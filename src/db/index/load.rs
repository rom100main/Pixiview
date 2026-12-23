//! Turso loaders and pre-sorted index builders for [`super::BookmarkIndex`].
use std::cmp::Ordering;
use std::collections::HashMap;

use turso::Connection;

use super::super::models::{DbError, IllustCard};
use super::{IndexedIllust, IndexedTagMeta};

pub async fn load_tags(
    conn: &Connection,
) -> Result<(Vec<IndexedTagMeta>, HashMap<i64, u32>, HashMap<String, u32>), DbError> {
    let mut tag_id_to_idx = HashMap::new();
    let mut tag_by_name = HashMap::new();
    let mut tags = Vec::new();

    let mut rows = conn
        .query(
            "SELECT id, name, translated_name, name_lower, translated_name_lower FROM tags",
            (),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let db_id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let name: String = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let translated_name: Option<String> = row
            .get(2)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let name_lower_raw: String = row
            .get(3)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let translated_lower_raw: Option<String> = row
            .get(4)
            .map_err(|error| DbError::Query(error.to_string()))?;

        let name_lower = if name_lower_raw.is_empty() && !name.is_empty() {
            name.to_lowercase()
        } else {
            name_lower_raw
        };
        let translated_lower =
            translated_lower_raw.or_else(|| translated_name.as_deref().map(str::to_lowercase));

        let idx = u32::try_from(tags.len()).unwrap_or(u32::MAX);
        tag_id_to_idx.insert(db_id, idx);
        tag_by_name.insert(name.clone(), idx);
        tags.push(IndexedTagMeta::new(
            name,
            translated_name,
            name_lower,
            translated_lower,
        ));
    }

    Ok((tags, tag_id_to_idx, tag_by_name))
}

pub async fn load_illusts(
    conn: &Connection,
) -> Result<(Vec<IndexedIllust>, HashMap<i64, u32>), DbError> {
    let mut illust_id_to_idx = HashMap::new();
    let mut illusts = Vec::new();

    let mut rows = conn
        .query(
            "SELECT i.id, i.user_id, COALESCE(u.name, ''), u.profile_image_url, \
                    i.title, i.square_medium_url, i.bookmark_private, i.x_restrict, \
                    i.illust_ai_type, i.page_count, i.bookmark_order, i.create_date, \
                    i.total_bookmarks, i.search_text \
             FROM illusts i \
             LEFT JOIN users u ON u.id = i.user_id",
            (),
        )
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let user_id: i64 = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let artist_name: String = row
            .get(2)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let artist_avatar_url: Option<String> = row
            .get(3)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let title: String = row
            .get(4)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let square_medium_url: String = row
            .get(5)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let bookmark_private_i64: i64 = row
            .get(6)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let x_restrict: i64 = row
            .get(7)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let illust_ai_type: i64 = row
            .get(8)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let page_count: i64 = row
            .get(9)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let bookmark_order: i64 = row
            .get(10)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let create_date: String = row
            .get(11)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let total_bookmarks: i64 = row
            .get(12)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let search_text: String = row
            .get(13)
            .map_err(|error| DbError::Query(error.to_string()))?;

        let bookmark_private = bookmark_private_i64 != 0;
        let mut flags = 0_u8;
        if bookmark_private {
            flags |= 1;
        }
        if illust_ai_type == 2 {
            flags |= 2;
        }
        let xr = u8::try_from(x_restrict.clamp(0, 2)).unwrap_or(0);
        flags |= xr << 2;

        let idx = u32::try_from(illusts.len()).unwrap_or(u32::MAX);
        illust_id_to_idx.insert(id, idx);
        illusts.push(IndexedIllust {
            card: IllustCard {
                id,
                user_id,
                artist_name,
                artist_avatar_url,
                title,
                square_medium_url,
                bookmark_private,
                x_restrict,
                illust_ai_type,
                page_count,
            },
            bookmark_order,
            create_date,
            total_bookmarks,
            flags,
            tag_start: 0,
            tag_len: 0,
            search_text,
        });
    }

    Ok((illusts, illust_id_to_idx))
}

pub async fn load_tag_links(
    conn: &Connection,
    tag_count: usize,
    illusts: &mut [IndexedIllust],
    illust_id_to_idx: &HashMap<i64, u32>,
    tag_id_to_idx: &HashMap<i64, u32>,
) -> Result<(Vec<u32>, Vec<Vec<u32>>), DbError> {
    let mut per_illust: Vec<Vec<u32>> = vec![Vec::new(); illusts.len()];

    let mut rows = conn
        .query("SELECT illust_id, tag_id FROM illust_tags", ())
        .await
        .map_err(|error| DbError::Query(error.to_string()))?;
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| DbError::Query(error.to_string()))?
    {
        let illust_id: i64 = row
            .get(0)
            .map_err(|error| DbError::Query(error.to_string()))?;
        let tag_db_id: i64 = row
            .get(1)
            .map_err(|error| DbError::Query(error.to_string()))?;
        if let (Some(&i_idx), Some(&t_idx)) = (
            illust_id_to_idx.get(&illust_id),
            tag_id_to_idx.get(&tag_db_id),
        ) && let Some(slot) = per_illust.get_mut(usize::try_from(i_idx).unwrap_or(usize::MAX))
        {
            slot.push(t_idx);
        }
    }

    let total_links: usize = per_illust.iter().map(Vec::len).sum();
    let mut tag_ids_flat = Vec::with_capacity(total_links);
    let mut tag_postings: Vec<Vec<u32>> = vec![Vec::new(); tag_count];

    for (i_usize, list) in per_illust.into_iter().enumerate() {
        let start = u32::try_from(tag_ids_flat.len()).unwrap_or(u32::MAX);
        let len = u16::try_from(list.len()).unwrap_or(u16::MAX);
        let i_u32 = u32::try_from(i_usize).unwrap_or(u32::MAX);
        for tid in list {
            tag_ids_flat.push(tid);
            if let Some(posting) = tag_postings.get_mut(usize::try_from(tid).unwrap_or(usize::MAX))
            {
                posting.push(i_u32);
            }
        }
        if let Some(illust) = illusts.get_mut(i_usize) {
            illust.tag_start = start;
            illust.tag_len = len;
        }
    }

    Ok((tag_ids_flat, tag_postings))
}

pub fn build_sort_orders(illusts: &[IndexedIllust]) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let base: Vec<u32> = (0..illusts.len())
        .filter_map(|i| u32::try_from(i).ok())
        .collect();

    let mut by_newest_liked = base.clone();
    by_newest_liked.sort_unstable_by(|&a, &b| {
        match (
            illusts.get(usize::try_from(a).unwrap_or(usize::MAX)),
            illusts.get(usize::try_from(b).unwrap_or(usize::MAX)),
        ) {
            (Some(ia), Some(ib)) => ib
                .bookmark_order
                .cmp(&ia.bookmark_order)
                .then_with(|| ib.card.id.cmp(&ia.card.id)),
            _ => Ordering::Equal,
        }
    });

    let mut by_newer = base.clone();
    by_newer.sort_unstable_by(|&a, &b| {
        match (
            illusts.get(usize::try_from(a).unwrap_or(usize::MAX)),
            illusts.get(usize::try_from(b).unwrap_or(usize::MAX)),
        ) {
            (Some(ia), Some(ib)) => ib
                .create_date
                .cmp(&ia.create_date)
                .then_with(|| ib.card.id.cmp(&ia.card.id)),
            _ => Ordering::Equal,
        }
    });

    let mut by_popular = base;
    by_popular.sort_unstable_by(|&a, &b| {
        match (
            illusts.get(usize::try_from(a).unwrap_or(usize::MAX)),
            illusts.get(usize::try_from(b).unwrap_or(usize::MAX)),
        ) {
            (Some(ia), Some(ib)) => ib
                .total_bookmarks
                .cmp(&ia.total_bookmarks)
                .then_with(|| ib.card.id.cmp(&ia.card.id)),
            _ => Ordering::Equal,
        }
    });

    (by_newest_liked, by_newer, by_popular)
}
