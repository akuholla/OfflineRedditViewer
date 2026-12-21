//! `reddit-extract --serve`: a local web app for browsing the output folder.
//!
//! Listens on 127.0.0.1 only. Routes:
//!   GET /                 the app (web/index.html, built into the binary)
//!   GET /api/posts        one summary per output JSON file
//!   GET /files/<path>     a file under the output folder (JSON or image)

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use tiny_http::{Header, Method, Request, Response, Server};

const APP: &str = include_str!("../web/index.html");

#[derive(Serialize)]
struct Summary {
    /// Path of the JSON file relative to the output folder, with forward slashes
    path: String,
    /// Folder the file sits in (the processing date), or "" at the top level
    folder: String,
    title: String,
    subreddit: Option<String>,
    author: Option<String>,
    created_utc: Option<String>,
    fetched_at: Option<String>,
    score: Option<i64>,
    num_comments: Option<i64>,
    comments_extracted: usize,
    images: usize,
    /// First downloaded image, relative to the output folder
    thumbnail: Option<String>,
    post_type: Option<String>,
    flair: Option<String>,
}

pub fn serve(output_dir: &Path, port: u16) -> Result<()> {
    std::fs::create_dir_all(output_dir)?;
    let root = output_dir.canonicalize().with_context(|| format!("cannot open {}", output_dir.display()))?;
    let server = Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!("cannot listen on port {port}: {e}"))?;
    eprintln!("Browsing {}\nOpen http://127.0.0.1:{port} (Ctrl-C to stop)", root.display());
    for req in server.incoming_requests() {
        if let Err(e) = handle(req, &root) {
            eprintln!("request failed: {e:#}");
        }
    }
    Ok(())
}

fn handle(req: Request, root: &Path) -> Result<()> {
    if *req.method() != Method::Get && *req.method() != Method::Head {
        return Ok(req.respond(Response::from_string("method not allowed").with_status_code(405))?);
    }
    let url = req.url().split('?').next().unwrap_or("/").to_string();
    match url.as_str() {
        "/" | "/index.html" => respond_bytes(req, APP.as_bytes().to_vec(), "text/html; charset=utf-8"),
        "/api/posts" => {
            let body = serde_json::to_vec(&list_posts(root))?;
            respond_bytes(req, body, "application/json")
        }
        p if p.starts_with("/files/") => {
            let rel = percent_decode(&p["/files/".len()..]);
            match safe_join(root, &rel) {
                Some(path) if path.is_file() => {
                    let bytes = std::fs::read(&path)?;
                    respond_bytes(req, bytes, content_type(&path))
                }
                _ => Ok(req.respond(Response::from_string("not found").with_status_code(404))?),
            }
        }
        _ => Ok(req.respond(Response::from_string("not found").with_status_code(404))?),
    }
}

fn respond_bytes(req: Request, body: Vec<u8>, ctype: &str) -> Result<()> {
    let header = Header::from_bytes("Content-Type", ctype).expect("valid header");
    let nocache = Header::from_bytes("Cache-Control", "no-store").expect("valid header");
    Ok(req.respond(Response::from_data(body).with_header(header).with_header(nocache))?)
}

/// Every *.json in the output folder and its subfolders (one level deep: the date folders).
fn list_posts(root: &Path) -> Vec<Summary> {
    let mut files = Vec::new();
    collect_json(root, root, 0, &mut files);
    let mut out: Vec<Summary> = files.iter().filter_map(|p| summarize(root, p)).collect();
    out.sort_by(|a, b| b.folder.cmp(&a.folder).then(b.created_utc.cmp(&a.created_utc)));
    out
}

fn collect_json(root: &Path, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth < 1 && !p.file_name().is_some_and(|n| n.to_string_lossy().ends_with("_images")) {
            collect_json(root, &p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x == "json") {
            out.push(p);
        }
    }
}

fn summarize(root: &Path, path: &Path) -> Option<Summary> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let post = v.get("post")?;
    let rel = path.strip_prefix(root).ok()?;
    let rel_str = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    let folder = rel.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let s = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
    let i = |o: &Value, k: &str| o.get(k).and_then(Value::as_i64);

    let comments = v.get("comments").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let post_images = post.get("images").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let comment_images = comments.iter().filter_map(|c| c.get("images").and_then(Value::as_array)).flatten();
    let all_images: Vec<&Value> = post_images.iter().chain(comment_images).collect();
    let thumbnail = all_images
        .iter()
        .find_map(|im| im.get("local_path").and_then(Value::as_str))
        .map(|lp| if folder.is_empty() { lp.to_string() } else { format!("{folder}/{lp}") });

    Some(Summary {
        path: rel_str,
        folder,
        title: s(post, "title").unwrap_or_else(|| "(untitled)".into()),
        subreddit: s(post, "subreddit"),
        author: s(post, "author"),
        created_utc: s(post, "created_utc"),
        fetched_at: v.pointer("/source/fetched_at").and_then(Value::as_str).map(str::to_string),
        score: i(post, "score"),
        num_comments: i(post, "num_comments"),
        comments_extracted: comments.len(),
        images: all_images.len(),
        thumbnail,
        post_type: s(post, "post_type"),
        flair: s(post, "flair"),
    })
}

/// Join a request path onto root, refusing anything that could leave it.
fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let joined = root.join(rel).canonicalize().ok()?;
    joined.starts_with(root).then_some(joined)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("json") => "application/json",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_safety_and_decoding() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        assert!(safe_join(&root, "../etc/passwd").is_none());
        assert!(safe_join(&root, "/etc/passwd").is_none());
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decode("100%"), "100%");
    }
}
