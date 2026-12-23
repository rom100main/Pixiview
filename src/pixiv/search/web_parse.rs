//! Pixiv Web Ajax tag/Pixpedia search response types and tolerant parser.
use std::collections::HashMap;

use super::super::types::ApiError;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PixpediaInfo {
    pub tag: String,
    pub image_url: Option<String>,
    pub abstract_text: Option<String>,
    pub parent_tag: Option<String>,
}

fn non_empty_str(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Parses Pixiv's Web Ajax `/ajax/tag/info?tag={word}&lang=en` response into [`PixpediaInfo`]
/// and an optional English tag translation.
///
/// # Errors
/// Returns [`ApiError::Decode`] if JSON parsing fails.
pub fn parse_web_tag_info_pixpedia(
    body: &str,
) -> Result<(Option<PixpediaInfo>, Option<String>), ApiError> {
    let root: serde_json::Value = serde_json::from_str(body).map_err(|_| ApiError::Decode)?;
    if root
        .get("error")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Ok((None, None));
    }
    let Some(body_obj) = root.get("body").and_then(serde_json::Value::as_object) else {
        return Ok((None, None));
    };

    let en_obj = body_obj.get("en").and_then(serde_json::Value::as_object);
    let ja_obj = body_obj.get("ja").and_then(serde_json::Value::as_object);

    let Some(tag) = non_empty_str(body_obj, "tag")
        .or_else(|| ja_obj.and_then(|o| non_empty_str(o, "tag")))
        .or_else(|| en_obj.and_then(|o| non_empty_str(o, "tag")))
    else {
        return Ok((None, None));
    };

    let image_url =
        non_empty_str(body_obj, "thumbnail").or_else(|| non_empty_str(body_obj, "image"));
    let abstract_text = en_obj
        .and_then(|o| non_empty_str(o, "abstract"))
        .or_else(|| non_empty_str(body_obj, "abstract"))
        .or_else(|| ja_obj.and_then(|o| non_empty_str(o, "abstract")));
    let parent_tag = non_empty_str(body_obj, "parent_tag");
    let en_tag = en_obj
        .and_then(|o| non_empty_str(o, "tag"))
        .filter(|en| !en.eq_ignore_ascii_case(&tag));

    let pixpedia = (image_url.is_some() || abstract_text.is_some()).then_some(PixpediaInfo {
        tag,
        image_url,
        abstract_text,
        parent_tag,
    });
    Ok((pixpedia, en_tag))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelatedTag {
    pub name: String,
    pub translated_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebTagSearchInfo {
    pub pixpedia: Option<PixpediaInfo>,
    pub translated_name: Option<String>,
    pub related_tags: Vec<RelatedTag>,
}

fn pick_translation(
    translations: &HashMap<String, serde_json::Value>,
    tag: &str,
) -> Option<String> {
    let entry = translations.get(tag)?.as_object()?;
    for key in ["en", "romaji"] {
        if let Some(text) = entry.get(key).and_then(serde_json::Value::as_str) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Parses Pixiv's Web Ajax `/ajax/search/artworks/{word}` payload, tolerating PHP empty arrays
/// (`[]`) in place of objects for `pixpedia` and `tagTranslation`.
///
/// # Errors
/// Returns [`ApiError::Decode`] if JSON parsing fails.
pub fn parse_web_search_tag_info(word: &str, body: &str) -> Result<WebTagSearchInfo, ApiError> {
    let root: serde_json::Value = serde_json::from_str(body).map_err(|_| ApiError::Decode)?;
    let Some(body_obj) = root.get("body").and_then(serde_json::Value::as_object) else {
        return Ok(WebTagSearchInfo::default());
    };

    let translations: HashMap<String, serde_json::Value> = body_obj
        .get("tagTranslation")
        .and_then(serde_json::Value::as_object)
        .map_or_default(|map| map.iter().map(|(k, v)| (k.clone(), v.clone())).collect());

    let pixpedia = body_obj
        .get("pixpedia")
        .and_then(serde_json::Value::as_object)
        .and_then(|obj| {
            let tag = obj
                .get("tag")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)?;
            let image_url = obj
                .get("image")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let abstract_text = obj
                .get("abstract")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let parent_tag = obj
                .get("parent_tag")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            (image_url.is_some() || abstract_text.is_some()).then_some(PixpediaInfo {
                tag,
                image_url,
                abstract_text,
                parent_tag,
            })
        });

    let lookup_key = pixpedia
        .as_ref()
        .map_or_else(|| word.trim(), |p| p.tag.as_str());
    let translated_name = pick_translation(&translations, lookup_key)
        .or_else(|| pick_translation(&translations, word.trim()));

    let related_tags = body_obj
        .get("relatedTags")
        .and_then(serde_json::Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(|name| RelatedTag {
                    name: name.to_owned(),
                    translated_name: pick_translation(&translations, name),
                })
                .collect()
        });

    Ok(WebTagSearchInfo {
        pixpedia,
        translated_name,
        related_tags,
    })
}

#[cfg(test)]
mod tests {
    use super::{PixpediaInfo, RelatedTag, parse_web_search_tag_info, parse_web_tag_info_pixpedia};

    #[test]
    fn parses_web_tag_info_pixpedia_with_en_fallback_and_empty_bodies() {
        let ja_only = r#"{
            "error": false,
            "body": {
                "tag": "風景",
                "abstract": "情緒豊かな風景を描いたイラストに付けられるタグ。",
                "thumbnail": "https://i.pximg.net/c/384x280_80_a2_g2/sample.jpg",
                "en": null,
                "ja": {
                    "tag": "風景",
                    "abstract": "情緒豊かな風景を描いたイラストに付けられるタグ。"
                }
            }
        }"#;
        let parsed = parse_web_tag_info_pixpedia(ja_only);
        assert!(parsed.is_ok());
        if let Ok((pixpedia, en_tag)) = parsed {
            assert_eq!(
                pixpedia,
                Some(PixpediaInfo {
                    tag: "風景".to_owned(),
                    image_url: Some("https://i.pximg.net/c/384x280_80_a2_g2/sample.jpg".to_owned()),
                    abstract_text: Some(
                        "情緒豊かな風景を描いたイラストに付けられるタグ。".to_owned()
                    ),
                    parent_tag: None,
                })
            );
            assert_eq!(en_tag, None);
        }

        let with_en = r#"{
            "error": false,
            "body": {
                "tag": "初音ミク",
                "abstract": "日本語の概要",
                "thumbnail": "https://i.pximg.net/c/384x280/miku.jpg",
                "en": {
                    "tag": "Hatsune Miku",
                    "abstract": "Virtual singer created by Crypton Future Media."
                },
                "ja": {
                    "tag": "初音ミク",
                    "abstract": "日本語の概要"
                }
            }
        }"#;
        let parsed_en = parse_web_tag_info_pixpedia(with_en);
        assert!(parsed_en.is_ok());
        if let Ok((pixpedia, en_tag)) = parsed_en {
            assert_eq!(
                pixpedia.as_ref().and_then(|p| p.abstract_text.as_deref()),
                Some("Virtual singer created by Crypton Future Media.")
            );
            assert_eq!(en_tag.as_deref(), Some("Hatsune Miku"));
        }

        assert_eq!(
            parse_web_tag_info_pixpedia(r#"{"error":false,"body":[]}"#).ok(),
            Some((None, None))
        );
        assert_eq!(
            parse_web_tag_info_pixpedia(r#"{"error":true,"body":[]}"#).ok(),
            Some((None, None))
        );
    }

    #[test]
    fn parses_web_ajax_pixpedia_and_handles_php_empty_arrays() {
        let with_pixpedia = r#"{
            "error": false,
            "body": {
                "pixpedia": {
                    "tag": "風景",
                    "image": "https://i.pximg.net/c/240x240/banner.jpg",
                    "abstract": "Scenery and landscape art.",
                    "parent_tag": "背景"
                },
                "relatedTags": ["空", "背景"],
                "tagTranslation": {
                    "風景": { "en": "scenery" },
                    "空": { "en": "sky" }
                }
            }
        }"#;
        let parsed = parse_web_search_tag_info("風景", with_pixpedia);
        assert!(parsed.is_ok());
        if let Ok(info) = parsed {
            assert_eq!(
                info.pixpedia,
                Some(PixpediaInfo {
                    tag: "風景".to_owned(),
                    image_url: Some("https://i.pximg.net/c/240x240/banner.jpg".to_owned()),
                    abstract_text: Some("Scenery and landscape art.".to_owned()),
                    parent_tag: Some("背景".to_owned()),
                })
            );
            assert_eq!(info.translated_name.as_deref(), Some("scenery"));
            assert_eq!(
                info.related_tags,
                vec![
                    RelatedTag {
                        name: "空".to_owned(),
                        translated_name: Some("sky".to_owned()),
                    },
                    RelatedTag {
                        name: "背景".to_owned(),
                        translated_name: None,
                    },
                ]
            );
        }

        let php_empty =
            r#"{"error":false,"body":{"pixpedia":[],"relatedTags":[],"tagTranslation":[]}}"#;
        let empty = parse_web_search_tag_info("unknown", php_empty);
        assert!(empty.is_ok());
        if let Ok(info) = empty {
            assert!(info.pixpedia.is_none());
            assert_eq!(info.related_tags, Vec::new());
        }
    }
}
