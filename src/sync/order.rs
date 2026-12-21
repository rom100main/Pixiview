//! Monotonic `bookmark_order` computation for newest-liked and oldest-liked sorting
//! across paginated `public` and `private` Pixiv bookmark streams.
use url::Url;

const PAGE_STRIDE: i64 = 64;
const SINGLE_PAGE_BASE: i64 = 1_000_000;

/// Extracts the `max_bookmark_id` cursor from a Pixiv pagination `next_url`.
#[must_use]
pub fn extract_max_bookmark_id(next_url: Option<&str>) -> Option<i64> {
    let raw = next_url?;
    let url = Url::parse(raw).ok()?;
    url.query_pairs().find_map(|(key, value)| {
        (key == "max_bookmark_id")
            .then(|| value.trim().parse::<i64>().ok())
            .flatten()
    })
}

/// Computes strictly decreasing `bookmark_order` keys across pages of a bookmark stream.
///
/// Pixiv returns bookmarks newest-liked first and puts the global `bookmark_id` of the
/// last item on each non-final page in `next_url`'s `max_bookmark_id` query parameter.
/// Scaling `max_bookmark_id` by [`PAGE_STRIDE`] preserves exact in-page order, interleaves
/// `public` and `private` streams in true chronological bookmark order, and ensures newer
/// bookmarks synced later automatically sort above previously stored ones.
#[derive(Default)]
pub struct PageOrderTracker {
    previous_max_id: Option<i64>,
}

impl PageOrderTracker {
    #[cfg(test)]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            previous_max_id: None,
        }
    }

    #[must_use]
    pub const fn with_previous_max_id(previous_max_id: Option<i64>) -> Self {
        Self { previous_max_id }
    }

    #[must_use]
    pub const fn previous_max_id(&self) -> Option<i64> {
        self.previous_max_id
    }

    /// Returns one strictly decreasing `bookmark_order` value per item on the page.
    pub fn assign_page(&mut self, item_count: usize, next_url: Option<&str>) -> Vec<i64> {
        let mut orders = Vec::with_capacity(item_count);
        if item_count == 0 {
            return orders;
        }

        if let Some(max_id) = extract_max_bookmark_id(next_url) {
            let base = max_id.saturating_mul(PAGE_STRIDE);
            for index in 0..item_count {
                let offset = i64::try_from(item_count.saturating_sub(index)).unwrap_or(0);
                orders.push(base.saturating_add(offset));
            }
            self.previous_max_id = Some(max_id);
            return orders;
        }

        let base = self
            .previous_max_id
            .map_or(SINGLE_PAGE_BASE, |prev| prev.saturating_mul(PAGE_STRIDE));
        for index in 0..item_count {
            let offset = i64::try_from(index.saturating_add(1)).unwrap_or(i64::MAX);
            orders.push(base.saturating_sub(offset));
        }
        orders
    }
}

#[cfg(test)]
mod tests {
    use super::{PageOrderTracker, extract_max_bookmark_id};

    #[test]
    fn extracts_max_bookmark_id_from_next_url() {
        assert_eq!(
            extract_max_bookmark_id(Some(
                "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1&restrict=public&max_bookmark_id=987654321"
            )),
            Some(987_654_321)
        );
        assert_eq!(extract_max_bookmark_id(None), None);
        assert_eq!(
            extract_max_bookmark_id(Some(
                "https://app-api.pixiv.net/v1/user/bookmarks/illust?user_id=1"
            )),
            None
        );
    }

    #[test]
    fn assigns_strictly_decreasing_orders_across_pages_and_interleaves_streams() {
        let mut public = PageOrderTracker::new();
        let page1 = public.assign_page(
            3,
            Some("https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=5000"),
        );
        let page2 = public.assign_page(
            2,
            Some("https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=3000"),
        );
        let page3 = public.assign_page(2, None);

        let all_public: Vec<i64> = page1.into_iter().chain(page2).chain(page3).collect();
        assert_eq!(all_public.len(), 7);
        for pair in all_public.windows(2) {
            assert!(pair.first() > pair.get(1));
        }

        // Private stream with bookmark_id 4000 falls strictly between public page1 (5000) and page2 (3000)
        let mut private = PageOrderTracker::new();
        let priv_page = private.assign_page(
            2,
            Some("https://app-api.pixiv.net/v1/user/bookmarks/illust?max_bookmark_id=4000"),
        );
        assert!(all_public.get(2) > priv_page.first());
        assert!(priv_page.get(1) > all_public.get(3));
    }

    #[test]
    fn single_page_stream_is_strictly_decreasing() {
        let mut tracker = PageOrderTracker::new();
        let orders = tracker.assign_page(4, None);
        assert_eq!(orders.len(), 4);
        for pair in orders.windows(2) {
            assert!(pair.first() > pair.get(1));
        }
    }
}
