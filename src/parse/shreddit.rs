//! Parser for www.reddit.com pages (the "shreddit" web-component markup).
//!
//! The post is a <shreddit-post> element whose attributes carry most metadata;
//! each comment is a <shreddit-comment> nested inside its parent, with its
//! body in a child element slot="comment".

use anyhow::{bail, Result};
use ego_tree::NodeRef;
use scraper::{ElementRef, Html, Node};

use super::{attr, attr_i64, flag, norm_time, sel};
use crate::model::{Comment, Image, Parsed, Post};
use crate::text::{self, absolutize, is_content_image, is_image_url, push_unique};

pub fn detect(doc: &Html) -> bool {
    doc.select(&sel("shreddit-post")).next().is_some()
}

pub fn parse(doc: &Html) -> Result<Parsed> {
    let mut warnings = Vec::new();
    let Some(p) = doc.select(&sel("shreddit-post")).next() else {
        bail!("no <shreddit-post> element on the page");
    };

    let mut post = Post {
        id: attr(p, "id").unwrap_or_default(),
        title: attr(p, "post-title").unwrap_or_default(),
        author: attr(p, "author"),
        subreddit: attr(p, "subreddit-name")
            .or_else(|| attr(p, "subreddit-prefixed-name").map(|s| s.trim_start_matches("r/").to_string())),
        created_utc: attr(p, "created-timestamp").and_then(|t| norm_time(&t)),
        score: attr_i64(p, "score"),
        num_comments: attr_i64(p, "comment-count"),
        awards: attr_i64(p, "award-count"),
        permalink: attr(p, "permalink").and_then(|s| absolutize(&s)),
        link_url: attr(p, "content-href").and_then(|s| absolutize(&s)),
        domain: attr(p, "domain"),
        post_type: attr(p, "post-type"),
        is_nsfw: Some(flag(p, "nsfw")),
        is_spoiler: Some(flag(p, "spoiler")),
        ..Default::default()
    };

    if post.title.is_empty() {
        if let Some(h1) = p.select(&sel("h1")).next() {
            post.title = text::extract(h1, &[]).text;
        }
    }
    if post.id.is_empty() {
        warnings.push("post id not found on the page".into());
    }
    // A text post links to itself; that is not a link_url.
    if let (Some(l), Some(pl)) = (&post.link_url, &post.permalink) {
        if l.trim_end_matches('/') == pl.trim_end_matches('/') {
            post.link_url = None;
        }
    }

    post.flair = p
        .select(&sel("shreddit-post-flair, [slot=\"post-flair\"]"))
        .next()
        .map(|f| text::extract(f, &[]).text)
        .filter(|s| !s.is_empty());

    // Edit time: shreddit shows a second <faceplate-timeago> in the credit bar when edited.
    post.edited = Some(false);
    if let Some(ts) = edited_ts(p, "shreddit-comment") {
        post.edited = Some(true);
        post.edited_utc = norm_time(&ts);
    }

    // Body text
    if let Some(body) = p.select(&sel("[slot=\"text-body\"]")).next() {
        let ex = text::extract(body, &[]);
        post.body_text = ex.text;
        post.links = ex.links;
        for u in ex.images {
            add_image(&mut post.images, u, "body");
        }
    }

    // Media
    let mut gallery = Vec::new();
    for g in p.select(&sel("gallery-carousel img, [slot=\"gallery\"] img")) {
        if let Some(u) = img_src(g) {
            push_unique(&mut gallery, u);
        }
    }
    if !gallery.is_empty() {
        for u in gallery {
            add_image(&mut post.images, u, "gallery");
        }
    } else {
        // Single image: the original file is the content-href; fall back to the shown <img>.
        let mut media = Vec::new();
        if let Some(l) = &post.link_url {
            if is_image_url(l) {
                media.push(l.clone());
            }
        }
        if media.is_empty() {
            for i in p.select(&sel("[slot=\"post-media-container\"] img, img#post-image")) {
                if let Some(u) = img_src(i) {
                    push_unique(&mut media, u);
                }
            }
        }
        for u in media {
            add_image(&mut post.images, u, "post_media");
        }
    }
    for v in p.select(&sel("shreddit-player, shreddit-player-2, video, source")) {
        if let Some(u) = attr(v, "src").and_then(|s| absolutize(&s)) {
            push_unique(&mut post.videos, u);
        }
    }
    if let Some(l) = &post.link_url {
        let host = url::Url::parse(l).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        if ["v.redd.it", "youtube.com", "www.youtube.com", "youtu.be", "streamable.com"].contains(&host.as_str()) {
            push_unique(&mut post.videos, l.clone());
        }
    }

    // Comments
    let post_fullname = post.id.clone();
    let mut comments = Vec::new();
    for c in doc.select(&sel("shreddit-comment")) {
        comments.push(parse_comment(c, &post_fullname, post.author.as_deref()));
    }

    let unexpanded = doc
        .select(&sel("faceplate-partial[src*=\"more-comments\"], faceplate-partial[src*=\"comments/\"]"))
        .count() as i64;

    Ok(Parsed { page_format: "shreddit", post, comments, unexpanded_comment_threads: unexpanded, warnings })
}

fn parse_comment(c: ElementRef, post_fullname: &str, op: Option<&str>) -> Comment {
    let author = attr(c, "author");
    let id = attr(c, "thingid").unwrap_or_default();
    let parent_id = attr(c, "parentid").unwrap_or_else(|| post_fullname.to_string());
    let deleted = flag(c, "is-author-deleted")
        || matches!(author.as_deref(), Some("[deleted]") | Some("[removed]"));

    let mut out = Comment {
        id,
        parent_id,
        depth: attr_i64(c, "depth").unwrap_or(0),
        is_submitter: author.is_some() && author.as_deref() == op,
        author: if deleted { None } else { author },
        score: attr_i64(c, "score"),
        awards: attr_i64(c, "award-count"),
        permalink: attr(c, "permalink").and_then(|s| absolutize(&s)),
        is_deleted: deleted,
        is_stickied: Some(flag(c, "stickied")),
        ..Default::default()
    };

    // Created time: attribute if present, else the first timestamp in this comment's own meta.
    out.created_utc = attr(c, "created")
        .or_else(|| attr(c, "created-timestamp"))
        .or_else(|| own_timestamps(c).into_iter().next())
        .and_then(|t| norm_time(&t));
    out.edited = Some(false);
    if let Some(ts) = edited_ts(c, "shreddit-comment") {
        out.edited = Some(true);
        out.edited_utc = norm_time(&ts);
    }

    if let Some(body) = own_child_slot(c, "comment") {
        let ex = text::extract(body, &["shreddit-comment"]);
        out.body_text = ex.text;
        out.links = ex.links;
        for u in ex.images {
            add_image(&mut out.images, u, "comment");
        }
    }
    if matches!(out.body_text.as_str(), "[deleted]" | "[removed]") {
        out.is_deleted = true;
    }
    out
}

fn add_image(v: &mut Vec<Image>, url: String, origin: &'static str) {
    if !v.iter().any(|i| i.url == url) {
        v.push(Image::new(url, origin));
    }
}

fn img_src(e: ElementRef) -> Option<String> {
    attr(e, "data-lazy-src")
        .or_else(|| attr(e, "src"))
        .and_then(|s| absolutize(&s))
        .filter(|u| is_content_image(u))
}

/// Elements of `root` (excluding anything inside a nested `stop` element), depth-first.
fn own_elements<'a>(root: ElementRef<'a>, stop: &str) -> Vec<ElementRef<'a>> {
    fn rec<'a>(n: NodeRef<'a, Node>, stop: &str, out: &mut Vec<ElementRef<'a>>) {
        for ch in n.children() {
            if let Some(e) = ElementRef::wrap(ch) {
                if e.value().name() == stop {
                    continue;
                }
                out.push(e);
                rec(ch, stop, out);
            }
        }
    }
    let mut out = Vec::new();
    rec(*root, stop, &mut out);
    out
}

fn own_child_slot<'a>(c: ElementRef<'a>, slot: &str) -> Option<ElementRef<'a>> {
    own_elements(c, "shreddit-comment")
        .into_iter()
        .find(|e| e.value().attr("slot") == Some(slot))
}

/// Timestamps (faceplate-timeago[ts] or time[datetime]) belonging to this element itself.
fn own_timestamps(root: ElementRef) -> Vec<String> {
    let mut v = Vec::new();
    for e in own_elements(root, "shreddit-comment") {
        let ts = match e.value().name() {
            "faceplate-timeago" => e.value().attr("ts"),
            "time" => e.value().attr("datetime"),
            _ => None,
        };
        if let Some(t) = ts {
            if !v.iter().any(|x: &String| x == t) {
                v.push(t.to_string());
            }
        }
    }
    v
}

/// An "edited" marker: a timestamp element whose surrounding text mentions "edited".
fn edited_ts(root: ElementRef, stop: &str) -> Option<String> {
    for e in own_elements(root, stop) {
        let name = e.value().name();
        if name != "faceplate-timeago" && name != "time" {
            continue;
        }
        // Only the parent's own text, so a later "edited" label does not tag the created time.
        let around: String = e
            .parent()
            .map(|p| {
                p.children()
                    .filter_map(|n| n.value().as_text().map(|t| t.to_lowercase()))
                    .collect()
            })
            .unwrap_or_default();
        if around.contains("edited") {
            return e.value().attr("ts").or(e.value().attr("datetime")).map(str::to_string);
        }
    }
    None
}
