//! Reddit's official Data API (OAuth, application-only).
//!
//! Credentials come from environment variables or a JSON file (see
//! `Credentials::load`). The app gets a token with the client_credentials
//! grant, so no Reddit password is ever needed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, SecondsFormat};
use reqwest::blocking::Client;
use scraper::Html;
use serde::Deserialize;
use serde_json::Value;

use crate::model::{Comment, Image, Parsed, Post};
use crate::text::{self, absolutize, is_image_url, push_unique};

const OAUTH: &str = "https://oauth.reddit.com";
/// /api/morechildren takes at most 100 ids per call.
const MORE_BATCH: usize = 100;

// ---------------------------------------------------------------- credentials

#[derive(Debug, Deserialize)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
    /// Your Reddit username; Reddit asks for it in the User-Agent. Not used to log in.
    pub username: String,
}

impl Credentials {
    /// Environment variables win; then `--credentials FILE`; then
    /// ./reddit_credentials.json; then ~/.config/reddit-extract/credentials.json.
    /// Ok(None) when nothing is configured.
    pub fn load(explicit: Option<&Path>) -> Result<Option<(Credentials, String)>> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        if let (Some(id), Some(secret), Some(user)) =
            (env("REDDIT_CLIENT_ID"), env("REDDIT_CLIENT_SECRET"), env("REDDIT_USERNAME"))
        {
            return Ok(Some((Credentials { client_id: id, client_secret: secret, username: user }, "environment".into())));
        }
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(p) = explicit {
            if !p.exists() {
                bail!("credentials file {} does not exist", p.display());
            }
            candidates.push(p.to_path_buf());
        }
        candidates.push(PathBuf::from("reddit_credentials.json"));
        if let Some(home) = std::env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join(".config/reddit-extract/credentials.json"));
        }
        for p in candidates {
            if p.exists() {
                let raw = std::fs::read_to_string(&p).with_context(|| format!("could not read {}", p.display()))?;
                let c: Credentials = serde_json::from_str(&raw)
                    .with_context(|| format!("{} must hold client_id, client_secret and username", p.display()))?;
                return Ok(Some((c, p.display().to_string())));
            }
        }
        Ok(None)
    }
}

// ---------------------------------------------------------------- client

pub struct Api {
    http: Client,
    token: String,
    pub requests: u32,
}

impl Api {
    pub fn login(creds: &Credentials) -> Result<Api> {
        let ua = format!("rust:reddit-extract:v{} (by /u/{})", env!("CARGO_PKG_VERSION"), creds.username);
        let http = Client::builder().user_agent(ua).timeout(Duration::from_secs(30)).build()?;
        let resp = http
            .post("https://www.reddit.com/api/v1/access_token")
            .basic_auth(&creds.client_id, Some(&creds.client_secret))
            .form(&[("grant_type", "client_credentials")])
            .send()
            .context("could not reach Reddit's token endpoint")?;
        let status = resp.status();
        let body: Value = resp.json().unwrap_or(Value::Null);
        let Some(token) = body.get("access_token").and_then(Value::as_str) else {
            bail!(
                "Reddit refused the API credentials (HTTP {status}: {}). Check client_id and client_secret, \
                 and that the app at https://www.reddit.com/prefs/apps is of type \"script\"",
                body
            );
        };
        Ok(Api { http, token: token.to_string(), requests: 1 })
    }

    /// GET a JSON document from oauth.reddit.com, waiting when the rate limit runs low.
    pub fn get(&mut self, path_and_query: &str) -> Result<Value> {
        let url = format!("{OAUTH}{path_and_query}");
        for attempt in 0..3 {
            let resp = self.http.get(&url).bearer_auth(&self.token).send().with_context(|| format!("request to {url} failed"))?;
            self.requests += 1;
            let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
            let remaining = header("x-ratelimit-remaining");
            let reset = header("x-ratelimit-reset");
            let status = resp.status();
            if status.as_u16() == 429 && attempt < 2 {
                let wait = reset.unwrap_or(10.0).clamp(1.0, 600.0);
                eprintln!("Rate limited by Reddit; waiting {wait:.0}s");
                sleep(Duration::from_secs_f64(wait));
                continue;
            }
            if !status.is_success() {
                let text = resp.text().unwrap_or_default();
                bail!("Reddit API answered HTTP {status} for {url}: {}", text.chars().take(300).collect::<String>());
            }
            let v: Value = resp.json().context("Reddit API did not return JSON")?;
            if let (Some(rem), Some(reset)) = (remaining, reset) {
                if rem < 2.0 {
                    eprintln!("Rate limit nearly used up; waiting {reset:.0}s");
                    sleep(Duration::from_secs_f64(reset.clamp(1.0, 600.0)));
                }
            }
            return Ok(v);
        }
        bail!("Reddit kept rate limiting {url}")
    }
}

/// Follow a short link (redd.it/<id> or /r/<sub>/s/<code>) to find the post id.
pub fn resolve_post_id(u: &url::Url) -> Result<String> {
    let http = Client::builder()
        .user_agent(crate::fetch::USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let resp = http.get(u.as_str()).send().context("could not resolve the short link")?;
    let loc = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(absolutize)
        .and_then(|l| url::Url::parse(&l).ok());
    match loc.as_ref().and_then(crate::fetch::post_id_from_url) {
        Some(id) => Ok(id),
        None => bail!("could not find the post behind {u}; open it in a browser and pass the full /comments/<id>/ URL"),
    }
}

// ---------------------------------------------------------------- download + assemble

pub struct Options {
    /// Fetch "load more comments" and "continue this thread" stubs.
    pub expand: bool,
}

/// Fetch the post and all its comments through the API.
pub fn fetch(api: &mut Api, post_id: &str, opts: &Options) -> Result<Parsed> {
    let doc = api.get(&format!("/comments/{post_id}?raw_json=1&limit=500&depth=50&sort=confidence"))?;
    let mut parsed = from_listing(&doc)?;
    if !opts.expand {
        return Ok(parsed.finish());
    }

    // Expand stubs until none are left (or they stop yielding anything new).
    let link_id = parsed.post.id.clone();
    let mut rounds = 0;
    while !parsed.more.is_empty() && rounds < 200 {
        rounds += 1;
        let stubs = std::mem::take(&mut parsed.more);
        let mut ids: Vec<String> = Vec::new();
        for stub in stubs {
            if stub.children.is_empty() {
                // "Continue this thread": load the subtree under the parent comment.
                let parent = stub.parent_id.trim_start_matches("t1_").to_string();
                let short = link_id.trim_start_matches("t3_");
                match api.get(&format!("/comments/{short}?raw_json=1&limit=500&depth=50&comment={parent}")) {
                    Ok(sub) => {
                        if let Some(listing) = sub.get(1) {
                            parsed.walk_listing(listing, &stub.parent_id);
                        }
                    }
                    Err(e) => {
                        parsed.warnings.push(format!("could not load thread under {}: {e:#}", stub.parent_id));
                        parsed.failed_stubs += 1;
                    }
                }
            } else {
                ids.extend(stub.children);
            }
        }
        ids.retain(|id| !parsed.seen.contains(&format!("t1_{id}")));
        for chunk in ids.chunks(MORE_BATCH) {
            let q = format!(
                "/api/morechildren?api_type=json&raw_json=1&limit_children=false&link_id={link_id}&children={}",
                chunk.join(",")
            );
            match api.get(&q) {
                Ok(v) => {
                    let things = v.pointer("/json/data/things").and_then(Value::as_array).cloned().unwrap_or_default();
                    for t in &things {
                        parsed.add_thing(t, None);
                    }
                }
                Err(e) => {
                    parsed.warnings.push(format!("could not load {} more comments: {e:#}", chunk.len()));
                    parsed.failed_stubs += 1;
                }
            }
        }
        eprintln!("Loaded {} comments so far", parsed.comments.len());
    }
    Ok(parsed.finish())
}

/// A comment listing being assembled; comments arrive in any order and are
/// put in thread order by `finish`.
pub struct Building {
    pub post: Post,
    pub comments: HashMap<String, Comment>,
    /// parent fullname -> child fullnames, in the order Reddit gave them
    pub children: HashMap<String, Vec<String>>,
    pub seen: HashSet<String>,
    pub more: Vec<MoreStub>,
    pub failed_stubs: i64,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct MoreStub {
    pub parent_id: String,
    pub children: Vec<String>,
}

/// Read either a plain /comments/<id> response or a capture bundle saved by the
/// browser extension (format "reddit-extract-capture/1"), whose "load more"
/// parts were already fetched in the browser. Returns the result and the post URL.
pub fn from_saved(doc: &Value) -> Result<(Parsed, Option<String>)> {
    let format = doc.get("format").and_then(Value::as_str).unwrap_or("");
    if !format.starts_with("reddit-extract-capture/") {
        let b = from_listing(doc)?;
        let url = b.post.permalink.clone();
        return Ok((b.finish(), url));
    }
    if format != "reddit-extract-capture/1" {
        bail!("capture format {format} is newer than this CLI understands; rebuild reddit-extract");
    }
    let mut b = from_listing(doc.get("listing").context("capture has no listing")?)?;
    b.more.clear(); // the browser already followed them
    for t in doc.get("more").and_then(Value::as_array).into_iter().flatten() {
        b.add_thing(t, None);
    }
    for th in doc.get("threads").and_then(Value::as_array).into_iter().flatten() {
        let parent = th.get("parent_id").and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(listing) = th.get("listing") {
            b.walk_listing(listing, &parent);
        }
    }
    b.more.clear(); // stubs inside the added parts are counted in "unexpanded" below
    b.failed_stubs = doc.get("unexpanded").and_then(Value::as_i64).unwrap_or(0);
    for e in doc.get("errors").and_then(Value::as_array).into_iter().flatten() {
        if let Some(e) = e.as_str() {
            b.warnings.push(format!("browser capture: {e}"));
        }
    }
    let url = doc.get("post_url").and_then(Value::as_str).map(str::to_string).or_else(|| b.post.permalink.clone());
    Ok((b.finish(), url))
}

/// Parse the two-listing response of /comments/<id> (also what <post url>.json returns).
pub fn from_listing(doc: &Value) -> Result<Building> {
    let post_data = doc
        .pointer("/0/data/children/0/data")
        .context("unexpected API response: no post in the first listing")?;
    let mut b = Building {
        post: post_from(post_data),
        comments: HashMap::new(),
        children: HashMap::new(),
        seen: HashSet::new(),
        more: Vec::new(),
        failed_stubs: 0,
        warnings: Vec::new(),
    };
    if let Some(listing) = doc.get(1) {
        let root = b.post.id.clone();
        b.walk_listing(listing, &root);
    }
    Ok(b)
}

impl Building {
    fn walk_listing(&mut self, listing: &Value, default_parent: &str) {
        let Some(items) = listing.pointer("/data/children").and_then(Value::as_array) else { return };
        for t in items {
            self.add_thing(t, Some(default_parent));
        }
    }

    /// Add a t1 (comment) or more stub, and recurse into its replies.
    fn add_thing(&mut self, t: &Value, default_parent: Option<&str>) {
        let kind = t.get("kind").and_then(Value::as_str).unwrap_or("");
        let d = &t["data"];
        let parent = d
            .get("parent_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| default_parent.map(str::to_string))
            .unwrap_or_default();
        match kind {
            "t1" => {
                let c = comment_from(d, &parent);
                let id = c.id.clone();
                if self.seen.insert(id.clone()) {
                    self.children.entry(parent).or_default().push(id.clone());
                    self.comments.insert(id.clone(), c);
                }
                if let Some(replies) = d.get("replies").filter(|r| r.is_object()) {
                    self.walk_listing(replies, &id);
                }
            }
            "more" => {
                let children: Vec<String> = d
                    .get("children")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let continue_thread = children.is_empty() || d.get("id").and_then(Value::as_str) == Some("_");
                if continue_thread && parent.starts_with("t3_") {
                    return; // nothing to load
                }
                self.more.push(MoreStub { parent_id: parent, children: if continue_thread { vec![] } else { children } });
            }
            _ => {}
        }
    }

    /// Flatten to thread order (depth-first, Reddit's sibling order) and fix depths.
    pub fn finish(mut self) -> Parsed {
        let mut flat = Vec::with_capacity(self.comments.len());
        let mut stack: Vec<(String, i64)> = self
            .children
            .get(&self.post.id)
            .map(|v| v.iter().rev().map(|id| (id.clone(), 0)).collect())
            .unwrap_or_default();
        while let Some((id, depth)) = stack.pop() {
            if let Some(mut c) = self.comments.remove(&id) {
                c.depth = depth;
                if let Some(kids) = self.children.get(&id) {
                    for k in kids.iter().rev() {
                        stack.push((k.clone(), depth + 1));
                    }
                }
                flat.push(c);
            }
        }
        // Anything whose parent never arrived: keep it rather than drop it.
        if !self.comments.is_empty() {
            self.warnings.push(format!("{} comment(s) arrived without their parent; listed at the end", self.comments.len()));
            let mut rest: Vec<Comment> = self.comments.into_values().collect();
            rest.sort_by(|a, b| a.created_utc.cmp(&b.created_utc));
            flat.extend(rest);
        }
        let op = self.post.author.clone();
        for c in &mut flat {
            if op.is_some() && c.author == op {
                c.is_submitter = true;
            }
        }
        let unexpanded = self.more.len() as i64 + self.failed_stubs;
        Parsed {
            page_format: "reddit_api",
            post: self.post,
            comments: flat,
            unexpanded_comment_threads: unexpanded,
            warnings: self.warnings,
        }
    }
}

// ---------------------------------------------------------------- field mapping

fn s(d: &Value, k: &str) -> Option<String> {
    d.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}
fn i(d: &Value, k: &str) -> Option<i64> {
    d.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
}
fn b(d: &Value, k: &str) -> Option<bool> {
    d.get(k).and_then(Value::as_bool)
}
fn time(v: Option<&Value>) -> Option<String> {
    let secs = v?.as_f64()?;
    DateTime::from_timestamp(secs as i64, 0).map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true))
}
/// `edited` is false, or the edit time in epoch seconds.
fn edited(d: &Value) -> (Option<bool>, Option<String>) {
    match d.get("edited") {
        Some(Value::Bool(b)) => (Some(*b), None),
        Some(v @ Value::Number(_)) => (Some(true), time(Some(v))),
        _ => (None, None),
    }
}
fn author(d: &Value) -> (Option<String>, bool) {
    match s(d, "author") {
        Some(a) if a == "[deleted]" || a == "[removed]" => (None, true),
        other => (other, false),
    }
}

/// Body HTML -> plain text, links and image URLs.
fn body(html: Option<String>, fallback: Option<String>) -> text::Extracted {
    match html {
        Some(h) => {
            let frag = Html::parse_fragment(&h);
            text::extract(frag.root_element(), &[])
        }
        None => text::Extracted { text: fallback.map(|t| text::tidy(&t)).unwrap_or_default(), ..Default::default() },
    }
}

/// Best URL of one media_metadata entry (still image, or gif for animated ones).
fn media_url(m: &Value) -> Option<String> {
    let src = m.get("s")?;
    s(src, "u").or_else(|| s(src, "gif")).or_else(|| s(src, "mp4"))
}

fn add_image(v: &mut Vec<Image>, url: String, origin: &'static str) {
    if !v.iter().any(|i| i.url == url) {
        v.push(Image::new(url, origin));
    }
}

pub fn post_from(d: &Value) -> Post {
    let (author, _) = author(d);
    let (edited, edited_utc) = edited(d);
    let is_self = b(d, "is_self").unwrap_or(false);
    let ex = body(s(d, "selftext_html"), s(d, "selftext"));
    let permalink = s(d, "permalink").and_then(|p| absolutize(&p));
    let link_url = s(d, "url_overridden_by_dest").or_else(|| s(d, "url")).and_then(|u| absolutize(&u));

    let mut post = Post {
        id: s(d, "name").unwrap_or_else(|| format!("t3_{}", s(d, "id").unwrap_or_default())),
        title: s(d, "title").unwrap_or_default(),
        author,
        subreddit: s(d, "subreddit"),
        created_utc: time(d.get("created_utc")),
        edited,
        edited_utc,
        score: i(d, "score"),
        upvote_ratio: d.get("upvote_ratio").and_then(Value::as_f64),
        num_comments: i(d, "num_comments"),
        awards: i(d, "total_awards_received"),
        flair: s(d, "link_flair_text"),
        link_url: if is_self { None } else { link_url },
        permalink,
        domain: s(d, "domain"),
        post_type: Some(post_type(d)),
        is_nsfw: b(d, "over_18"),
        is_spoiler: b(d, "spoiler"),
        body_text: ex.text,
        links: ex.links,
        ..Default::default()
    };

    // Gallery, in the order the post shows it.
    let meta = d.get("media_metadata").and_then(Value::as_object);
    let mut in_gallery = HashSet::new();
    if let Some(items) = d.pointer("/gallery_data/items").and_then(Value::as_array) {
        for it in items {
            if let Some(mid) = it.get("media_id").and_then(Value::as_str) {
                in_gallery.insert(mid.to_string());
                if let Some(u) = meta.and_then(|m| m.get(mid)).and_then(media_url) {
                    add_image(&mut post.images, u, "gallery");
                }
            }
        }
    }
    // Single image post, or the preview image of a link post.
    if post.images.is_empty() && !is_self {
        if let Some(l) = post.link_url.clone().filter(|l| is_image_url(l)) {
            add_image(&mut post.images, l, "post_media");
        } else if let Some(u) = d.pointer("/preview/images/0/source/url").and_then(Value::as_str) {
            add_image(&mut post.images, u.to_string(), "post_media");
        }
    }
    // Images in the body: links in the text, then inline media not in a gallery.
    for u in ex.images {
        add_image(&mut post.images, u, "body");
    }
    if let Some(m) = meta {
        for (mid, entry) in m {
            if !in_gallery.contains(mid) && entry.get("e").and_then(Value::as_str) != Some("RedditVideo") {
                if let Some(u) = media_url(entry) {
                    add_image(&mut post.images, u, "body");
                }
            }
        }
    }

    // Videos
    for p in ["/secure_media/reddit_video/fallback_url", "/media/reddit_video/fallback_url", "/preview/reddit_video_preview/fallback_url"] {
        if let Some(u) = d.pointer(p).and_then(Value::as_str) {
            push_unique(&mut post.videos, u.to_string());
        }
    }
    if let Some(l) = &post.link_url {
        let host = url::Url::parse(l).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        if ["v.redd.it", "youtube.com", "www.youtube.com", "youtu.be", "streamable.com"].contains(&host.as_str()) {
            push_unique(&mut post.videos, l.clone());
        }
    }
    post
}

fn post_type(d: &Value) -> String {
    if b(d, "is_gallery") == Some(true) {
        "gallery".into()
    } else if b(d, "is_video") == Some(true) {
        "video".into()
    } else if b(d, "is_self") == Some(true) {
        "text".into()
    } else if let Some(h) = s(d, "post_hint") {
        match h.as_str() {
            "hosted:video" | "rich:video" => "video".into(),
            other => other.into(), // image, link, ...
        }
    } else {
        "link".into()
    }
}

pub fn comment_from(d: &Value, parent: &str) -> Comment {
    let (author, author_gone) = author(d);
    let (edited, edited_utc) = edited(d);
    let ex = body(s(d, "body_html"), s(d, "body"));
    let mut c = Comment {
        id: s(d, "name").unwrap_or_else(|| format!("t1_{}", s(d, "id").unwrap_or_default())),
        parent_id: parent.to_string(),
        depth: i(d, "depth").unwrap_or(0),
        author,
        is_submitter: b(d, "is_submitter").unwrap_or(false),
        created_utc: time(d.get("created_utc")),
        edited,
        edited_utc,
        score: i(d, "score"),
        awards: i(d, "total_awards_received"),
        permalink: s(d, "permalink").and_then(|p| absolutize(&p)),
        is_deleted: author_gone,
        is_stickied: b(d, "stickied"),
        body_text: ex.text,
        links: ex.links,
        images: Vec::new(),
    };
    if matches!(c.body_text.as_str(), "[deleted]" | "[removed]") {
        c.is_deleted = true;
    }
    for u in ex.images {
        add_image(&mut c.images, u, "comment");
    }
    if let Some(m) = d.get("media_metadata").and_then(Value::as_object) {
        for entry in m.values() {
            if let Some(u) = media_url(entry) {
                add_image(&mut c.images, u, "comment");
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_bundle_merges_loaded_parts() {
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/capture_sample.json")).unwrap();
        let doc: Value = serde_json::from_str(&raw).unwrap();
        let (p, url) = from_saved(&doc).unwrap();
        let ids: Vec<&str> = p.comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["t1_c1", "t1_c2", "t1_c7", "t1_c4", "t1_c3", "t1_c5", "t1_c6"]);
        assert_eq!(p.comments[2].depth, 2);
        assert_eq!(p.unexpanded_comment_threads, 0);
        assert_eq!(url.as_deref(), Some("https://www.reddit.com/r/testsub/comments/abc123/gallery_stuff/"));
    }

    #[test]
    fn listing_to_flat_thread_order() {
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/api_sample.json")).unwrap();
        let doc: Value = serde_json::from_str(&raw).unwrap();
        let b = from_listing(&doc).unwrap();
        assert_eq!(b.more.len(), 2, "one 'load more' and one 'continue thread' stub");
        let p = b.finish();
        let ids: Vec<&str> = p.comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["t1_c1", "t1_c2", "t1_c4", "t1_c3"]);
        let depths: Vec<i64> = p.comments.iter().map(|c| c.depth).collect();
        assert_eq!(depths, [0, 1, 0, 0]);
        assert_eq!(p.post.post_type.as_deref(), Some("gallery"));
        assert_eq!(p.post.images.len(), 2);
        assert_eq!(p.post.upvote_ratio, Some(0.93));
        assert!(p.comments[1].is_submitter);
        assert_eq!(p.comments[1].edited_utc.as_deref(), Some("2025-12-01T13:00:00Z"));
        assert!(p.comments[3].is_deleted && p.comments[3].author.is_none());
        assert_eq!(p.unexpanded_comment_threads, 2);
    }
}
