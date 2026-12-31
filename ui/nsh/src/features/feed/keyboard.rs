mod find;
mod jump;
pub(super) use jump::Jump;

use super::*;
use app_core::search::Category;
use nsh_client::search::Query;
use ui_model::shortcuts::Shortcut;

fn search_query(mut query: Query, term: &str, tab: Option<&Value>) -> Option<Query> {
    if let Some(tab) = tab {
        let index = usize::try_from(tab.as_u64()?).ok()?;
        query = filters::with_tab(query, *filters::CATEGORIES.get(index)?);
    }
    query.term = term.to_owned();
    Some(query)
}

impl Browser {
    pub(super) fn listen_for_shortcuts(self) {
        self.shell.on_shortcut(move |key| {
            let detail_full =
                self.detail.is_open_untracked() && !self.shell.terminal_mini.get_untracked();
            let reading_in_detail = crate::terminal()
                && detail_full
                && self
                    .detail
                    .route
                    .with_untracked(|r| matches!(r.target(), Some(Target::Reading(_))));
            let reading_open =
                crate::terminal() && (self.reading.is_open_untracked() || reading_in_detail);
            if (detail_full && !reading_in_detail)
                || self.shell.terminal_modal_untracked()
                || self.gallery.visible()
                || self.shell.terminal_gallery.get_untracked()
                || self.search.get_untracked()
                || self.history.editing.get_untracked()
                || untracked(|| self.history.confirming() || lifecycle() == Lifecycle::Background)
            {
                return;
            }
            self.confirm.cancel();
            if reading_open {
                if self
                    .sheet
                    .get_untracked()
                    .is_some_and(|sheet| !Browser::is_page_sheet(Some(sheet)))
                {
                    return;
                }
                let Some(action) = nsh_client::preferences::keyboard::resolve_app(key) else {
                    return;
                };
                if let Some(index) = action.primary_index()
                    && let Some(item) = self
                        .chrome
                        .with_untracked(|nav| nav.primary.get(index).copied())
                {
                    self.shell.note_key_input();
                    self.reading.return_to_grid();
                    if reading_in_detail {
                        self.detail.return_to_grid();
                    }
                    self.select_rail(item);
                }
                return;
            }
            if key == "alt-right"
                && self.shell.family == UiFamily::LargeScreen
                && self.sheet.get_untracked().is_none()
            {
                self.shell.note_key_input();
                self.travel(true);
                return;
            }
            let action = match key {
                "secondary-k" => Some(Shortcut::OpenLink),
                "secondary-/" => Some(Shortcut::Help),
                _ => nsh_client::preferences::keyboard::resolve_app(key),
            };
            let Some(action) = action else {
                return;
            };
            if let Some(sheet) = self.sheet.get_untracked() {
                if sheet == Sheet::Shortcuts && action == Shortcut::Help {
                    self.sheet.set(None);
                }
                return;
            }
            if action == Shortcut::ToggleSidebar {
                if self.shell.policy_untracked().is_tablet() {
                    self.shell.sidebars.toggle_navigation(self.shell);
                }
                return;
            }
            self.shell.note_key_input();
            match action {
                Shortcut::Search => self.key("search"),
                Shortcut::OpenLink => self.search.set(true),
                Shortcut::Help => self.sheet.set(Some(Sheet::Shortcuts)),
                Shortcut::RefreshPage => self.select_tool(REFRESH_TOOL),
                Shortcut::PlayerSettings => self.sheet.set(Some(Sheet::Settings)),
                _ => {
                    if let Some(index) = action.primary_index()
                        && let Some(item) = self
                            .chrome
                            .with_untracked(|nav| nav.primary.get(index).copied())
                    {
                        self.select_rail(item);
                    }
                }
            }
        });
    }
}

impl Browser {
    pub(super) fn listen_terminal(self, can_back: Memo<bool>) {
        let search_request = Task::new();
        let hints = search::terminal::listen(self.shell);
        let previous_find = find::listen(self);
        jump::listen(self);
        on_host_event("giligili.terminalFocus", move |value| {
            if let Some(focused) = value.as_bool() {
                self.shell.terminal_focused.set(focused);
            }
        });
        let mini = self.shell.terminal_mini;
        effect(move || {
            self.detail.route.get();
            mini.set(false);
        });
        effect(move || {
            self.route.with(|_| ());
            self.sheet.get();
            self.search.get();
            self.detail.route.with(|_| ());
            self.reading.route.with(|_| ());
            self.shell.identity_epoch.get();
            self.history.confirming();
            self.detail.audio_queue_open.get();
            search_request.cancel();
            hints.cancel();
        });
        let appearance = computed(move || {
            self.shell
                .preferences
                .with(|p| (p.appearance, p.appearance.active_seed(p.visuals)))
        });
        let last_terminal_state: Stored<Option<Value>> = stored(None);
        effect(move || {
            let (theme, seed) = appearance.get();
            let detail = self.detail.is_open();
            let reading_open = self.reading.is_open();
            let live = self
                .detail
                .route
                .with(|r| matches!(r.target(), Some(Target::Live(_))));
            let panel = self.terminal_panel();
            let readonly_panel = self.shell.terminal_readonly_panel.get();
            let caps = self.shell.terminal_player_caps.get();
            let (scan_id, scan) = self.shell.terminal_scan.get();
            let route = self.route.get();
            let detail_full = detail && !mini.get();
            let browsing = !panel && !detail_full && !reading_open;
            let label = if panel {
                if readonly_panel { "统计" } else { "" }
            } else if detail_full {
                self.detail.route.with(|r| match r.target() {
                    Some(Target::Reading(source)) => source.label(),
                    Some(Target::Note(_)) => "笔记",
                    Some(Target::Course(_)) => "课程",
                    Some(Target::Live(_)) => "直播",
                    Some(Target::Creator(_)) => "UP 主空间",
                    Some(Target::Social(_)) => "动态",
                    _ => "视频",
                })
            } else if reading_open {
                self.reading.route.with(|r| match r.target() {
                    Some(Target::Reading(source)) => source.label(),
                    _ => "专栏",
                })
            } else {
                match &route {
                    Browse::Creator(_) => "UP 主空间",
                    Browse::Search(_) => "搜索",
                    _ => Tab::of(&route).map(Tab::label).unwrap_or_else(|| {
                        navigation::short_label(navigation::destination(&route, self.shell.family))
                    }),
                }
            };
            let count = if browsing { self.count.get() } else { 0 };
            let find = self.terminal_grid();
            let index = match self.focus.get() {
                Focus::Card(i) if i < count => i + 1,
                _ => 0,
            };
            let reading = (!detail_full && reading_open)
                || (detail_full
                    && self
                        .detail
                        .route
                        .with(|r| matches!(r.target(), Some(Target::Reading(_)))));
            let search_filters = browsing
                && matches!(
                    &route,
                    Browse::Search(q)
                        if matches!(
                            q.category,
                            Category::All | Category::User | Category::Article
                        )
                );
            let payload = serde_json::json!({
                "back": can_back.get(),
                "card": self.terminal_card().map(|card| {
                    let online = match &card.target {
                        Target::Online(link) => Some(link),
                        _ => None,
                    };
                    serde_json::json!({
                        "id": card.target.key(),
                        "creator": card.owner_id.is_some(),
                        "preview": online.is_some() && self.can_preview(),
                        "copy": self.shell.caps.clipboard && online.is_some(),
                        "later": online.and_then(|link| self.later.selection(self, &link.id))
                    })
                }),
                "detail": detail,
                "reading": reading,
                "live": live,
                "mini": mini.get(),
                "scan": scan && !panel && detail && !live && !mini.get(),
                "scan_id": scan_id,
                "panel": panel,
                "readonly_panel": readonly_panel,
                "drawer": caps.drawer,
                "can_theater": caps.can_theater,
                "can_sidebar": caps.can_sidebar,
                "tooltip": ui_nsh_widgets::controls::terminal_tooltip(),
                "preview_playing": self.preview_playing.get(),
                "search_filters": search_filters,
                "history_batch": browsing && self.history.editing.get(),
                "preview": matches!(self.sheet.get(), Some(Sheet::Preview(_))),
                "blocking": self.terminal_blocking(),
                "notice": self.banner.get().or_else(|| {
                    previous_find.with(|item| item.as_ref()?.notice(index, count))
                }),
                "gallery": self.shell.terminal_gallery.get(),
                "find": find,
                "jump": self.jump.get().map(|j|j.prefix()),
                "finding": find && previous_find.with(Option::is_some),
                "rail": self.chrome.with(|nav| nav.primary.iter().copied().map(Primary::label).collect::<Vec<_>>()),
                "label": label,
                "query": match &route {
                    Browse::Search(q) if browsing => q.term.as_str(),
                    _ => "",
                },
                "search_tabs": filters::CATEGORIES.map(|item| item.label(Category::label)),
                "search_tab": match &route {
                    Browse::Search(q) if browsing => filters::index(q),
                    _ => self.shell.preferences.with(|p| filters::index(&Query {
                        category: p.navigation.search_start,
                        ..Default::default()
                    })),
                },
                "theme": theme,
                "seed": seed,
                "count": count,
                "index": index
            });
            let changed = last_terminal_state.with(|last| {
                if last.as_ref() == Some(&payload) {
                    false
                } else {
                    *last = Some(payload.clone());
                    true
                }
            });
            if changed {
                host_post("giligili.terminalState", payload);
            }
        });
        on_host_event("giligili.terminal", move |request| {
            search_request.cancel();
            hints.cancel();
            if let Some(tab) = request.get("tab").and_then(Value::as_bool) {
                self.shell.terminal_tab.set(tab);
                return;
            }
            if request == "shutdown" {
                self.reading.depart();
                self.detail.depart();
                self.detail.close_audio();
                let client = self.shell.client.get();
                spawn(async move {
                    let done = client.write(|_| Ok(())).await.is_ok();
                    host_post("giligili.terminalClosed", Value::Bool(done));
                });
                return;
            }
            if !matches!(request.as_str(), Some("back" | "historyBack"))
                && untracked(|| self.terminal_blocking())
            {
                return;
            }
            if let Some(term) = request.get("settingsQuery").and_then(Value::as_str) {
                if term.chars().count() > 64 || term.chars().any(char::is_control) {
                    self.notify("设置搜索词无效");
                    return;
                }
                if self.sheet.get_untracked() != Some(Sheet::Settings) {
                    if untracked(|| self.terminal_panel()) || self.history.editing.get_untracked() {
                        self.notify("请先关闭当前面板");
                        return;
                    }
                    self.browse_while_playing();
                    self.select_rail(Primary::Settings);
                }
                self.settings_query.set(Some(term.trim().to_owned()));
                return;
            }
            if let Some(key) = request.get("jump").and_then(Value::as_str) {
                self.jump_key(key);
                return;
            }
            if let Some(action) = request.get("card").and_then(Value::as_str)
                && let Some(id) = request.get("id").and_then(Value::as_str)
            {
                self.terminal_card_action(action, id);
                return;
            }
            let full = request.get("fullSearch").and_then(Value::as_str);
            if let Some(term) = full.or_else(|| request.get("search").and_then(Value::as_str)) {
                let tab = request.get("tab");
                let initial = if full.is_some() || tab.is_some() {
                    self.initial_search()
                } else {
                    Query {
                        category: self
                            .shell
                            .preferences
                            .with_untracked(|p| p.navigation.search_start),
                        ..Default::default()
                    }
                };
                let Some(query) = search_query(initial, term, tab) else {
                    self.notify("搜索分类无效");
                    return;
                };
                if full.is_some() {
                    self.terminal_full_search(Some(query));
                    return;
                }
                search::submit(self.shell, search_request, query, move |result| {
                    use nsh_client::search::Destination;
                    match result {
                        Ok(Destination::Open(target)) => {
                            self.terminal_browse();
                            self.open(target);
                        }
                        Ok(Destination::Results(query)) => {
                            self.browse_while_playing();
                            self.go(Browse::Search(query));
                        }
                        Err(error) => self.notify(describe(&error)),
                    }
                });
                return;
            }
            if let Some(key) = request.as_str() {
                self.terminal_command(key);
            }
        });
    }

    fn terminal_blocking(self) -> bool {
        self.history.confirming() || self.detail.audio_queue_open.get()
    }

    fn terminal_panel(self) -> bool {
        self.panel_open()
            || self.shell.terminal_gallery.get()
            || self.shell.web.visible()
            || self.shell.terminal_modal()
    }

    fn terminal_grid(self) -> bool {
        self.count.get() > 0
            && !self.terminal_panel()
            && !self.reading.is_open()
            && (!self.detail.is_open() || self.shell.terminal_mini.get())
            && !self.history.editing.get()
            && !self.favorites.selecting.get()
            && !self.watch_later_batch.selecting.get()
            && !self.cloud_history.selecting.get()
            && !self.follows.selecting.get()
            && self.route.with(|route| {
                !matches!(route, Browse::Mine) && mine::space::account(route).is_none()
            })
    }

    fn terminal_card(self) -> Option<Rc<Card>> {
        let Focus::Card(index) = self.focus.get() else {
            return None;
        };
        if !self.terminal_grid() {
            return None;
        }
        self.revision.get();
        let card = self.rows.with(|rows| rows.items.get(index).cloned())?;
        if self
            .dismissed
            .with(|map| map.contains_key(&card.target.key()))
        {
            return None;
        }
        Some(card)
    }

    fn terminal_card_action(self, action: &str, id: &str) {
        let Some(card) = untracked(|| self.terminal_card()).filter(|card| card.target.key() == id)
        else {
            self.notify("当前位置已变化，请重新选择");
            return;
        };
        self.shell.note_key_input();
        match (action, &card.target) {
            ("author", _) if let Some(uid) = card.owner_id => {
                self.open(Target::Creator(uid.into()))
            }
            ("preview", Target::Online(_))
                if let Focus::Card(index) = self.focus.get_untracked() =>
            {
                self.open_preview(index);
            }
            ("copy", Target::Online(link)) if self.shell.caps.clipboard => {
                self.copy(link.to_url().into())
            }
            ("add" | "remove", Target::Online(link)) => {
                self.later
                    .toggle_selected(self, &link.id, action == "remove");
            }
            _ => {}
        }
    }

    fn terminal_full_search(self, query: Option<Query>) {
        if self.shell.terminal_modal_untracked() {
            return;
        }
        let reopen = self.search.get_untracked();
        self.browse_while_playing();
        self.search_initial.replace(query);
        if reopen {
            self.search_focus.update(|n| *n = n.wrapping_add(1));
        }
        self.search.set(true);
    }

    fn browse_while_playing(self) {
        if self.detail.route.with_untracked(|r| {
            matches!(
                r.target(),
                Some(
                    Target::Online(_)
                        | Target::Comment(..)
                        | Target::Offline(_)
                        | Target::Series(_)
                        | Target::TimedSeries(..)
                        | Target::Live(_)
                )
            )
        }) && !self.shell.terminal_modal_untracked()
        {
            self.shell.terminal_mini.set(true);
        }
        self.terminal_browse();
    }

    fn terminal_browse(self) {
        self.shell.note_key_input();
        self.gallery.key("back");
        self.sheet.set(None);
        self.search.set(false);
        if self.reading.is_open_untracked() {
            self.reading.return_to_grid();
        }
        if self.detail.is_open_untracked() && !self.shell.terminal_mini.get_untracked() {
            self.detail.return_to_grid();
        }
    }

    fn terminal_command(self, command: &str) {
        let shell = self.shell;
        match command {
            "jump" => self.jump_key("start"),
            "searchFilters" if !untracked(|| self.covered()) => {
                if let Browse::Search(query) = self.route.get_untracked()
                    && matches!(
                        query.category,
                        Category::All | Category::User | Category::Article
                    )
                {
                    self.shell.note_key_input();
                    self.focus.set(Focus::Filter(filters::CATEGORIES.len()));
                }
            }
            "mini" if self.detail.is_open_untracked() => {
                if shell.terminal_mini.get_untracked() {
                    if !untracked(|| self.terminal_blocking()) {
                        if self.sheet.get_untracked().is_some() {
                            self.sheet.set(None);
                        }
                        if self.search.get_untracked() {
                            self.search.set(false);
                        }
                        shell.terminal_mini.set(false);
                    }
                } else if !untracked(|| self.terminal_panel()) {
                    shell.terminal_mini.set(true);
                }
            }
            "fullSearch" => self.terminal_full_search(None),
            "historyBack"
                if self.detail.is_open_untracked()
                    && !shell.terminal_mini.get_untracked()
                    && !untracked(|| self.terminal_panel())
                    && self.detail.route.with_untracked(|r| {
                        !matches!(r.target(), Some(Target::Live(_) | Target::Reading(_)))
                    }) =>
            {
                self.detail.back_video();
            }
            "back" | "historyBack" => {
                if !kit::back::dispatch()
                    && shell.terminal_mini.get_untracked()
                    && !self.history.editing.get_untracked()
                    && !untracked(|| self.terminal_panel())
                {
                    shell.terminal_mini.set(false);
                }
            }
            "forward"
                if !untracked(|| self.covered())
                    || (self.detail.is_open_untracked()
                        && !shell.terminal_mini.get_untracked()
                        && !untracked(|| self.terminal_panel())) =>
            {
                self.travel(true);
            }
            "first" | "last" | "halfUp" | "halfDown" if !untracked(|| self.covered()) => {
                let count = self.count.get_untracked();
                if count == 0 {
                    return;
                }
                let grid = self.geometry.get_untracked();
                let current = match self.focus.get_untracked() {
                    Focus::Card(index) => {
                        if matches!(command, "halfUp" | "halfDown")
                            && self.pending_reveal.get().is_none()
                            && let Some((first, last)) = self.visible.get()
                        {
                            let last = last.min(count - 1);
                            if first <= last && !(first..=last).contains(&index) {
                                clamp_card_to_visible(index, first, last, grid.columns)
                            } else {
                                index
                            }
                        } else {
                            index
                        }
                    }
                    _ => 0,
                };
                if command == "last"
                    && matches!(self.focus.get_untracked(), Focus::Card(i) if i + 1 == count)
                {
                    self.suppress_auto_more.replace(false);
                    shell.note_key_input();
                    self.fetch(Load::More);
                    return;
                }
                let rows = shell.policy_untracked().content_height() / grid.estimated.max(1.);
                let step = (rows * 0.5).round().max(1.) as usize * grid.columns;
                let (index, position) = match command {
                    "first" => {
                        self.suppress_auto_more.replace(false);
                        (0, 0.)
                    }
                    "last" => {
                        self.suppress_auto_more.replace(true);
                        (count - 1, 1.)
                    }
                    "halfUp" => (current.saturating_sub(step), 0.4),
                    _ => {
                        self.suppress_auto_more.replace(false);
                        ((current + step).min(count - 1), 0.4)
                    }
                };
                shell.note_key_input();
                self.focus.set(Focus::Card(index));
                self.scroll_to_card(index, position, 0.);
                if command == "halfDown"
                    && index + grid.columns * 2 >= count
                    && self.load.with_untracked(|l| l.error().is_none())
                {
                    self.fetch(Load::More);
                }
            }
            "refresh" if !self.history.editing.get_untracked() && !untracked(|| self.covered()) => {
                self.select_tool(REFRESH_TOOL)
            }
            "previousTab" | "nextTab" if !untracked(|| self.covered()) => {
                self.swipe(
                    if command == "nextTab" {
                        Swipe::Next
                    } else {
                        Swipe::Previous
                    },
                    0.,
                );
            }
            other => {
                if shell.terminal_modal_untracked() {
                    return;
                }
                let home = match other {
                    "home" => Some(Home::Recommended),
                    "popular" => Some(Home::Popular),
                    "ranking" => Some(Home::Ranking),
                    "weekly" => Some(Home::Weekly),
                    "classics" => Some(Home::Classics),
                    _ => None,
                };
                if let Some(home) = home {
                    self.browse_while_playing();
                    self.home(Tab::Feed(home));
                    return;
                }
                let destination = match other {
                    "start" => Primary::Home,
                    "social" => Primary::Social,
                    "live" => Primary::Live,
                    "anime" => Primary::Anime,
                    "film" => Primary::Film,
                    "messages" => Primary::Notifications,
                    "settings" => Primary::Settings,
                    "account" => Primary::Account,
                    "mine" => Primary::Mine,
                    "history" => Primary::History,
                    "later" => Primary::WatchLater,
                    "favorites" => Primary::Favorites,
                    "downloads" => Primary::Downloads,
                    _ => return,
                };
                self.browse_while_playing();
                self.select_rail(destination);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::search::{ContentSort, VideoDuration};
    use serde_json::json;

    #[test]
    fn search_tabs_round_trip_through_the_result_categories() -> Result<(), &'static str> {
        let labels = filters::CATEGORIES.map(|item| item.label(Category::label));
        assert_eq!(
            labels,
            ["综合", "视频", "番剧", "影视", "直播", "用户", "专栏"]
        );
        for (i, label) in labels.into_iter().enumerate() {
            let query = search_query(Query::default(), "Rust", Some(&json!(i))).ok_or(label)?;
            assert_eq!(filters::index(&query), i);
            if i == 1 {
                assert_eq!(query.category, Category::All);
                assert_eq!(query.filters.order, Some(ContentSort::Views));
            } else {
                assert_eq!(query.category.label(), label);
                assert!(!query.filtered());
            }
        }
        Ok(())
    }

    #[test]
    fn new_terms_keep_filters_on_the_same_tab_and_reset_them_when_switching() {
        let mut prior = Query::default();
        prior.filters.duration = Some(VideoDuration::UnderTenMinutes);
        prior.filters.order = Some(ContentSort::Published);
        prior.published(Some(7));
        prior.term = "旧词".to_owned();
        let mut expected = prior.clone();
        expected.term = "新词".to_owned();
        assert_eq!(
            search_query(prior.clone(), "新词", Some(&json!(1))),
            Some(expected)
        );
        for (tab, target) in [(0, Category::All), (4, Category::Live)] {
            let expected = Query {
                term: "新词".to_owned(),
                category: target,
                ..Default::default()
            };
            assert_eq!(
                search_query(prior.clone(), "新词", Some(&json!(tab))),
                Some(expected)
            );
        }
    }

    #[test]
    fn absent_tab_preserves_the_input_but_invalid_overrides_are_rejected() {
        let term = "https://www.bilibili.com/video/BV1a54y1o7yK";
        let initial = Query::default().category(Category::Article);
        let mut expected = initial.clone();
        expected.term = term.to_owned();
        assert_eq!(search_query(initial.clone(), term, None), Some(expected));
        for invalid in [
            json!(-1),
            json!(7),
            json!(1.5),
            json!("1"),
            Value::Null,
            json!(u64::MAX),
        ] {
            assert_eq!(search_query(initial.clone(), term, Some(&invalid)), None);
        }
    }
}
