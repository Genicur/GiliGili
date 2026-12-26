//! Device and account libraries share the grid, but keep different query,
//! permission and mutation paths.
mod cloud_history;
pub(super) mod favorites;
mod large_screen;
mod watch_later;
use super::*;
use crate::{
    picker::{Choice, Picker},
    tokens,
};
use app_core::favorites::SubscriptionId;
pub(super) use cloud_history::CloudHistory;
pub(super) use large_screen::{large_bar, swipe_target};
use mobile_client::library::{self, Collection, HistoryFilter, Query, Sort};
pub(super) use watch_later::{CleanupMode, WatchLaterBatch};

const LABELS: [&str; 4] = ["本机历史", "稍后再看", "收藏夹", "云端历史"];
const SHORT: [&str; 4] = ["本机", "稍后", "收藏", "云端"];

impl Browser {
    pub(super) fn observe_platform_blocks(self) {
        let shell = self.shell;
        if !shell.secure_storage {
            return;
        }
        effect(move || {
            let epoch = shell.identity_epoch.get();
            shell.platform_blocks.with(|uids| uids.clear());
            self.reload_platform(epoch);
        })
    }

    fn reload_platform(self, epoch: u64) {
        let shell = self.shell;
        shell.load(
            shell.block_load,
            Priority::Background,
            mobile_client::blocks::platform,
            move |result| {
                if shell.identity_epoch.get_untracked() != epoch {
                    return;
                }
                let Ok(blocked) = result else { return };
                if shell.platform_blocks.with(|uids| *uids == blocked) {
                    return;
                }
                self.invalidate_creators(Browse::filters_creators);
                if self.route.with_untracked(Browse::filters_creators) {
                    self.remove_cards(|card| {
                        card.owner_id.is_some_and(|uid| blocked.contains(&uid))
                    });
                }
                shell.platform_blocks.replace(blocked);
            },
        );
    }

    fn invalidate_creators(self, affected: impl Fn(&Browse) -> bool) {
        self.tabs.with(|tabs| tabs.retain(|r| !affected(r)));
        for pages in [self.previous, self.forward] {
            pages.with(|origins| {
                for entry in origins {
                    if affected(&entry.grid.route) {
                        entry.grid.rows = Rows::default();
                    }
                }
            });
        }
    }

    pub(super) fn creator_changed(self, change: crate::library::CreatorChange) {
        use mobile_client::blocks::Scope;
        if matches!(change.scope, Scope::Platform(_)) {
            self.shell.platform_blocks.with(|uids| {
                if change.hidden {
                    uids.insert(change.uid);
                } else {
                    uids.remove(&change.uid);
                }
            });
            self.reload_platform(self.shell.identity_epoch.get_untracked());
        }
        let posts = |route: &Browse| {
            matches!(route, Browse::Social(_))
                || matches!(route,Browse::Creator(q) if q.at.shelf.posts())
        };
        let affected = |route: &Browse| match change.scope {
            Scope::Search => matches!(route, Browse::Search(_)),
            Scope::Local => route.filters_creators() || posts(route),
            Scope::Platform(_) => route.filters_creators(),
        };
        self.invalidate_creators(affected);
        if !self.route.with_untracked(affected) {
            return;
        }
        if !change.hidden
            || self.load.with_untracked(FeedLoad::is_loading)
            || self.route.with_untracked(posts)
        {
            self.reset_grid();
            self.fetch(Load::Open);
            return;
        }
        self.request.cancel();
        self.load.set(FeedLoad::Idle);
        self.remove_cards(|card| card.owner_id == Some(change.uid));
    }

    pub(super) fn remove_favorite_cards(
        self,
        keys: &HashSet<String>,
        rewind_forward: bool,
    ) -> usize {
        if keys.is_empty() {
            return 0;
        }
        if self.load.with_untracked(FeedLoad::is_loading) {
            self.request.cancel();
            self.load.set(FeedLoad::Idle);
        }
        self.remove_cards_inner(|card| keys.contains(&card.target.key()), rewind_forward)
    }

    pub(in crate::features) fn watch_later_changed(self) {
        self.invalidate_creators(watch_later);
    }

    pub(super) fn watch_later_removed(self, key: &str) {
        self.remove_watch_later_where(|card| card.target.key() == key);
    }

    pub(in crate::features) fn watch_later_removed_video(self, bvid: &app_core::links::Bvid) {
        self.remove_watch_later_where(|card| {
            matches!(&card.target, Target::Online(link) if link.id.bvid().as_deref() == Some(bvid))
        });
    }

    pub(in crate::features) fn has_watch_later_video(self, bvid: &app_core::links::Bvid) -> bool {
        let matches_bvid = |card: &Card| matches!(&card.target, Target::Online(link) if link.id.bvid().as_deref() == Some(bvid));
        if self.route.with_untracked(watch_later)
            && self
                .rows
                .with(|rows| rows.items.iter().any(|c| matches_bvid(c)))
        {
            return true;
        }
        self.mine_state.has_later(matches_bvid)
    }

    fn remove_watch_later_where(self, remove: impl Fn(&Card) -> bool) {
        self.invalidate_creators(watch_later);
        self.mine_state.remove_later(&remove);
        if !self.route.with_untracked(watch_later) {
            return;
        }
        if self.load.with_untracked(FeedLoad::is_loading) {
            self.request.cancel();
            self.load.set(FeedLoad::Idle);
        }
        self.remove_cards_inner(remove, false);
    }

    pub(super) fn remove_watch_later(self, index: usize) {
        if !self.shell.secure_storage || !self.route.with_untracked(watch_later) {
            return;
        }
        let Some(card) = self.rows.with(|rows| rows.items.get(index).cloned()) else {
            return;
        };
        let Target::Online(link) = card.target.clone() else {
            return;
        };
        let key = card.target.key();
        let mut inserted = false;
        self.watch_later_removing.update(|keys| {
            inserted = keys.insert(key.clone());
        });
        if !inserted {
            return;
        }
        let epoch = self.shell.identity_epoch.get_untracked();
        let client = self.shell.client.get();
        let removing = self.watch_later_removing;
        self.shell.owner.run(|| {
            spawn(async move {
                let result = client
                    .write(move |app| {
                        let uid = mobile_client::catalog::engagement::interaction_account(app)?;
                        mobile_client::catalog::engagement::remove_watch_later(app, &link.id, uid)
                    })
                    .await;
                removing.update(|keys| {
                    keys.remove(&key);
                });
                if self.shell.identity_epoch.get_untracked() != epoch {
                    return;
                }
                match result {
                    Ok(()) => {
                        self.watch_later_removed(&key);
                        self.notify("已移出稍后再看");
                    }
                    Err(RequestError::SignIn(_)) => self.sheet.set(Some(Sheet::Account)),
                    Err(error) => self.notify(describe(&error)),
                }
            });
        });
    }

    pub(super) fn remove_cards(self, remove: impl Fn(&Card) -> bool) {
        self.remove_cards_inner(remove, false);
    }

    fn remove_cards_inner(self, remove: impl Fn(&Card) -> bool, rewind_forward: bool) -> usize {
        let (removed, count, more, related) = self.rows.with(|rows| {
            let related = rows.related.as_ref().is_some_and(|item| remove(item));
            if related && let Some(card) = rows.related.take() {
                let key = card.target.key();
                rows.keys.remove(&key);
                rows.favorite_ids.remove(&key);
                rows.watch_later_aids.remove(&key);
            }
            let mut removed = Vec::new();
            let mut index = 0;
            rows.items.retain(|card| {
                let drop = remove(card);
                if drop {
                    let key = card.target.key();
                    rows.keys.remove(&key);
                    rows.favorite_ids.remove(&key);
                    rows.watch_later_aids.remove(&key);
                    removed.push(index);
                }
                index += 1;
                !drop
            });
            if rewind_forward
                && !removed.is_empty()
                && let Some(Cursor::Library(cursor)) = rows.tail.cursor_mut()
                && let Some(previous) = cursor.rewind_favorite_page(rows.items.len())
            {
                rows.favorite_overlap_until = Some(
                    rows.favorite_overlap_until
                        .map_or(previous, |existing| existing.max(previous)),
                );
            }
            (removed, rows.items.len(), rows.tail.has_more(), related)
        });
        if related && matches!(self.focus.get_untracked(), Focus::Related(_)) {
            self.focus.set(Focus::Card(0));
        }
        if removed.is_empty() && !related {
            return 0;
        }
        let restore = |i: usize| {
            i.saturating_sub(removed.partition_point(|&at| at < i))
                .min(count.saturating_sub(1))
        };
        if let Focus::Card(i) = self.focus.get_untracked() {
            if count == 0 {
                let filter = self
                    .route
                    .with_untracked(|route| focus_range(self, route).map_or(0, |r| r.0));
                self.focus.set(Focus::Filter(filter));
            } else {
                let next = restore(i);
                self.focus.set(Focus::Card(next));
                if self.shell.keys.get_untracked() {
                    self.restore.start(async move {
                        next_frame().await;
                        self.list
                            .scroll_to_index(next as u32, Percentage(0.4), px(0.), false);
                    });
                }
            }
        }
        self.anchor.replace(restore(self.anchor.get()));
        self.revision.update(|n| *n += 1);
        self.count.set(count);
        if count == 0 && more {
            self.fetch(Load::More);
        }
        removed.len()
    }
}

pub(super) fn watch_later(route: &Browse) -> bool {
    matches!(route, Browse::Library(Query::WatchLater { .. }, _))
}

pub(super) fn cloud_history(route: &Browse) -> bool {
    matches!(route, Browse::Library(Query::History { .. }, _))
}

pub(super) fn history(route: &Browse) -> bool {
    matches!(
        route,
        Browse::History(_) | Browse::Library(Query::History { .. }, _)
    )
}

pub(super) fn keyword(route: &Browse) -> Option<&str> {
    match route {
        Browse::History(q) => Some(q),
        Browse::Library(Query::Category(_), _) => None,
        Browse::Library(q, _) => Some(q.keyword()),
        _ => None,
    }
}

pub(super) fn with_keyword(route: Browse, value: &str) -> Browse {
    let value = value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    match route {
        Browse::History(_) => Browse::History(value),
        Browse::Library(q, name) => Browse::Library(q.with_keyword(&value), name),
        route => route,
    }
}

pub(super) fn reset_account(route: &Browse) -> Option<Browse> {
    match route {
        Browse::History(_) => Some(Browse::History(String::new())),
        Browse::Library(query, _) => Some(section(active(query))),
        _ => None,
    }
}

fn active(q: &Query) -> usize {
    match q {
        Query::WatchLater { .. } => 1,
        Query::Favorites { .. } | Query::Collection(_) | Query::Category(_) => 2,
        Query::History { .. } => 3,
    }
}

pub(super) fn section(index: usize) -> Browse {
    match index {
        1 => Browse::Library(Query::default(), String::new()),
        2 => Browse::Library(
            Query::Favorites {
                folder: None,
                order: Sort::Added,
                keyword: String::new(),
            },
            String::new(),
        ),
        3 => Browse::Library(
            Query::History {
                category: HistoryFilter::All,
                keyword: String::new(),
            },
            String::new(),
        ),
        _ => Browse::History(String::new()),
    }
}

pub(super) fn heading(route: &Browse) -> String {
    let title = match route {
        Browse::History(_) => LABELS[0].to_owned(),
        Browse::Library(q, folder) => {
            let mut title = if folder.is_empty() {
                q.label().to_owned()
            } else {
                folder.clone()
            };
            match q {
                Query::WatchLater {
                    unfinished, oldest, ..
                } => {
                    if *unfinished {
                        title.push_str(" · 未看完");
                    }
                    if *oldest {
                        title.push_str(" · 最早添加");
                    }
                }
                Query::History { category, .. } if *category != HistoryFilter::All => {
                    title.push_str(" · ");
                    title.push_str(category.label());
                }
                Query::Favorites { order, .. } if *order != Sort::Added => {
                    title.push_str(" · ");
                    title.push_str(order.label());
                }
                _ => {}
            }
            title
        }
        _ => return String::new(),
    };
    match keyword(route) {
        Some(term) if !term.is_empty() => format!("{title}  ·  {term}"),
        _ => title,
    }
}

fn configurable(route: &Browse) -> bool {
    matches!(
        route,
        Browse::Library(
            Query::WatchLater { .. }
                | Query::Favorites { .. }
                | Query::Collection(_)
                | Query::History { .. },
            _
        )
    )
}

pub(super) fn sections(secure: bool) -> usize {
    if secure { LABELS.len() } else { 1 }
}

pub(super) fn controls(route: &Browse, secure: bool) -> Option<(usize, usize)> {
    let current = match route {
        Browse::History(_) => 0,
        Browse::Library(q, _) => active(q),
        _ => return None,
    };
    Some((current, sections(secure) + usize::from(configurable(route))))
}

pub(super) fn focus_range(b: Browser, route: &Browse) -> Option<(usize, usize)> {
    if favorites::active(b.shell.policy_untracked(), route) {
        return Some(b.favorites.range(b, route));
    }
    let (current, end) = controls(route, b.shell.secure_storage)?;
    let queue = b.count.get_untracked() > 0 && !b.history.editing.get_untracked();
    if b.shell.family == UiFamily::LargeScreen {
        return Some(large_screen::range(b, route, queue));
    }
    Some((current, end - usize::from(!queue)))
}

pub(super) fn select(b: Browser, index: usize) {
    if b.route
        .with_untracked(|r| favorites::active(b.shell.policy_untracked(), r))
    {
        return b.favorites.activate(b, index);
    }
    if b.shell.family == UiFamily::LargeScreen {
        return large_screen::activate(b, index);
    }
    let route = b.route.get_untracked();
    let Some((current, last)) = controls(&route, b.shell.secure_storage) else {
        return;
    };
    if index == last && b.count.get_untracked() > 0 && !b.history.editing.get_untracked() {
        b.offer_queue(None);
    } else if index >= sections(b.shell.secure_storage) || index == current && configurable(&route)
    {
        b.sheet.set(Some(Sheet::Library));
    } else {
        b.go(section(index));
    }
}

pub(super) fn bar(b: Browser, inline: bool) -> View {
    let ctx = b.shell.ui_ctx;
    let secure = b.shell.secure_storage;
    let count = sections(secure);
    let compact = move || b.geometry.get().compact;
    let active = move || b.route.with(|r| controls(r, secure).map_or(0, |f| f.0));
    let press = move |i| {
        b.shell.note_touch_input();
        select(b, i);
    };
    view()
        .test_id("library-sections")
        .flex_row()
        .items_center()
        .justify_center()
        .flex_none()
        .h(move || {
            px(if inline {
                ctx.get().top_bar_height() - 2.
            } else if ctx.get().is_tv() {
                56.
            } else {
                46.
            })
        })
        .bg(tokens::CHROME)
        .when(!inline, |v| v.border_b_1())
        .border_color(tokens::hairline)
        .pl(move || px(b.left_inset() + if compact() { 4. } else { 14. }))
        .pr(move || px(ctx.get().overscan_padding().right + if compact() { 4. } else { 14. }))
        .gap(move || px(if compact() { 2. } else { 6. }))
        .child(ui_nsh_widgets::library_list::sections(
            ctx,
            &LABELS[..count],
            &SHORT,
            move || compact() && secure,
            active,
            move |i| b.focused(Focus::Filter(i)),
            press,
        ))
        .child(when(
            move || b.route.with(configurable),
            move || {
                crate::kit::navigation::toolbar_button(
                    b.shell.ui_ctx,
                    FILTER,
                    "筛选与排序",
                    move || b.focused(Focus::Filter(count)),
                    || false,
                    move || press(count),
                )
                .test_id("library-filters")
            },
        ))
        .child(dynamic(move || {
            let last = b.route.with(|r| controls(r, secure).map_or(count, |f| f.1));
            (b.count.get() > 0 && !b.history.editing.get()).then(|| playlist::button(b, last))
        }))
}

#[derive(Clone)]
enum Action {
    Go(Query, String),
    ChooseFolder,
    ChooseSubscriptions,
    NewFolder,
    FolderActions(SubscriptionId),
    ToggleSubscribe(SubscriptionId, String),
    WatchLaterSelect,
    WatchLaterCleanup(CleanupMode),
    CloudHistoryTogglePause,
    CloudHistorySelect,
    CloudHistoryClearAll,
}

#[derive(Clone, Copy)]
struct SheetState {
    b: Browser,
    picker: Picker,
    task: Task,
    rows: Stored<Vec<Action>>,
    folder: Signal<bool>,
    loading: Signal<bool>,
    error: Signal<Option<String>>,
}

pub(super) fn page(b: Browser) -> View {
    let p = SheetState {
        b,
        picker: Picker::for_shell(b.shell),
        task: Task::new(),
        rows: stored(vec![]),
        folder: signal(false),
        loading: signal(false),
        error: signal(None),
    };
    if let Browse::Library(Query::Collection(c), name) = b.route.get_untracked() {
        if b.shell.family == UiFamily::LargeScreen {
            p.order(c, name)
        } else {
            p.root()
        }
    } else if b.shell.family == UiFamily::LargeScreen {
        p.folders()
    } else {
        p.root()
    }
    let back = move || p.back();
    let choose = move |index| p.choose(index);
    on_back_press(move || {
        back();
        true
    });
    on_host_event("giligili.key", move |e| {
        if let Some(key) = e.as_str() {
            if p.loading.get_untracked() || p.error.get_untracked().is_some() {
                if matches!(key, "left" | "back") {
                    back();
                } else if key == "ok" && !p.loading.get_untracked() {
                    p.folders();
                }
            } else {
                p.picker.key(key, back, choose);
            }
        }
    });
    view().absolute().inset_0().child(
        when(
            move || !p.loading.get() && p.error.get().is_none(),
            move || p.picker.view(back, choose),
        )
        .otherwise(move || {
            crate::kit::status::pending_choices(
                b.shell,
                "收藏夹",
                "正在读取收藏夹…",
                move || p.error.get(),
                back,
                ("重试", move || p.folders()),
            )
        }),
    )
}

impl SheetState {
    fn show(self, title: &str, rows: Vec<(Choice, Action)>, focus: Option<usize>) {
        let (choices, actions) = rows.into_iter().unzip();
        self.rows.replace(actions);
        self.picker.set(title, choices, focus);
    }
    fn root(self) {
        self.task.cancel();
        let folder = self.folder.get_untracked();
        self.folder.set(false);
        self.error.set(None);
        self.loading.set(false);
        let Browse::Library(query, name) = self.b.route.get_untracked() else {
            return;
        };
        let label = query.label();
        match query {
            Query::WatchLater {
                unfinished,
                oldest,
                keyword,
            } => {
                let go = |unfinished, oldest| {
                    Action::Go(
                        Query::WatchLater {
                            unfinished,
                            oldest,
                            keyword: keyword.clone(),
                        },
                        String::new(),
                    )
                };
                let mut rows = vec![
                    (
                        Choice::toggle("仅显示未看完", unfinished),
                        go(!unfinished, oldest),
                    ),
                    (Choice::new("最近添加", "", !oldest), go(unfinished, false)),
                    (Choice::new("最早添加", "", oldest), go(unfinished, true)),
                ];
                if self.b.shell.secure_storage {
                    if self.b.count.get_untracked() > 0 {
                        rows.push((
                            Choice::new("批量整理待看", "批量删除或复制/移动到收藏夹", false),
                            Action::WatchLaterSelect,
                        ));
                    }
                    rows.push((
                        Choice::new("清理已看完", "移除已看完的视频", false),
                        Action::WatchLaterCleanup(CleanupMode::Completed),
                    ));
                    rows.push((
                        Choice::new("清理失效", "移除失效视频", false),
                        Action::WatchLaterCleanup(CleanupMode::Invalid),
                    ));
                    rows.push((
                        Choice::new("清空稍后再看", "移除全部待看视频", false),
                        Action::WatchLaterCleanup(CleanupMode::All),
                    ));
                }
                self.show("稍后再看", rows, Some(0));
            }
            Query::History { category, keyword } => {
                let mut rows = Vec::new();
                for filter in HistoryFilter::ALL {
                    rows.push((
                        Choice::new(filter.label(), "", filter == category),
                        Action::Go(
                            Query::History {
                                category: filter,
                                keyword: keyword.clone(),
                            },
                            String::new(),
                        ),
                    ));
                }
                if self.b.shell.secure_storage {
                    let paused = self.b.cloud_history.paused.get_untracked().unwrap_or(false);
                    rows.push((
                        Choice::new(
                            if paused {
                                "恢复平台观看记录"
                            } else {
                                "暂停平台观看记录"
                            },
                            if paused {
                                "当前已暂停记录"
                            } else {
                                "当前正在记录"
                            },
                            false,
                        ),
                        Action::CloudHistoryTogglePause,
                    ));
                    if self.b.count.get_untracked() > 0 {
                        rows.push((
                            Choice::new("批量选择删除", "多选删除云端观看记录", false),
                            Action::CloudHistorySelect,
                        ));
                    }
                    rows.push((
                        Choice::new("清空全部云端历史", "清空账号在平台的观看记录", false),
                        Action::CloudHistoryClearAll,
                    ));
                }
                self.show("云端历史", rows, Some(0));
            }
            Query::Favorites {
                folder: key,
                order,
                keyword,
            } => {
                let mut rows = vec![
                    (
                        Choice::new(
                            "选择收藏夹",
                            if name.is_empty() {
                                label
                            } else {
                                name.as_str()
                            },
                            false,
                        ),
                        Action::ChooseFolder,
                    ),
                    (
                        Choice::new("订阅合集", "查看已订阅的公开收藏夹与合集", false),
                        Action::ChooseSubscriptions,
                    ),
                    (Choice::new("新建收藏夹", "", false), Action::NewFolder),
                ];
                let current_folder = key
                    .map(|k| k.id)
                    .or_else(|| self.b.favorites.default_folder_id());
                if let Some(folder_id) = current_folder {
                    rows.push((
                        Choice::new("收藏夹操作", "编辑、清理失效、分享或删除", false),
                        Action::FolderActions(SubscriptionId::Folder(folder_id)),
                    ));
                }
                rows.extend(Sort::ALL.into_iter().map(|kind| {
                    (
                        Choice::new(kind.label(), "", kind == order),
                        Action::Go(
                            Query::Favorites {
                                folder: key,
                                order: kind,
                                keyword: keyword.clone(),
                            },
                            name.clone(),
                        ),
                    )
                }));
                self.show("收藏夹和排序", rows, folder.then_some(0));
            }
            Query::Collection(c) => {
                let mut rows = vec![
                    (
                        Choice::new("选择我的收藏夹", "", false),
                        Action::ChooseFolder,
                    ),
                    (
                        Choice::new("订阅合集", "", false),
                        Action::ChooseSubscriptions,
                    ),
                ];
                let subscribed = untracked(|| self.b.favorites.is_subscribed(c.id));
                rows.push((
                    Choice::new(if subscribed { "取消订阅" } else { "订阅" }, "", false),
                    Action::ToggleSubscribe(c.id, name.clone()),
                ));
                rows.push((
                    Choice::new("更多操作", "分享或复制链接", false),
                    Action::FolderActions(c.id),
                ));
                if !c.season() || c.search_all.is_some() {
                    for order in Sort::ALL {
                        rows.push((
                            Choice::new(order.label(), "", c.order == order),
                            Action::Go(
                                Query::Collection(Collection { order, ..c.clone() }),
                                name.clone(),
                            ),
                        ));
                    }
                }
                if !c.season() || c.search_all.is_none() {
                    for (reverse, caption) in [(false, "正序"), (true, "倒序")] {
                        rows.push((
                            Choice::new(caption, "", reverse == c.reverse),
                            Action::Go(
                                Query::Collection(Collection {
                                    reverse,
                                    ..c.clone()
                                }),
                                name.clone(),
                            ),
                        ));
                    }
                }
                self.show(
                    if name.is_empty() {
                        label
                    } else {
                        name.as_str()
                    },
                    rows,
                    Some(0),
                );
            }
            _ => {}
        }
    }
    fn folders(self) {
        if self.b.load.with_untracked(FeedLoad::needs_sign_in) {
            self.b.sheet.set(Some(Sheet::Account));
            return;
        }
        let (folder, order, keyword) = match self.b.route.get_untracked() {
            Browse::Library(
                Query::Favorites {
                    folder,
                    order,
                    keyword,
                },
                _,
            ) => (folder, order, keyword),
            Browse::Library(Query::Collection(c), _) => (None, c.order, c.keyword),
            _ => return,
        };
        self.folder.set(true);
        self.loading.set(true);
        self.error.set(None);
        self.b.shell.load(
            self.task,
            Priority::Interactive,
            library::directory,
            move |result| {
                self.loading.set(false);
                match result {
                    Ok((uid, items)) => {
                        self.b.favorites.sync_folders(uid, items.clone());
                        let query = |key| Query::Favorites {
                            folder: key,
                            order,
                            keyword: keyword.clone(),
                        };
                        let mut rows = Vec::new();
                        if !keyword.is_empty() {
                            let all = query(None);
                            rows.push((
                                Choice::new(all.label(), "", folder.is_none()),
                                Action::Go(all, String::new()),
                            ));
                        }
                        rows.extend(items.into_iter().take(1024).map(|item| {
                            let key = library::FolderKey {
                                account: uid,
                                id: item.id,
                            };
                            (
                                Choice::new(
                                    item.title.clone(),
                                    format!("{} 条", item.media_count),
                                    folder.map_or(
                                        keyword.is_empty() && item.is_default(),
                                        |current| current == key,
                                    ),
                                ),
                                Action::Go(query(Some(key)), item.title),
                            )
                        }));
                        self.show("选择收藏夹", rows, None);
                    }
                    Err(e) if e.needs_sign_in() => self.b.sheet.set(Some(Sheet::Account)),
                    Err(e) => self.error.set(Some(describe(&e))),
                }
            },
        );
    }
    fn subscriptions(self) {
        if self.b.load.with_untracked(FeedLoad::needs_sign_in) {
            self.b.sheet.set(Some(Sheet::Account));
            return;
        }
        self.folder.set(true);
        self.loading.set(true);
        self.error.set(None);
        self.b.shell.load(
            self.task,
            Priority::Interactive,
            |app| {
                let (uid, folders) = library::directory(app)?;
                let subs = library::subscriptions(app, uid, std::num::NonZeroU32::MIN)?;
                Ok((uid, folders, subs))
            },
            move |result| {
                self.loading.set(false);
                match result {
                    Ok((uid, folders, subs)) => {
                        self.b.favorites.sync_folders(uid, folders);
                        let rows: Vec<_> = subs
                            .items
                            .into_iter()
                            .filter(|item| item.available)
                            .map(|item| {
                                let title = item.folder.title.clone();
                                (
                                    Choice::new(
                                        title.clone(),
                                        format!("{} 条", item.folder.media_count),
                                        false,
                                    ),
                                    Action::Go(
                                        Query::Collection(Collection::new(uid, item.id)),
                                        title,
                                    ),
                                )
                            })
                            .collect();
                        if rows.is_empty() {
                            self.show(
                                "订阅合集",
                                vec![(
                                    Choice::new("暂无订阅的公开收藏夹或合集", "", false),
                                    Action::ChooseFolder,
                                )],
                                Some(0),
                            );
                        } else {
                            self.show("订阅合集", rows, Some(0));
                        }
                    }
                    Err(e) if e.needs_sign_in() => self.b.sheet.set(Some(Sheet::Account)),
                    Err(e) => self.error.set(Some(describe(&e))),
                }
            },
        );
    }
    fn back(self) {
        if self.folder.get_untracked() && self.b.shell.family == UiFamily::Phone {
            self.root();
        } else {
            self.b.sheet.set(None);
        }
    }
    fn choose(self, index: usize) {
        match self.rows.with(|v| v.get(index).cloned()) {
            Some(Action::Go(q, name)) => {
                self.b.sheet.set(None);
                self.b.go(Browse::Library(q, name));
            }
            Some(Action::ChooseFolder) => self.folders(),
            Some(Action::ChooseSubscriptions) => self.subscriptions(),
            Some(Action::NewFolder) => {
                self.b.favorites.load(self.b, false);
                self.b.sheet.set(Some(Sheet::FavoriteFolder(None)));
            }
            Some(Action::FolderActions(id)) => {
                self.b.sheet.set(Some(Sheet::FavoriteFolderActions(id)));
            }
            Some(Action::ToggleSubscribe(id, title)) => {
                self.b.sheet.set(None);
                self.b.favorites.toggle_subscription(self.b, id, title);
            }
            Some(Action::WatchLaterSelect) => {
                self.b.sheet.set(None);
                self.b.watch_later_batch.enter(self.b);
            }
            Some(Action::WatchLaterCleanup(mode)) => {
                self.b.sheet.set(Some(Sheet::WatchLaterCleanup(Some(mode))));
            }
            Some(Action::CloudHistoryTogglePause) => {
                self.b.sheet.set(None);
                self.b.cloud_history.toggle_paused(self.b);
            }
            Some(Action::CloudHistorySelect) => {
                self.b.sheet.set(None);
                self.b.cloud_history.enter(self.b);
            }
            Some(Action::CloudHistoryClearAll) => {
                self.b.sheet.set(Some(Sheet::CloudHistoryConfirm(true)));
            }
            None => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use nsh_core::platform::Os;
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use serde_json::json;
    use std::num::NonZeroU64;

    #[test]
    fn local_only_hosts_offer_local_sections_and_online_filters_do_not_change_scope() {
        assert_eq!(controls(&section(0), false), Some((0, 1)));
        assert_eq!(controls(&section(1), true), Some((1, 5)));
        assert_eq!(heading(&section(2)), "默认收藏夹");
        let searched = with_keyword(section(2), "  test ");
        assert_eq!(keyword(&searched), Some("test"));
        assert_eq!(heading(&searched), "全部收藏  ·  test");
        assert_eq!(heading(&with_keyword(searched.clone(), "")), "默认收藏夹");
        assert!(reset_account(&searched) == Some(section(2)));
        assert_eq!(controls(&section(3), true), Some((3, 5)));
        assert_eq!(
            heading(&Browse::Library(
                Query::History {
                    category: HistoryFilter::Live,
                    keyword: String::new()
                },
                String::new()
            )),
            "云端历史 · 直播"
        );
        assert!(keyword(&Browse::default()).is_none());
    }

    #[component]
    fn LibraryParityPage() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            b.route.set(section(1));
            b.cloud_history.paused.set(Some(true));
            let items: Vec<Card> = (1..=3)
                .map(|n| {
                    let aid = NonZeroU64::new(100 + n).unwrap();
                    Card {
                        target: Target::Online(app_core::links::VideoLink {
                            id: app_core::links::VideoId::Av(aid),
                            part: None,
                            start: None,
                        }),
                        title: format!("内容库视频 {n}"),
                        owner: "作者".into(),
                        owner_id: None,
                        duration: None,
                        cover: None,
                        views: None,
                        document: None,
                        post: None,
                        published: None,
                        history_key: Some(app_core::list::HistoryKey {
                            business: "archive".into(),
                            kid: aid,
                        }),
                        danmaku: None,
                        progress: None,
                        badge: None,
                    }
                })
                .collect();
            let watch_later_aids: mobile_client::library::WatchLaterIds = items
                .iter()
                .enumerate()
                .map(|(i, card)| (card.target.key(), NonZeroU64::new(101 + i as u64).unwrap()))
                .collect();
            b.display(
                catalog::Loaded {
                    watch_later_aids,
                    ..catalog::Page { items, next: None }.into()
                },
                Load::Open,
            );
            on_host_event("giligili.testRoute", move |value| {
                if value.as_str() == Some("cloud_history") {
                    b.route.set(section(3));
                } else {
                    b.route.set(section(1));
                }
            });
            view()
                .size_full()
                .child(if shell.family == UiFamily::LargeScreen {
                    b.large_workspace()
                } else {
                    b.phone_workspace()
                })
                .child(dynamic(move || match b.sheet.get()? {
                    Sheet::Library => Some(untracked(|| page(b))),
                    Sheet::WatchLaterBatch => {
                        Some(untracked(|| b.watch_later_batch.batch_sheet(b)))
                    }
                    Sheet::WatchLaterCleanup(mode) => {
                        Some(untracked(|| b.watch_later_batch.cleanup_sheet(b, mode)))
                    }
                    Sheet::CloudHistoryConfirm(clear_all) => {
                        Some(untracked(|| b.cloud_history.confirm_sheet(b, clear_all)))
                    }
                    _ => None,
                }))
        })
    }

    #[test]
    fn watch_later_batch_and_cloud_history_controls_work_on_phone_and_tablet() -> Result<(), String>
    {
        for (width, is_tablet) in [(1200u16, true), (390u16, false)] {
            let private = tempfile::tempdir().unwrap();
            let root = windowed_root::<LibraryParityPage>()
                .app_id("io.github.giligili.library.parity")
                .capabilities_json(
                    r#"{"host":["giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs","giligili.testRoute"]}"#,
                );
            let mut cfg = EngineConfig::new(root);
            cfg.environment.os = Os::Android;
            cfg.viewport = Size {
                width: px(f32::from(width)),
                height: px(780.),
            };
            cfg.support_dir = Some(private.path().join("runtime"));
            cfg.data_dir = Some(private.path().join("state"));
            cfg.host
                .send(
                    "giligili.environment",
                    json!({"tv":false,"smallest_width_dp":width,"secure_storage":true,
                        "files":crate::fixture_storage().join("files"),
                        "cache":crate::fixture_storage().join("cache")}),
                )
                .unwrap();
            cfg.host
                .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
            let mut ui = Headless::start(cfg).unwrap();
            ui.first_render()?;

            if is_tablet {
                ui.wait_for("id:watch-later-manage")?;
                ui.press("id:watch-later-cleanup")?;
                ui.wait_for("text:清理已看完")?;
                assert!(ui.shows("清理失效") && ui.shows("清空稍后再看"));
                ui.press("text:清理已看完")?;
                ui.wait_for("text:清理已看完的视频？")?;
                ui.send_host_event("giligili.key", json!("back"))?;
                ui.send_host_event("giligili.key", json!("back"))?;
                ui.press("id:watch-later-manage")?;
            } else {
                ui.wait_for("id:library-filters")?;
                ui.press("id:library-filters")?;
                ui.wait_for("text:批量整理待看")?;
                assert!(ui.shows("清理已看完") && ui.shows("清理失效") && ui.shows("清空稍后再看"));
                ui.press("text:批量整理待看")?;
            }

            ui.wait_for("id:watch-later-select-all")?;
            ui.press("id:watch-later-select-all")?;
            ui.wait_for("text:管理所选 (3)")?;
            ui.press("id:watch-later-batch-actions")?;
            ui.wait_for("text:批量删除")?;
            assert!(ui.shows("复制到收藏夹") && ui.shows("移动到收藏夹"));
            ui.send_host_event("giligili.key", json!("back"))?;
            ui.press("id:watch-later-done")?;

            ui.send_host_event("giligili.testRoute", json!("cloud_history"))?;
            ui.wait_for("id:cloud-history-cat-1")?;
            ui.wait_for("id:cloud-history-paused-badge")?;
            assert!(ui.shows("平台记录已暂停"));

            if is_tablet {
                ui.wait_for("id:cloud-history-toggle-pause")?;
                ui.press("id:cloud-history-manage")?;
            } else {
                ui.press("id:library-filters")?;
                ui.wait_for("text:恢复平台观看记录")?;
                assert!(ui.shows("清空全部云端历史"));
                ui.press("text:批量选择删除")?;
            }

            ui.wait_for("id:cloud-history-select-all")?;
            ui.press("id:cloud-history-select-all")?;
            ui.wait_for("text:删除所选 (3)")?;
            ui.press("id:cloud-history-delete-selected")?;
            ui.wait_for("text:删除所选 3 条云端观看记录？")?;
            ui.send_host_event("giligili.key", json!("back"))?;
            ui.press("id:cloud-history-done")?;
        }
        Ok(())
    }
}
