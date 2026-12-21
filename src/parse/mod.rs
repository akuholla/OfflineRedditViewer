pub mod old;
pub mod shreddit;

use anyhow::{bail, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use scraper::{ElementRef, Html, Selector};

use crate::model::Parsed;

/// Pick the parser that matches the page's markup.
pub fn parse(html: &str) -> Result<Parsed> {
    let doc = Html::parse_document(html);
    if shreddit::detect(&doc) {
        return shreddit::parse(&doc);
    }
    if old::detect(&doc) {
        return old::parse(&doc);
    }
    bail!(
        "the page does not contain a Reddit post (no <shreddit-post> or old-Reddit div.thing.link). \
         It may be a login page, a bot check, or a deleted post"
    )
}

pub(crate) fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap_or_else(|e| panic!("bad selector {css}: {e:?}"))
}

pub(crate) fn attr(e: ElementRef, name: &str) -> Option<String> {
    e.value().attr(name).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub(crate) fn attr_i64(e: ElementRef, name: &str) -> Option<i64> {
    attr(e, name).and_then(|s| s.replace(',', "").parse::<f64>().ok()).map(|f| f as i64)
}

/// Boolean attribute: present (and not "false") means true.
pub(crate) fn flag(e: ElementRef, name: &str) -> bool {
    matches!(e.value().attr(name), Some(v) if v != "false")
}

/// Normalise Reddit's timestamp formats to RFC 3339 UTC.
pub(crate) fn norm_time(s: &str) -> Option<String> {
    let s = s.trim();
    let parsed = DateTime::parse_from_rfc3339(s)
        .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z"))
        .or_else(|_| DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%z"))
        .ok()?;
    Some(parsed.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Secs, true))
}

#[cfg(test)]
mod tests {
    use super::norm_time;

    #[test]
    fn times() {
        assert_eq!(norm_time("2024-05-01T12:34:56.789000+0000").unwrap(), "2024-05-01T12:34:56Z");
        assert_eq!(norm_time("2024-05-01T12:34:56+00:00").unwrap(), "2024-05-01T12:34:56Z");
        assert!(norm_time("yesterday").is_none());
    }
}
