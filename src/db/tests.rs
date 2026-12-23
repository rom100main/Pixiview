use turso::Builder;

use super::{
    BookmarkStore, FilterState, SortOrder, TagFilterState, UpsertBookmark, UpsertFollowedArtist,
    UpsertTag, UpsertUser, remove_db_files,
};

#[allow(clippy::too_many_arguments)]
fn make_bookmark(
    id: i64,
    artist_id: i64,
    artist_name: &str,
    title: &str,
    caption: &str,
    create_date: &str,
    total_bookmarks: i64,
    bookmark_order: i64,
    bookmark_private: bool,
    illust_ai_type: i64,
    x_restrict: i64,
    tags: &[(&str, Option<&str>)],
) -> UpsertBookmark {
    UpsertBookmark {
        id,
        user: UpsertUser {
            id: artist_id,
            name: artist_name.to_owned(),
            account: format!("acct_{artist_id}"),
            profile_image_url: None,
            is_followed: false,
        },
        title: title.to_owned(),
        illust_type: "illust".to_owned(),
        caption: caption.to_owned(),
        create_date: create_date.to_owned(),
        page_count: 1,
        width: 1200,
        height: 1200,
        sanity_level: 2,
        total_view: total_bookmarks.saturating_mul(10),
        total_bookmarks,
        visible: true,
        x_restrict,
        illust_ai_type,
        bookmark_private,
        bookmark_order,
        square_medium_url: format!("https://i.pximg.net/c/360x360_70/{id}_square1200.jpg"),
        medium_url: format!("https://i.pximg.net/c/540x540_70/{id}_master1200.jpg"),
        large_url: None,
        image_urls_json: "{}".to_owned(),
        meta_pages_json: "[]".to_owned(),
        tools_json: "[]".to_owned(),
        tags: tags
            .iter()
            .map(|(name, translated)| UpsertTag {
                name: (*name).to_owned(),
                translated_name: translated.map(ToOwned::to_owned),
            })
            .collect(),
    }
}

async fn seeded_store() -> BookmarkStore {
    let store = BookmarkStore::open_in_memory()
        .await
        .unwrap_or_else(|_| std::process::abort());
    let fixtures = vec![
        // Public, Non-AI, Safe — oldest created, highest bookmark_order (newest liked)
        make_bookmark(
            101,
            1,
            "Hana",
            "Blue Horizon",
            "Ocean breeze at dusk",
            "2023-01-10T00:00:00+09:00",
            500,
            5000,
            false,
            1,
            0,
            &[
                ("風景", Some("scenery")),
                ("空", Some("sky")),
                ("オリジナル", Some("original")),
            ],
        ),
        // Public, Non-AI, Safe — newer created, most popular, liked earlier than 101
        make_bookmark(
            102,
            2,
            "Ren",
            "Starry City",
            "Neon reflections",
            "2025-05-01T00:00:00+09:00",
            9000,
            3000,
            false,
            1,
            0,
            &[("風景", Some("scenery")), ("夜景", Some("night view"))],
        ),
        // Private, Non-AI, R-18
        make_bookmark(
            103,
            2,
            "Ren",
            "Secret Sketch",
            "Late night study",
            "2024-06-15T00:00:00+09:00",
            1200,
            4000,
            true,
            1,
            1,
            &[("R-18", None), ("オリジナル", Some("original"))],
        ),
        // Public, AI, Safe
        make_bookmark(
            104,
            3,
            "SynthBot",
            "Synthetic Garden",
            "Generated botanical art",
            "2025-08-20T00:00:00+09:00",
            2500,
            4500,
            false,
            2,
            0,
            &[
                ("AIイラスト", Some("AI illustration")),
                ("風景", Some("scenery")),
            ],
        ),
        // Private, Non-AI, R-18G
        make_bookmark(
            105,
            1,
            "Hana",
            "Crimson Blade",
            "Dark fantasy",
            "2024-02-02T00:00:00+09:00",
            800,
            2000,
            true,
            0,
            2,
            &[("R-18G", None), ("空", Some("sky"))],
        ),
    ];
    store
        .upsert_bookmarks(&fixtures)
        .await
        .unwrap_or_else(|_| std::process::abort());
    store
}

#[tokio::test]
async fn default_filters_and_all_five_sort_orders() {
    let store = seeded_store().await;

    // Default: Public + Non-AI + Safe, sorted NewestLiked -> [101, 102]
    let default_res = store
        .query_workspace(&FilterState::default())
        .await
        .unwrap_or_else(|_| std::process::abort());
    let default_ids: Vec<i64> = default_res.illusts.iter().map(|i| i.id).collect();
    assert_eq!(default_ids, vec![101, 102]);
    assert_eq!(default_res.total_count, 2);

    // Enable all checkboxes and check all 5 sort modes
    let mut all = FilterState {
        show_public: true,
        show_private: true,
        show_non_ai: true,
        show_ai: true,
        show_safe: true,
        show_r18: true,
        show_r18g: true,
        ..FilterState::default()
    };

    let expected = [
        (SortOrder::NewestLiked, vec![101, 104, 103, 102, 105]),
        (SortOrder::OldestLiked, vec![105, 102, 103, 104, 101]),
        (SortOrder::Newer, vec![104, 102, 103, 105, 101]),
        (SortOrder::Oldest, vec![101, 105, 103, 102, 104]),
        (SortOrder::Popular, vec![102, 104, 103, 105, 101]),
    ];
    for (sort, want) in expected {
        all.sort = sort;
        let res = store
            .query_workspace(&all)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let got: Vec<i64> = res.illusts.iter().map(|i| i.id).collect();
        assert_eq!(got, want, "mismatch for sort order {sort:?}");
    }
}

#[tokio::test]
async fn checkbox_groups_and_empty_group_behavior() {
    let store = seeded_store().await;

    // Only AI + Public + Safe -> [104]
    let ai_only = FilterState {
        show_non_ai: false,
        show_ai: true,
        ..FilterState::default()
    };
    let res = store
        .query_workspace(&ai_only)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![104]
    );

    // Only Private + R-18G -> [105]
    let r18g_only = FilterState {
        show_public: false,
        show_private: true,
        show_safe: false,
        show_r18g: true,
        ..FilterState::default()
    };
    let res = store
        .query_workspace(&r18g_only)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![105]
    );

    // Unchecking both public and private yields 0 results
    let none_visible = FilterState {
        show_public: false,
        show_private: false,
        ..FilterState::default()
    };
    let res = store
        .query_workspace(&none_visible)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(res.illusts.len(), 0);
    assert_eq!(res.total_count, 0);
}

#[tokio::test]
async fn main_search_matches_title_caption_artist_and_tags() {
    let store = seeded_store().await;
    let base = FilterState {
        show_public: true,
        show_private: true,
        show_non_ai: true,
        show_ai: true,
        show_safe: true,
        show_r18: true,
        show_r18g: true,
        ..FilterState::default()
    };

    let cases = [
        ("horizon", vec![101]),
        ("neon", vec![102]),
        ("synthbot", vec![104]),
        ("acct_1", vec![101, 105]),
        ("夜景", vec![102]),
        ("night view", vec![102]),
        ("scenery hana", vec![101]),
    ];
    for (query, want) in cases {
        let mut filter = base.clone();
        filter.search_query = query.to_owned();
        let res = store
            .query_workspace(&filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let got: Vec<i64> = res.illusts.iter().map(|i| i.id).collect();
        assert_eq!(got, want, "search query {query:?} failed");
    }
}

#[tokio::test]
async fn include_exclude_tags_and_dynamic_tag_counts() {
    let store = seeded_store().await;

    // Default filters match [101, 102]; "風景" appears on both (count 2)
    let res = store
        .query_workspace(&FilterState::default())
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(res.tags.first().map(|t| t.name.as_str()), Some("風景"));
    assert_eq!(res.tags.first().map(|t| t.count), Some(2));
    assert_eq!(
        res.tags.first().and_then(|t| t.translated_name.as_deref()),
        Some("scenery")
    );

    // Include "風景" AND exclude "夜景" -> only 101 remains; tag counts update dynamically
    let mut filter = FilterState::default();
    filter.toggle_include_tag("風景");
    filter.toggle_exclude_tag("夜景");
    let res = store
        .query_workspace(&filter)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        res.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![101]
    );
    let scenery = res.tags.iter().find(|t| t.name == "風景");
    assert_eq!(scenery.map(|t| t.count), Some(1));
    assert_eq!(scenery.map(|t| t.state), Some(TagFilterState::Included));

    // Excluded tag remains listed with count 0 so the user can toggle it off
    let night = res.tags.iter().find(|t| t.name == "夜景");
    assert_eq!(night.map(|t| t.count), Some(0));
    assert_eq!(night.map(|t| t.state), Some(TagFilterState::Excluded));

    // Tag search filters tag list by English translation
    filter.tag_search_query = "orig".to_owned();
    let res = store
        .query_workspace(&filter)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        res.tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        vec!["オリジナル"]
    );
}

#[tokio::test]
async fn reupsert_updates_metadata_and_sync_state_round_trips() {
    let store = seeded_store().await;
    let updated = make_bookmark(
        101,
        1,
        "Hana",
        "Blue Horizon (Edited)",
        "Updated caption",
        "2023-01-10T00:00:00+09:00",
        9999,
        5000,
        true,
        1,
        0,
        &[("風景", Some("scenery"))],
    );
    store
        .upsert_bookmarks(&[updated])
        .await
        .unwrap_or_else(|_| std::process::abort());

    let public_ids = store
        .existing_illust_ids(false)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert!(!public_ids.contains(&101));
    let private_ids = store
        .existing_illust_ids(true)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert!(private_ids.contains(&101));

    store
        .set_sync_state("full_sync_completed", "1")
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        store
            .get_sync_state("full_sync_completed")
            .await
            .unwrap_or_else(|_| std::process::abort()),
        Some("1".to_owned())
    );

    store
        .clear_all_bookmarks()
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        store
            .existing_illust_ids(true)
            .await
            .unwrap_or_else(|_| std::process::abort())
            .len(),
        0
    );
}

#[tokio::test]
async fn user_bookmark_tags_merge_without_double_counting_and_survive_reupsert() {
    let store = seeded_store().await;
    // Add custom user tag "wallpaper" to 101 & 102, and overlapping illust tag "風景" to 101
    let changed = store
        .upsert_user_bookmark_tags_batch(&[
            (101, vec!["wallpaper".to_owned(), "風景".to_owned()]),
            (102, vec!["wallpaper".to_owned()]),
        ])
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(changed, 2);

    // Re-running with identical bookmark tags reports 0 changes (enables fast incremental stop)
    let unchanged = store
        .upsert_user_bookmark_tags_batch(&[
            (101, vec!["wallpaper".to_owned(), "風景".to_owned()]),
            (102, vec!["wallpaper".to_owned()]),
        ])
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(unchanged, 0);

    // Re-upserting illust 101 should NOT erase its user-added "wallpaper" tag
    let reupserted = make_bookmark(
        101,
        1,
        "Hana",
        "Blue Horizon",
        "Ocean breeze at dusk",
        "2023-01-10T00:00:00+09:00",
        550,
        5000,
        false,
        1,
        0,
        &[("風景", Some("scenery"))],
    );
    store
        .upsert_bookmarks(&[reupserted])
        .await
        .unwrap_or_else(|_| std::process::abort());

    let mut filter = FilterState::default();
    let res = store
        .query_workspace(&filter)
        .await
        .unwrap_or_else(|_| std::process::abort());
    // "風景" count must still be 2 (not 3!) thanks to COUNT(DISTINCT it.illust_id)
    let scenery = res.tags.iter().find(|t| t.name == "風景");
    assert_eq!(scenery.map(|t| t.count), Some(2));
    // Custom user bookmark tag "wallpaper" appears with count 2
    let wallpaper = res.tags.iter().find(|t| t.name == "wallpaper");
    assert_eq!(wallpaper.map(|t| t.count), Some(2));

    // Filtering by custom user bookmark tag returns [101, 102]
    filter.toggle_include_tag("wallpaper");
    let filtered = store
        .query_workspace(&filter)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        filtered.illusts.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![101, 102]
    );
}

#[tokio::test]
async fn open_rebuilds_corrupt_and_incompatible_local_db_automatically() {
    let dir = tempfile::tempdir().unwrap_or_else(|_| std::process::abort());
    let db_path = dir.path().join("pixiview.db");

    // 1. Corrupt non-SQLite bytes on disk -> rebuilt automatically
    std::fs::write(&db_path, b"not a valid sqlite database")
        .unwrap_or_else(|_| std::process::abort());
    let store = BookmarkStore::open(&db_path)
        .await
        .unwrap_or_else(|_| std::process::abort());
    let res = store
        .query_workspace(&FilterState::default())
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(res.total_count, 0);
    drop(store);

    // 2. Incompatible schema (missing `source` column on `illust_tags`) -> rebuilt automatically
    remove_db_files(&db_path);
    let path_str = db_path.to_string_lossy().into_owned();
    let old_db = Builder::new_local(&path_str)
        .build()
        .await
        .unwrap_or_else(|_| std::process::abort());
    let old_conn = old_db.connect().unwrap_or_else(|_| std::process::abort());
    old_conn
        .execute(
            "CREATE TABLE illust_tags (illust_id INTEGER NOT NULL, tag_id INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap_or_else(|_| std::process::abort());
    drop(old_conn);
    drop(old_db);

    let rebuilt = BookmarkStore::open(&db_path)
        .await
        .unwrap_or_else(|_| std::process::abort());
    let changed = rebuilt
        .upsert_user_bookmark_tags_batch(&[])
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(changed, 0);
}

fn parity_filter_cases() -> Vec<FilterState> {
    let all_on = FilterState {
        show_public: true,
        show_private: true,
        show_non_ai: true,
        show_ai: true,
        show_safe: true,
        show_r18: true,
        show_r18g: true,
        ..FilterState::default()
    };

    let mut cases = vec![
        FilterState::default(),
        all_on.clone(),
        FilterState {
            show_public: false,
            show_private: false,
            ..FilterState::default()
        },
        FilterState {
            show_non_ai: false,
            show_ai: true,
            ..FilterState::default()
        },
        FilterState {
            search_query: "scenery hana".to_owned(),
            ..all_on.clone()
        },
        FilterState {
            search_query: "neon".to_owned(),
            ..all_on.clone()
        },
        FilterState {
            include_tags: vec!["風景".to_owned()],
            exclude_tags: vec!["夜景".to_owned()],
            tag_search_query: "orig".to_owned(),
            ..FilterState::default()
        },
        FilterState {
            include_tags: vec!["wallpaper".to_owned()],
            ..FilterState::default()
        },
        FilterState {
            include_tags: vec!["nonexistent-tag".to_owned()],
            ..FilterState::default()
        },
        FilterState {
            show_artist_tags: true,
            show_user_tags: false,
            ..all_on.clone()
        },
        FilterState {
            show_artist_tags: false,
            show_user_tags: true,
            ..all_on.clone()
        },
        FilterState {
            show_artist_tags: false,
            show_user_tags: false,
            ..all_on.clone()
        },
        FilterState {
            show_artist_tags: false,
            show_user_tags: true,
            include_tags: vec!["風景".to_owned()],
            ..all_on.clone()
        },
        FilterState {
            show_artist_tags: true,
            show_user_tags: false,
            include_tags: vec!["wallpaper".to_owned()],
            ..all_on.clone()
        },
        FilterState {
            include_artists: vec![1, 3],
            ..all_on.clone()
        },
        FilterState {
            exclude_artists: vec![2],
            ..all_on.clone()
        },
        FilterState {
            include_artists: vec![1],
            include_tags: vec!["空".to_owned()],
            ..all_on.clone()
        },
    ];
    for sort in SortOrder::ALL {
        cases.push(FilterState {
            sort: *sort,
            ..all_on.clone()
        });
    }
    cases
}

#[tokio::test]
async fn in_memory_index_matches_sql_across_all_filters_sorts_and_searches() {
    let store = seeded_store().await;
    let _ = store
        .upsert_user_bookmark_tags_batch(&[
            (101, vec!["wallpaper".to_owned(), "風景".to_owned()]),
            (102, vec!["wallpaper".to_owned()]),
        ])
        .await
        .unwrap_or_else(|_| std::process::abort());

    let index = store
        .load_index()
        .await
        .unwrap_or_else(|_| std::process::abort());

    for filter in &parity_filter_cases() {
        let sql_res = store
            .query_workspace(filter)
            .await
            .unwrap_or_else(|_| std::process::abort());
        let mem_res = index.query_workspace(filter);
        assert_eq!(mem_res, sql_res, "SQL vs Index mismatch for {filter:?}");

        let illust_only = index.query_illusts_only(filter);
        let got_ids: Vec<i64> = illust_only
            .iter()
            .filter_map(|&idx| index.illust(idx).map(|c| c.id))
            .collect();
        let want_ids: Vec<i64> = sql_res.illusts.iter().map(|c| c.id).collect();
        assert_eq!(
            got_ids, want_ids,
            "query_illusts_only mismatch for {filter:?}"
        );
    }
}

#[tokio::test]
async fn followed_artists_rank_by_local_bookmark_count_descending() {
    let store = seeded_store().await;
    // In seeded_store: artist 1 (Hana) has 2 bookmarks (101, 105),
    // artist 2 (Ren) has 2 bookmarks (102, 103), artist 3 (SynthBot) has 1 (104),
    // artist 99 has 0 bookmarks.
    store
        .replace_followed_artists(&[
            UpsertFollowedArtist {
                user_id: 99,
                name: "ZeroWorks".to_owned(),
                account: "zero".to_owned(),
                profile_image_url: None,
                private: false,
                follow_order: 100,
            },
            UpsertFollowedArtist {
                user_id: 3,
                name: "SynthBot".to_owned(),
                account: "acct_3".to_owned(),
                profile_image_url: None,
                private: false,
                follow_order: 90,
            },
            UpsertFollowedArtist {
                user_id: 1,
                name: "Hana".to_owned(),
                account: "acct_1".to_owned(),
                profile_image_url: None,
                private: false,
                follow_order: 50,
            },
            UpsertFollowedArtist {
                user_id: 2,
                name: "Ren".to_owned(),
                account: "acct_2".to_owned(),
                profile_image_url: None,
                private: true,
                follow_order: 80,
            },
        ])
        .await
        .unwrap_or_else(|_| std::process::abort());

    let ranked = store
        .list_followed_artists_ranked()
        .await
        .unwrap_or_else(|_| std::process::abort());
    let ids: Vec<(i64, u64)> = ranked
        .iter()
        .map(|row| (row.user_id, row.bookmark_count))
        .collect();
    // Ren (2, order 80) before Hana (2, order 50), then SynthBot (1), then ZeroWorks (0)
    assert_eq!(ids, vec![(2, 2), (1, 2), (3, 1), (99, 0)]);
}

#[tokio::test]
async fn user_bookmark_tags_ranked_and_write_through_mutations() {
    let store = seeded_store().await;
    let _ = store
        .upsert_user_bookmark_tags_batch(&[
            (101, vec!["fav".to_owned(), "bg".to_owned()]),
            (102, vec!["fav".to_owned()]),
        ])
        .await
        .unwrap_or_else(|_| std::process::abort());

    // Only user bookmark tags (from_bookmark = 1) appear; illust-only tags like "風景" are excluded
    let ranked = store
        .list_user_bookmark_tags_ranked()
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(
        ranked,
        vec![("fav".to_owned(), None, 2), ("bg".to_owned(), None, 1)]
    );

    store
        .set_bookmark_visibility(101, true)
        .await
        .unwrap_or_else(|_| std::process::abort());
    let priv_ids = store
        .existing_illust_ids(true)
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert!(priv_ids.contains(&101));

    store
        .delete_bookmark(101)
        .await
        .unwrap_or_else(|_| std::process::abort());
    let ranked_after = store
        .list_user_bookmark_tags_ranked()
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(ranked_after, vec![("fav".to_owned(), None, 1)]);
}

#[tokio::test]
async fn followed_artist_single_upsert_and_delete_write_through() {
    let store = seeded_store().await;
    store
        .upsert_followed_artist(&UpsertFollowedArtist {
            user_id: 1,
            name: "Hana".to_owned(),
            account: "hana".to_owned(),
            profile_image_url: Some("https://i.pximg.net/u/1.jpg".to_owned()),
            private: false,
            follow_order: 0,
        })
        .await
        .unwrap_or_else(|_| std::process::abort());

    let list = store
        .list_followed_artists_ranked()
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(list.len(), 1);
    assert_eq!(
        list.first().map(|a| (a.user_id, a.bookmark_count)),
        Some((1, 2))
    );

    store
        .delete_followed_artist(1)
        .await
        .unwrap_or_else(|_| std::process::abort());
    let after = store
        .list_followed_artists_ranked()
        .await
        .unwrap_or_else(|_| std::process::abort());
    assert_eq!(after.len(), 0);
}

#[tokio::test]
async fn tag_source_checkboxes_filter_artist_and_user_tags_independently() {
    let store = seeded_store().await;
    // 101 has artist tags ["風景", "空", "オリジナル"] AND user tags ["wallpaper", "風景"].
    // 102 has artist tags ["風景", "夜景"] AND user tag ["wallpaper"].
    let _ = store
        .upsert_user_bookmark_tags_batch(&[
            (101, vec!["wallpaper".to_owned(), "風景".to_owned()]),
            (102, vec!["wallpaper".to_owned()]),
        ])
        .await
        .unwrap_or_else(|_| std::process::abort());
    let index = store
        .load_index()
        .await
        .unwrap_or_else(|_| std::process::abort());

    // User tags only: "風景" only counts on 101 (where from_bookmark = 1), "夜景" disappears.
    let user_only = FilterState {
        show_artist_tags: false,
        show_user_tags: true,
        ..FilterState::default()
    };
    let res = index.query_workspace(&user_only);
    let names: Vec<(&str, u64)> = res
        .tags
        .iter()
        .map(|t| (t.name.as_str(), t.count))
        .collect();
    assert_eq!(names, vec![("wallpaper", 2), ("風景", 1)]);

    // Artist tags only: "wallpaper" disappears, "風景" counts on both 101 and 102.
    let artist_only = FilterState {
        show_artist_tags: true,
        show_user_tags: false,
        ..FilterState::default()
    };
    let res = index.query_workspace(&artist_only);
    assert!(res.tags.iter().all(|t| t.name != "wallpaper"));
    assert_eq!(
        res.tags.iter().find(|t| t.name == "風景").map(|t| t.count),
        Some(2)
    );

    // Neither tag source checked: artworks still show when no tag is included, tag list is empty.
    let neither = FilterState {
        show_artist_tags: false,
        show_user_tags: false,
        ..FilterState::default()
    };
    let res = index.query_workspace(&neither);
    assert_eq!(res.total_count, 2);
    assert_eq!(res.tags.len(), 0);
}

#[tokio::test]
async fn artist_include_uses_or_semantics_with_faceted_counts_and_search() {
    let store = seeded_store().await;
    let index = store
        .load_index()
        .await
        .unwrap_or_else(|_| std::process::abort());

    let mut filter = FilterState {
        show_public: true,
        show_private: true,
        show_non_ai: true,
        show_ai: true,
        show_safe: true,
        show_r18: true,
        show_r18g: true,
        ..FilterState::default()
    };

    // Include Hana (1): grid shows [101, 105], while Ren (2) and SynthBot (3) keep their faceted counts.
    filter.toggle_include_artist(1);
    let res = index.query(&filter);
    let ids: Vec<i64> = res
        .illust_indices
        .iter()
        .filter_map(|&idx| index.illust(idx).map(|c| c.id))
        .collect();
    assert_eq!(ids, vec![101, 105]);

    let artist_counts: Vec<(i64, u64, TagFilterState)> = res
        .unfiltered_artists
        .iter()
        .filter_map(|e| Some((index.artist(e.artist_idx)?.user_id, e.count, e.state)))
        .collect();
    assert_eq!(
        artist_counts,
        vec![
            (1, 2, TagFilterState::Included),
            (2, 2, TagFilterState::Neutral),
            (3, 1, TagFilterState::Neutral),
        ]
    );

    // Include SynthBot (3) as well -> OR semantics: [101, 104, 105]
    filter.toggle_include_artist(3);
    let res_or = index.query(&filter);
    let ids_or: Vec<i64> = res_or
        .illust_indices
        .iter()
        .filter_map(|&idx| index.illust(idx).map(|c| c.id))
        .collect();
    assert_eq!(ids_or, vec![101, 104, 105]);

    // Filter artist list by account or name substring
    let filtered_by_acct = index.filter_artists(&res_or.unfiltered_artists, "acct_2");
    assert_eq!(filtered_by_acct.len(), 1);
    assert_eq!(
        filtered_by_acct
            .first()
            .and_then(|e| index.artist(e.artist_idx))
            .map(|m| m.user_id),
        Some(2)
    );

    // Exclude Ren (2) -> stays visible at count 0 with Excluded state
    filter.toggle_exclude_artist(2);
    let res_exc = index.query(&filter);
    let ren = res_exc
        .unfiltered_artists
        .iter()
        .find(|e| index.artist(e.artist_idx).is_some_and(|m| m.user_id == 2));
    assert_eq!(
        ren.map(|e| (e.count, e.state)),
        Some((0, TagFilterState::Excluded))
    );
}
