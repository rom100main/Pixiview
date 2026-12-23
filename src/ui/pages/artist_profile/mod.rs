//! Artist Profile page state, parallel detail/follow/tab loaders, and public/private follow actions.
mod view;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{Context, ListAlignment, ListOffset, ListState, Task, Window, px};

use crate::pixiv::{
    BookmarkRestrict, FollowState, SocialLink, UserDetail, UserPreview, UserPreviewsPage,
    UserWorkType,
};
use crate::ui::components::artist_row::artist_row_tile_px;
use crate::ui::components::remote_feed::{RemoteFeedState, fetch_with_session_refresh};
use crate::ui::pages::search::LoadStatus;
use crate::ui::projection::sync_list_rows;
use crate::ui::{Generation, WorkspaceView};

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
    pub detail_status: LoadStatus,
    pub error: Option<String>,
    pub detail_generation: Generation,
    pub detail_task: Option<Task<()>>,
    pub web_socials_task: Option<Task<()>>,
    pub follow_task: Option<Task<()>>,

    pub illusts: RemoteFeedState,
    pub manga: RemoteFeedState,
    pub bookmarks: RemoteFeedState,

    pub similar: Arc<[UserPreview]>,
    pub similar_next_url: Option<String>,
    pub similar_status: LoadStatus,
    pub similar_loaded: bool,
    pub similar_error: Option<String>,
    pub similar_scroll: ListState,
    pub synced_similar_rows: usize,
    pub last_artist_tile_px: f32,
    pub similar_generation: Generation,
    pub similar_task: Option<Task<()>>,
}

impl Default for ArtistProfileState {
    fn default() -> Self {
        Self {
            artist_id: None,
            detail: None,
            web_socials: Arc::from([]),
            follow_state: FollowState::NotFollowed,
            tab: ArtistTab::Illustrations,
            detail_status: LoadStatus::Idle,
            error: None,
            detail_generation: Generation::default(),
            detail_task: None,
            web_socials_task: None,
            follow_task: None,
            illusts: RemoteFeedState::default(),
            manga: RemoteFeedState::default(),
            bookmarks: RemoteFeedState::default(),
            similar: Arc::from([]),
            similar_next_url: None,
            similar_status: LoadStatus::Idle,
            similar_loaded: false,
            similar_error: None,
            similar_scroll: ListState::new(1, ListAlignment::Top, px(360.)),
            synced_similar_rows: 0,
            last_artist_tile_px: 128.0,
            similar_generation: Generation::default(),
            similar_task: None,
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
        self.illusts.sync_list(available_width);
        self.manga.sync_list(available_width);
        self.bookmarks.sync_list(available_width);

        let sim_rows = self.similar.len();
        let artist_tile = artist_row_tile_px(available_width);
        let artist_tile_changed = (artist_tile - self.last_artist_tile_px).abs() >= 0.5;
        sync_list_rows(
            &self.similar_scroll,
            1,
            &mut self.synced_similar_rows,
            sim_rows,
            artist_tile_changed,
        );
        if artist_tile_changed {
            self.last_artist_tile_px = artist_tile;
        }
    }

    pub fn clear(&mut self) {
        self.detail_task = None;
        self.web_socials_task = None;
        self.follow_task = None;
        self.similar_task = None;
        self.detail_generation.advance();
        self.similar_generation.advance();
        self.artist_id = None;
        self.detail = None;
        self.web_socials = Arc::from([]);
        self.follow_state = FollowState::NotFollowed;
        self.tab = ArtistTab::Illustrations;
        self.detail_status = LoadStatus::Idle;
        self.error = None;
        self.illusts.clear();
        self.manga.clear();
        self.bookmarks.clear();
        self.similar = Arc::from([]);
        self.similar_next_url = None;
        self.similar_status = LoadStatus::Idle;
        self.similar_loaded = false;
        self.similar_error = None;
        sync_list_rows(
            &self.similar_scroll,
            1,
            &mut self.synced_similar_rows,
            0,
            false,
        );
    }

    fn append_similar_page(&mut self, page: UserPreviewsPage, load_more: bool) {
        let mut combined: Vec<UserPreview> = if load_more {
            self.similar.to_vec()
        } else {
            Vec::with_capacity(page.user_previews.len())
        };
        let mut seen: HashSet<i64> = combined.iter().map(|u| u.user.id).collect();
        for preview in page.user_previews {
            if seen.insert(preview.user.id) {
                combined.push(preview);
            }
        }
        self.similar = Arc::from(combined);
        self.similar_next_url = page.next_url.filter(|u| !u.trim().is_empty());
        self.similar_loaded = true;
        self.similar_error = None;
    }
}

impl WorkspaceView {
    pub(in crate::ui) fn sync_artist_lists(&mut self, window: &Window) {
        let width = Self::central_available_width(window);
        self.artist.sync_lists(width);
    }

    pub(in crate::ui) fn load_artist_profile(&mut self, artist_id: i64, cx: &mut Context<Self>) {
        if self.artist.artist_id == Some(artist_id)
            && (self.artist.detail.is_some() || self.artist.detail_status.is_loading())
        {
            return;
        }
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        self.artist.clear();
        self.artist.artist_id = Some(artist_id);
        self.artist.detail_status = LoadStatus::Loading;
        let generation = self.artist.detail_generation.bump();
        let client = self.client.clone();
        let session_follow = session.clone();
        let php_session_id = session.php_session_id.clone();
        cx.notify();

        self.artist.detail_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.user_detail(&token, artist_id).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.artist.detail_generation != generation {
                    return;
                }
                this.artist.detail_status = LoadStatus::Idle;
                match result {
                    Ok(detail) => {
                        if this.artist.follow_state == FollowState::NotFollowed
                            && detail.user.is_followed
                        {
                            this.artist.follow_state = FollowState::Public;
                        }
                        this.artist.detail = Some(detail);
                        this.artist.error = None;
                    }
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.artist.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));

        let client_follow = self.client.clone();
        self.artist.follow_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) =
                fetch_with_session_refresh(&client_follow, session_follow, |token| {
                    let client = client_follow.clone();
                    async move { client.user_follow_detail(&token, artist_id).await }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh);
                }
                if this.artist.detail_generation != generation {
                    return;
                }
                if let Ok(state) = result {
                    this.artist.follow_state = state;
                    this.search
                        .followed_overrides
                        .insert(artist_id, state.is_followed());
                    cx.notify();
                }
            });
        }));

        let client_socials = self.client.clone();
        self.artist.web_socials_task = Some(cx.spawn(async move |this, cx| {
            let result = client_socials
                .user_web_social_links(php_session_id.as_ref(), artist_id)
                .await;
            if let Ok(links) = result
                && !links.is_empty()
            {
                let _ = this.update(cx, |this, cx| {
                    if this.artist.detail_generation != generation {
                        return;
                    }
                    this.artist.web_socials = Arc::from(links);
                    cx.notify();
                });
            }
        }));

        self.load_artist_works_tab(ArtistTab::Illustrations, false, cx);
    }

    pub(in crate::ui) fn set_artist_tab(&mut self, tab: ArtistTab, cx: &mut Context<Self>) {
        if self.artist.tab == tab {
            return;
        }
        self.artist.tab = tab;
        match tab {
            ArtistTab::Similar => {
                if !self.artist.similar_loaded && self.artist.similar_status.is_idle() {
                    self.load_artist_similar(false, cx);
                }
            }
            ArtistTab::Illustrations | ArtistTab::Manga | ArtistTab::Bookmarks => {
                let needs_load = self
                    .artist
                    .works_feed(tab)
                    .is_some_and(|f| !f.loaded_once && !f.loading);
                if needs_load {
                    self.load_artist_works_tab(tab, false, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn load_artist_works_tab(
        &mut self,
        tab: ArtistTab,
        load_more: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(artist_id) = self.artist.artist_id else {
            return;
        };
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        let Some(feed) = self.artist.works_feed_mut(tab) else {
            return;
        };

        let (generation, next_url) = if load_more {
            if feed.loading || feed.loading_more {
                return;
            }
            let Some(cursor) = feed.next_url.clone() else {
                return;
            };
            feed.loading_more = true;
            (feed.generation, Some(cursor))
        } else {
            (feed.reset_for_reload(), None)
        };

        let client = self.client.clone();
        cx.notify();

        feed.task = Some(cx.spawn(async move |this, cx| {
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
                    this.persist_refreshed_session(fresh);
                }
                let Some(feed) = this.artist.works_feed_mut(tab) else {
                    return;
                };
                if feed.generation != generation {
                    return;
                }
                match result {
                    Ok(page) => feed.append_page(page, !load_more),
                    Err(error) if error.requires_reauth() => {
                        feed.loading = false;
                        feed.loading_more = false;
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        feed.loading = false;
                        feed.loading_more = false;
                        feed.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn load_artist_similar(&mut self, load_more: bool, cx: &mut Context<Self>) {
        let Some(artist_id) = self.artist.artist_id else {
            return;
        };
        let Some(session) = self.auth.session.clone() else {
            return;
        };

        let (generation, next_url) = if load_more {
            if !self.artist.similar_status.is_idle() {
                return;
            }
            let Some(cursor) = self.artist.similar_next_url.clone() else {
                return;
            };
            self.artist.similar_status = LoadStatus::LoadingMore;
            (self.artist.similar_generation, Some(cursor))
        } else {
            self.artist.similar = Arc::from([]);
            self.artist.similar_next_url = None;
            self.artist.similar_status = LoadStatus::Loading;
            self.artist.similar_error = None;
            sync_list_rows(
                &self.artist.similar_scroll,
                1,
                &mut self.artist.synced_similar_rows,
                0,
                false,
            );
            self.artist.similar_scroll.scroll_to(ListOffset::default());
            (self.artist.similar_generation.bump(), None)
        };

        let client = self.client.clone();
        cx.notify();

        self.artist.similar_task = Some(cx.spawn(async move |this, cx| {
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
                    this.persist_refreshed_session(fresh);
                }
                if this.artist.similar_generation != generation {
                    return;
                }
                this.artist.similar_status = LoadStatus::Idle;
                match result {
                    Ok(page) => this.artist.append_similar_page(page, load_more),
                    Err(error) if error.requires_reauth() => {
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.artist.similar_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::ui) fn click_artist_profile_follow(
        &mut self,
        clicked_private: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = &self.artist.detail else {
            return;
        };
        let next = self.artist.follow_state.transition(clicked_private);
        self.artist.follow_state = next;

        let user_id = detail.user.id;
        let name = detail.user.name.clone();
        let account = detail.user.account.clone();
        let avatar = detail.user.profile_image_urls.medium.clone();
        let restrict = if next.is_private() {
            BookmarkRestrict::Private
        } else {
            BookmarkRestrict::Public
        };
        self.toggle_follow_artist(
            user_id,
            name,
            account,
            avatar,
            next.is_followed(),
            restrict,
            cx,
        );
    }
}
