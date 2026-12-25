//! HTML caption/bio cleaner and external link chips row for Pixiv descriptions (`<br>`, `<a href>`, entities).
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
    h_flex,
};
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled};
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

fn friendly_label_for_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let host_no_www = host.strip_prefix("www.").unwrap_or(&host);

    if host_no_www == "x.com" || host_no_www == "twitter.com" || host_no_www == "mobile.twitter.com"
    {
        if let Some(handle) = parsed
            .path_segments()
            .and_then(|mut s| s.next())
            .map(str::trim)
            .filter(|seg| {
                !seg.is_empty()
                    && !matches!(
                        seg.to_ascii_lowercase().as_str(),
                        "i" | "intent" | "home" | "search" | "hashtag" | "share"
                    )
            })
        {
            return format!("X (@{})", handle.trim_start_matches('@'));
        }
        return "X / Twitter".to_owned();
    }
    if host_no_www == "fanbox.cc" || host_no_www.ends_with(".fanbox.cc") {
        return "FANBOX".to_owned();
    }
    if host_no_www == "skeb.jp" {
        return "Skeb".to_owned();
    }
    if host_no_www == "bsky.app" {
        return "Bluesky".to_owned();
    }
    if host_no_www == "instagram.com" {
        return "Instagram".to_owned();
    }
    if host_no_www == "patreon.com" {
        return "Patreon".to_owned();
    }
    if host_no_www == "booth.pm" || host_no_www.ends_with(".booth.pm") {
        return "BOOTH".to_owned();
    }
    if host_no_www == "youtube.com" || host_no_www == "youtu.be" {
        return "YouTube".to_owned();
    }
    if host_no_www == "twitch.tv" {
        return "Twitch".to_owned();
    }
    if host_no_www == "discord.gg" || host_no_www == "discord.com" {
        return "Discord".to_owned();
    }
    if host_no_www == "tumblr.com" || host_no_www.ends_with(".tumblr.com") {
        return "Tumblr".to_owned();
    }
    if host_no_www == "facebook.com" {
        return "Facebook".to_owned();
    }
    if host_no_www == "pawoo.net" {
        return "Pawoo".to_owned();
    }
    if host_no_www.contains("misskey") {
        return "Misskey".to_owned();
    }
    if host_no_www == "lit.link" {
        return "lit.link".to_owned();
    }
    if host_no_www == "linktr.ee" {
        return "Linktree".to_owned();
    }
    if host_no_www == "potofu.me" {
        return "POTOFU".to_owned();
    }
    if host_no_www == "profcard.info" {
        return "Profcard".to_owned();
    }
    if host_no_www.ends_with("circle.ms") {
        return "Circle.ms".to_owned();
    }
    if host_no_www.is_empty() {
        url.to_owned()
    } else {
        host_no_www.to_owned()
    }
}

const fn is_url_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '<' | '>' | '"' | '\'' | '「' | '」' | '【' | '】' | '（' | '）' | '『' | '』' | '　'
        )
}

fn trim_trailing_url_punct(raw: &str) -> &str {
    raw.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '。', '、'])
}

fn extract_plain_urls(text: &str, links: &mut Vec<CaptionLink>) {
    let mut rest = text;
    while let Some(offset) = rest.find("https://").or_else(|| rest.find("http://")) {
        let Some(candidate_start) = rest.get(offset..) else {
            break;
        };
        let end = candidate_start
            .find(is_url_delimiter)
            .unwrap_or(candidate_start.len());
        let raw_token = candidate_start.get(..end).unwrap_or("");
        let trimmed = trim_trailing_url_punct(raw_token);
        if let Some(url) = sanitize_external_url(trimmed)
            && !links.iter().any(|existing| existing.url == url)
        {
            let label = friendly_label_for_url(&url);
            links.push(CaptionLink { label, url });
        }
        let advance = offset.saturating_add(end.max(1));
        rest = rest.get(advance..).unwrap_or("");
    }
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
    extract_plain_urls(&cleaned, &mut links);
    CleanedCaption {
        text: cleaned,
        links,
    }
}

/// Renders a wrapping row of clickable external link chips that open validated URLs in the browser.
pub fn render_external_links_row<'a, V: 'static>(
    id_prefix: &'static str,
    links: impl IntoIterator<Item = (&'a str, &'a str)>,
    outlined: bool,
    cx: &Context<V>,
) -> AnyElement {
    let mut row = h_flex().w_full().flex_wrap().items_center().gap_1p5();
    for (ix, (label, url)) in links.into_iter().enumerate() {
        let target = url.to_owned();
        let btn = Button::new(SharedString::from(format!("{id_prefix}-{ix}")))
            .xsmall()
            .icon(IconName::ExternalLink)
            .label(label.to_owned())
            .tooltip(url.to_owned())
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.open_url(&target);
            }));
        let btn = if outlined { btn.outline() } else { btn.ghost() };
        row = row.child(btn);
    }
    row.into_any_element()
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

    #[test]
    fn extracts_plain_text_social_urls_from_artist_bio() {
        let bio = "Twitter: https://x.com/hana_art\nFANBOX: https://hana.fanbox.cc/ (support!)\nSkeb: https://skeb.jp/@hana_art。";
        let result = clean_pixiv_html(bio);
        assert_eq!(
            result.links,
            vec![
                CaptionLink {
                    label: "X (@hana_art)".to_owned(),
                    url: "https://x.com/hana_art".to_owned(),
                },
                CaptionLink {
                    label: "FANBOX".to_owned(),
                    url: "https://hana.fanbox.cc/".to_owned(),
                },
                CaptionLink {
                    label: "Skeb".to_owned(),
                    url: "https://skeb.jp/@hana_art".to_owned(),
                },
            ]
        );
    }
}
