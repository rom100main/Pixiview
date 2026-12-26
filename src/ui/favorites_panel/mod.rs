//! Right sidebar ("last favorites edit panel") GPUI entity for rapid bookmark & tag curation.
mod tags;
mod view;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, KeyDownEvent, ScrollStrategy,
    Subscription, UniformListScrollHandle, Window,
};

pub use self::tags::{EditorTagRow, MAX_BOOKMARK_TAGS};
use self::tags::{auto_bookmark_restrict, build_editor_tag_rows, select_auto_bookmark_tags};
use crate::pixiv::{BookmarkRestrict, PixivIllust, run_on_tokio};
use crate::sync::illust_to_upsert;
use crate::ui::async_state::AsyncSlot;
use crate::ui::remote_feed::fetch_with_session_refresh;
use crate::ui::events::AppEvent;
use crate::ui::services::AppServices;

/// Outbound navigation and focus requests emitted by [`BookmarkEditorView`].
#[derive(Clone, Debug)]
pub enum BookmarkEditorEvent {
    OpenIllust(i64),
    OpenArtist(i64),
    StepTagCursorFromInput { down: bool },
}

/// State of the right-hand favorites tag editor panel.
pub struct BookmarkEditorState {
    pub illust: Option<PixivIllust>,
    pub is_bookmarked: bool,
    pub restrict: BookmarkRestrict,
    pub selected_tags: Vec<String>,
    pub tag_query: String,
    pub user_tags: Arc<[(String, Option<String>, u64)]>,
    pub rows: Arc<[EditorTagRow]>,
    pub load_req: AsyncSlot,
    pub save_req: AsyncSlot,
    pub scroll: UniformListScrollHandle,
}

impl Default for BookmarkEditorState {
    fn default() -> Self {
        Self {
            illust: None,
            is_bookmarked: false,
            restrict: BookmarkRestrict::Public,
            selected_tags: Vec::new(),
            tag_query: String::new(),
            user_tags: Arc::from([]),
            rows: Arc::from([]),
            load_req: AsyncSlot::default(),
            save_req: AsyncSlot::default(),
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl BookmarkEditorState {
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.save_req
            .error
            .as_deref()
            .or(self.load_req.error.as_deref())
    }

    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.load_req.is_busy() || self.save_req.is_busy()
    }

    pub fn rebuild_rows(&mut self) {
        let illust_tags: Vec<(String, Option<String>)> = self.illust.as_ref().map_or_default(|i| {
            i.tags
                .iter()
                .map(|t| (t.name.clone(), t.translated_name.clone()))
                .collect()
        });
        self.rows = Arc::from(build_editor_tag_rows(
            &self.selected_tags,
            &illust_tags,
            &self.user_tags,
            &self.tag_query,
        ));
    }

    pub fn clear(&mut self) {
        self.load_req.clear();
        self.save_req.clear();
        self.illust = None;
        self.is_bookmarked = false;
        self.selected_tags.clear();
        self.tag_query.clear();
        self.rows = Arc::from([]);
    }
}

/// Standalone GPUI entity for the right-hand favorites & tag editor sidebar.
pub struct BookmarkEditorView {
    services: Entity<AppServices>,
    pub(super) state: BookmarkEditorState,
    pub(super) tag_input: Entity<InputState>,
    pub(super) focused_row: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BookmarkEditorEvent> for BookmarkEditorView {}

async fn persist_new_bookmark_to_store(
    store: crate::db::BookmarkStore,
    illust: PixivIllust,
    is_private: bool,
    registered_tags: Vec<String>,
) {
    let illust_id = illust.id;
    let _ = run_on_tokio(async move {
        let order = store
            .max_bookmark_order()
            .await
            .unwrap_or(0)
            .saturating_add(64);
        let upsert = illust_to_upsert(illust, is_private, order);
        let _ = store.upsert_bookmarks(&[upsert]).await;
        if !registered_tags.is_empty() {
            let _ = store
                .upsert_user_bookmark_tags_batch(&[(illust_id, registered_tags)])
                .await;
        }
    })
    .await;
}

impl BookmarkEditorView {
    #[must_use]
    pub fn new(
        services: Entity<AppServices>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tag_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter or add tag…"));
        let tag_sub = cx.subscribe_in(&tag_input, window, Self::on_tag_input_event);
        let services_sub = cx.subscribe(&services, |this, services, event, cx| {
            this.on_app_event(&services, event, cx);
        });
        let initial_user_tags = services.read(cx).user_tags.clone();

        Self {
            services,
            state: BookmarkEditorState {
                user_tags: initial_user_tags,
                ..BookmarkEditorState::default()
            },
            tag_input,
            focused_row: None,
            _subscriptions: vec![tag_sub, services_sub],
        }
    }

    fn on_app_event(
        &mut self,
        services: &Entity<AppServices>,
        event: &AppEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            AppEvent::IndexReloaded => {
                self.state.user_tags = services.read(cx).user_tags.clone();
                self.state.rebuild_rows();
                cx.notify();
            }
            AppEvent::SessionSignedOut => {
                self.state.clear();
                self.focused_row = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_tag_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = input.read(cx).value().to_string();
        match event {
            InputEvent::Change => {
                if self.state.tag_query != value {
                    self.state.tag_query = value;
                    self.state.rebuild_rows();
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => {
                self.state.tag_query = value;
                self.submit_tag_input(window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn on_filter_key_down(
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform || mods.alt {
            return;
        }
        let down = match event.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return,
        };
        cx.stop_propagation();
        cx.emit(BookmarkEditorEvent::StepTagCursorFromInput { down });
    }

    #[must_use]
    pub const fn current_illust(&self) -> Option<&PixivIllust> {
        self.state.illust.as_ref()
    }

    #[must_use]
    pub const fn is_bookmarked(&self) -> bool {
        self.state.is_bookmarked
    }

    #[must_use]
    pub fn rows(&self) -> &[EditorTagRow] {
        &self.state.rows
    }

    pub fn set_focused_row(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        if self.focused_row != row {
            self.focused_row = row;
            cx.notify();
        }
    }

    pub fn reveal_row(&self, ix: usize) {
        self.state.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
    }

    /// Appends a printable character to the tag filter input when typing directly in Favorites.
    pub fn handle_type_to_filter(
        &mut self,
        key_char: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.illust.is_none()
            || self
                .tag_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return false;
        }
        let next_value = format!("{}{key_char}", self.tag_input.read(cx).value());
        self.tag_input.update(cx, |input, cx| {
            input.set_value(next_value.clone(), window, cx);
        });
        self.tag_input.read(cx).focus_handle(cx).focus(window, cx);
        self.state.tag_query = next_value;
        self.state.rebuild_rows();
        cx.notify();
        true
    }

    /// Loads `illust_id` into the editor, optionally bookmarking it with auto-tags first.
    pub fn load(
        &mut self,
        illust_id: i64,
        cached: Option<PixivIllust>,
        add_if_unbookmarked: bool,
        cx: &mut Context<Self>,
    ) {
        let (session, client, store) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone(), services.store.clone())
        };

        self.state.illust = None;
        self.state.is_bookmarked = false;
        self.state.restrict = BookmarkRestrict::Public;
        self.state.selected_tags.clear();
        self.state.rows = Arc::from([]);
        self.state.save_req.error = None;
        let generation = self.state.load_req.begin();
        cx.notify();

        self.state.load_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let cached = cached.clone();
                async move {
                    let illust = if let Some(existing) = cached {
                        existing
                    } else {
                        client.illust_detail(&token, illust_id).await?
                    };
                    let detail = if add_if_unbookmarked {
                        let restrict = auto_bookmark_restrict(&illust);
                        let auto_tags = select_auto_bookmark_tags(&illust);
                        client
                            .add_bookmark(&token, illust_id, restrict, &auto_tags)
                            .await?;
                        crate::pixiv::BookmarkDetail {
                            is_bookmarked: true,
                            restrict,
                            tags: auto_tags
                                .into_iter()
                                .map(|name| crate::pixiv::BookmarkDetailTag {
                                    name,
                                    is_registered: true,
                                })
                                .collect(),
                        }
                    } else {
                        client.illust_bookmark_detail(&token, illust_id).await?
                    };
                    Ok((illust, detail))
                }
            })
            .await;

            // Write newly bookmarked artwork and its auto-applied tags into Turso
            // so local Bookmarks stays in sync immediately.
            if add_if_unbookmarked && let Ok((ref illust, ref detail)) = result {
                let registered_tags: Vec<String> = detail
                    .tags
                    .iter()
                    .filter(|t| t.is_registered)
                    .map(|t| t.name.clone())
                    .collect();
                persist_new_bookmark_to_store(
                    store.clone(),
                    illust.clone(),
                    detail.restrict.is_private(),
                    registered_tags,
                )
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.load_req.is_current(generation) {
                    return;
                }
                this.apply_load_result(illust_id, add_if_unbookmarked, result, cx);
            });
        }));
    }

    fn apply_load_result(
        &mut self,
        illust_id: i64,
        add_if_unbookmarked: bool,
        result: Result<(PixivIllust, crate::pixiv::BookmarkDetail), crate::pixiv::ApiError>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok((mut illust, detail)) => {
                illust.is_bookmarked = detail.is_bookmarked;
                self.notify_bookmark_mutated(illust.id, detail.is_bookmarked, cx);
                self.state.is_bookmarked = detail.is_bookmarked;
                self.state.restrict = detail.restrict;
                self.state.selected_tags = detail
                    .tags
                    .into_iter()
                    .filter(|t| t.is_registered)
                    .map(|t| t.name)
                    .collect();
                self.state.illust = Some(illust);
                self.state.load_req.finish_ok();
                self.state.rebuild_rows();
                if add_if_unbookmarked {
                    self.services.update(cx, |s, cx| s.schedule_index_reload(cx));
                }
            }
            Err(error) if error.requires_reauth() => {
                self.state.load_req.finish_ok();
                if add_if_unbookmarked {
                    self.notify_bookmark_mutated(illust_id, false, cx);
                }
                let msg = error.to_string();
                self.services
                    .update(cx, |s, cx| s.request_reconnect(msg, cx));
            }
            Err(error) => {
                if add_if_unbookmarked {
                    self.notify_bookmark_mutated(illust_id, false, cx);
                }
                self.state.load_req.finish_err(error.to_string());
            }
        }
        cx.notify();
    }

    fn notify_bookmark_mutated(&self, illust_id: i64, bookmarked: bool, cx: &mut Context<Self>) {
        self.services.update(cx, |services, cx| {
            services.notify_bookmark_mutated(illust_id, bookmarked, cx);
        });
    }

    pub(super) fn submit_tag_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.illust.is_none() {
            return;
        }
        let trimmed = self.state.tag_query.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let already_selected = self
            .state
            .selected_tags
            .iter()
            .any(|existing| existing == &trimmed);
        if !already_selected && self.state.selected_tags.len() >= MAX_BOOKMARK_TAGS {
            return;
        }
        if !already_selected {
            self.state.selected_tags.insert(0, trimmed);
            self.state.is_bookmarked = true;
        }
        self.state.tag_query.clear();
        self.tag_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.state.rebuild_rows();
        if already_selected {
            cx.notify();
        } else {
            self.persist_bookmark(cx);
        }
    }

    pub fn toggle_tag(&mut self, tag_name: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self
            .state
            .selected_tags
            .iter()
            .position(|existing| existing == tag_name)
        {
            self.state.selected_tags.remove(pos);
        } else {
            if self.state.selected_tags.len() >= MAX_BOOKMARK_TAGS {
                return;
            }
            // Move newly added tag straight to the top of the list.
            self.state.selected_tags.insert(0, tag_name.to_owned());
        }
        self.state.is_bookmarked = true;
        self.state.rebuild_rows();
        self.persist_bookmark(cx);
    }

    pub fn toggle_visibility(&mut self, cx: &mut Context<Self>) {
        self.state.restrict = match self.state.restrict {
            BookmarkRestrict::Public => BookmarkRestrict::Private,
            BookmarkRestrict::Private => BookmarkRestrict::Public,
        };
        self.state.is_bookmarked = true;
        self.persist_bookmark(cx);
    }

    pub fn remove_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(illust) = self.state.illust.clone() else {
            return;
        };
        let (session, client, store) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone(), services.store.clone())
        };
        let illust_id = illust.id;
        self.state.is_bookmarked = false;
        self.state.selected_tags.clear();
        self.state.rebuild_rows();
        self.state.load_req.error = None;
        self.notify_bookmark_mutated(illust_id, false, cx);
        let generation = self.state.save_req.begin();
        cx.notify();

        self.state.save_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.delete_bookmark(&token, illust_id).await }
            })
            .await;

            if result.is_ok() {
                let _ = run_on_tokio(async move {
                    let _ = store.delete_bookmark(illust_id).await;
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.save_req.is_current(generation) {
                    return;
                }
                this.apply_save_result(result, cx);
            });
        }));
    }

    fn persist_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(illust) = self.state.illust.clone() else {
            return;
        };
        let (session, client, store) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone(), services.store.clone())
        };
        let illust_id = illust.id;
        let restrict = self.state.restrict;
        let tags = self.state.selected_tags.clone();
        self.state.load_req.error = None;
        self.notify_bookmark_mutated(illust_id, true, cx);
        let generation = self.state.save_req.begin();
        cx.notify();

        self.state.save_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let tags = tags.clone();
                async move {
                    client
                        .add_bookmark(&token, illust_id, restrict, &tags)
                        .await
                }
            })
            .await;

            if result.is_ok() {
                let illust_clone = illust.clone();
                let tags_clone = tags.clone();
                let is_priv = restrict.is_private();
                let _ = run_on_tokio(async move {
                    let existing = store
                        .existing_illust_ids(is_priv)
                        .await
                        .unwrap_or_default()
                        .contains(&illust_id);
                    if existing {
                        let _ = store.set_bookmark_visibility(illust_id, is_priv).await;
                    } else {
                        let order = store
                            .max_bookmark_order()
                            .await
                            .unwrap_or(0)
                            .saturating_add(64);
                        let upsert = illust_to_upsert(illust_clone, is_priv, order);
                        let _ = store.upsert_bookmarks(&[upsert]).await;
                    }
                    let _ = store
                        .upsert_user_bookmark_tags_batch(&[(illust_id, tags_clone)])
                        .await;
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.save_req.is_current(generation) {
                    return;
                }
                this.apply_save_result(result, cx);
            });
        }));
    }

    fn apply_save_result(
        &mut self,
        result: Result<(), crate::pixiv::ApiError>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                self.state.save_req.finish_ok();
                self.services.update(cx, |s, cx| s.schedule_index_reload(cx));
            }
            Err(error) if error.requires_reauth() => {
                self.state.save_req.finish_ok();
                let msg = error.to_string();
                self.services
                    .update(cx, |s, cx| s.request_reconnect(msg, cx));
            }
            Err(error) => self.state.save_req.finish_err(error.to_string()),
        }
        cx.notify();
    }
}
