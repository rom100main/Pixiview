//! Shared clickable tag chip displaying `#tag` with optional greyed English translation.
use gpui_kit::component::{ActiveTheme, Sizable, button::Button, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div};

/// Trims `translated` and returns `None` when it is empty or duplicates `name` (case-insensitively).
#[must_use]
pub fn clean_tag_translation<'a>(name: &str, translated: Option<&'a str>) -> Option<&'a str> {
    translated
        .map(str::trim)
        .filter(|en| !en.is_empty() && !en.eq_ignore_ascii_case(name))
}

/// Renders a clickable tag pill (`#name` in foreground, optional translation in muted grey)
/// that invokes `on_select` with the tag name on click.
pub fn render_tag_chip<V: 'static>(
    id: SharedString,
    name: &str,
    translated_name: Option<&str>,
    on_select: fn(&mut V, &str, &mut Window, &mut Context<V>),
    cx: &Context<V>,
) -> AnyElement {
    let term = name.to_owned();
    let translated = clean_tag_translation(name, translated_name).map(str::to_owned);
    let label_text = format!("#{name}");
    let a11y = translated
        .as_ref()
        .map_or_else(|| label_text.clone(), |en| format!("#{name} {en}"));

    Button::new(id)
        .outline()
        .xsmall()
        .accessibility_label(a11y)
        .on_click(cx.listener(move |this, _, window, cx| {
            on_select(this, &term, window, cx);
        }))
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(div().text_color(cx.theme().foreground).child(label_text))
                .when_some(translated, |row, en| {
                    row.child(div().text_color(cx.theme().muted_foreground).child(en))
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::clean_tag_translation;

    #[test]
    fn clean_tag_translation_filters_empty_and_duplicate_labels() {
        assert_eq!(clean_tag_translation("風景", Some("  scenery ")), Some("scenery"));
        assert_eq!(clean_tag_translation("original", Some("Original")), None);
        assert_eq!(clean_tag_translation("風景", Some("   ")), None);
        assert_eq!(clean_tag_translation("風景", None), None);
    }
}
