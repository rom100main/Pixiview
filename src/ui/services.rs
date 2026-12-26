//! Shared application service hub (`Entity<AppServices>`) owning the Pixiv client,
//! Turso bookmark store, auth lifecycle, background sync, in-memory bookmark index,
//! and optimistic follow/bookmark mutation broadcasting.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{AnyWindowHandle, Context, EventEmitter, Task};

use crate::auth::{StoredSession, save_session};
use crate::db::{BookmarkIndex, BookmarkStore, FollowedArtistRow, UpsertFollowedArtist};
use crate::pixiv::{
    AuthSession, BookmarkRestrict, PixivClient, PixivIllust, PixivTag, PixivUser, SocialLink,
    TtlCache, UserDetail, WebTagSearchInfo, run_on_tokio,
};
use crate::ui::Generation;
use crate::ui::auth::AuthState;
use crate::ui::events::AppEvent;
use crate::ui::remote_feed::fetch_with_session_refresh;
use crate::ui::sync::SyncState;

const SHORT_READ_TTL: Duration = Duration::from_secs(300);
const TAG_INFO_TTL: Duration = Duration::from_secs(600);

/// Bounded, short-TTL in-memory caches for frequently revisited read endpoints.
pub struct ApiReadCache {
    pub autocomplete: TtlCache<String, Arc<[PixivTag]>>,
    pub illusts: TtlCache<i64, PixivIllust>,
    pub artists: TtlCache<i64, UserDetail>,
    pub artist_socials: TtlCache<i64, Arc<[SocialLink]>>,
    pub tag_info: TtlCache<String, WebTagSearchInfo>,
}

impl Default for ApiReadCache {
    fn default() -> Self {
        Self {
            autocomplete: TtlCache::new(64, SHORT_READ_TTL),
            illusts: TtlCache::new(64, SHORT_READ_TTL),
            artists: TtlCache::new(32, SHORT_READ_TTL),
            artist_socials: TtlCache::new(32, SHORT_READ_TTL),
            tag_info: TtlCache::new(32, TAG_INFO_TTL),
        }
    }
}

impl ApiReadCache {
    pub fn clear(&mut self) {
        self.autocomplete.clear();
        self.illusts.clear();
        self.artists.clear();
        self.artist_socials.clear();
        self.tag_info.clear();
    }
}

/// Shared app-wide services and cached local index state observed by workspace entities.
pub struct AppServices {
    pub client: PixivClient,
    pub store: BookmarkStore,
    pub window_handle: AnyWindowHandle,
    pub auth: AuthState,
    pub sync: SyncState,
    pub index: Option<Arc<BookmarkIndex>>,
    pub followed_artists: Arc<[FollowedArtistRow]>,
    pub user_tags: Arc<[(String, Option<String>, u64)]>,
    pub index_status: Option<String>,
    pub followed_overrides: HashMap<i64, bool>,
    pub read_cache: ApiReadCache,
    pub(super) index_generation: Generation,
    pub(super) index_task: Option<Task<()>>,
}

impl EventEmitter<AppEvent> for AppServices {}

impl AppServices {
    #[must_use]
    pub fn new(client: PixivClient, store: BookmarkStore, window_handle: AnyWindowHandle) -> Self {
        Self {
            client,
            store,
            window_handle,
            auth: AuthState::default(),
            sync: SyncState::default(),
            index: None,
            followed_artists: Arc::from([]),
            user_tags: Arc::from([]),
            index_status: None,
            followed_overrides: HashMap::new(),
            read_cache: ApiReadCache::default(),
            index_generation: Generation::default(),
            index_task: None,
        }
    }

    #[must_use]
    pub const fn session(&self) -> Option<&AuthSession> {
        self.auth.session.as_ref()
    }

    #[must_use]
    pub fn session_cloned(&self) -> Option<AuthSession> {
        self.auth.session.clone()
    }

    /// Persists an OAuth-refreshed session to disk and updates in-memory auth state.
    pub fn persist_refreshed_session(&mut self, fresh: AuthSession, cx: &mut Context<Self>) {
        let stored = StoredSession {
            refresh_token: fresh.refresh_token.clone(),
            php_session_id: fresh.php_session_id.clone(),
            user: fresh.user.clone(),
        };
        let _ = save_session(&stored);
        self.auth.session = Some(fresh);
        cx.emit(AppEvent::SessionUpdated);
        cx.notify();
    }

    /// Broadcasts a bookmark add/remove mutation to all subscribed views and patches the
    /// cached illustration payload if present.
    pub fn notify_bookmark_mutated(
        &mut self,
        illust_id: i64,
        bookmarked: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(illust) = self.read_cache.illusts.get_mut(&illust_id) {
            illust.is_bookmarked = bookmarked;
        }
        cx.emit(AppEvent::BookmarkMutated {
            illust_id,
            bookmarked,
        });
        cx.notify();
    }

    /// Records a known follow state override (e.g., from `user_follow_detail`) and notifies views.
    pub fn set_artist_followed_override(
        &mut self,
        artist_id: i64,
        followed: bool,
        cx: &mut Context<Self>,
    ) {
        self.followed_overrides.insert(artist_id, followed);
        cx.emit(AppEvent::ArtistFollowMutated);
        cx.notify();
    }

    /// Returns the effective followed state for `user_id` considering local optimistic overrides
    /// and the synced `followed_artists` list.
    #[must_use]
    pub fn is_artist_followed(&self, user_id: i64, api_hint: bool) -> bool {
        if let Some(&overridden) = self.followed_overrides.get(&user_id) {
            return overridden;
        }
        api_hint
            || self
                .followed_artists
                .iter()
                .any(|artist| artist.user_id == user_id)
    }

    /// Convenience wrapper over [`Self::toggle_follow_artist`] accepting a [`PixivUser`].
    pub fn toggle_follow_user(
        &mut self,
        user: &PixivUser,
        follow: bool,
        restrict: BookmarkRestrict,
        cx: &mut Context<Self>,
    ) {
        self.toggle_follow_artist(
            user.id,
            user.name.clone(),
            user.account.clone(),
            user.profile_image_urls.medium.clone(),
            follow,
            restrict,
            cx,
        );
    }

    /// Follows or unfollows an artist optimistically, writing through to Turso and broadcasting
    /// [`AppEvent::ArtistFollowMutated`].
    #[allow(clippy::too_many_arguments)]
    pub fn toggle_follow_artist(
        &mut self,
        user_id: i64,
        name: String,
        account: String,
        profile_image_url: Option<String>,
        follow: bool,
        restrict: BookmarkRestrict,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.auth.session.clone() else {
            return;
        };
        self.followed_overrides.insert(user_id, follow);
        cx.emit(AppEvent::ArtistFollowMutated);
        let client = self.client.clone();
        let store = self.store.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (result, refreshed) = fetch_with_session_refresh(&client, session, |token| {
                let client = client.clone();
                async move {
                    if follow {
                        client.follow_user(&token, user_id, restrict).await
                    } else {
                        client.unfollow_user(&token, user_id).await
                    }
                }
            })
            .await;

            if result.is_ok() {
                let _ = run_on_tokio(async move {
                    if follow {
                        let row = UpsertFollowedArtist {
                            user_id,
                            name,
                            account,
                            profile_image_url,
                            private: restrict.is_private(),
                            follow_order: 0,
                        };
                        let _ = store.upsert_followed_artist(&row).await;
                    } else {
                        let _ = store.delete_followed_artist(user_id).await;
                    }
                })
                .await;
            }

            let _ = this.update(cx, |this, cx| {
                if let Some(fresh) = refreshed {
                    this.persist_refreshed_session(fresh, cx);
                }
                match result {
                    Ok(()) => this.schedule_index_reload(cx),
                    Err(error) if error.requires_reauth() => {
                        this.followed_overrides.insert(user_id, !follow);
                        cx.emit(AppEvent::ArtistFollowMutated);
                        this.request_reconnect(error.to_string(), cx);
                    }
                    Err(_) => {
                        this.followed_overrides.insert(user_id, !follow);
                        cx.emit(AppEvent::ArtistFollowMutated);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
