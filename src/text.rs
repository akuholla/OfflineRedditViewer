//! HTML fragment -> plain text, plus the links and images found in it.

use ego_tree::NodeRef;
use scraper::{ElementRef, Node};

pub const BASE: &str = "https://www.reddit.com";

#[derive(Default, Debug)]
pub struct Extracted {
    pub text: String,
    pub links: Vec<String>,
    pub images: Vec<String>,
}

/// Elements whose content is never text worth keeping.
const SKIP: &[&str] = &[
    "script", "style", "svg", "button", "noscript", "template", "iframe", "input", "select",
];

/// Convert an element's content to plain text. Elements named in `stop_at`
/// (e.g. nested comments) are not descended into.
pub fn extract(el: ElementRef, stop_at: &[&str]) -> Extracted {
    let mut out = Extracted::default();
    let mut buf = String::new();
    for child in el.children() {
        walk(child, stop_at, false, &mut buf, &mut out);
    }
    out.text = tidy(&buf);
    out
}

fn walk(node: NodeRef<Node>, stop_at: &[&str], in_pre: bool, buf: &mut String, out: &mut Extracted) {
    match node.value() {
        Node::Text(t) => {
            if in_pre {
                buf.push_str(t);
            } else {
                let mut last_space = buf.ends_with(' ') || buf.ends_with('\n') || buf.is_empty();
                for ch in t.chars() {
                    if ch.is_whitespace() {
                        if !last_space {
                            buf.push(' ');
                            last_space = true;
                        }
                    } else {
                        buf.push(ch);
                        last_space = false;
                    }
                }
            }
        }
        Node::Element(e) => {
            let name = e.name();
            if SKIP.contains(&name) || stop_at.contains(&name) {
                return;
            }
            match name {
                "a" => {
                    if let Some(h) = e.attr("href") {
                        if let Some(u) = absolutize(h) {
                            if is_image_url(&u) {
                                push_unique(&mut out.images, u.clone());
                            }
                            push_unique(&mut out.links, u);
                        }
                    }
                }
                "img" => {
                    let src = e.attr("data-lazy-src").or(e.attr("src"));
                    if let Some(u) = src.and_then(absolutize) {
                        if is_content_image(&u) {
                            push_unique(&mut out.images, u);
                        }
                    }
                    return;
                }
                "br" => {
                    while buf.ends_with(' ') {
                        buf.pop();
                    }
                    buf.push('\n');
                    return;
                }
                "hr" => {
                    ensure_newlines(buf, 2);
                    return;
                }
                _ => {}
            }
            let block = block_sep(name);
            if block > 0 {
                ensure_newlines(buf, block);
            }
            if name == "li" {
                buf.push_str("- ");
            }
            let pre = in_pre || name == "pre";
            for child in node.children() {
                walk(child, stop_at, pre, buf, out);
            }
            if block > 0 {
                ensure_newlines(buf, block);
            }
            if name == "td" || name == "th" {
                buf.push_str("\t");
            }
        }
        _ => {}
    }
}

/// Newlines a block element needs around it: 2 = paragraph break, 1 = line break.
fn block_sep(name: &str) -> usize {
    match name {
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "ul" | "ol"
        | "table" | "figure" => 2,
        "li" | "tr" | "div" | "section" | "figcaption" => 1,
        _ => 0,
    }
}

/// Trim each line and squeeze runs of blank lines down to one.
pub fn tidy(s: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    let mut pending_blank = false;
    for line in s.lines() {
        let l = line.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\u{a0}');
        if l.is_empty() {
            pending_blank = !lines.is_empty();
            continue;
        }
        if pending_blank {
            lines.push("");
            pending_blank = false;
        }
        lines.push(l);
    }
    lines.join("\n")
}

/// Make sure `buf` ends with at least `n` newlines (trailing spaces ignored).
fn ensure_newlines(buf: &mut String, n: usize) {
    while buf.ends_with(' ') {
        buf.pop();
    }
    if buf.is_empty() {
        return;
    }
    let have = buf.chars().rev().take_while(|c| *c == '\n').count();
    for _ in have..n {
        buf.push('\n');
    }
}

pub fn push_unique(v: &mut Vec<String>, s: String) {
    if !v.contains(&s) {
        v.push(s);
    }
}

/// Make a URL absolute against www.reddit.com; drops anchors, javascript: and data: URLs.
pub fn absolutize(href: &str) -> Option<String> {
    let h = href.trim();
    if h.is_empty() || h.starts_with('#') || h.starts_with("javascript:") || h.starts_with("data:") {
        return None;
    }
    if h.starts_with("//") {
        return Some(format!("https:{h}"));
    }
    if h.starts_with('/') {
        return Some(format!("{BASE}{h}"));
    }
    if h.starts_with("http://") || h.starts_with("https://") {
        return Some(h.to_string());
    }
    None
}

pub fn is_image_url(u: &str) -> bool {
    let Ok(parsed) = url::Url::parse(u) else { return false };
    let host = parsed.host_str().unwrap_or("");
    let path = parsed.path().to_ascii_lowercase();
    let image_ext = [".jpg", ".jpeg", ".png", ".gif", ".webp", ".avif", ".bmp"]
        .iter()
        .any(|e| path.ends_with(e));
    host == "i.redd.it" || host == "preview.redd.it" || host == "i.imgur.com" || image_ext
}

/// Like is_image_url but also accepts any <img>, minus Reddit's own UI art and avatars.
pub fn is_content_image(u: &str) -> bool {
    let Ok(parsed) = url::Url::parse(u) else { return false };
    let host = parsed.host_str().unwrap_or("");
    let ui_hosts = ["www.redditstatic.com", "styles.redditmedia.com", "emoji.redditmedia.com"];
    !ui_hosts.contains(&host) && !parsed.path().contains("/avatars/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::{Html, Selector};

    #[test]
    fn plain_text_and_links() {
        let html = Html::parse_fragment(
            r#"<div id="x"><p>Hello <strong>bold</strong> <a href="/r/rust">rust</a></p>
            <ul><li>one</li><li>two <a href="https://i.redd.it/a.png">pic</a></li></ul>
            <p>line<br>break</p><script>bad()</script></div>"#,
        );
        let sel = Selector::parse("#x").unwrap();
        let e = extract(html.select(&sel).next().unwrap(), &[]);
        assert_eq!(e.text, "Hello bold rust\n\n- one\n- two pic\n\nline\nbreak");
        assert_eq!(e.links, vec!["https://www.reddit.com/r/rust", "https://i.redd.it/a.png"]);
        assert_eq!(e.images, vec!["https://i.redd.it/a.png"]);
    }
}
