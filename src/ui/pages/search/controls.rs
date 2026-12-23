//! Search filter dropdowns and custom date input event handlers.
use gpui_kit::component::{
    IndexPath,
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectState},
};
use gpui_kit::{AppContext as _, Context, Entity, Subscription, Window};

use crate::pixiv::{
    PopularityTag, SearchAgeRating, SearchDateRange, SearchSort, SearchTarget, SearchWorkType,
};
use crate::ui::WorkspaceView;

/// Interactive GPUI form controls bound to the Search Illustrations filter bar.
pub struct SearchControls {
    pub target_select: Entity<SelectState<Vec<&'static str>>>,
    pub work_type_select: Entity<SelectState<Vec<&'static str>>>,
    pub date_range_select: Entity<SelectState<Vec<&'static str>>>,
    pub rating_select: Entity<SelectState<Vec<&'static str>>>,
    pub popularity_select: Entity<SelectState<Vec<&'static str>>>,
    pub sort_select: Entity<SelectState<Vec<&'static str>>>,
    pub custom_start_input: Entity<InputState>,
    pub custom_end_input: Entity<InputState>,
}

impl SearchControls {
    pub fn new(window: &mut Window, cx: &mut Context<WorkspaceView>) -> (Self, Vec<Subscription>) {
        let mk_select =
            |labels: Vec<&'static str>, window: &mut Window, cx: &mut Context<WorkspaceView>| {
                cx.new(|cx| SelectState::new(labels, Some(IndexPath::default()), window, cx))
            };

        let target_select = mk_select(
            SearchTarget::ALL.iter().map(|v| v.label()).collect(),
            window,
            cx,
        );
        let work_type_select = mk_select(
            SearchWorkType::ALL.iter().map(|v| v.label()).collect(),
            window,
            cx,
        );
        let date_range_select = mk_select(
            SearchDateRange::ALL.iter().map(|v| v.label()).collect(),
            window,
            cx,
        );
        let rating_select = mk_select(
            SearchAgeRating::ALL.iter().map(|v| v.label()).collect(),
            window,
            cx,
        );
        let popularity_select = mk_select(
            PopularityTag::ALL.iter().map(|v| v.label()).collect(),
            window,
            cx,
        );
        let sort_select = mk_select(
            SearchSort::ALL.iter().map(|v| v.label()).collect(),
            window,
            cx,
        );

        let custom_start_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Start YYYY-MM-DD"));
        let custom_end_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("End YYYY-MM-DD"));

        let subs = vec![
            cx.subscribe_in(
                &target_select,
                window,
                WorkspaceView::on_search_target_select,
            ),
            cx.subscribe_in(
                &work_type_select,
                window,
                WorkspaceView::on_search_work_type_select,
            ),
            cx.subscribe_in(
                &date_range_select,
                window,
                WorkspaceView::on_search_date_range_select,
            ),
            cx.subscribe_in(
                &rating_select,
                window,
                WorkspaceView::on_search_rating_select,
            ),
            cx.subscribe_in(
                &popularity_select,
                window,
                WorkspaceView::on_search_popularity_select,
            ),
            cx.subscribe_in(&sort_select, window, WorkspaceView::on_search_sort_select),
            cx.subscribe_in(
                &custom_start_input,
                window,
                WorkspaceView::on_search_custom_date_input,
            ),
            cx.subscribe_in(
                &custom_end_input,
                window,
                WorkspaceView::on_search_custom_date_input,
            ),
        ];

        (
            Self {
                target_select,
                work_type_select,
                date_range_select,
                rating_select,
                popularity_select,
                sort_select,
                custom_start_input,
                custom_end_input,
            },
            subs,
        )
    }
}

impl WorkspaceView {
    fn on_search_target_select(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&target) = SearchTarget::ALL.iter().find(|v| v.label() == *label)
            && self.search.query.target != target
        {
            self.search.query.target = target;
            self.run_search_illusts(false, cx);
        }
    }

    fn on_search_work_type_select(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&work_type) = SearchWorkType::ALL.iter().find(|v| v.label() == *label)
            && self.search.query.work_type != work_type
        {
            self.search.query.work_type = work_type;
            self.search.recompute_visible_illusts();
            cx.notify();
        }
    }

    fn on_search_date_range_select(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&range) = SearchDateRange::ALL.iter().find(|v| v.label() == *label)
            && self.search.query.date_range != range
        {
            self.search.query.date_range = range;
            if range == SearchDateRange::Custom {
                cx.notify();
            } else {
                self.run_search_illusts(false, cx);
            }
        }
    }

    fn on_search_rating_select(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&rating) = SearchAgeRating::ALL.iter().find(|v| v.label() == *label)
            && self.search.query.rating != rating
        {
            let needs_refetch =
                rating == SearchAgeRating::R18 || self.search.query.rating == SearchAgeRating::R18;
            self.search.query.rating = rating;
            if needs_refetch {
                self.run_search_illusts(false, cx);
            } else {
                self.search.recompute_visible_illusts();
                cx.notify();
            }
        }
    }

    fn on_search_popularity_select(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&pop) = PopularityTag::ALL.iter().find(|v| v.label() == *label)
            && self.search.query.popularity != pop
        {
            self.search.query.popularity = pop;
            self.run_search_illusts(false, cx);
        }
    }

    fn on_search_sort_select(
        &mut self,
        _select: &Entity<SelectState<Vec<&'static str>>>,
        event: &SelectEvent<Vec<&'static str>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else {
            return;
        };
        if let Some(&sort) = SearchSort::ALL.iter().find(|v| v.label() == *label)
            && self.search.query.sort != sort
        {
            self.search.query.sort = sort;
            self.run_search_illusts(false, cx);
        }
    }

    fn on_search_custom_date_input(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.query.custom_start = self
            .search_controls
            .custom_start_input
            .read(cx)
            .value()
            .to_string();
        self.search.query.custom_end = self
            .search_controls
            .custom_end_input
            .read(cx)
            .value()
            .to_string();
        if matches!(event, InputEvent::PressEnter { .. }) {
            self.run_search_illusts(false, cx);
        }
    }
}
