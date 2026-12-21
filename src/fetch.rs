//! Downloading the post page and its images.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;

pub const USER_AGENT: &str = concat!("reddit-extract/", env!("CARGO_PKG_VERSION"), " (personal archiving CLI)");

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .build()?)
}

/// Check the URL is a Reddit post link and return it normalised.
pub fn validate_url(raw: &str) -> Result<url::Url> {
    let u = url::Url::parse(raw.trim()).with_context(|| format!("not a valid URL: {raw}"))?;
    let host = u.host_str().unwrap_or("");
    let ok_host = host == "reddit.com" || host.ends_with(".reddit.com") || host == "redd.it";
    if !ok_host {
        bail!("not a Reddit URL (host {host})");
    }
    let path = u.path();
    let is_post = path.contains("/comments/") || path.contains("/s/") || host == "redd.it";
    if !is_post {
        bail!("URL does not look like a post (expected /r/<sub>/comments/<id>/...)");
    }
    Ok(u)
}

/// Short post id from a URL path, if it is there (…/comments/<id>/…, or redd.it/<id>).
pub fn post_id_from_url(u: &url::Url) -> Option<String> {
    let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    if u.host_str() == Some("redd.it") {
        return segs.first().map(|s| s.to_string());
    }
    segs.iter().position(|s| *s == "comments").and_then(|i| segs.get(i + 1)).map(|s| s.to_string())
}

pub struct Page {
    pub html: String,
    pub final_url: String,
}

pub fn fetch_page(client: &Client, u: &url::Url) -> Result<Page> {
    let resp = client.get(u.as_str()).send().with_context(|| format!("request to {u} failed"))?;
    let status = resp.status();
    let final_url = resp.url().to_string();
    let html = resp.text().context("could not read the response body")?;

    let blocked = final_url.contains("/login")
        || html.contains("name=\"solution\"")
        || html.contains("blocked by network security")
        || status.as_u16() == 403
        || status.as_u16() == 429;
    if blocked {
        bail!(
            "Reddit did not serve the post to this program (HTTP {status}, ended at {final_url}); \
             it returned a login page or a bot check instead.\n\
             Open the post in your browser, save the page (File > Save Page As..., \"Webpage, HTML only\"), \
             then run again with --html <saved file>."
        );
    }
    if !status.is_success() {
        bail!("Reddit answered HTTP {status} for {final_url}");
    }
    Ok(Page { html, final_url })
}

/// Download one image into `dir`, named `<stem>.<ext>`. Returns the file name.
pub fn download_image(client: &Client, image_url: &str, dir: &Path, stem: &str) -> Result<String> {
    let resp = client.get(image_url).send().context("request failed")?;
    let status = resp.status();
    if !status.is_success() {
        bail!("HTTP {status}");
    }
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ctype.is_empty() && !ctype.starts_with("image/") {
        bail!("not an image (content-type {ctype})");
    }
    let ext = ext_for(&ctype, image_url);
    let bytes = resp.bytes().context("could not read the image")?;
    let name = format!("{stem}.{ext}");
    std::fs::write(dir.join(&name), &bytes).with_context(|| format!("could not write {name}"))?;
    Ok(name)
}

fn ext_for(ctype: &str, image_url: &str) -> String {
    let from_type = match ctype.split(';').next().unwrap_or("").trim() {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/avif" => Some("avif"),
        "image/svg+xml" => Some("svg"),
        _ => None,
    };
    if let Some(e) = from_type {
        return e.into();
    }
    url::Url::parse(image_url)
        .ok()
        .and_then(|u| u.path().rsplit('.').next().map(str::to_ascii_lowercase))
        .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| "img".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = validate_url("https://www.reddit.com/r/rust/comments/abc123/some_title/").unwrap();
        assert_eq!(post_id_from_url(&u).as_deref(), Some("abc123"));
        assert!(validate_url("https://example.com/r/rust/comments/abc/").is_err());
        assert!(validate_url("https://www.reddit.com/r/rust/").is_err());
        assert!(validate_url("https://www.reddit.com/r/rust/s/AbCdEf").is_ok());
    }
}
