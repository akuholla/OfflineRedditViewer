//! Parser for old.reddit.com pages. Metadata lives in data-* attributes on
//! div.thing elements; replies sit in the parent comment's div.child.

use anyhow::{bail, Result};
use scraper::{ElementRef, Html};

use super::{attr, attr_i64, norm_time, sel};
use crate::model::{Comment, Image, Parsed, Post};
use crate::text::{self, absolutize, is_content_image, is_image_url, push_unique};

pub fn detect(doc: &Html) -> bool {
    doc.select(&sel("div.thing.link")).next().is_some()
}

pub fn parse(doc: &Html) -> Result<Parsed> {
    let mut warnings = Vec::new();
    let Some(p) = doc.select(&sel("#siteTable div.thing.link, div.thing.link")).next() else {
        bail!("no div.thing.link element on the page");
    };

    let mut post = Post {
        id: attr(p, "data-fullname").unwrap_or_default(),
        author: attr(p, "data-author"),
        subreddit: attr(p, "data-subreddit"),
        score: attr_i64(p, "data-score"),
        num_comments: attr_i64(p, "data-comments-count"),
        permalink: attr(p, "data-permalink").and_then(|s| absolutize(&s)),
        link_url: attr(p, "data-url").and_then(|s| absolutize(&s)),
        domain: attr(p, "data-domain"),
        post_type: attr(p, "data-type").filter(|t| t != "link").or_else(|| guess_type(p)),
        is_nsfw: Some(attr(p, "data-nsfw").as_deref() == Some("true")),
        is_spoiler: Some(attr(p, "data-spoiler").as_deref() == Some("true")),
        ..Default::default()
    };
    post.title = p.select(&sel("a.title")).next().map(|t| text::extract(t, &[]).text).unwrap_or_default();
    post.created_utc = attr(p, "data-timestamp")
        .and_then(|ms| ms.parse::<i64>().ok())
        .and_then(|ms| chrono::DateTime::from_timestamp_millis(ms))
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .or_else(|| first_attr(p, "p.tagline time", "datetime").and_then(|t| norm_time(&t)));
    post.flair = p
        .select(&sel("span.linkflairlabel"))
        .next()
        .map(|f| attr(f, "title").unwrap_or_else(|| text::extract(f, &[]).text))
        .filter(|s| !s.is_empty());
    let edited = first_attr(p, "p.tagline time.edited-timestamp", "datetime");
    post.edited = Some(edited.is_some());
    post.edited_utc = edited.and_then(|t| norm_time(&t));

    if let (Some(l), Some(pl)) = (&post.link_url, &post.permalink) {
        if l.trim_end_matches('/') == pl.trim_end_matches('/') {
            post.link_url = None;
        }
    }
    if post.id.is_empty() {
        warnings.push("post id not found on the page".into());
    }

    if let Some(body) = p.select(&sel("div.expando div.usertext-body div.md")).next() {
        let ex = text::extract(body, &[]);
        post.body_text = ex.text;
        post.links = ex.links;
        for u in ex.images {
            add_image(&mut post.images, u, "body");
        }
    }

    // Gallery tiles link to full-size previews.
    let mut gallery = Vec::new();
    for a in p.select(&sel("div.gallery-tile a, div.media-gallery a")) {
        if let Some(u) = attr(a, "href").and_then(|s| absolutize(&s)).filter(|u| is_image_url(u)) {
            push_unique(&mut gallery, u);
        }
    }
    for u in &gallery {
        add_image(&mut post.images, u.clone(), "gallery");
    }
    if gallery.is_empty() {
        if let Some(l) = post.link_url.clone().filter(|l| is_image_url(l)) {
            add_image(&mut post.images, l, "post_media");
        } else {
            for i in p.select(&sel("div.media-preview img")) {
                if let Some(u) = attr(i, "src").and_then(|s| absolutize(&s)).filter(|u| is_content_image(u)) {
                    add_image(&mut post.images, u, "post_media");
                }
            }
        }
    }
    if let Some(l) = &post.link_url {
        let host = url::Url::parse(l).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        if ["v.redd.it", "youtube.com", "www.youtube.com", "youtu.be", "streamable.com"].contains(&host.as_str()) {
            post.videos.push(l.clone());
        }
    }

    let mut comments = Vec::new();
    for c in doc.select(&sel("div.commentarea div.thing.comment")) {
        comments.push(parse_comment(c, &post.id));
    }
    let unexpanded = doc.select(&sel("div.commentarea div.thing.morechildren")).count() as i64;

    Ok(Parsed { page_format: "old_reddit", post, comments, unexpanded_comment_threads: unexpanded, warnings })
}

fn parse_comment(c: ElementRef, post_fullname: &str) -> Comment {
    // Ancestor comments give parent and depth.
    let mut ancestors = c
        .ancestors()
        .filter_map(ElementRef::wrap)
        .filter(|a| a.value().name() == "div" && a.value().has_class("comment", scraper::CaseSensitivity::AsciiCaseInsensitive)
            && a.value().has_class("thing", scraper::CaseSensitivity::AsciiCaseInsensitive));
    let parent = ancestors.next();
    let depth = parent.map(|_| 1 + ancestors.count() as i64).unwrap_or(0);

    let classes: Vec<&str> = c.value().classes().collect();
    let deleted = classes.contains(&"deleted") || attr(c, "data-author").is_none();
    let entry = c.children().filter_map(ElementRef::wrap).find(|e| e.value().has_class("entry", scraper::CaseSensitivity::AsciiCaseInsensitive));

    let mut out = Comment {
        id: attr(c, "data-fullname").unwrap_or_default(),
        parent_id: parent.and_then(|p| attr(p, "data-fullname")).unwrap_or_else(|| post_fullname.to_string()),
        depth,
        author: if deleted { None } else { attr(c, "data-author") },
        permalink: attr(c, "data-permalink").and_then(|s| absolutize(&s)),
        is_deleted: deleted,
        is_stickied: Some(classes.contains(&"stickied")),
        ..Default::default()
    };
    if let Some(e) = entry {
        out.is_submitter = e.select(&sel("p.tagline a.author.submitter")).next().is_some();
        out.created_utc = first_attr(e, "p.tagline time.live-timestamp", "datetime").and_then(|t| norm_time(&t));
        let edited = first_attr(e, "p.tagline time.edited-timestamp", "datetime");
        out.edited = Some(edited.is_some());
        out.edited_utc = edited.and_then(|t| norm_time(&t));
        out.score = first_attr(e, "p.tagline span.score.unvoted", "title").and_then(|s| s.parse().ok());
        if let Some(body) = e.select(&sel("div.usertext-body div.md")).next() {
            let ex = text::extract(body, &[]);
            out.body_text = ex.text;
            out.links = ex.links;
            for u in ex.images {
                add_image(&mut out.images, u, "comment");
            }
        }
    }
    if matches!(out.body_text.as_str(), "[deleted]" | "[removed]") {
        out.is_deleted = true;
    }
    out
}

fn first_attr(root: ElementRef, css: &str, name: &str) -> Option<String> {
    root.select(&sel(css)).next().and_then(|e| attr(e, name))
}

fn guess_type(p: ElementRef) -> Option<String> {
    let classes: Vec<&str> = p.value().classes().collect();
    if classes.contains(&"self") {
        Some("text".into())
    } else {
        Some("link".into())
    }
}

fn add_image(v: &mut Vec<Image>, url: String, origin: &'static str) {
    if !v.iter().any(|i| i.url == url) {
        v.push(Image::new(url, origin));
    }
}
