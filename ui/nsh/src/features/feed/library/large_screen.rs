use super::*;
enum Item {
    Visit(String, &'static str, bool, Browse),
    AutoRemoveWatchLater,
    Folder(String, bool),
    Subscriptions(String, bool),
    Queue,
    Layout,
    Account,
    Clear,
}

const SECTIONS: [usize; 3] = [0, 1, 3];

pub(in crate::features::feed) fn swipe_target(
    swipe: Swipe,
    current: usize,
    secure: bool,
) -> Option<usize> {
    swipe.index(&SECTIONS[..if secure { 3 } else { 1 }], current)
}

fn items(b: Browser, route: &Browse, queue: bool) -> Vec<Item> {
    let mut rows = vec![];
    let tv = b.shell.policy_untracked().is_tv();
    match route {
        Browse::Library(
            query @ Query::Favorites {
                folder,
                order,
                keyword,
            },
            name,
        ) => {
            rows.push(Item::Folder(
                if name.is_empty() {
                    query.label().into()
                } else {
                    name.clone()
                },
                true,
            ));
            if tv {
                rows.push(Item::Subscriptions("订阅合集".into(), false));
            }
            for (i, sort) in Sort::ALL.iter().copied().enumerate() {
                rows.push(Item::Visit(
                    format!("favorite-order-{i}"),
                    sort.label(),
                    sort == *order,
                    Browse::Library(
                        Query::Favorites {
                            folder: *folder,
                            order: sort,
                            keyword: keyword.clone(),
                        },
                        name.clone(),
                    ),
                ));
            }
        }
        Browse::Library(Query::Collection(c), name) => {
            rows.push(Item::Folder("我的收藏夹".into(), false));
            if tv {
                rows.push(Item::Subscriptions(
                    if name.is_empty() {
                        "订阅合集".into()
                    } else {
                        name.clone()
                    },
                    true,
                ));
            }
            if c.season() {
                for (i, (reverse, label)) in
                    [(false, "正序"), (true, "倒序")].into_iter().enumerate()
                {
                    rows.push(Item::Visit(
                        format!("favorite-order-{i}"),
                        label,
                        c.reverse == reverse,
                        Browse::Library(
                            Query::Collection(library::Collection {
                                reverse,
                                ..c.clone()
                            }),
                            name.clone(),
                        ),
                    ));
                }
            } else {
                for (i, sort) in Sort::ALL.iter().copied().enumerate() {
                    rows.push(Item::Visit(
                        format!("favorite-order-{i}"),
                        sort.label(),
                        sort == c.order,
                        Browse::Library(
                            Query::Collection(library::Collection {
                                order: sort,
                                ..c.clone()
                            }),
                            name.clone(),
                        ),
                    ));
                }
            }
        }
        _ => {
            for i in SECTIONS {
                if i >= sections(b.shell.secure_storage) {
                    continue;
                }
                let active =
                    controls(route, b.shell.secure_storage).is_some_and(|(active, _)| active == i);
                rows.push(Item::Visit(
                    format!("library-section-{i}"),
                    LABELS[i],
                    active,
                    section(i),
                ));
            }
            if let Browse::Library(
                Query::WatchLater {
                    unfinished,
                    oldest,
                    keyword,
                },
                _,
            ) = route
            {
                for (i, (title, active, remaining, reverse)) in [
                    ("未看完", *unfinished, !*unfinished, *oldest),
                    ("最近添加", !*oldest, *unfinished, false),
                    ("最早添加", *oldest, *unfinished, true),
                ]
                .into_iter()
                .enumerate()
                {
                    rows.push(Item::Visit(
                        format!("watch-later-{i}"),
                        title,
                        active,
                        Browse::Library(
                            Query::WatchLater {
                                unfinished: remaining,
                                oldest: reverse,
                                keyword: keyword.clone(),
                            },
                            String::new(),
                        ),
                    ));
                }
                if b.shell.tv && b.shell.secure_storage {
                    rows.push(Item::AutoRemoveWatchLater);
                }
            }
        }
    }
    if b.shell.policy_untracked().is_tablet() && history(route) {
        if queue {
            rows.push(Item::Layout);
        }
        if b.shell.secure_storage {
            rows.push(Item::Account);
        }
        if matches!(route,Browse::History(s) if s.is_empty()) && queue {
            rows.push(Item::Clear);
        }
    }
    if queue {
        rows.push(Item::Queue);
    }
    rows
}

pub(super) fn range(b: Browser, route: &Browse, queue: bool) -> (usize, usize) {
    let entries = items(b, route, queue);
    (
        entries
            .iter()
            .position(|i| {
                matches!(
                    i,
                    Item::Folder(_, true)
                        | Item::Subscriptions(_, true)
                        | Item::Visit(_, _, true, _)
                )
            })
            .unwrap_or(0),
        entries.len() - 1,
    )
}

pub(super) fn activate(b: Browser, index: usize) {
    let route = b.route.get_untracked();
    let queue = b.count.get_untracked() > 0 && !b.history.editing.get_untracked();
    if let Some(item) = items(b, &route, queue).into_iter().nth(index) {
        match item {
            Item::Visit(id, _, selected, next) if !selected || id == "watch-later-0" => b.go(next),
            Item::AutoRemoveWatchLater => b.toggle_watch_later_auto_remove(),
            Item::Folder(_, _) => b.sheet.set(Some(Sheet::Library(Mode::Folders))),
            Item::Subscriptions(_, _) => b.sheet.set(Some(Sheet::Library(Mode::Subscriptions))),
            Item::Queue => b.offer_queue(None),
            Item::Account => b.sheet.set(Some(Sheet::AccountFor(
                app_core::accounts::Purpose::History,
            ))),
            Item::Clear => b.history.ask(None),
            Item::Layout => {
                let first = b.visible.get().map_or(0, |(first, _)| first);
                b.history.list_mode.update(|list| *list = !*list);
                b.restore.start(async move {
                    next_frame().await;
                    if first < b.count.get_untracked() {
                        b.list
                            .scroll_to_index(first as u32, Percentage(0.), px(0.), false);
                    }
                });
            }
            _ => {}
        }
    }
}

pub(in crate::features::feed) fn large_bar(b: Browser) -> View {
    let bar = crate::kit::navigation::SectionBar::new(b.shell);
    bar.view(
        move || {
            if b.shell.policy().is_tablet() && b.route.with(history) {
                b.shell.policy().grid_margin()
            } else {
                b.geometry.get().margin + TileMetrics::INSET
            }
        },
        dynamic(move || {
            let entries = items(
                b,
                &b.route.get(),
                b.count.get() > 0 && !b.history.editing.get(),
            );
            let mut line = bar.line();
            for (i, item) in entries.into_iter().enumerate() {
                let focused = move || b.focused(Focus::Filter(i));
                match item {
                    Item::Queue => line = line.child(playlist::button(b, i)),
                    Item::Layout => {
                        let list = b.history.list_mode.get();
                        line = line.child(view().flex_1()).child(
                            crate::kit::controls::sized_icon_button(
                                b.shell.ui_ctx,
                                if list { MEDIA_IMAGE } else { LIST },
                                if list { "网格视图" } else { "列表视图" },
                                36.,
                                focused,
                                || false,
                                move || {
                                    b.shell.note_touch_input();
                                    select(b, i);
                                },
                            )
                            .test_id("history-layout"),
                        );
                    }
                    Item::Account => {
                        line = line.child(
                            crate::kit::controls::pill_button(
                                b.shell.ui_ctx,
                                None,
                                "切换同步账号",
                                focused,
                                || false,
                                move || {
                                    b.shell.note_touch_input();
                                    select(b, i);
                                },
                            )
                            .test_id("history-account"),
                        );
                    }
                    Item::Clear => {
                        line = line.child(
                            crate::kit::controls::pill_button(
                                b.shell.ui_ctx,
                                None,
                                "清空",
                                focused,
                                || false,
                                move || {
                                    b.shell.note_touch_input();
                                    select(b, i);
                                },
                            )
                            .test_id("history-clear-all"),
                        );
                    }
                    Item::Folder(title, active) => {
                        line = line.child(
                            crate::kit::controls::pill_button(
                                b.shell.ui_ctx,
                                None,
                                title,
                                focused,
                                move || active,
                                move || {
                                    b.shell.note_touch_input();
                                    select(b, i);
                                },
                            )
                            .child(icon(CHEVRON_DOWN, 13., move || {
                                if active {
                                    tokens::ACCENT.rgba()
                                } else {
                                    tokens::MUTED.rgba()
                                }
                            }))
                            .test_id("library-filters"),
                        )
                    }
                    Item::AutoRemoveWatchLater => {
                        let enabled = b.shell.preferences.with(|p| p.watch_later_auto_remove);
                        line = line.child(bar.divider()).child(bar.tab(
                            "watch-later-auto-remove",
                            "播完自动移出",
                            enabled,
                            focused,
                            move || select(b, i),
                        ));
                    }
                    Item::Subscriptions(title, active) => {
                        line = line.child(
                            crate::kit::controls::pill_button(
                                b.shell.ui_ctx,
                                None,
                                title,
                                focused,
                                move || active,
                                move || {
                                    b.shell.note_touch_input();
                                    select(b, i);
                                },
                            )
                            .child(icon(CHEVRON_DOWN, 13., move || {
                                if active {
                                    tokens::ACCENT.rgba()
                                } else {
                                    tokens::MUTED.rgba()
                                }
                            }))
                            .test_id("library-subscriptions"),
                        )
                    }
                    Item::Visit(id, title, active, _) => {
                        if id == "watch-later-0" || id == "favorite-order-0" {
                            line = line.child(bar.divider());
                        }
                        line =
                            line.child(bar.tab(&id, title, active, focused, move || select(b, i)));
                    }
                }
            }
            line
        }),
    )
    .test_id("library-sections")
}
