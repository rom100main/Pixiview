//! Pure HTML caption/bio cleaner for Pixiv descriptions (`<br>`, `<a href>`, entities).
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptionLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanedCaption {
    pub text: String,
    pub links: Vec<CaptionLink>,
}

/// Validates that an external link uses an explicit `http://` or `https://` scheme.
#[must_use]
pub fn sanitize_external_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        if let Some(prefix) = rest.get(..amp) {
            out.push_str(prefix);
        }
        let after_amp = rest.get(amp.saturating_add(1)..).unwrap_or("");
        if let Some(semi) = after_amp.find(';') {
            let entity = after_amp.get(..semi).unwrap_or("");
            if let Some(decoded) = decode_entity(entity) {
                out.push_str(&decoded);
                rest = after_amp.get(semi.saturating_add(1)..).unwrap_or("");
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".to_owned()),
        "lt" => Some("<".to_owned()),
        "gt" => Some(">".to_owned()),
        "quot" => Some("\"".to_owned()),
        "apos" | "#39" | "#x27" | "#X27" => Some("'".to_owned()),
        "nbsp" => Some(" ".to_owned()),
        _ => {
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                let code = u32::from_str_radix(hex, 16).ok()?;
                char::from_u32(code).map(|c| c.to_string())
            } else if let Some(dec) = entity.strip_prefix('#') {
                let code = dec.parse::<u32>().ok()?;
                char::from_u32(code).map(|c| c.to_string())
            } else {
                None
            }
        }
    }
}

fn extract_href(tag_body: &str) -> Option<String> {
    let lower = tag_body.to_ascii_lowercase();
    let idx = lower.find("href=")?;
    let after = tag_body.get(idx.saturating_add(5)..)?.trim_start();
    let (quote, rest) = if let Some(r) = after.strip_prefix('"') {
        ('"', r)
    } else if let Some(r) = after.strip_prefix('\'') {
        ('\'', r)
    } else {
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        return after.get(..end).map(decode_html_entities);
    };
    let end = rest.find(quote)?;
    rest.get(..end).map(decode_html_entities)
}

fn normalize_pixiv_href(raw: &str) -> Option<String> {
    if let Some(target) = raw.strip_prefix("/jump.php?") {
        let decoded = url::form_urlencoded::parse(target.as_bytes())
            .next()
            .map_or_else(
                || target.to_owned(),
                |(k, v)| {
                    if v.is_empty() {
                        k.into_owned()
                    } else {
                        v.into_owned()
                    }
                },
            );
        return sanitize_external_url(&decoded);
    }
    if raw.starts_with('/') {
        return sanitize_external_url(&format!("https://www.pixiv.net{raw}"));
    }
    sanitize_external_url(raw)
}

/// Converts Pixiv HTML captions/bios into clean readable text and validated external links.
#[must_use]
pub fn clean_pixiv_html(raw: &str) -> CleanedCaption {
    let mut text = String::with_capacity(raw.len());
    let mut links: Vec<CaptionLink> = Vec::new();
    let mut active_href: Option<String> = None;
    let mut active_label = String::new();

    let mut rest = raw;
    while let Some(lt) = rest.find('<') {
        if let Some(chunk) = rest.get(..lt) {
            let decoded = decode_html_entities(chunk);
            text.push_str(&decoded);
            if active_href.is_some() {
                active_label.push_str(&decoded);
            }
        }
        let after_lt = rest.get(lt.saturating_add(1)..).unwrap_or("");
        let Some(gt) = after_lt.find('>') else {
            text.push('<');
            text.push_str(&decode_html_entities(after_lt));
            rest = "";
            break;
        };
        let tag_body = after_lt.get(..gt).unwrap_or("").trim();
        let lower = tag_body.to_ascii_lowercase();

        if lower == "br" || lower.starts_with("br ") || lower.starts_with("br/") {
            text.push('\n');
        } else if lower == "/p" || lower == "/div" {
            if !text.ends_with('\n') {
                text.push('\n');
            }
        } else if lower == "a" || lower.starts_with("a ") {
            active_href = extract_href(tag_body).and_then(|h| normalize_pixiv_href(&h));
            active_label.clear();
        } else if lower == "/a" {
            if let Some(url) = active_href.take() {
                let label = active_label.trim();
                let final_label = if label.is_empty() {
                    url.clone()
                } else {
                    label.to_owned()
                };
                if !links.iter().any(|l| l.url == url) {
                    links.push(CaptionLink {
                        label: final_label,
                        url,
                    });
                }
            }
            active_label.clear();
        }

        rest = after_lt.get(gt.saturating_add(1)..).unwrap_or("");
    }

    if !rest.is_empty() {
        text.push_str(&decode_html_entities(rest));
    }

    let cleaned = text.trim().to_owned();
    CleanedCaption {
        text: cleaned,
        links,
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptionLink, clean_pixiv_html, sanitize_external_url};

    #[test]
    fn cleans_breaks_entities_and_links_while_rejecting_unsafe_schemes() {
        let html = r#"Hello &amp; welcome!<br />Check <a href="https://example.com/art?a=1&amp;b=2">my <strong>site</strong></a> &lt;3<br><a href="javascript:alert(1)">bad</a>"#;
        let result = clean_pixiv_html(html);
        assert_eq!(result.text, "Hello & welcome!\nCheck my site <3\nbad");
        assert_eq!(
            result.links,
            vec![CaptionLink {
                label: "my site".to_owned(),
                url: "https://example.com/art?a=1&b=2".to_owned(),
            }]
        );
        assert_eq!(sanitize_external_url("javascript:alert(1)"), None);
        assert_eq!(
            sanitize_external_url("https://x.com/artist").as_deref(),
            Some("https://x.com/artist")
        );
    }
}
