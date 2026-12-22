//! Performance benchmark comparing Pixiview's optimized Turso SQL queries
//! against its production in-memory `BookmarkIndex` across either a provided
//! database (`--local` / `--db <path>`) or a synthetic 20,000-bookmark dataset.
#![allow(clippy::too_many_lines, clippy::significant_drop_tightening)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pixiview::db::{BookmarkStore, FilterState, SortOrder, UpsertBookmark, UpsertTag, UpsertUser};
use turso::{Builder, Connection};

const SYNTHETIC_BOOKMARKS: usize = 20_000;
const SYNTHETIC_ARTISTS: i64 = 1_500;
const SYNTHETIC_TAG_POOL: usize = 8_000;
const RUNS_PER_CASE: usize = 5;

struct DbStats {
    illusts: i64,
    users: i64,
    tags: i64,
    illust_tags: i64,
    max_tags_per_illust: i64,
    top_tags: Vec<(String, i64)>,
}

async fn seed_synthetic_db(path: &Path) -> Result<BookmarkStore, String> {
    let store = BookmarkStore::open(path).await.map_err(|e| e.to_string())?;
    let mut batch = Vec::with_capacity(500);
    let head = [
        ("オリジナル", Some("original")),
        ("女の子", Some("girl")),
        ("風景", Some("scenery")),
        ("背景", Some("background")),
        ("青空", Some("blue sky")),
        ("ファンタジー", Some("fantasy")),
        ("制服", Some("uniform")),
        ("黒髪", Some("black hair")),
    ];

    for i in 0..SYNTHETIC_BOOKMARKS {
        let id = i64::try_from(i.saturating_add(1)).unwrap_or(1);
        let artist_id = id.rem_euclid(SYNTHETIC_ARTISTS).saturating_add(1);
        let private = id.rem_euclid(5) == 0;
        let ai_type = if id.rem_euclid(10) == 0 { 2 } else { 1 };
        let x_restrict = if id.rem_euclid(7) == 0 {
            1
        } else if id.rem_euclid(40) == 0 {
            2
        } else {
            0
        };

        let mut tags = Vec::with_capacity(14);
        for slot in 0..4_usize {
            let pick = i
                .saturating_add(slot.saturating_mul(3))
                .rem_euclid(head.len());
            if let Some(&(name, trans)) = head.get(pick) {
                tags.push(UpsertTag {
                    name: name.to_owned(),
                    translated_name: trans.map(ToOwned::to_owned),
                });
            }
        }
        for slot in 0..10_usize {
            let tag_num = i
                .saturating_mul(17)
                .saturating_add(slot.saturating_mul(31))
                .rem_euclid(SYNTHETIC_TAG_POOL);
            tags.push(UpsertTag {
                name: format!("タグ_{tag_num}"),
                translated_name: (tag_num.rem_euclid(2) == 0).then(|| format!("tag_en_{tag_num}")),
            });
        }

        let month = id.rem_euclid(12).saturating_add(1);
        let day = id.rem_euclid(28).saturating_add(1);
        batch.push(UpsertBookmark {
            id,
            user: UpsertUser {
                id: artist_id,
                name: format!("Artist {artist_id}"),
                account: format!("artist_{artist_id}"),
                profile_image_url: None,
                is_followed: artist_id.rem_euclid(10) == 0,
            },
            title: format!("Artwork Title #{id}"),
            illust_type: "illust".to_owned(),
            caption: format!("Description for artwork {id} with scenery and sky"),
            create_date: format!("2025-{month:02}-{day:02}T12:00:00+09:00"),
            page_count: id.rem_euclid(4).saturating_add(1),
            width: 1200,
            height: 1600,
            sanity_level: 2,
            total_view: id.saturating_mul(13).rem_euclid(500_000),
            total_bookmarks: id.saturating_mul(7).rem_euclid(50_000),
            visible: true,
            x_restrict,
            illust_ai_type: ai_type,
            bookmark_private: private,
            bookmark_order: id.saturating_mul(64),
            square_medium_url: format!("https://i.pximg.net/c/360x360_70/{id}_square1200.jpg"),
            medium_url: format!("https://i.pximg.net/c/540x540_70/{id}_master1200.jpg"),
            large_url: None,
            image_urls_json: "{}".to_owned(),
            meta_pages_json: "[]".to_owned(),
            tools_json: "[]".to_owned(),
            tags,
        });

        if batch.len() >= 500 {
            store
                .upsert_bookmarks(&batch)
                .await
                .map_err(|e| e.to_string())?;
            batch.clear();
        }
    }
    if !batch.is_empty() {
        store
            .upsert_bookmarks(&batch)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(store)
}

async fn scalar_i64(conn: &Connection, sql: &str) -> Result<i64, String> {
    let mut rows = conn.query(sql, ()).await.map_err(|e| e.to_string())?;
    let Some(row) = rows.next().await.map_err(|e| e.to_string())? else {
        return Ok(0);
    };
    row.get(0).map_err(|e| e.to_string())
}

async fn collect_stats(conn: &Connection) -> Result<DbStats, String> {
    let illusts = scalar_i64(conn, "SELECT COUNT(*) FROM illusts").await?;
    let users = scalar_i64(conn, "SELECT COUNT(*) FROM users").await?;
    let tags = scalar_i64(conn, "SELECT COUNT(*) FROM tags").await?;
    let illust_tags = scalar_i64(conn, "SELECT COUNT(*) FROM illust_tags").await?;
    let max_tags_per_illust = scalar_i64(
        conn,
        "SELECT COALESCE(MAX(c), 0) FROM (SELECT COUNT(*) AS c FROM illust_tags GROUP BY illust_id)",
    )
    .await?;

    let mut top_tags = Vec::new();
    let mut rows = conn
        .query(
            "SELECT t.name, COUNT(*) AS cnt \
             FROM illust_tags it JOIN tags t ON t.id = it.tag_id \
             GROUP BY t.id, t.name ORDER BY cnt DESC LIMIT 5",
            (),
        )
        .await
        .map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().await.map_err(|e| e.to_string())? {
        let name: String = row.get(0).map_err(|e| e.to_string())?;
        let cnt: i64 = row.get(1).map_err(|e| e.to_string())?;
        top_tags.push((name, cnt));
    }

    Ok(DbStats {
        illusts,
        users,
        tags,
        illust_tags,
        max_tags_per_illust,
        top_tags,
    })
}

async fn explain_plan(conn: &Connection, label: &str, sql: &str) {
    println!("\n--- EXPLAIN QUERY PLAN: {label} ---");
    match conn.query(&format!("EXPLAIN QUERY PLAN {sql}"), ()).await {
        Ok(mut rows) => {
            while let Ok(Some(row)) = rows.next().await {
                let detail: String = row.get(3).unwrap_or_default();
                println!("  {detail}");
            }
        }
        Err(error) => println!("  (explain error: {error})"),
    }
}

fn fmt_ms(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1_000.0)
}

fn parse_db_arg() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--local" {
            return dirs::data_local_dir().map(|base| base.join("Pixiview").join("pixiview.db"));
        }
        if arg == "--db" {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

async fn run_benchmark() -> Result<(), String> {
    let _temp_dir;
    let db_path = if let Some(explicit) = parse_db_arg() {
        println!("Using existing DB: {}", explicit.display());
        explicit
    } else {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("synthetic_20k.db");
        let t0 = Instant::now();
        let _ = seed_synthetic_db(&path).await?;
        println!(
            "Seeded synthetic {SYNTHETIC_BOOKMARKS}-bookmark DB in {}",
            fmt_ms(t0.elapsed())
        );
        _temp_dir = dir;
        path
    };

    let store = BookmarkStore::open(&db_path)
        .await
        .map_err(|e| e.to_string())?;
    let raw_db = Builder::new_local(&db_path.to_string_lossy())
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let conn = raw_db.connect().map_err(|e| e.to_string())?;

    let stats = collect_stats(&conn).await?;
    println!(
        "\nDB stats: illusts={}, users={}, tags={}, illust_tags={}, max_tags_per_illust={}",
        stats.illusts, stats.users, stats.tags, stats.illust_tags, stats.max_tags_per_illust
    );
    println!("Top tags: {:?}", stats.top_tags);

    let top1 = stats
        .top_tags
        .first()
        .map_or_else(|| "オリジナル".to_owned(), |(n, _)| n.clone());
    let top2 = stats
        .top_tags
        .get(1)
        .map_or_else(|| "風景".to_owned(), |(n, _)| n.clone());

    let cases: Vec<(&str, FilterState)> = vec![
        ("default (public+nonAI+safe)", FilterState::default()),
        (
            "all checkboxes enabled",
            FilterState {
                show_public: true,
                show_private: true,
                show_non_ai: true,
                show_ai: true,
                show_safe: true,
                show_r18: true,
                show_r18g: true,
                ..FilterState::default()
            },
        ),
        (
            "sort = Popular (sort-only)",
            FilterState {
                sort: SortOrder::Popular,
                ..FilterState::default()
            },
        ),
        (
            "include 1 top tag",
            FilterState {
                include_tags: vec![top1.clone()],
                ..FilterState::default()
            },
        ),
        (
            "include 2 top tags",
            FilterState {
                include_tags: vec![top1.clone(), top2],
                ..FilterState::default()
            },
        ),
        (
            "exclude 1 top tag",
            FilterState {
                exclude_tags: vec![top1],
                ..FilterState::default()
            },
        ),
        (
            "main search ('orig')",
            FilterState {
                search_query: "orig".to_owned(),
                ..FilterState::default()
            },
        ),
        (
            "tag search typing ('ori')",
            FilterState {
                tag_search_query: "ori".to_owned(),
                ..FilterState::default()
            },
        ),
    ];

    let load_start = Instant::now();
    let index = store.load_index().await.map_err(|e| e.to_string())?;
    let load_dur = load_start.elapsed();
    println!(
        "\nBookmarkIndex load: {} (illusts={}, tags={}, flat_links={})",
        fmt_ms(load_dur),
        index.illust_count(),
        index.tag_count(),
        index.flat_tag_links()
    );

    println!(
        "\n{:<30} | {:>12} | {:>12} | {:>10} | {:>10}",
        "Scenario", "New SQL", "BookmarkIdx", "Illusts", "Tags"
    );
    println!("{}", "-".repeat(86));

    let default_indexed = index.query(&FilterState::default());
    let runs_u32 = u32::try_from(RUNS_PER_CASE).unwrap_or(1);

    for (label, filter) in &cases {
        let _ = store
            .query_workspace(filter)
            .await
            .map_err(|e| e.to_string())?;
        let mut sql_total = Duration::ZERO;
        let mut last_illusts = 0_usize;
        let mut last_tags = 0_usize;
        for _ in 0..RUNS_PER_CASE {
            let t0 = Instant::now();
            let res = store
                .query_workspace(filter)
                .await
                .map_err(|e| e.to_string())?;
            sql_total = sql_total.saturating_add(t0.elapsed());
            last_illusts = res.total_count;
            last_tags = res.tags.len();
        }
        let sql_avg = sql_total.checked_div(runs_u32).unwrap_or(Duration::ZERO);

        let mut mem_total = Duration::ZERO;
        for _ in 0..RUNS_PER_CASE {
            let t0 = Instant::now();
            if *label == "tag search typing ('ori')" {
                let filtered = index.filter_tags(&default_indexed.unfiltered_tags, "ori");
                std::hint::black_box(&filtered);
            } else if *label == "sort = Popular (sort-only)" {
                let sorted = index.query_illusts_only(filter);
                std::hint::black_box(&sorted);
            } else {
                let res = index.query(filter);
                std::hint::black_box(&res);
            }
            mem_total = mem_total.saturating_add(t0.elapsed());
        }
        let mem_avg = mem_total.checked_div(runs_u32).unwrap_or(Duration::ZERO);

        println!(
            "{:<30} | {:>12} | {:>12} | {:>10} | {:>10}",
            label,
            fmt_ms(sql_avg),
            fmt_ms(mem_avg),
            last_illusts,
            last_tags
        );
    }

    explain_plan(
        &conn,
        "query_illusts (default)",
        "SELECT i.id, i.title FROM illusts i \
         WHERE i.bookmark_private = 0 AND i.illust_ai_type != 2 AND i.x_restrict IN (0) \
         ORDER BY i.bookmark_order DESC, i.id DESC",
    )
    .await;

    explain_plan(
        &conn,
        "query_dynamic_tags (default)",
        "SELECT t.name, t.translated_name, COUNT(*) AS usage_count \
         FROM illusts i \
         JOIN illust_tags it ON it.illust_id = i.id \
         JOIN tags t ON t.id = it.tag_id \
         WHERE i.bookmark_private = 0 AND i.illust_ai_type != 2 AND i.x_restrict IN (0) \
         GROUP BY t.id, t.name, t.translated_name \
         ORDER BY usage_count DESC, t.name ASC",
    )
    .await;

    Ok(())
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match runtime {
        Ok(rt) => {
            if let Err(error) = rt.block_on(run_benchmark()) {
                eprintln!("Benchmark failed: {error}");
            }
        }
        Err(error) => eprintln!("Tokio init failed: {error}"),
    }
}
