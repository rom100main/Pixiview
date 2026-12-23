//! Artist Profile page GPUI entity: parallel detail/follow/tab loaders and public/private follow actions.
mod view;

use std::sync::Arc;

use gpui_kit::{Context, Entity, EventEmitter, Subscription, Task};

use crate::pixiv::{
    BookmarkRestrict, FollowState, PixivIllust, SocialLink, UserDetail, UserPreview, UserWorkType,
};
use crate::ui::async_state::{AsyncSlot, PaginatedList};
use crate::ui::components::artist_row::ArtistRowActions;
use crate::ui::components::illust_card::CardActions;
use crate::ui::components::remote_feed::{RemoteFeedState, fetch_with_session_refresh};
use crate::ui::events::{AppEvent, NavEvent};
use crate::ui::keyboard::ContentLayout;
use crate::ui::navigation::Page;
use crate::ui::pages::illust_detail::ContextIllustItem;
use crate::ui::projection::GRID_COLUMNS;
use crate::ui::services::AppServices;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArtistTab {
    #[default]
    Illustrations,
    Manga,
    Bookmarks,
    Similar,
}

impl ArtistTab {
    pub const LEFT_TABS: &'static [(Self, &'static str)] = &[
        (Self::Illustrations, "Illustrations"),
        (Self::Manga, "Manga"),
        (Self::Bookmarks, "Bookmarks"),
    ];
}

pub struct ArtistProfileState {
    pub artist_id: Option<i64>,
    pub detail: Option<UserDetail>,
    pub web_socials: Arc<[SocialLink]>,
    pub follow_state: FollowState,
    pub tab: ArtistTab,
    pub detail_req: AsyncSlot,
    pub web_socials_task: Option<Task<()>>,
    pub follow_task: Option<Task<()>>,
    pub illusts: RemoteFeedState,
    pub manga: RemoteFeedState,
    pub bookmarks: RemoteFeedState,
    pub similar: PaginatedList<UserPreview>,
}

impl Default for ArtistProfileState {
    fn default() -> Self {
        Self {
            artist_id: None,
            detail: None,
            web_socials: Arc::from([]),
            follow_state: FollowState::NotFollowed,
            tab: ArtistTab::Illustrations,
            detail_req: AsyncSlot::default(),
            web_socials_task: None,
            follow_task: None,
            illusts: RemoteFeedState::illust_grid(),
            manga: RemoteFeedState::illust_grid(),
            bookmarks: RemoteFeedState::illust_grid(),
            similar: PaginatedList::artist_rows(),
        }
    }
}

impl ArtistProfileState {
    pub const fn works_feed(&self, tab: ArtistTab) -> Option<&RemoteFeedState> {
        match tab {
            ArtistTab::Illustrations => Some(&self.illusts),
            ArtistTab::Manga => Some(&self.manga),
            ArtistTab::Bookmarks => Some(&self.bookmarks),
            ArtistTab::Similar => None,
        }
    }

    pub const fn works_feed_mut(&mut self, tab: ArtistTab) -> Option<&mut RemoteFeedState> {
        match tab {
            ArtistTab::Illustrations => Some(&mut self.illusts),
            ArtistTab::Manga => Some(&mut self.manga),
            ArtistTab::Bookmarks => Some(&mut self.bookmarks),
            ArtistTab::Similar => None,
        }
    }

    pub fn sync_lists(&mut self, available_width: f32) {
        self.illusts.sync_illust_grid(available_width);
        self.manga.sync_illust_grid(available_width);
        self.bookmarks.sync_illust_grid(available_width);
        self.similar.sync_artist_rows(available_width);
    }

    pub fn clear(&mut self) {
        self.detail_req.clear();
        self.web_socials_task = None;
        self.follow_task = None;
        self.artist_id = None;
        self.detail = None;
        self.web_socials = Arc::from([]);
        self.follow_state = FollowState::NotFollowed;
        self.tab = ArtistTab::Illustrations;
        self.illusts.clear();
        self.manga.clear();
        self.bookmarks.clear();
        self.similar.clear();
    }
}

/// Standalone GPUI entity managing an artist's profile, tabs, works, and similar artists.
pub struct ArtistProfileView {
    pub(super) services: Entity<AppServices>,
    pub(super) state: ArtistProfileState,
    pub(super) focused_index: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NavEvent> for ArtistProfileView {}

impl ArtistProfileView {
    pub(super) const CARD_ACTIONS: CardActions<Self> = CardActions {
        open_illust: |this, illust_id, _, cx| {
            let context = this.context_list_for(illust_id);
            cx.emit(NavEvent::OpenPage {
                page: Page::IllustDetail(illust_id),
                detail_context: context,
            });
        },
        open_artist: |_, artist_id, _, cx| {
            cx.emit(NavEvent::OpenPage {
                page: Page::Artist(artist_id),
                detail_context: None,
            });
        },
        favorite: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            let add_if_unbookmarked = cached.as_ref().is_some_and(|i| !i.is_bookmarked);
            if add_if_unbookmarked {
                this.set_bookmarked_flag(illust_id, true);
                cx.notify();
            }
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked,
            });
        },
        edit: |this, illust_id, _, cx| {
            let cached = this.find_cached_illust(illust_id);
            cx.emit(NavEvent::OpenBookmarkEditor {
                illust_id,
                cached: cached.map(Box::new),
                add_if_unbookmarked: false,
            });
        },
    };

    pub(super) const ARTIST_ROW_ACTIONS: ArtistRowActions<Self> = ArtistRowActions {
        open_artist: |_, artist_id, _, cx| {
            cx.emit(NavEvent::OpenPage {
                page: Page::Artist(artist_id),
                detail_context: None,
            });
        },
        open_illust: |this, illust_id, _, cx| {
            let context = this.context_list_for(illust_id);
            cx.emit(NavEvent::OpenPage {
                page: Page::IllustDetail(illust_id),
                detail_context: context,
            });
        },
        toggle_follow: |this, user, follow, restrict, _, cx| {
            this.services.update(cx, |services, cx| {
                services.toggle_follow_artist(
                    user.id,
                    user.name,
                    user.account,
                    user.profile_image_urls.medium,
                    follow,
                    restrict,
                    cx,
                );
            });
        },
    };

    #[must_use]
    pub fn new(services: Entity<AppServices>, cx: &mut Context<Self>) -> Self {
        let services_sub = cx.subscribe(&services, Self::on_app_event);
        Self {
            services,
            state: ArtistProfileState::default(),
            focused_index: None,
            _subscriptions: vec![services_sub],
        }
    }

    fn on_app_event(
        &mut self,
        _services: Entity<AppServices>,
        event: &AppEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            AppEvent::SessionSignedOut => {
                self.state.clear();
                self.focused_index = None;
                cx.notify();
            }
            AppEvent::BookmarkMutated {
                illust_id,
                bookmarked,
            } if self.set_bookmarked_flag(*illust_id, *bookmarked) => {
                cx.notify();
            }
            AppEvent::ArtistFollowMutated | AppEvent::IndexReloaded => {
                cx.notify();
            }
            _ => {}
        }
    }

    pub fn set_bookmarked_flag(&mut self, illust_id: i64, bookmarked: bool) -> bool {
        let a = self
            .state
            .illusts
            .set_bookmarked_flag(illust_id, bookmarked);
        let b = self.state.manga.set_bookmarked_flag(illust_id, bookmarked);
        let c = self
            .state
            .bookmarks
            .set_bookmarked_flag(illust_id, bookmarked);
        a || b || c
    }

    pub fn set_focused_index(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.focused_index != index {
            self.focused_index = index;
            cx.notify();
        }
    }

    pub fn reveal_index(&self, index: usize) {
        match self.state.tab {
            ArtistTab::Similar => {
                self.state
                    .similar
                    .scroll
                    .scroll_to_reveal_item(index.saturating_add(1));
            }
            tab => {
                if let Some(feed) = self.state.works_feed(tab) {
                    let row = index / GRID_COLUMNS;
                    feed.scroll.scroll_to_reveal_item(row.saturating_add(1));
                }
            }
        }
    }

    #[must_use]
    pub const fn tab(&self) -> ArtistTab {
        self.state.tab
    }

    #[must_use]
    pub fn content_layout(&self) -> ContentLayout {
        match self.state.tab {
            ArtistTab::Similar => ContentLayout::List {
                count: self.state.similar.items.len(),
            },
            tab => ContentLayout::Grid {
                count: self
                    .state
                    .works_feed(tab)
                    .map_or(0, |feed| feed.items.len()),
                columns: GRID_COLUMNS,
            },
        }
    }

    #[must_use]
    pub fn illust_at(&self, index: usize) -> Option<&PixivIllust> {
        self.state
            .works_feed(self.state.tab)
            .and_then(|feed| feed.items.get(index))
    }

    #[must_use]
    pub fn similar_user_at(&self, index: usize) -> Option<&UserPreview> {
        self.state.similar.items.get(index)
    }

    #[must_use]
    pub fn find_cached_illust(&self, illust_id: i64) -> Option<PixivIllust> {
        for slice in [
            &self.state.illusts.items,
            &self.state.manga.items,
            &self.state.bookmarks.items,
        ] {
            if let Some(found) = slice.iter().find(|i| i.id == illust_id) {
                return Some(found.clone());
            }
        }
        None
    }

    #[must_use]
    pub fn context_list_for(&self, illust_id: i64) -> Option<Arc<[ContextIllustItem]>> {
        match self.state.tab {
            ArtistTab::Similar => self
                .state
                .similar
                .items
                .iter()
                .find(|p| p.illusts.iter().any(|i| i.id == illust_id))
                .map(|p| {
                    Arc::from(
                        p.illusts
                            .iter()
                            .map(ContextIllustItem::from_remote)
                            .collect::<Vec<_>>(),
                    )
                }),
            tab => self.state.works_feed(tab).map(|feed| {
                Arc::from(
                    feed.items
                        .iter()
                        .map(ContextIllustItem::from_remote)
                        .collect::<Vec<_>>(),
                )
            }),
        }
    }

    pub fn load_artist(&mut self, artist_id: i64, cx: &mut Context<Self>) {
        if self.state.artist_id == Some(artist_id)
            && (self.state.detail.is_some() || self.state.detail_req.is_loading())
        {
            return;
        }
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };

        self.state.clear();
        self.state.artist_id = Some(artist_id);
        let generation = self.state.detail_req.begin();
        let session_follow = session.clone();
        let php_session_id = session.php_session_id.clone();
        cx.notify();

        let client_detail = client.clone();
        self.state.detail_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) =
                fetch_with_session_refresh(&client_detail, session, |token| {
                    let client = client_detail.clone();
                    async move { client.user_detail(&token, artist_id).await }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.detail_req.is_current(generation) {
                    return;
                }
                match result {
                    Ok(detail) => {
                        if this.state.follow_state == FollowState::NotFollowed
                            && detail.user.is_followed
                        {
                            this.state.follow_state = FollowState::Public;
                        }
                        this.state.detail = Some(detail);
                        this.state.detail_req.finish_ok();
                    }
                    Err(error) if error.requires_reauth() => {
                        this.state.detail_req.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        this.state.detail_req.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));

        let client_follow = client.clone();
        self.state.follow_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) =
                fetch_with_session_refresh(&client_follow, session_follow, |token| {
                    let client = client_follow.clone();
                    async move { client.user_follow_detail(&token, artist_id).await }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.detail_req.is_current(generation) {
                    return;
                }
                if let Ok(state) = result {
                    this.state.follow_state = state;
                    this.services.update(cx, |services, cx| {
                        services.set_artist_followed_override(artist_id, state.is_followed(), cx);
                    });
                    cx.notify();
                }
            });
        }));

        self.state.web_socials_task = Some(cx.spawn(async move |this, cx| {
            let result = client
                .user_web_social_links(php_session_id.as_ref(), artist_id)
                .await;
            if let Ok(links) = result
                && !links.is_empty()
            {
                let _ = this.update(cx, |this, cx| {
                    if !this.state.detail_req.is_current(generation) {
                        return;
                    }
                    this.state.web_socials = Arc::from(links);
                    cx.notify();
                });
            }
        }));

        self.load_works_tab(ArtistTab::Illustrations, false, cx);
    }

    pub fn set_tab(&mut self, tab: ArtistTab, cx: &mut Context<Self>) {
        if self.state.tab == tab {
            return;
        }
        self.state.tab = tab;
        match tab {
            ArtistTab::Similar => {
                if !self.state.similar.loaded_once && !self.state.similar.is_busy() {
                    self.load_similar(false, cx);
                }
            }
            ArtistTab::Illustrations | ArtistTab::Manga | ArtistTab::Bookmarks => {
                let needs_load = self
                    .state
                    .works_feed(tab)
                    .is_some_and(|f| !f.loaded_once && !f.is_loading());
                if needs_load {
                    self.load_works_tab(tab, false, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn load_works_tab(
        &mut self,
        tab: ArtistTab,
        load_more: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(artist_id) = self.state.artist_id else {
            return;
        };
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };
        let Some(feed) = self.state.works_feed_mut(tab) else {
            return;
        };

        let (generation, next_url) = if load_more {
            let Some((generation, cursor)) = feed.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            (feed.reset_for_reload(), None)
        };

        cx.notify();

        feed.request.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let cursor = next_url.clone();
                async move {
                    match tab {
                        ArtistTab::Illustrations => {
                            client
                                .user_illusts_page(
                                    &token,
                                    artist_id,
                                    UserWorkType::Illust,
                                    cursor.as_deref(),
                                )
                                .await
                        }
                        ArtistTab::Manga => {
                            client
                                .user_illusts_page(
                                    &token,
                                    artist_id,
                                    UserWorkType::Manga,
                                    cursor.as_deref(),
                                )
                                .await
                        }
                        ArtistTab::Bookmarks => {
                            client
                                .bookmarks_page(
                                    &token,
                                    artist_id,
                                    BookmarkRestrict::Public,
                                    cursor.as_deref(),
                                )
                                .await
                        }
                        ArtistTab::Similar => Ok(crate::pixiv::BookmarkPage::default()),
                    }
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                let Some(feed) = this.state.works_feed_mut(tab) else {
                    return;
                };
                if !feed.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => feed.apply_page(page.illusts, page.next_url, !load_more, |i| i.id),
                    Err(error) if error.requires_reauth() => {
                        feed.request.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        feed.request.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn load_similar(&mut self, load_more: bool, cx: &mut Context<Self>) {
        let Some(artist_id) = self.state.artist_id else {
            return;
        };
        let (session, client) = {
            let services = self.services.read(cx);
            let Some(session) = services.session_cloned() else {
                return;
            };
            (session, services.client.clone())
        };

        let (generation, next_url) = if load_more {
            let Some((generation, cursor)) = self.state.similar.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            (self.state.similar.reset_for_reload(), None)
        };

        cx.notify();

        self.state.similar.request.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                let cursor = next_url.clone();
                async move {
                    client
                        .user_related_page(&token, artist_id, cursor.as_deref())
                        .await
                }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.services
                        .update(cx, |s, cx| s.persist_refreshed_session(fresh, cx));
                }
                if !this.state.similar.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => {
                        this.state.similar.apply_page(
                            page.user_previews,
                            page.next_url,
                            !load_more,
                            |u| u.user.id,
                        );
                    }
                    Err(error) if error.requires_reauth() => {
                        this.state.similar.request.finish_ok();
                        let msg = error.to_string();
                        this.services
                            .update(cx, |s, cx| s.request_reconnect(msg, cx));
                    }
                    Err(error) => {
                        this.state.similar.request.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn click_follow(&mut self, clicked_private: bool, cx: &mut Context<Self>) {
        let Some(detail) = &self.state.detail else {
            return;
        };
        let next = self.state.follow_state.transition(clicked_private);
        self.state.follow_state = next;

        let user_id = detail.user.id;
        let name = detail.user.name.clone();
        let account = detail.user.account.clone();
        let avatar = detail.user.profile_image_urls.medium.clone();
        let restrict = if next.is_private() {
            BookmarkRestrict::Private
        } else {
            BookmarkRestrict::Public
        };
        self.services.update(cx, |services, cx| {
            services.toggle_follow_artist(
                user_id,
                name,
                account,
                avatar,
                next.is_followed(),
                restrict,
                cx,
            );
        });
    }
}
