//! Artist Profile page state, parallel detail/follow/tab loaders, and public/private follow actions.
mod view;

use std::sync::Arc;

use gpui_kit::{Context, Task, Window};

use crate::pixiv::{
    BookmarkRestrict, FollowState, SocialLink, UserDetail, UserPreview, UserWorkType,
};
use crate::ui::WorkspaceView;
use crate::ui::async_state::{AsyncSlot, PaginatedList};
use crate::ui::components::remote_feed::{RemoteFeedState, fetch_with_session_refresh};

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

impl WorkspaceView {
    pub(in crate::ui) fn sync_artist_lists(&mut self, window: &Window) {
        let width = Self::central_available_width(window);
        self.artist.sync_lists(width);
    }

    pub(in crate::ui) fn load_artist_profile(&mut self, artist_id: i64, cx: &mut Context<Self>) {
        if self.artist.artist_id == Some(artist_id)
            && (self.artist.detail.is_some() || self.artist.detail_req.is_loading())
        {
            return;
        }
        let Some(session) = self.session(cx) else {
            return;
        };

        self.artist.clear();
        self.artist.artist_id = Some(artist_id);
        let generation = self.artist.detail_req.begin();
        let client = self.client(cx);
        let session_follow = session.clone();
        let php_session_id = session.php_session_id.clone();
        cx.notify();

        self.artist.detail_req.task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move { client.user_detail(&token, artist_id).await }
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh, cx);
                }
                if !this.artist.detail_req.is_current(generation) {
                    return;
                }
                match result {
                    Ok(detail) => {
                        if this.artist.follow_state == FollowState::NotFollowed
                            && detail.user.is_followed
                        {
                            this.artist.follow_state = FollowState::Public;
                        }
                        this.artist.detail = Some(detail);
                        this.artist.detail_req.finish_ok();
                    }
                    Err(error) if error.requires_reauth() => {
                        this.artist.detail_req.finish_ok();
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.artist.detail_req.finish_err(error.to_string());
                    }
                }
                cx.notify();
            });
        }));

        let client_follow = self.client(cx);
        self.artist.follow_task = Some(cx.spawn(async move |this, cx| {
            let (result, refreshed) =
                fetch_with_session_refresh(&client_follow, session_follow, |token| {
                    let client = client_follow.clone();
                    async move { client.user_follow_detail(&token, artist_id).await }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh, cx);
                }
                if !this.artist.detail_req.is_current(generation) {
                    return;
                }
                if let Ok(state) = result {
                    this.artist.follow_state = state;
                    this.services.update(cx, |services, cx| {
                        services.set_artist_followed_override(artist_id, state.is_followed(), cx);
                    });
                    cx.notify();
                }
            });
        }));

        let client_socials = self.client(cx);
        self.artist.web_socials_task = Some(cx.spawn(async move |this, cx| {
            let result = client_socials
                .user_web_social_links(php_session_id.as_ref(), artist_id)
                .await;
            if let Ok(links) = result
                && !links.is_empty()
            {
                let _ = this.update(cx, |this, cx| {
                    if !this.artist.detail_req.is_current(generation) {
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
                if !self.artist.similar.loaded_once && !self.artist.similar.is_busy() {
                    self.load_artist_similar(false, cx);
                }
            }
            ArtistTab::Illustrations | ArtistTab::Manga | ArtistTab::Bookmarks => {
                let needs_load = self
                    .artist
                    .works_feed(tab)
                    .is_some_and(|f| !f.loaded_once && !f.is_loading());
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
        let Some(session) = self.session(cx) else {
            return;
        };
        let client = self.client(cx);
        let Some(feed) = self.artist.works_feed_mut(tab) else {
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
                    this.persist_refreshed_session(fresh, cx);
                }
                let Some(feed) = this.artist.works_feed_mut(tab) else {
                    return;
                };
                if !feed.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => feed.apply_page(page.illusts, page.next_url, !load_more, |i| i.id),
                    Err(error) if error.requires_reauth() => {
                        feed.request.finish_ok();
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        feed.request.finish_err(error.to_string());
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
        let Some(session) = self.session(cx) else {
            return;
        };
        let client = self.client(cx);

        let (generation, next_url) = if load_more {
            let Some((generation, cursor)) = self.artist.similar.begin_load_more() else {
                return;
            };
            (generation, Some(cursor))
        } else {
            (self.artist.similar.reset_for_reload(), None)
        };

        cx.notify();

        self.artist.similar.request.task = Some(cx.spawn(async move |this, cx| {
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
                    this.persist_refreshed_session(fresh, cx);
                }
                if !this.artist.similar.request.is_current(generation) {
                    return;
                }
                match result {
                    Ok(page) => {
                        this.artist.similar.apply_page(
                            page.user_previews,
                            page.next_url,
                            !load_more,
                            |u| u.user.id,
                        );
                    }
                    Err(error) if error.requires_reauth() => {
                        this.artist.similar.request.finish_ok();
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(error) => {
                        this.artist.similar.request.finish_err(error.to_string());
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
