use super::*;
use crate::kit::{
    navigation::{RailBadge, RailItem, RailPlacement, Reselect, destinations},
    tabs::{ScrollableTabs, TabItem},
};
use nsh_client::preferences::navigation::Navigation;
use ui_model::navigation::NavigationLayout;

#[derive(Clone, Copy)]
enum RailOwner {
    Browse,
    Detail,
    Page(PageRail),
}

#[derive(Clone, Copy)]
pub(in crate::features) struct PageRail {
    browser: Option<Stored<Browser>>,
    active: Primary,
    focus: Signal<Option<Primary>>,
    busy: Memo<bool>,
}

impl PageRail {
    pub(in crate::features) fn new(
        browser: Option<Browser>,
        active: Primary,
        busy: impl Fn() -> bool + 'static,
    ) -> Self {
        let focus = signal(None);
        if let Some(b) = browser.filter(|b| b.shell.family == UiFamily::LargeScreen) {
            effect(move || {
                if !b.shell.keys.get() {
                    focus.set(None);
                }
            });
        }
        Self {
            browser: browser.map(stored),
            active,
            focus,
            busy: computed(busy),
        }
    }

    pub(in crate::features) fn has_browser(self) -> bool {
        self.browser.is_some()
    }

    fn rail_browser(self) -> Option<Browser> {
        self.browser
            .map(|browser| browser.get())
            .filter(|b| b.shell.family == UiFamily::LargeScreen)
    }

    pub(in crate::features) fn open_history(self) {
        let Some(browser) = self.browser else { return };
        let browser = browser.get();
        browser.sheet.set(None);
        browser.go(Browse::History(String::new()));
    }

    pub(in crate::features) fn open_space(
        self,
        uid: std::num::NonZeroU64,
        section: nsh_client::creator::Section,
    ) {
        use nsh_client::creator::{Query, Shelf};
        let Some(browser) = self.browser else { return };
        let browser = browser.get();
        browser.sheet.set(None);
        let route = Browse::Creator(Query::mine(uid, Shelf::Account(section)));
        if browser.shell.family == UiFamily::Phone {
            browser.open_grid(route, None);
        } else {
            browser.go(route);
        }
    }

    pub(in crate::features) fn content_width(self, ctx: UiContext) -> f32 {
        ctx.content_width()
            - if self.rail_browser().is_some() {
                ctx.rail_width()
            } else {
                0.
            }
    }

    pub(in crate::features) fn body(
        self,
        ctx: Memo<UiContext>,
        content: View,
        covered: impl Fn() -> bool + Copy + 'static,
    ) -> View {
        let Some(b) = self.rail_browser() else {
            return content.pl(move || px(ctx.get().overscan_padding().left));
        };
        crate::kit::navigation::workspace_body(
            b.workspace_rail(RailOwner::Page(self), covered),
            content,
        )
    }

    pub(in crate::features) fn focused(self) -> bool {
        self.focus.get().is_some()
    }

    pub(in crate::features) fn key(self, key: &str, at_back: bool) -> bool {
        let Some(b) = self.rail_browser() else {
            return false;
        };
        if crate::terminal()
            && let Some(index) = nsh_client::preferences::keyboard::resolve_app(key)
                .and_then(|action| action.primary_index())
        {
            if let Some(item) = b
                .chrome
                .with_untracked(|nav| nav.primary.get(index).copied())
            {
                self.select(item);
            }
            return true;
        }
        let key = if key == "left" && at_back && !self.focused() {
            "rail"
        } else {
            key
        };
        b.rail_key(key, self.focus, self.active, |item| self.select(item))
    }

    pub(in crate::features) fn select(self, item: Primary) {
        let Some(b) = self.rail_browser() else {
            return;
        };
        if self.busy.get_untracked() {
            return;
        }
        self.focus.set(None);
        if matches!(self.active, Primary::Settings | Primary::Notifications) && item == self.active
        {
            return;
        }
        if self.active == Primary::Search {
            b.search.set(false);
            dismiss_keyboard();
            b.select_rail(item);
            return;
        }
        b.sheet.set(None);
        if b.route.with_untracked(|r| destination(r, b.shell.family)) != item {
            b.select_rail(item);
        } else {
            b.focus.set(Focus::Rail(item));
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Chrome {
    pub(super) start: Home,
    pub(super) home: Home,
    pub(super) layout: NavigationLayout,
    pub(super) primary: Vec<Primary>,
    pub(super) tabs: Vec<Tab>,
}

impl Chrome {
    pub(super) fn new(
        prefs: &Navigation,
        experience: crate::policy::Experience,
        supported: impl Fn(Primary) -> bool,
    ) -> Self {
        use crate::policy::Experience;
        let (tabs, primary) = match experience {
            Experience::Tablet => (
                prefs.tabs().map(Tab::Feed).collect(),
                prefs
                    .primary()
                    .filter(|&item| {
                        !matches!(
                            item,
                            Primary::Account
                                | Primary::Downloads
                                | Primary::History
                                | Primary::Settings
                        ) && supported(item)
                    })
                    .chain([Primary::Notifications, Primary::Settings, Primary::Mine])
                    .collect(),
            ),
            Experience::Tv => (
                Navigation::TABS.into_iter().map(Tab::Feed).collect(),
                [
                    Primary::Home,
                    Primary::Social,
                    Primary::Live,
                    Primary::Anime,
                    Primary::Film,
                ]
                .into_iter()
                .filter(|&item| supported(item))
                .chain([Primary::Settings, Primary::Mine])
                .collect(),
            ),
            Experience::Phone => (PHONE_TABS.to_vec(), prefs.phone_primary(&supported)),
        };
        let desktop = experience != Experience::Phone;
        let start = if !desktop && CHARTS.contains(&prefs.home_start) {
            Home::Popular
        } else {
            prefs.home_start
        };
        let home = match experience {
            Experience::Tablet => prefs.home_tab(),
            Experience::Tv => {
                if Navigation::TABS.contains(&start) {
                    start
                } else {
                    Home::Recommended
                }
            }
            Experience::Phone => start,
        };
        Self {
            start,
            home,
            layout: prefs.layout,
            primary,
            tabs,
        }
    }

    pub(super) fn uses_bottom(&self, ctx: crate::policy::UiContext) -> bool {
        ctx.uses_bottom_nav()
    }

    #[cfg(test)]
    pub(super) fn uses_rail(&self, ctx: crate::policy::UiContext) -> bool {
        ctx.uses_side_rail()
    }

    /// Group side-rail destinations into Primary Browse (top) and System Utilities
    /// (bottom), preserving user order within each group.
    pub(super) fn side_rail_groups(&self) -> (Vec<Primary>, Vec<Primary>) {
        let mut split = self.primary.len();
        while split > 0
            && matches!(
                self.primary[split - 1],
                Primary::Downloads | Primary::Notifications | Primary::Settings | Primary::Mine
            )
        {
            split -= 1;
        }
        let (browse, utility) = self.primary.split_at(split);
        (browse.to_vec(), utility.to_vec())
    }

    pub(super) fn focus(&self, ctx: crate::policy::UiContext, item: Primary) -> Focus {
        if item == Primary::Search && !self.primary.contains(&item) {
            return Focus::Tool(SEARCH_TOOL);
        }
        let item = self.resolve_primary(ctx, item);
        Focus::Rail(if self.primary.contains(&item) {
            item
        } else {
            Primary::Home
        })
    }

    pub(super) fn resolve_primary(&self, ctx: crate::policy::UiContext, item: Primary) -> Primary {
        match item {
            Primary::History | Primary::WatchLater | Primary::Favorites => {
                if ctx.family() == UiFamily::Phone && self.primary.contains(&item) {
                    item
                } else {
                    Primary::Mine
                }
            }
            Primary::Live if ctx.family() == UiFamily::Phone => Primary::Home,
            _ => item,
        }
    }

    pub(super) fn phone_active(&self, route: &Browse, entered_from_mine: bool) -> Option<Primary> {
        let dest = destination(route, UiFamily::Phone);
        match dest {
            Primary::History | Primary::WatchLater | Primary::Favorites => {
                if !entered_from_mine && self.primary.contains(&dest) {
                    Some(dest)
                } else {
                    Some(Primary::Mine)
                }
            }
            Primary::Live => Some(Primary::Home),
            _ => self.primary.contains(&dest).then_some(dest),
        }
    }

    pub(super) fn adjacent(&self, current: Focus, forward: bool) -> Focus {
        let Some(index) = self
            .primary
            .iter()
            .position(|&item| Focus::Rail(item) == current)
        else {
            return self
                .primary
                .first()
                .copied()
                .map_or(Focus::Rail(Primary::Home), Focus::Rail);
        };
        let next = if forward {
            (index + 1).min(self.primary.len().saturating_sub(1))
        } else {
            index.saturating_sub(1)
        };
        self.primary.get(next).copied().map_or(current, Focus::Rail)
    }

    pub(super) fn primary_tab(&self, tab: Tab) -> Tab {
        if self.tabs.contains(&Tab::Live) {
            tab.primary()
        } else {
            tab
        }
    }

    fn visible(&self, route: &Browse) -> bool {
        if !self.tabs.contains(&Tab::Live)
            && let Some(item) = route.tab().and_then(Primary::channel)
        {
            return self.primary.contains(&item);
        }
        route
            .tab()
            .map(Tab::Feed)
            .is_none_or(|tab| self.tabs.contains(&self.primary_tab(tab)))
    }
}

pub(super) fn tool(tab: Tab) -> usize {
    match tab {
        Tab::Feed(home) => home as usize,
        Tab::Live => LIVE_TOOL,
    }
}

fn primary(ctx: UiContext, item: Primary) -> Primary {
    match item {
        Primary::History | Primary::WatchLater | Primary::Favorites => Primary::Mine,
        Primary::Live if ctx.family() == UiFamily::Phone => Primary::Home,
        _ => item,
    }
}

pub(super) fn destination(route: &Browse, family: UiFamily) -> Primary {
    if family == UiFamily::LargeScreen
        && let Some(item) = route.tab().and_then(Primary::channel)
    {
        return item;
    }
    match route {
        Browse::Mine => Primary::Mine,
        Browse::Creator(q) if q.mine => Primary::Mine,
        Browse::Home(_) | Browse::Channel(_) => Primary::Home,
        Browse::Search(_) | Browse::Creator(_) => Primary::Search,
        Browse::History(_) => Primary::History,
        Browse::Library(q, _) if q.favorites() => Primary::Favorites,
        Browse::Library(nsh_client::library::Query::WatchLater { .. }, _) => Primary::WatchLater,
        Browse::Library(..) => Primary::History,
        Browse::Live(..) => Primary::Live,
        Browse::Social(_) => Primary::Social,
    }
}

pub(super) fn short_label(item: Primary) -> &'static str {
    match item {
        Primary::Home => "首页",
        Primary::Search => "搜索",
        Primary::History => "历史",
        Primary::WatchLater => "稍后再看",
        Primary::Favorites => "收藏",
        Primary::Live => "直播",
        Primary::Anime => "番剧",
        Primary::Film => "影视",
        Primary::Social => "动态",
        Primary::Mine => "我的",
        Primary::Downloads => "离线",
        Primary::Account => "账号",
        Primary::Notifications => "消息",
        Primary::Settings => "设置",
    }
}

pub(super) fn rail_icon(item: Primary) -> (&'static str, &'static str) {
    match item {
        Primary::Home => (HOME, "rail-home"),
        Primary::Search => (SEARCH, "rail-search"),
        Primary::History => (HISTORY, "rail-history"),
        Primary::WatchLater => (WATCH_LATER, "rail-watch-later"),
        Primary::Favorites => (STAR, "rail-favorites"),
        Primary::Live => (BROADCAST, "rail-live"),
        Primary::Anime => (ANIME, "rail-anime"),
        Primary::Film => (FILM, "rail-film"),
        Primary::Social => (ACTIVITY, "rail-social"),
        Primary::Mine => (PROFILE, "nav-mine"),
        Primary::Downloads => (DOWNLOAD, "rail-downloads"),
        Primary::Account => (PROFILE, "rail-account"),
        Primary::Notifications => (BELL, "rail-notifications"),
        Primary::Settings => (SETTINGS, "rail-settings"),
    }
}

fn double_tap<T: Copy + Eq + 'static>() -> impl Fn(T) -> bool + Copy {
    use nsh_core::time::{Instant, now};
    use std::time::Duration;
    let last = stored(None::<(T, Instant)>);
    move |item| {
        let now = now();
        if last.get().is_some_and(|(previous, at)| {
            previous == item && now.duration_since(at) <= Duration::from_millis(350)
        }) {
            last.replace(None);
            true
        } else {
            last.replace(Some((item, now)));
            false
        }
    }
}

impl Browser {
    pub(super) fn step_focus(self, current: Focus, next: Focus) {
        if matches!(next, Focus::Rail(_)) && !matches!(current, Focus::Rail(_)) {
            self.rail_origin.replace(current);
        }
        self.focus.set(next);
    }

    pub(super) fn dismiss_tv_rail(self) -> bool {
        if !self.shell.tv || !matches!(self.focus.get_untracked(), Focus::Rail(_)) {
            return false;
        }
        let target = match self.rail_origin.get() {
            Focus::Card(i) => Focus::Card(i.min(self.count.get_untracked().saturating_sub(1))),
            Focus::Continue(i) => self
                .continue_watching
                .resolve_focus(i)
                .unwrap_or_else(|| self.top_focus()),
            other => other,
        };
        self.focus.set(target);
        true
    }

    pub(super) fn grid_top(self) {
        if self.away.get_untracked() || self.shell.tv {
            self.focus.set(self.top_focus());
            self.anchor.replace(0);
            self.list
                .scroll_to_offset(px(0.), !reduce_motion() && !crate::terminal());
        }
    }

    pub(super) fn grid_tab_press(
        self,
        selected: impl Fn() -> usize + Copy + 'static,
        activate: impl Fn(usize) + Copy + 'static,
    ) -> impl Fn(usize) + Copy {
        let double = double_tap();
        move |index| {
            self.shell.note_touch_input();
            if self.shell.policy_untracked().is_tablet() && selected() == index {
                if crate::terminal() {
                    if self.away.get_untracked() {
                        self.grid_top();
                    } else if !self.load.with_untracked(FeedLoad::is_loading) {
                        self.select_tool(REFRESH_TOOL);
                    }
                } else if double(index) {
                    self.grid_top();
                }
            } else {
                activate(index);
            }
        }
    }

    fn rail_action(self, item: Primary) -> Reselect {
        let current = self.route.with(|route| {
            destination(route, self.shell.family) == item
                && (matches!(route, Browse::Mine)
                    || matches!(
                        route,
                        Browse::Home(_) | Browse::Channel(_) | Browse::Live(..)
                    )
                    || social::timeline(route))
        });
        if !current {
            Reselect::Open
        } else if self.away.get() {
            Reselect::Top
        } else if self.load.with(FeedLoad::is_loading) {
            Reselect::Loading
        } else {
            Reselect::Refresh
        }
    }

    pub(super) fn phone_library_root(self) -> bool {
        if self.shell.family != UiFamily::Phone || self.entered_from_mine.get() {
            return false;
        }
        let dest = self.route.with(|r| destination(r, UiFamily::Phone));
        matches!(
            dest,
            Primary::WatchLater | Primary::Favorites | Primary::History
        ) && self.chrome.with(|nav| nav.primary.contains(&dest))
    }

    pub(super) fn phone_library_root_untracked(self) -> bool {
        if self.shell.family != UiFamily::Phone || self.entered_from_mine.get_untracked() {
            return false;
        }
        let dest = self
            .route
            .with_untracked(|r| destination(r, UiFamily::Phone));
        matches!(
            dest,
            Primary::WatchLater | Primary::Favorites | Primary::History
        ) && self
            .chrome
            .with_untracked(|nav| nav.primary.contains(&dest))
    }

    pub(super) fn reconcile_navigation(self, nav: &Chrome) {
        if self.shell.family == UiFamily::Phone {
            if self.phone_downloads.get_untracked() && !nav.primary.contains(&Primary::Downloads) {
                self.phone_downloads.set(false);
            }
            let current = self
                .route
                .with_untracked(|r| destination(r, UiFamily::Phone));
            if matches!(
                current,
                Primary::WatchLater | Primary::Favorites | Primary::History
            ) && !self.entered_from_mine.get_untracked()
                && !nav.primary.contains(&current)
            {
                self.entered_from_mine.set(true);
            }
        }
        if !self.route.with_untracked(|r| nav.visible(r)) {
            self.home(Tab::Feed(nav.home));
        }
        self.tabs.with(|tabs| {
            tabs.retain(|r| nav.visible(r));
            if !nav
                .tabs
                .contains(&nav.primary_tab(Tab::Feed(tabs.last_feed)))
            {
                tabs.last_feed = nav.home;
            }
            if !nav.tabs.contains(&nav.primary_tab(tabs.active)) {
                tabs.active = Tab::Feed(nav.home);
            }
        });
        for pages in [self.previous, self.forward] {
            pages.with(|stack| stack.retain(|origin| nav.visible(&origin.grid.route)));
        }
        match self.focus.get_untracked() {
            Focus::Rail(item) if !nav.primary.contains(&item) => {
                self.focus.set(Focus::Rail(Primary::Home))
            }
            Focus::Tool(id) if id < SEARCH_TOOL && !nav.tabs.iter().any(|&t| tool(t) == id) => {
                let tab = self
                    .route
                    .with_untracked(Tab::of)
                    .unwrap_or(Tab::Feed(nav.home));
                self.focus.set(Focus::Tool(tool(tab)));
            }
            _ => {}
        }
    }

    pub(super) fn select_rail(self, item: Primary) {
        if self.shell.tv {
            if item == Primary::Mine && self.route.get_untracked() == Browse::Mine {
                return self.select_mine_section(0);
            }
            if self.rail_action(item) != Reselect::Open {
                return self.grid_top();
            }
        }
        if self.shell.family == UiFamily::Phone {
            self.entered_from_mine.set(false);
            if item != Primary::Downloads {
                self.phone_downloads.set(false);
            }
        }
        match item {
            Primary::Mine if self.shell.policy_untracked().is_tablet() => self.enter_mine(),
            Primary::Mine => self.go(Browse::Mine),
            Primary::Home if self.shell.family == UiFamily::Phone => {
                self.home(self.tabs.with(|tabs| tabs.active))
            }
            Primary::Home | Primary::Anime | Primary::Film => {
                let current = self.route.get_untracked();
                let route = if destination(&current, self.shell.family) == item {
                    current
                } else {
                    let home = self.chrome.with_untracked(|c| c.home);
                    let fixed = if self.shell.policy_untracked().is_tablet() {
                        item.section().and_then(|tab| {
                            self.shell
                                .preferences
                                .with_untracked(|p| channels::start(tab, &p.navigation))
                        })
                    } else {
                        None
                    };
                    fixed.unwrap_or_else(|| self.tabs.with(|tabs| tabs.restore_section(item, home)))
                };
                self.go(route)
            }
            Primary::Search if self.shell.family == UiFamily::Phone => {
                if self.search.get_untracked() {
                    self.search_focus.update(|n| *n = n.wrapping_add(1));
                } else if self
                    .route
                    .with_untracked(|r| matches!(r, Browse::Search(_)))
                {
                    self.search.set(true);
                } else if let Some(saved) = self.tabs.with(|tabs| tabs.last_search.clone()) {
                    self.go(saved);
                } else {
                    self.search.set(true);
                }
            }
            Primary::Search => self.search.set(true),
            Primary::WatchLater => {
                let route = self
                    .tabs
                    .with(|tabs| tabs.last_watch_later.clone())
                    .unwrap_or_else(|| library::section(1));
                self.go(route);
            }
            Primary::Favorites => {
                let route = self
                    .tabs
                    .with(|tabs| tabs.last_favorites.clone())
                    .unwrap_or_else(|| library::section(2));
                self.go(route);
            }
            Primary::History if self.shell.family == UiFamily::Phone => {
                let route = self
                    .tabs
                    .with(|tabs| tabs.last_history.clone())
                    .unwrap_or_else(|| Self::initial_history(self.shell));
                self.go(route);
            }
            Primary::History => self.history_page(),
            Primary::Live if self.shell.family == UiFamily::LargeScreen => {
                if !matches!(self.route.get_untracked(), Browse::Live(..)) {
                    let tablet = self.shell.policy_untracked().is_tablet();
                    let tab = tablet
                        .then(|| {
                            self.shell
                                .preferences
                                .with_untracked(|p| p.navigation.live_start)
                        })
                        .flatten()
                        .or_else(|| {
                            self.previous.with(|stack| {
                                stack.iter().find_map(|page| match page.grid.route {
                                    Browse::Live(section, _) => Some(section.tab()),
                                    _ => None,
                                })
                            })
                        })
                        .unwrap_or(if tablet {
                            ui_model::navigation::LiveTab::default()
                        } else {
                            ui_model::navigation::LiveTab::Hot
                        });
                    self.go(channels::live_route(self, tab));
                }
            }
            Primary::Live => self.go(Browse::Live(nsh_client::live::Browse::Hot, "热门".into())),
            Primary::Social => self.social_page(),
            Primary::Downloads
                if self.shell.caps.offline && self.shell.family == UiFamily::Phone =>
            {
                self.search.set(false);
                dismiss_keyboard();
                self.phone_downloads.set(true);
            }
            Primary::Downloads if self.shell.caps.offline => self.sheet.set(Some(Sheet::Downloads)),
            Primary::Downloads => {}
            Primary::Account => self.sheet.set(Some(Sheet::Account)),
            Primary::Notifications if !self.shell.tv => self.sheet.set(Some(Sheet::Notifications)),
            Primary::Notifications => {}
            Primary::Settings => self.sheet.set(Some(Sheet::Settings)),
        }
    }

    pub(super) fn browse_rail(self) -> impl IntoElement {
        self.workspace_rail(RailOwner::Browse, move || {
            (self.shell.tv && self.search.get())
                || self.page_open()
                || (self.detail.is_open() && !self.shell.terminal_mini.get())
        })
    }

    fn workspace_rail(
        self,
        owner: RailOwner,
        covered: impl Fn() -> bool + Copy + 'static,
    ) -> impl IntoElement {
        when(
            move || !covered() && !self.shell.policy().terminal_rail_hidden(),
            move || dynamic(move || self.destination_rail(false, owner, None)),
        )
        .otherwise(move || {
            view().w(move || {
                let p = self.shell.ui_ctx.get();
                px(p.rail_width() + p.overscan_padding().left)
            })
        })
    }

    pub(super) fn rail(self, horizontal: bool, search_open_id: Memo<bool>) -> View {
        self.destination_rail(horizontal, RailOwner::Browse, Some(search_open_id))
    }

    pub(in crate::features) fn detail_rail(self) -> View {
        self.destination_rail(false, RailOwner::Detail, None)
    }

    fn home_grid(self, route: &Browse) -> bool {
        if self.shell.family == UiFamily::Phone {
            phone::home_index(route).is_some() && !phone_subpage(route)
        } else {
            destination(route, self.shell.family) == Primary::Home
        }
    }

    pub(in crate::features) fn on_home(self) -> bool {
        !self.search.get()
            && !self.phone_downloads.get()
            && self.sheet.get().is_none()
            && self.route.with(|route| self.home_grid(route))
    }

    pub(in crate::features) fn return_home(self) {
        self.search.set(false);
        self.phone_downloads.set(false);
        self.sheet.set(None);
        self.departed.replace(None);
        if !self.route.with_untracked(|route| self.home_grid(route)) {
            if self.shell.family == UiFamily::Phone {
                let tab = self.tabs.with(|tabs| tabs.active.primary());
                let saved = self.previous.with(|stack| {
                    let index = stack.iter().position(|entry| {
                        self.home_grid(&entry.grid.route) && Tab::of(&entry.grid.route) == Some(tab)
                    })?;
                    stack.remove(index)
                });
                if let Some(entry) = saved {
                    self.tabs.with(|tabs| tabs.stash(entry.grid));
                }
                self.home(tab);
            } else {
                self.select_rail(Primary::Home);
            }
        }
        self.previous.with(VecDeque::clear);
    }

    pub(in crate::features) fn detail_search(self) {
        self.departed.replace(self.detail.depart());
        self.search.set(true);
    }

    pub(in crate::features) fn detail_can_forward(self) -> bool {
        self.can_travel(true)
    }

    pub(in crate::features) fn detail_forward(self) -> bool {
        self.travel(true)
    }

    pub(in crate::features) fn detail_nav_key(self, key: &str) -> bool {
        self.rail_key(key, self.detail_focus, self.current_destination(), |item| {
            self.leave_for(item)
        })
    }

    fn current_destination(self) -> Primary {
        self.route.with_untracked(|r| {
            primary(
                self.shell.policy_untracked(),
                destination(r, self.shell.family),
            )
        })
    }

    fn rail_key(
        self,
        key: &str,
        focus: Signal<Option<Primary>>,
        active: Primary,
        activate: impl Fn(Primary),
    ) -> bool {
        if key == "rail" {
            let nav = self.chrome.get_untracked();
            focus.set(
                nav.primary
                    .iter()
                    .copied()
                    .find(|item| *item == active)
                    .or_else(|| nav.primary.first().copied()),
            );
            return true;
        }
        let Some(current) = focus.get_untracked() else {
            return false;
        };
        match key {
            "back" | "right" => focus.set(None),
            "up" | "down" | "tab" | "shiftTab" => {
                if let Focus::Rail(next) = self
                    .chrome
                    .get_untracked()
                    .adjacent(Focus::Rail(current), matches!(key, "down" | "tab"))
                {
                    focus.set(Some(next));
                }
            }
            "ok" => activate(current),
            _ => {}
        }
        true
    }

    fn leave_for(self, item: Primary) {
        if item == Primary::Home && self.shell.policy_untracked().is_tablet() && !crate::terminal()
        {
            self.detail.return_to_grid();
            self.return_home();
            return;
        }
        let place = self.current_destination();
        if place == item && self.shell.policy_untracked().is_tablet() {
            self.detail.return_to_grid();
            return;
        }
        let path = self.detail.depart();
        if place != item {
            self.departed.replace(path);
            self.select_rail(item);
        }
    }

    fn destination_rail(
        self,
        horizontal: bool,
        owner: RailOwner,
        search_open_id: Option<Memo<bool>>,
    ) -> View {
        let nav = self.chrome.get();
        let placement = if horizontal {
            RailPlacement::Bottom
        } else {
            RailPlacement::Sidebar {
                main: nav.side_rail_groups().0.len(),
            }
        };
        let reselect =
            matches!(owner, RailOwner::Browse) && self.shell.policy_untracked().is_tablet();
        let double = double_tap();
        let search_open = search_open_id.is_some_and(|flag| flag.get());
        let items = nav
            .primary
            .iter()
            .copied()
            .map(|value| {
                let (glyph, id) = if value == Primary::Search
                    && self.shell.family == UiFamily::Phone
                    && search_open
                {
                    (SEARCH, "search-open")
                } else if value == Primary::Mine && self.shell.family == UiFamily::LargeScreen {
                    (PROFILE, "rail-account")
                } else {
                    rail_icon(value)
                };
                let label = if horizontal || self.shell.family == UiFamily::LargeScreen {
                    short_label(value)
                } else {
                    value.label()
                };
                RailItem {
                    value,
                    profile: (value == Primary::Mine).then(|| self.mine_state.rail_profile()),
                    unread: match value {
                        Primary::Notifications => {
                            Some(RailBadge::Notifications(self.notices.total))
                        }
                        Primary::Social if self.shell.family == UiFamily::Phone => {
                            Some(RailBadge::Updates(self.updates.count))
                        }
                        _ => None,
                    },
                    reselect: (reselect
                        && matches!(
                            value,
                            Primary::Home
                                | Primary::Mine
                                | Primary::Anime
                                | Primary::Film
                                | Primary::Social
                                | Primary::Live
                        ))
                    .then(|| computed(move || self.rail_action(value))),
                    id,
                    glyph,
                    label,
                }
            })
            .collect();
        destinations(
            self.shell,
            placement,
            items,
            move |item| {
                if let RailOwner::Page(page) = owner {
                    return item == page.active;
                }
                if self.shell.family == UiFamily::Phone {
                    if self.phone_downloads.get() {
                        return item == Primary::Downloads;
                    }
                    if self.search.get() {
                        return item == Primary::Search;
                    }
                    let from_mine = self.entered_from_mine.get();
                    return self.route.with(|route| {
                        self.chrome
                            .with(|nav| nav.phone_active(route, from_mine) == Some(item))
                    });
                }
                self.route.with(|route| {
                    !self.search.get()
                        && primary(
                            self.shell.ui_ctx.get(),
                            destination(route, self.shell.family),
                        ) == item
                })
            },
            move |item| match owner {
                RailOwner::Page(page) => self.shell.keys.get() && page.focus.get() == Some(item),
                RailOwner::Detail => self.shell.keys.get() && self.detail_focus.get() == Some(item),
                RailOwner::Browse => self.focused(Focus::Rail(item)),
            },
            move |item| match owner {
                RailOwner::Page(page) => page.select(item),
                RailOwner::Detail => self.leave_for(item),
                RailOwner::Browse => {
                    if self.shell.family == UiFamily::Phone {
                        let leaving_search = self.search.get_untracked() && item != Primary::Search;
                        let leaving_downloads =
                            self.phone_downloads.get_untracked() && item != Primary::Downloads;
                        if leaving_search {
                            self.search.set(false);
                            dismiss_keyboard();
                        }
                        if leaving_downloads {
                            self.phone_downloads.set(false);
                        }
                        if (leaving_search || leaving_downloads)
                            && self.route.with_untracked(|r| {
                                self.chrome.with_untracked(|nav| {
                                    nav.phone_active(r, self.entered_from_mine.get_untracked())
                                        == Some(item)
                                })
                            })
                        {
                            return;
                        }
                    } else if self.search.get_untracked() {
                        self.search.set(false);
                        dismiss_keyboard();
                    }
                    if !reselect || self.rail_action(item) == Reselect::Open {
                        self.select_rail(item);
                    } else if (crate::terminal() && !self.away.get_untracked() || double(item))
                        && !self.load.with_untracked(FeedLoad::is_loading)
                    {
                        self.select_tool(REFRESH_TOOL);
                    } else if item == Primary::Mine {
                        self.mine_top();
                    } else {
                        self.grid_top();
                    }
                }
            },
        )
        .when(
            !horizontal && self.shell.policy_untracked().is_tablet(),
            |rail| rail.child(crate::sidebar::Sidebar::Navigation.divider(self.shell)),
        )
    }

    pub(super) fn tab_strip(self, tabs_ctl: ScrollableTabs) -> View {
        let ctx = self.shell.ui_ctx;
        let items = move || {
            self.chrome.with(|nav| {
                nav.tabs
                    .iter()
                    .copied()
                    .map(|tab| match tab {
                        Tab::Feed(home) => TabItem::new(home.label())
                            .with_test_id(format!("home-tab-{}", tool(tab))),
                        Tab::Live => TabItem::new("直播").with_test_id("home-tab-live"),
                    })
                    .collect()
            })
        };
        let selected = move || {
            let active = self.route.with(Tab::of);
            self.chrome.with(|nav| {
                active
                    .and_then(|tab| nav.tabs.iter().position(|&t| t == tab))
                    .unwrap_or(0)
            })
        };
        let focused = move || match self.focus.get() {
            Focus::Tool(id) if self.shell.keys.get() && id < SEARCH_TOOL => self
                .chrome
                .with(|nav| nav.tabs.iter().position(|&t| tool(t) == id)),
            _ => None,
        };
        let on_select = self.grid_tab_press(selected, move |index: usize| {
            let tab = self
                .chrome
                .with_untracked(|nav| nav.tabs.get(index).copied());
            if let Some(tab) = tab {
                self.select_tool(tool(tab));
            }
        });
        if !crate::terminal() {
            return tabs_ctl.view(ctx, items, selected, focused, on_select);
        }
        let compact = move || {
            let columns = if ui_nsh_widgets::icons::terminal_graphics() {
                59.
            } else {
                66.
            };
            ctx.get().content_width() < crate::terminal_cell().width.0 * columns
        };
        let current = move || focused().unwrap_or_else(selected);
        tabs_ctl.view(
            ctx,
            move || {
                let tabs: Vec<TabItem> = items();
                if compact()
                    && let Some(tab) = tabs.get(current())
                {
                    vec![
                        TabItem::new("[").with_tooltip("上一标签"),
                        tab.clone(),
                        TabItem::new("]").with_tooltip("下一标签"),
                    ]
                } else {
                    tabs
                }
            },
            move || {
                if compact() {
                    (selected() == current()).then_some(1)
                } else {
                    Some(selected())
                }
            },
            move || focused().map(|i| if compact() { 1 } else { i }),
            move |i| {
                if !compact() {
                    on_select(i);
                    return;
                }
                let count = self.chrome.with_untracked(|nav| nav.tabs.len());
                let index = match i {
                    0 => Swipe::Previous.adjacent(current(), count),
                    1 => Some(current()),
                    _ => Swipe::Next.adjacent(current(), count),
                };
                if let Some(index) = index {
                    on_select(index);
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        space_dm_test::{start_harness, start_harness_observed},
        tests::sample_page,
    };
    use super::*;
    use crate::policy::{DeviceKind, Inset, UiContext};

    #[test]
    fn android_home_releases_system_back_after_search() -> Result<(), String> {
        use nsh_core::{EventKind, MountItem, ROOT_ID};
        let (send, events) = std::sync::mpsc::channel();
        let (_dir, mut ui) = start_harness_observed::<crate::App>(
            nsh_engine::Clock::system(),
            390.,
            800.,
            390,
            move |_, batch| {
                for item in &batch.items {
                    if let MountItem::Events {
                        id: ROOT_ID,
                        events,
                    } = item
                    {
                        send.send((
                            events.contains(EventKind::BackPress),
                            events.contains(EventKind::BackProgress),
                        ))
                        .unwrap();
                    }
                }
            },
        )?;
        ui.wait_for("id:search-open")?;
        assert_eq!(events.try_iter().last().unwrap_or_default(), (false, false));
        ui.press("id:search-open")?;
        ui.wait_for("id:search-input")?;
        assert_eq!(events.try_iter().last(), Some((true, true)));
        ui.back()?;
        ui.wait_for("id:search-open")?;
        assert_eq!(events.try_iter().last(), Some((false, false)));
        ui.wait_for(CARD)?;
        ui.scroll("id:videos", px(400.))?;
        assert_eq!(events.try_iter().last(), Some((true, true)));
        ui.back()?;
        assert_eq!(events.try_iter().last(), Some((false, false)));
        Ok(())
    }

    fn back_step(ui: &mut nsh_testing::Headless, phase: BackPhase, edge: PanEdge) {
        ui.engine().control().dispatch_event(
            nsh_core::ROOT_ID,
            nsh_core::EventKind::BackProgress,
            BackProgressEvent::new(
                phase,
                Percentage(if phase == BackPhase::Start { 0. } else { 0.65 }),
                Some(edge),
            )
            .payload(),
        );
        assert!(ui.settle());
    }

    #[test]
    fn library_back_keeps_mine_mounted_and_reveals_it_only_for_the_final_pop() -> Result<(), String>
    {
        for (width, mine) in [(390, "id:nav-mine"), (1024, "id:rail-account")] {
            let (_dir, mut ui) = start_harness::<crate::App>(width as f32, 800., width)?;
            ui.wait_for(mine)?;
            ui.press(mine)?;
            ui.wait_for("id:mine-history")?;
            let original = ui.screen().id("id:media-library")?;
            let hidden = |ui: &nsh_testing::Headless| {
                ui.screen()
                    .layout_nodes()
                    .into_iter()
                    .find(|node| node.id == original)
                    .expect("the original Mine scroller must stay mounted")
                    .hidden
            };
            for entry in ["id:mine-history", "id:mine-later", "id:mine-favorites"] {
                if width == 1024 && entry == "id:mine-favorites" {
                    continue;
                }
                ui.press(entry)?;
                assert!(hidden(&ui));
                if width == 390 && entry == "id:mine-history" {
                    ui.press("id:history-find")?;
                    ui.wait_for("id:search-input")?;
                    ui.type_text("id:search-input", "Rust")?;
                    ui.submit("id:search-input")?;
                    ui.wait_for_gone("id:search-input", Duration::from_secs(1))?;
                    back_step(&mut ui, BackPhase::Start, PanEdge::Left);
                    back_step(&mut ui, BackPhase::Move, PanEdge::Left);
                    assert!(hidden(&ui));
                    back_step(&mut ui, BackPhase::End, PanEdge::Left);
                    ui.back()?;
                    ui.wait_for("id:history-heading")?;
                    assert!(hidden(&ui));
                }
                back_step(&mut ui, BackPhase::Start, PanEdge::Right);
                back_step(&mut ui, BackPhase::Move, PanEdge::Right);
                assert!(!hidden(&ui));
                back_step(&mut ui, BackPhase::Cancel, PanEdge::Right);
                assert!(hidden(&ui));
                back_step(&mut ui, BackPhase::Start, PanEdge::Left);
                back_step(&mut ui, BackPhase::Move, PanEdge::Left);
                assert!(!hidden(&ui));
                back_step(&mut ui, BackPhase::End, PanEdge::Left);
                ui.back()?;
                ui.wait_for("id:mine-history")?;
                assert!(!hidden(&ui));
            }
        }
        Ok(())
    }

    #[test]
    fn phone_settings_and_messages_preview_mine_but_nested_settings_stay_put() -> Result<(), String>
    {
        let (_dir, mut ui) = start_harness::<crate::App>(390., 800., 390)?;
        ui.wait_for("id:nav-mine")?;
        ui.press("id:nav-mine")?;
        ui.wait_for("id:mine-settings")?;
        let mine = ui.screen().id("id:mine-header")?;
        let visible = |ui: &nsh_testing::Headless| {
            ui.screen()
                .layout_nodes()
                .iter()
                .any(|node| node.id == mine && !node.hidden)
        };
        ui.press("id:mine-settings")?;
        ui.press("id:settings-cat-1")?;
        ui.press("id:settings-navigation")?;
        ui.wait_for("id:settings-phone-bar")?;
        back_step(&mut ui, BackPhase::Start, PanEdge::Left);
        assert!(!visible(&ui));
        back_step(&mut ui, BackPhase::End, PanEdge::Left);
        ui.back()?;
        ui.wait_for("id:settings-navigation")?;
        for page in ["id:settings", "id:notifications"] {
            if page == "id:notifications" {
                ui.press("id:mine-messages")?;
            }
            ui.wait_for(page)?;
            back_step(&mut ui, BackPhase::Start, PanEdge::Left);
            back_step(&mut ui, BackPhase::Move, PanEdge::Left);
            assert!(visible(&ui));
            back_step(&mut ui, BackPhase::Cancel, PanEdge::Left);
            assert!(!visible(&ui));
            ui.back()?;
            ui.wait_for_gone(page, Duration::from_secs(1))?;
            assert!(visible(&ui));
        }
        Ok(())
    }

    #[test]
    fn search_returning_to_video_never_previews_the_feed() -> Result<(), String> {
        let (_dir, mut ui) = start_harness::<crate::App>(1280., 800., 800)?;
        ui.wait_for(CARD)?;
        ui.press(CARD)?;
        ui.wait_for("id:detail-search")?;
        ui.press("id:detail-search")?;
        ui.wait_for("id:search-input")?;
        back_step(&mut ui, BackPhase::Start, PanEdge::Left);
        back_step(&mut ui, BackPhase::Move, PanEdge::Left);
        assert!(
            ui.screen()
                .layout_nodes()
                .iter()
                .any(|node| node.test_id.as_deref() == Some("large-workspace") && node.hidden)
        );
        back_step(&mut ui, BackPhase::End, PanEdge::Left);
        ui.back()?;
        ui.wait_for("id:detail-search")?;
        Ok(())
    }

    #[test]
    fn predictive_search_back_reveals_the_same_workspace_only_during_the_gesture()
    -> Result<(), String> {
        for (width, below) in [(390, "home-tab-0"), (1024, "large-workspace")] {
            let (_dir, mut ui) = start_harness::<crate::App>(width as f32, 800., width)?;
            ui.wait_for("id:search-open")?;
            let original = ui.screen().id(&format!("id:{below}"))?;
            let visible = |ui: &nsh_testing::Headless| {
                ui.screen()
                    .layout_nodes()
                    .iter()
                    .any(|node| node.id == original && !node.hidden)
            };
            ui.press("id:search-open")?;
            ui.wait_for("id:search-input")?;
            if width == 1024 {
                ui.press("id:search-recording")?;
                ui.wait_for("text:本机观看和搜索记录")?;
                back_step(&mut ui, BackPhase::Start, PanEdge::Right);
                assert!(!visible(&ui));
                back_step(&mut ui, BackPhase::End, PanEdge::Right);
                ui.back()?;
                ui.wait_for_gone("text:本机观看和搜索记录", Duration::from_secs(1))?;
            }
            ui.type_text("id:search-input", "Rust")?;
            assert!(!visible(&ui));
            ui.set_environment("keyboard", |env| env.keyboard_height = px(260.))?;
            back_step(&mut ui, BackPhase::Start, PanEdge::Left);
            assert!(!visible(&ui));
            back_step(&mut ui, BackPhase::Cancel, PanEdge::Left);
            ui.set_environment("keyboard hidden", |env| env.keyboard_height = px(0.))?;
            back_step(&mut ui, BackPhase::Start, PanEdge::Left);
            back_step(&mut ui, BackPhase::Move, PanEdge::Left);
            assert!(visible(&ui));
            back_step(&mut ui, BackPhase::Cancel, PanEdge::Left);
            assert!(!visible(&ui));
            assert_eq!(ui.screen().input_text("id:search-input")?, Some("Rust"));
            back_step(&mut ui, BackPhase::Start, PanEdge::Right);
            back_step(&mut ui, BackPhase::Move, PanEdge::Right);
            assert!(visible(&ui));
            back_step(&mut ui, BackPhase::End, PanEdge::Right);
            ui.back()?;
            ui.wait_for_gone("id:search-box", Duration::from_secs(1))?;
            assert!(visible(&ui));
        }
        Ok(())
    }

    #[component]
    fn TimelineNavigation() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            b.route
                .set(social::start(true, nsh_client::social::Filter::Video));
            b.display(sample_page(1).into(), Load::Open);
            b.scrolled(320.);
            b.anchor.replace(4);
            crate::host::on_event(crate::host::KEY, move |value| match value.as_str() {
                Some("updates") => b.updates.count.set(128),
                Some("switch") => shell.identity_epoch.update(|epoch| *epoch += 1),
                _ => {}
            });
            view()
                .size_full()
                .child(text(move || {
                    if b.load.with(FeedLoad::needs_sign_in)
                        && b.anchor.get() == 0
                        && b.route.with(social::phone_index) == Some(1)
                    {
                        "刷新完成"
                    } else {
                        "动态列表"
                    }
                }))
                .child(b.rail(true, computed(|| false)))
        })
    }

    #[test]
    fn phone_timeline_reselect_returns_to_top_and_refreshes_the_current_filter()
    -> Result<(), String> {
        let (_dir, mut ui) = start_harness::<TimelineNavigation>(320., 720., 320)?;
        ui.wait_for("id:rail-social")?;
        ui.send_host_event(crate::host::KEY, json!("updates"))?;
        ui.wait_for("id:rail-social >> text:99+")?;
        let badge = ui
            .screen()
            .layout("id:rail-unread")?
            .ok_or("missing badge")?
            .bounds;
        assert!(badge.size.height <= px(14.) && badge.size.width <= px(24.));
        ui.press("id:rail-social")?;
        ui.wait_for("text:刷新完成")?;
        ui.screen().id("id:rail-social >> text:99+")?;
        ui.send_host_event(crate::host::KEY, json!("switch"))?;
        ui.wait_for_gone("id:rail-unread", Duration::from_secs(1))?;
        Ok(())
    }

    #[component]
    fn CardPlayback() -> impl IntoElement {
        card_fixture::<false>()
    }

    #[component]
    fn PortraitCardPlayback() -> impl IntoElement {
        card_fixture::<true>()
    }

    fn card_fixture<const PORTRAIT: bool>() -> impl IntoElement {
        crate::with_shell(|shell| {
            let aspect = PORTRAIT.then_some(9. / 16.);
            let b = browser(shell);
            b.route.set(Browse::Home(Home::Recommended));
            let mut page = sample_page(1);
            page.items.extend(sample_page(2).items);
            page.items[0].cover = Some("https://i0.hdslb.com/bfs/archive/cover.jpg".into());
            b.display(page.into(), Load::Open);
            kit::back::root(
                view().size_full(),
                shell.ui_ctx,
                move || b.detail.is_open(),
                || false,
            )
            .child(
                view()
                    .child(b.video_card(|| 0, card::Slot::Standalone, false))
                    .child(view().test_id("no-cover").child(b.video_card(
                        || 1,
                        card::Slot::Standalone,
                        false,
                    ))),
            )
            .child(dynamic(move || {
                b.detail.is_open().then(|| {
                    untracked(|| detail::phone_tests::render_upload(shell, b.detail, b, aspect))
                        .absolute()
                        .inset_0()
                })
            }))
        })
    }

    const CARD: &str = "id:video-card >> nth=0";

    fn card_harness<C: Component>(
        width: f32,
        height: f32,
    ) -> Result<(mobile_client::IsolatedProcessGuard, nsh_testing::Headless), String>
    where
        C::Props: Default,
    {
        let (dir, mut ui) = start_harness_observed::<C>(
            nsh_engine::Clock::manual(std::time::SystemTime::UNIX_EPOCH),
            width,
            height,
            390,
            |_, _| {},
        )?;
        ui.pause_clock()?;
        Ok((dir, ui))
    }

    fn open_card(ui: &mut nsh_testing::Headless, card: &str) -> Result<(), String> {
        ui.wait_for(card)?;
        ui.press(card)?;
        ui.wait_for("id:native-player")
    }

    fn first_frame(width: u32, height: u32) -> serde_json::Value {
        json!({
            "id": 1, "phase": "ready", "foreground": true, "firstFrame": true,
            "durationMs": 300000, "positionMs": 0, "width": width, "height": height
        })
    }

    #[test]
    fn phone_card_opens_without_waiting_for_a_frame() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<PortraitCardPlayback>(390., 844.)?;
        open_card(&mut ui, CARD)?;
        let player = ui.screen().id("id:native-player")?;
        ui.screen().id("id:opening-card")?;
        ui.run_for(Duration::from_millis(300))?;
        assert!(!ui.screen().matches("id:opening-card")?);
        ui.screen().id("id:player-exit-fullscreen")?;
        ui.screen().id("id:first-frame-fade")?;
        ui.native_event("id:native-player", "status", first_frame(0, 0))?;
        ui.run_for(Duration::from_millis(40))?;
        ui.screen().id("id:first-frame-fade")?;
        ui.run_for(Duration::from_millis(120))?;
        assert!(!ui.screen().matches("id:first-frame-fade")?);
        assert_eq!(ui.screen().id("id:native-player")?, player);
        ui.back()?;
        ui.wait_for_gone("id:native-player", Duration::from_secs(1))?;
        ui.screen().id(CARD)?;
        Ok(())
    }

    #[test]
    fn phone_card_preserves_aspect_and_reveals_video_during_expansion() -> Result<(), String> {
        use std::sync::{Arc, Mutex};
        let (_dir, mut ui) = card_harness::<CardPlayback>(390., 844.)?;
        let graph = Arc::new(Mutex::new(nsh_core::animation::Animator::default()));
        let observer = graph.clone();
        ui.observe(move |_, batch| {
            if let Ok(mut animator) = observer.lock() {
                for item in &batch.items {
                    animator.apply(item);
                }
            }
        });
        open_card(&mut ui, CARD)?;
        let player = ui.screen().id("id:native-player")?;
        let window = ui.screen().id("id:card-window")?;
        let page = ui.screen().id("id:detail")?;
        let mut animator = graph.lock().map_err(|_| "animation graph")?.clone();
        animator.tick(0.);
        animator.tick(0.08);
        let mut scales = [None; 3];
        animator.write(
            |id| (id == window || id == page).then_some(id),
            |id, values, _| {
                if id == window {
                    scales[0] = values.transform[2];
                    scales[1] = values.transform[3];
                } else {
                    scales[2] = values.transform[0];
                }
            },
        );
        let [Some(x), Some(y), Some(correction)] = scales else {
            return Err(format!("missing scale {scales:?}"));
        };
        assert!(x > 0. && x < 1. && y > 0. && y < 1.);
        assert!((x - y * correction).abs() < 0.001);
        ui.run_for(Duration::from_millis(50))?;
        ui.native_event(
            "id:native-player",
            "status",
            json!({
                "id": 1, "phase": "buffering", "foreground": true, "firstFrame": false,
                "width": 1080, "height": 1920
            }),
        )?;
        assert_eq!(
            ui.screen()
                .layout("id:detail-player-surface")?
                .ok_or("missing player")?
                .bounds
                .size
                .height,
            px(844.)
        );
        ui.screen().id("id:first-frame-fade")?;
        ui.native_event("id:native-player", "status", first_frame(1080, 1920))?;
        ui.run_for(Duration::from_millis(50))?;
        ui.native_event("id:native-player", "status", first_frame(1080, 1920))?;
        ui.run_for(Duration::from_millis(100))?;
        ui.screen().id("id:opening-card")?;
        assert!(!ui.screen().matches("id:first-frame-fade")?);
        ui.run_for(Duration::from_millis(100))?;
        assert!(!ui.screen().matches("id:opening-card")?);
        assert_eq!(ui.screen().id("id:native-player")?, player);
        ui.screen().id("id:player-exit-fullscreen")?;
        Ok(())
    }

    #[test]
    fn phone_card_cancels_loading_and_opens_landscape_inline() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<CardPlayback>(390., 844.)?;
        open_card(&mut ui, CARD)?;
        ui.press("id:opening-card")?;
        ui.wait_for_gone("id:native-player", Duration::from_secs(1))?;
        open_card(&mut ui, CARD)?;
        assert_inline_opening(&mut ui)
    }

    #[test]
    fn landscape_phone_expands_the_card_into_the_split_player() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<CardPlayback>(844., 390.)?;
        open_card(&mut ui, CARD)?;
        assert_inline_opening(&mut ui)
    }

    #[test]
    fn landscape_phone_expands_to_fullscreen_when_rotation_is_enabled() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<CardPlayback>(844., 390.)?;
        ui.send_host_event("giligili.canRotate", json!(true))?;
        open_card(&mut ui, CARD)?;
        ui.native_event("id:native-player", "status", first_frame(1920, 1080))?;
        ui.run_for(Duration::from_millis(300))?;
        assert!(!ui.screen().matches("id:opening-card")?);
        ui.screen().id("id:player-exit-fullscreen")?;
        Ok(())
    }

    fn assert_inline_opening(ui: &mut nsh_testing::Headless) -> Result<(), String> {
        let player = ui.screen().id("id:native-player")?;
        ui.native_event("id:native-player", "status", first_frame(1920, 1080))?;
        ui.run_for(Duration::from_millis(300))?;
        assert!(!ui.screen().matches("id:opening-card")?);
        ui.screen().id("id:phone-detail")?;
        assert_eq!(ui.screen().id("id:native-player")?, player);
        Ok(())
    }

    #[test]
    fn phone_card_releases_the_feed_on_playback_error() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<CardPlayback>(390., 844.)?;
        open_card(&mut ui, CARD)?;
        ui.native_event(
            "id:native-player",
            "status",
            json!({
                "id": 1, "phase": "error", "foreground": true, "error": "播放失败"
            }),
        )?;
        ui.run_for(Duration::from_millis(300))?;
        assert!(!ui.screen().matches("id:first-frame-fade")?);
        assert!(!ui.screen().matches("id:opening-card")?);
        ui.screen().id("id:phone-detail")?;
        Ok(())
    }

    #[test]
    fn background_during_card_opening_allows_another_card_after_return() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<CardPlayback>(390., 844.)?;
        open_card(&mut ui, CARD)?;
        ui.run_for(Duration::from_millis(60))?;
        ui.set_environment("background", |e| e.lifecycle = Lifecycle::Background)?;
        ui.set_environment("foreground", |e| e.lifecycle = Lifecycle::Active)?;
        assert!(!ui.screen().matches("id:opening-card")?);
        ui.back()?;
        ui.wait_for_gone("id:native-player", Duration::from_secs(1))?;
        open_card(&mut ui, "id:no-cover >> id:video-card")?;
        ui.native_event("id:native-player", "status", first_frame(1920, 1080))?;
        ui.run_for(Duration::from_millis(300))?;
        assert!(!ui.screen().matches("id:opening-card")?);
        assert!(!ui.screen().matches("id:first-frame-fade")?);
        Ok(())
    }

    #[test]
    fn phone_card_rotation_clears_the_overlay_without_replacing_playback() -> Result<(), String> {
        let (_dir, mut ui) = card_harness::<CardPlayback>(390., 844.)?;
        open_card(&mut ui, CARD)?;
        let player = ui.screen().id("id:native-player")?;
        ui.run_for(Duration::from_millis(80))?;
        ui.screen().id("id:opening-card")?;
        ui.set_viewport(Size::new(px(844.), px(390.)))?;
        ui.wait_for_gone("id:opening-card", Duration::from_secs(1))?;
        assert_eq!(ui.screen().id("id:native-player")?, player);
        Ok(())
    }

    #[test]
    fn phone_card_handles_missing_cover_and_reduced_motion() -> Result<(), String> {
        for (card, reduce) in [("id:no-cover >> id:video-card", false), (CARD, true)] {
            let (_dir, mut ui) = card_harness::<CardPlayback>(390., 844.)?;
            ui.set_environment("reduce motion", |env| env.reduce_motion = reduce)?;
            open_card(&mut ui, card)?;
            assert_eq!(ui.screen().matches("id:opening-card")?, !reduce);
            ui.native_event("id:native-player", "status", first_frame(1080, 1920))?;
            if !reduce {
                ui.run_for(Duration::from_millis(300))?;
            }
            assert!(!ui.screen().matches("id:first-frame-fade")?);
            ui.press("id:player-exit-fullscreen")?;
            ui.wait_for_gone("id:native-player", Duration::from_secs(1))?;
            ui.screen().id(card)?;
        }
        Ok(())
    }

    #[component]
    fn VideoHome() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            let target = || sample_page(1).items.remove(0).target;
            b.display(sample_page(1).into(), Load::Open);
            b.scrolled(320.);
            b.detail.start(target());
            crate::host::on_event(crate::host::KEY, move |value| match value.as_str() {
                Some("next") => b
                    .detail
                    .follow_incoming(target(), false, |_, _| unreachable!()),
                Some("creator") => {
                    b.remember_visit(b.route.get_untracked(), b.detail.depart());
                    let creator = nsh_client::creator::Location::from(std::num::NonZeroU64::MIN);
                    b.route.set(Browse::Creator(creator.into()));
                    b.detail.start(target());
                }
                Some("search") => {
                    b.navigate(Browse::Search(Default::default()), Some(sample_page(2)));
                    b.detail.start(target());
                }
                _ => {}
            });
            view().size_full().child(dynamic(move || {
                if b.detail.is_open() {
                    untracked(|| detail::phone_tests::render_upload(shell, b.detail, b, None))
                } else {
                    assert!(matches!(b.route.get(), Browse::Home(_)));
                    assert_eq!(b.offset.get(), 320.);
                    assert_eq!(b.rows.with(|rows| rows.items.len()), 1);
                    assert!(!b.can_travel(false));
                    view()
                        .size_full()
                        .test_id("restored-home")
                        .child(text("首页"))
                }
            }))
        })
    }

    #[test]
    fn player_home_skips_video_and_creator_history_without_refreshing() -> Result<(), String> {
        let (_dir, mut ui) = start_harness::<VideoHome>(320., 720., 320)?;
        ui.wait_for("id:player-floating-back")?;
        assert!(ui.screen().id("id:player-home").is_err());
        ui.press("label:进入全屏")?;
        assert!(ui.screen().id("id:player-home").is_err());
        ui.press("id:player-exit-fullscreen")?;
        ui.send_host_event(crate::host::KEY, json!("next"))?;
        ui.wait_for("id:player-home")?;
        let bounds = |id| {
            ui.screen()
                .layout(id)?
                .map(|layout| layout.bounds)
                .ok_or_else(|| format!("missing {id}"))
        };
        let back = bounds("id:player-floating-back")?;
        let home = bounds("id:player-home")?;
        let more = bounds("id:player-more")?;
        assert_eq!(back.right(), home.origin.x);
        assert!(home.right() <= more.origin.x);
        assert!(home.size.width >= px(tokens::MIN_TOUCH_TARGET));
        assert_eq!(home.origin.y, back.origin.y);
        assert_eq!(home.size, back.size);
        ui.press("label:进入全屏")?;
        ui.wait_for("id:player-home")?;
        ui.press("id:player-exit-fullscreen")?;
        ui.press("id:player-floating-back")?;
        assert!(ui.screen().id("id:player-home").is_err());
        ui.send_host_event(crate::host::KEY, json!("creator"))?;
        ui.wait_for("id:player-home")?;
        ui.send_host_event(crate::host::KEY, json!("next"))?;
        ui.press("id:player-home")?;
        ui.wait_for("id:restored-home")?;
        ui.send_host_event(crate::host::KEY, json!("search"))?;
        ui.press("id:player-home")?;
        ui.wait_for("id:restored-home")?;
        Ok(())
    }

    #[test]
    fn phone_home_exits_fullscreen_in_both_orientations() -> Result<(), String> {
        let (_dir, mut ui) = start_harness::<VideoHome>(320., 720., 320)?;
        ui.wait_for("id:player-floating-back")?;
        for portrait in [true, false] {
            ui.send_host_event(crate::host::KEY, json!("search"))?;
            if portrait {
                ui.native_event(
                    "id:native-player",
                    "status",
                    json!({
                        "id": 1, "phase": "ready", "foreground": true, "firstFrame": true,
                        "width": 1080, "height": 1920, "pixelRatio": 1., "durationMs": 120000
                    }),
                )?;
                ui.wait_for("id:portrait-comments")?;
            } else {
                ui.press("label:进入全屏")?;
                ui.set_viewport(Size::new(px(720.), px(320.)))?;
            }
            ui.wait_for("id:player-exit-fullscreen")?;
            let screen = ui.screen();
            let back = screen
                .layout("id:player-exit-fullscreen")?
                .ok_or("exit")?
                .bounds;
            let home = screen.layout("id:player-home")?.ok_or("home")?.bounds;
            assert_eq!(back.right(), home.origin.x);
            assert!(home.size.width >= px(tokens::MIN_TOUCH_TARGET));
            assert_eq!(back.origin.y, home.origin.y);
            assert_eq!(back.size, home.size);
            ui.press("id:player-home")?;
            ui.wait_for("id:restored-home")?;
            assert!(ui.screen().id("id:player-exit-fullscreen").is_err());
        }
        Ok(())
    }

    #[test]
    fn tablet_video_home_moves_to_the_rail_when_widened() -> Result<(), String> {
        let (_dir, mut ui) = start_harness::<VideoHome>(640., 840., 800)?;
        ui.wait_for("id:player-floating-back")?;
        ui.send_host_event(crate::host::KEY, json!("next"))?;
        ui.wait_for("id:player-home")?;
        ui.press("label:进入全屏")?;
        assert!(ui.screen().id("id:player-home").is_err());
        ui.press("id:player-exit-fullscreen")?;
        ui.set_viewport(Size::new(px(1280.), px(800.)))?;
        ui.wait_for("id:rail-home")?;
        assert!(ui.screen().id("id:player-home").is_err());
        ui.press("id:rail-home")?;
        ui.wait_for("id:restored-home")?;
        Ok(())
    }

    fn ctx(device: DeviceKind, width: f32, height: f32, sw: Option<f32>) -> UiContext {
        UiContext::from_metrics(
            device,
            device.default_input(),
            Size {
                width: px(width),
                height: px(height),
            },
            Inset::ZERO,
            sw,
        )
    }

    #[test]
    fn traversal_uses_visible_order_and_skips_unsupported_services() {
        for (id, tab) in Home::ALL.into_iter().enumerate() {
            assert_eq!(tool(Tab::Feed(tab)), id);
        }
        let mut prefs = Navigation::default();
        prefs.move_destination(Primary::Social, Primary::Search);
        prefs.toggle_destination(Primary::History);
        prefs.move_home(Home::Film, Home::Recommended);
        prefs.toggle_home(Home::Weekly);
        let chrome = Chrome::new(&prefs, crate::policy::Experience::Tablet, |p| {
            !matches!(p, Primary::Account | Primary::Downloads | Primary::Search)
        });
        assert_eq!(
            chrome.primary,
            [
                Primary::Home,
                Primary::Social,
                Primary::Live,
                Primary::Anime,
                Primary::Film,
                Primary::Notifications,
                Primary::Settings,
                Primary::Mine
            ]
        );
        let tv_chrome = Chrome::new(&prefs, crate::policy::Experience::Tv, |p| {
            !matches!(
                p,
                Primary::Account | Primary::Downloads | Primary::Search | Primary::Notifications
            )
        });
        assert_eq!(
            tv_chrome.primary,
            [
                Primary::Home,
                Primary::Social,
                Primary::Live,
                Primary::Anime,
                Primary::Film,
                Primary::Settings,
                Primary::Mine
            ]
        );
        assert!(tv_chrome.visible(&Browse::Home(Home::Weekly)));
        let tv = ctx(DeviceKind::AndroidTv, 960., 540., Some(540.));
        assert_eq!(
            tv_chrome.adjacent(Focus::Rail(Primary::Home), true),
            Focus::Rail(Primary::Social)
        );
        assert_eq!(
            tv_chrome.adjacent(Focus::Rail(Primary::Live), false),
            Focus::Rail(Primary::Social)
        );
        assert_eq!(
            tv_chrome.focus(tv, Primary::History),
            Focus::Rail(Primary::Mine)
        );
        assert!(!chrome.visible(&Browse::Home(Home::Weekly)));
        assert!(chrome.visible(&Browse::History(String::new())));
    }

    #[test]
    fn tablet_defaults_to_sidebar_and_preserves_every_entry_on_explicit_bottom_bar() {
        let mut prefs: Navigation = serde_json::from_str("{}").expect("legacy settings");
        let full = ctx(DeviceKind::Handheld, 1280., 800., Some(800.));
        let split = ctx(DeviceKind::Handheld, 390., 800., Some(800.));
        let desktop = |prefs: &Navigation| {
            Chrome::new(prefs, crate::policy::Experience::Tablet, |item| {
                item != Primary::Search
            })
        };
        let default = desktop(&prefs);
        assert!(default.uses_rail(full) && default.uses_rail(split));
        prefs.layout = NavigationLayout::Bottom;
        let custom = desktop(&prefs);
        assert!(custom.uses_rail(full) && custom.uses_rail(split));
        assert_eq!(custom.primary, default.primary);
        assert_eq!(
            custom.side_rail_groups().1,
            [Primary::Notifications, Primary::Settings, Primary::Mine]
        );
    }

    #[test]
    fn handheld_navigation_places_mine_last_and_respects_configured_phone_bar() {
        let mut prefs = Navigation {
            home_start: Home::Popular,
            ..Default::default()
        };
        for chart in CHARTS {
            prefs.home_start = chart;
            assert_eq!(
                Chrome::new(&prefs, crate::policy::Experience::Phone, |_| true).start,
                Home::Popular
            );
            assert_eq!(
                Chrome::new(&prefs, crate::policy::Experience::Tablet, |_| true).start,
                chart
            );
            assert_eq!(
                Chrome::new(&prefs, crate::policy::Experience::Tv, |_| true).start,
                chart
            );
        }
        prefs.toggle_destination(Primary::Social);
        prefs.move_home(Home::Film, Home::Recommended);
        prefs.toggle_home(Home::Weekly);
        let nav = Chrome::new(&prefs, crate::policy::Experience::Phone, |_| true);
        assert_eq!(nav.start, Home::Popular);
        assert_eq!(nav.tabs, PHONE_TABS);
        assert!(nav.visible(&Browse::Home(Home::Weekly)));
        assert_eq!(
            nav.primary_tab(Tab::Feed(Home::Ranking)),
            Tab::Feed(Home::Popular)
        );
        assert_eq!(
            nav.primary,
            [
                Primary::Home,
                Primary::Social,
                Primary::Search,
                Primary::Mine
            ]
        );
        assert_eq!(
            nav.phone_active(&Browse::History(String::new()), false),
            Some(Primary::Mine)
        );
        for policy in [
            ctx(DeviceKind::Handheld, 412., 915., Some(412.)),
            ctx(DeviceKind::Handheld, 915., 412., Some(412.)),
            ctx(DeviceKind::Handheld, 640., 800., Some(412.)),
        ] {
            assert_eq!(
                nav.focus(policy, Primary::History),
                Focus::Rail(Primary::Mine)
            );
            assert_eq!(nav.focus(policy, Primary::Live), Focus::Rail(Primary::Home));
            assert_eq!(
                nav.focus(policy, Primary::Search),
                Focus::Rail(Primary::Search)
            );
            assert_eq!(
                nav.adjacent(Focus::Rail(Primary::Social), true),
                Focus::Rail(Primary::Search)
            );
            assert_eq!(
                nav.adjacent(Focus::Rail(Primary::Search), true),
                Focus::Rail(Primary::Mine)
            );
        }

        assert!(prefs.toggle_phone_destination(Primary::WatchLater, |_| true));
        assert!(prefs.toggle_phone_destination(Primary::Social, |_| true));
        assert!(prefs.toggle_phone_destination(Primary::History, |_| true));
        let custom = Chrome::new(&prefs, crate::policy::Experience::Phone, |_| true);
        assert_eq!(
            custom.primary,
            [
                Primary::Home,
                Primary::Search,
                Primary::WatchLater,
                Primary::History,
                Primary::Mine
            ]
        );
        assert_eq!(
            custom.phone_active(&Browse::History(String::new()), false),
            Some(Primary::History)
        );
        assert_eq!(
            custom.phone_active(&Browse::History(String::new()), true),
            Some(Primary::Mine)
        );
    }
}
