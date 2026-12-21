//! Output types. Field order and names mirror template/output.schema.json;
//! every run is validated against that schema before it is written.

use serde::Serialize;

pub const SCHEMA_VERSION: &str = "1.1";

#[derive(Debug, Serialize)]
pub struct Output {
    pub schema_version: &'static str,
    pub source: Source,
    pub post: Post,
    pub comments: Vec<Comment>,
    pub stats: Stats,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub url: String,
    pub final_url: Option<String>,
    pub fetched_at: String,
    pub fetch_method: &'static str,
    pub page_format: &'static str,
}

#[derive(Debug, Serialize, Default)]
pub struct Post {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub subreddit: Option<String>,
    pub created_utc: Option<String>,
    pub edited: Option<bool>,
    pub edited_utc: Option<String>,
    pub score: Option<i64>,
    pub upvote_ratio: Option<f64>,
    pub num_comments: Option<i64>,
    pub awards: Option<i64>,
    pub flair: Option<String>,
    pub permalink: Option<String>,
    pub link_url: Option<String>,
    pub domain: Option<String>,
    pub post_type: Option<String>,
    pub is_nsfw: Option<bool>,
    pub is_spoiler: Option<bool>,
    pub body_text: String,
    pub links: Vec<String>,
    pub images: Vec<Image>,
    pub videos: Vec<String>,
}

#[derive(Debug, Serialize, Default)]
pub struct Comment {
    pub id: String,
    pub parent_id: String,
    pub depth: i64,
    pub author: Option<String>,
    pub is_submitter: bool,
    pub created_utc: Option<String>,
    pub edited: Option<bool>,
    pub edited_utc: Option<String>,
    pub score: Option<i64>,
    pub awards: Option<i64>,
    pub permalink: Option<String>,
    pub is_deleted: bool,
    pub is_stickied: Option<bool>,
    pub body_text: String,
    pub links: Vec<String>,
    pub images: Vec<Image>,
}

#[derive(Debug, Serialize, Clone)]
pub struct Image {
    pub url: String,
    pub origin: &'static str,
    pub local_path: Option<String>,
    pub download_status: &'static str,
    pub error: Option<String>,
}

impl Image {
    pub fn new(url: String, origin: &'static str) -> Self {
        Image { url, origin, local_path: None, download_status: "skipped", error: None }
    }
}

#[derive(Debug, Serialize, Default)]
pub struct Stats {
    pub comments_extracted: i64,
    pub comments_reported: Option<i64>,
    pub unexpanded_comment_threads: i64,
    pub images_found: i64,
    pub images_downloaded: i64,
}

/// What a page parser returns; main.rs wraps it into `Output`.
pub struct Parsed {
    pub page_format: &'static str,
    pub post: Post,
    pub comments: Vec<Comment>,
    pub unexpanded_comment_threads: i64,
    pub warnings: Vec<String>,
}
