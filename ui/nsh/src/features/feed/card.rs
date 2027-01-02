use super::*;
use crate::kit::media::{RowState, TileState, VideoCover, VideoTile};

#[derive(Clone, Copy)]
pub(super) enum Slot {
    Grid,
    Directory(Position),
    Standalone,
    SectionRow { start: usize, count: usize },
}

impl Browser {
    pub(super) fn card(self, at: Position, directory: bool) -> View {
        let index = move || {
            self.history_sections.with(|s| {
                s.as_ref().map_or_else(
                    || Some(self.geometry.get().card_index(at.index())),
                    |g| g.item(at.index()),
                )
            })
        };
        if self.shell.tv || directory {
            return self
                .video_card(
                    move || self.geometry.get().card_index(at.index()),
                    if directory {
                        Slot::Directory(at)
                    } else {
                        Slot::Grid
                    },
                    false,
                )
                .when(crate::terminal(), |tile| {
                    self.bind_jump(tile, move || self.geometry.get().card_index(at.index()))
                });
        }
        view()
            .w_full()
            .child(dynamic(move || {
                let groups = self.history_sections.get()?;
                let title = groups.heading(at.index(), self.geometry.get().columns)?;
                Some(
                    text(title)
                        .text_color(tokens::INK)
                        .font_weight(tokens::TITLE_WEIGHT)
                        .text_size(px(16.))
                        .h(px(32.))
                        .pl(px(3.)),
                )
            }))
            .child(when(
                move || index().is_some(),
                move || {
                    self.video_card(move || index().unwrap_or(usize::MAX), Slot::Grid, false)
                        .when(crate::terminal(), |tile| {
                            self.bind_jump(tile, move || index().unwrap_or(usize::MAX))
                        })
                },
            ))
    }

    pub(super) fn video_card(
        self,
        index: impl Fn() -> usize + Copy + 'static,
        slot: Slot,
        preview: bool,
    ) -> View {
        let ctx = self.shell.ui_ctx;
        let terminal = crate::terminal();
        let focused = move || !preview && self.focused(Focus::Card(index()));
        let ranked = move || {
            self.shell.family == UiFamily::Phone
                && self.route.with(Browse::tab) == Some(Home::Ranking)
        };
        let read = move || {
            self.revision.get();
            let index = index();
            self.rows.with(|r| r.items.get(index).cloned())
        };
        if let Slot::Directory(at) = slot {
            if self.shell.policy_untracked().is_tablet()
                && self.route.with_untracked(filters::users)
            {
                return view().child(dynamic(move || {
                    let card = read()?;
                    Some(
                        filters::user_card(self, card, focused, move || self.show(at.index()))
                            .test_id("video-card"),
                    )
                }));
            }
            let tile = social::tile(self, at, read, focused);
            if ctx.get_untracked().is_tv() {
                return tile;
            }
            let tile = tile.on_long_press(move || {
                if self.follows.selecting.get_untracked() {
                    return;
                }
                if let Some((_, shelf)) = self
                    .route
                    .with_untracked(relations::Follows::relation_route)
                    && let Some(uid) = read().and_then(|c| c.owner_id)
                {
                    self.shell.note_touch_input();
                    self.sheet.set(Some(Sheet::RelationUser(uid, shelf)));
                }
            });
            return view().w_full().child(tile).child(when(
                move || {
                    self.follows.selecting.get()
                        && self
                            .route
                            .with(relations::Follows::relation_route)
                            .is_some()
                },
                move || self.follows.mark(self, at),
            ));
        }
        let geo = self.geometry;
        let metrics = computed(move || geo.get().card_metrics(ctx.get(), index()));
        let frozen_cover = stored(None::<(u16, bool)>);
        let cover_size = computed(move || {
            if self.grid_width.is_dragging()
                && let Some(locked) = frozen_cover.get()
            {
                return locked;
            }
            let size = metrics.get().cover_size();
            frozen_cover.replace(Some(size));
            size
        });
        let cover = VideoCover::new(ctx, move || {
            let Some(card) = read() else {
                return Default::default();
            };
            let (width, portrait) = cover_size.get();
            let cover = catalog::cover_url(card.cover.as_deref(), width, portrait);
            let mut item = video_item(&card, cover);
            if self.route.with(|r| matches!(r, Browse::Live(..)))
                && card.active_live_room().is_some()
            {
                item.badge = self.rows.with(|r| {
                    r.discovery
                        .as_ref()?
                        .badge(self, card.active_live_room()?, index())
                });
                if terminal && let Some(online) = item.views.take() {
                    let online = ui_model::format::abbreviated_count(online);
                    item.badge = Some(match item.badge {
                        Some(area) => format!("{area} · {online}人在线"),
                        None => format!("{online}人在线"),
                    });
                }
            }
            if !ctx.get().is_tv() && self.route.with(library::history) {
                item.history = true;
                item.views = None;
                item.danmaku = None;
                let live_history = self.route.with(discovery::is_history);
                item.badge = history::time(
                    card.viewed_at,
                    live_history || self.history.list_mode.get(),
                    metrics.get().width,
                );
                if live_history && let Some(status @ ("直播中" | "已下播")) = card.badge.as_deref()
                {
                    item.badge = Some(
                        item.badge
                            .map_or_else(|| status.to_owned(), |time| format!("{status} · {time}")),
                    );
                }
            }
            if self.shell.family == UiFamily::LargeScreen
                && let Some(tab @ (Home::Anime | Home::Film)) = self.route.with(Browse::tab)
            {
                use app_core::pgc_browse::BrowseKind;
                let kind = if tab == Home::Anime {
                    BrowseKind::Anime
                } else {
                    BrowseKind::Film
                };
                item.owner =
                    ui_model::format::compact_pgc_details(std::slice::from_ref(&card.owner), kind);
            }
            item.fallback = Some(match card.target {
                Target::Creator(at) if matches!(at.shelf, nsh_client::creator::Shelf::List(_)) => {
                    (LIST, card.owner.chars().take(12).collect())
                }
                Target::Creator(_) => (PROFILE, "查看详情".into()),
                Target::Reading(_) => (CHAT, "阅读全文".into()),
                Target::Live(_) => (LIVE, "查看详情".into()),
                _ => (PLAY, "查看详情".into()),
            });
            item
        });
        let has_menu = move || {
            !self.route.with(|r| matches!(r, Browse::History(_)))
                && read().is_some_and(|c| {
                    matches!(c.target, Target::Online(_))
                        || (self.shell.family == UiFamily::Phone
                            && self.route.with(discovery::active)
                            && c.active_live_room().is_some())
                        || self.rows.with(|r| r.follows.contains_key(&c.target.key()))
                })
        };
        let single = computed(move || {
            if terminal {
                return false;
            }
            self.revision.get();
            let layout = geo.get();
            if let Some(groups) = self.history_sections.get() {
                let row = layout.row(groups.position(index()));
                return self.rows.with(|rows| {
                    row.filter_map(|cell| groups.item(cell))
                        .filter_map(|i| rows.items.get(i))
                        .all(|c| metrics.get().fits_title(&c.display_title()))
                });
            }
            let row = match slot {
                Slot::SectionRow { start, count } if layout.metrics.two_column_phone => {
                    start..start + count
                }
                _ => layout.row(index()),
            };
            self.rows.with(|rows| {
                if row.end > rows.items.len() {
                    self.count.get();
                }
                rows.items
                    .iter()
                    .skip(row.start)
                    .take(row.len())
                    .all(|c| metrics.get().fits_title(&c.display_title()))
            })
        });
        let tile = VideoTile { cover, metrics };
        let reveal_slot = (!terminal && !self.in_home_pager()).then(|| {
            let reveal_slot = self.grid_reveal.dynamic_slot();
            effect(move || {
                self.revision.get();
                let idx = index();
                let (width, portrait) = cover_size.get();
                let info = self.rows.with(|rows| {
                    rows.items.get(idx).map(|card| {
                        let url = catalog::cover_url(card.cover.as_deref(), width, portrait);
                        let identity =
                            format!("{}|{}", card.target.key(), url.as_deref().unwrap_or(""));
                        (identity, url.is_some())
                    })
                });
                if let Some((identity, has_cover)) = info {
                    let layout = geo.get_untracked();
                    let cols = layout.columns.max(1);
                    let (row, col) = if layout.featured {
                        if idx == 0 {
                            (0, 0)
                        } else {
                            (1 + (idx - 1) / cols, (idx - 1) % cols)
                        }
                    } else {
                        (idx / cols, idx % cols)
                    };
                    reveal_slot.rebind(row, col, identity, has_cover);
                    self.grid_reveal.flush();
                }
            });
            reveal_slot
        });
        let list_mode = move || {
            self.route.with(|r| {
                (!ctx.get().is_tv()
                    && matches!(r, Browse::Channel(Channel::Following(_)))
                    && self.anime.list_mode.get())
                    || (library::favorites::active(ctx.get(), r) && self.favorites.list_mode.get())
                    || discovery::is_history(r)
                    || (library::uses_rows(ctx.get(), r) && self.history.list_mode.get())
            })
        };
        let history_actions = move || {
            !ctx.get().is_tv()
                && self.route.with(library::history)
                && !self.history.editing.get()
                && !self.cloud_history.selecting.get()
                && read().is_some_and(|c| {
                    matches!(c.target, Target::Online(_))
                        || (self.route.with(|r| matches!(r, Browse::History(_)))
                            && matches!(
                                c.target,
                                Target::Series(_) | Target::TimedSeries(..) | Target::Offline(_)
                            ))
                })
        };
        let is_follow_card = move || {
            read().is_some_and(|c| self.rows.with(|r| r.follows.contains_key(&c.target.key())))
        };
        let is_dismissed = move || {
            read().is_some_and(|c| {
                let key = c.target.key();
                self.dismissed.with(|map| map.contains_key(&key))
            })
        };
        let card = view().w_full().child(
            when(is_dismissed, move || {
                let scale = TypeScale::for_distance(ctx.get().distance);
                view()
                    .w_full()
                    .min_h(px(88.))
                    .px(px(12.))
                    .py(px(12.))
                    .rounded(px(tokens::radius::MD))
                    .bg(tokens::SURFACE)
                    .border_1()
                    .border_color(tokens::hairline)
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .test_id("feed-dismissed")
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .child(
                                text("已减少类似推荐 ·")
                                    .text_size(px(scale.meta))
                                    .text_color(tokens::MUTED),
                            )
                            .child(
                                view()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(tokens::radius::SM))
                                    .bg(tokens::active_fill_rgba())
                                    .hover(|s| s.bg(tokens::HOVER))
                                    .role(AccessibilityRole::Button)
                                    .label("撤销")
                                    .on_press(move || {
                                        self.shell.note_touch_input();
                                        if let Some(card) = read() {
                                            self.undo_dismiss(card.target.key());
                                        }
                                    })
                                    .child(
                                        text("撤销")
                                            .text_size(px(scale.meta))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens::ACCENT),
                                    ),
                            ),
                    )
            })
            .otherwise(move || {
                let can_open_creator = move || {
                    !self.history.editing.get()
                        && !self.favorites.selecting.get()
                        && !self.watch_later_batch.selecting.get()
                        && !self.cloud_history.selecting.get()
                        && read().is_some_and(|c| c.owner_id.is_some() && !c.owner.is_empty())
                };
                let open_options = move || {
                    self.shell.note_touch_input();
                    self.options(index());
                };
                let open_creator = move || {
                    if let Some(uid) = read().and_then(|c| c.owner_id) {
                        self.shell.note_touch_input();
                        self.focus.set(Focus::Card(index()));
                        self.open(Target::Creator(uid.into()));
                    }
                };
                let bind = move |view| {
                    self.bind_preload(view, move || {
                        if preview
                            || self.history.editing.get_untracked()
                            || self.favorites.selecting.get_untracked()
                            || self.watch_later_batch.selecting.get_untracked()
                            || self.cloud_history.selecting.get_untracked()
                        {
                            return None;
                        }
                        match &read()?.target {
                            Target::Online(link) => Some(link.clone()),
                            _ => None,
                        }
                    })
                };
                let open_card = move |anchor| {
                    self.shell.note_touch_input();
                    self.show(index());
                    if !preview
                        && !terminal
                        && ctx.get_untracked().is_phone()
                        && let Some(card) = read()
                        && let Target::Online(link) = &card.target
                    {
                        self.detail
                            .open_from_card(ctx.get_untracked(), anchor, link);
                    }
                };
                when(list_mode, move || {
                    when(is_follow_card, move || {
                        self.anime.row_card(self, index, read, focused)
                    })
                    .otherwise(move || {
                        bind(
                            crate::kit::media::VideoRow {
                                cover,
                                width: computed(move || {
                                    if ctx.get().content_width() < 510. {
                                        112.
                                    } else {
                                        164.
                                    }
                                }),
                            }
                            .render_with_creator(
                                move || RowState {
                                    focused: focused(),
                                    creator: can_open_creator(),
                                    history_actions: history_actions(),
                                },
                                open_card,
                                open_options,
                                open_creator,
                            ),
                        )
                        .test_id("video-card")
                    })
                })
                .otherwise(move || {
                    let room = move || {
                        self.revision.get();
                        let i = index();
                        self.rows.with(|rows| rows.items.get(i)?.active_live_room())
                    };
                    let hold = live_preview::Hold::new(self, room);
                    tile.grid_revealed(
                        index,
                        move || TileState {
                            focused: focused()
                                || (terminal
                                    && !preview
                                    && self.shell.terminal_tab.get()
                                    && self.shell.keys.get()
                                    && self.sheet.get().is_none()
                                    && self.focus.get() == Focus::Card(index())),
                            ranked: ranked(),
                            editing: ctx.get().is_tv() && self.history.editing.get(),
                            has_menu: has_menu(),
                            creator: can_open_creator(),
                            single_line: single.get(),
                        },
                        open_card,
                        open_options,
                        open_creator,
                        reveal_slot,
                        hold.as_ref()
                            .map(|h| h as &dyn crate::kit::media::CardPreview),
                        bind,
                    )
                })
            }),
        );
        let card = if self.shell.caps.secure_storage && !self.shell.tv {
            let card = card.when(terminal, |v| v.group_named("video-card"));
            card.child(dynamic(move || {
                if list_mode()
                    || self
                        .route
                        .with(|route| library::watch_later(route) || library::history(route))
                    || self.history.editing.get()
                    || self.favorites.selecting.get()
                    || is_dismissed()
                {
                    return None;
                }
                let card = read()?;
                let Target::Online(link) = &card.target else {
                    return None;
                };
                let index = index();
                self.later
                    .button(
                        self,
                        (!preview).then_some(index),
                        &link.id,
                        metrics.get().two_column_phone,
                    )
                    .map(|button| {
                        button
                            .test_id(&format!("watch-later-toggle-{index}"))
                            .when(terminal, |v| {
                                v.opacity(0.)
                                    .group_hover_named("video-card", |s| s.opacity(1.))
                                    .focus_visible(|s| s.opacity(1.))
                            })
                    })
            }))
        } else {
            card
        };
        if !matches!(slot, Slot::Grid) {
            return card;
        }
        fn cover_close(
            terminal: bool,
            label: &'static str,
            id: &str,
            press: impl Fn() + 'static,
        ) -> View {
            let button = view()
                .absolute()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(tokens::status::DANGER))
                .active(|s| s.opacity(0.75))
                .role(AccessibilityRole::Button)
                .label(label)
                .tooltip(crate::kit::controls::icon_hint(label))
                .test_id(id)
                .on_press(press);
            if terminal {
                let cell = crate::terminal_cell();
                let button = button
                    .top_0()
                    .right(cell.width)
                    .w(cell.width * 3.)
                    .h(cell.height)
                    .bg(tokens::CHROME);
                if ui_nsh_widgets::icons::terminal_graphics() {
                    button.child(ui_nsh_widgets::icons::terminal_icon(CLOSE, || {
                        tokens::INK.rgba()
                    }))
                } else {
                    button.child(text("×").number_of_lines(1).text_color(tokens::INK))
                }
            } else {
                button
                    .top(px(8.))
                    .right(px(8.))
                    .size(px(26.))
                    .hit_slop(EdgeInsets::all(px(6.)))
                    .rounded_full()
                    .bg(move || {
                        rgb(tokens::player::SCRIM).opacity(tokens::player::COVER_ICON_BG_ALPHA)
                    })
                    .child(icon_bold(CLOSE, 13., || rgb(tokens::player::COVER_ICON)))
            }
        }
        let card = card
            .child(when(
                move || {
                    !ctx.get().is_tv()
                        && self.shell.caps.secure_storage
                        && self.route.with(library::watch_later)
                        && !self.watch_later_batch.selecting.get()
                        && read().is_some_and(|c| matches!(c.target, Target::Online(_)))
                },
                move || {
                    let pending =
                        move || read().is_some_and(|c| self.is_watch_later_removing(&c.target));
                    cover_close(
                        terminal,
                        "移出稍后再看",
                        "watch-later-remove",
                        move || {
                            self.shell.note_touch_input();
                            self.remove_watch_later(index());
                        },
                    )
                    .opacity(move || if pending() { 0.45_f32 } else { 1_f32 })
                    .disabled(pending)
                },
            ))
            .child(when(
                move || {
                    !ctx.get().is_tv()
                        && self.shell.caps.secure_storage
                        && self.route.with(library::cloud_history)
                        && !(list_mode() && history_actions())
                        && self.cloud_history.can_manage(self)
                        && !self.cloud_history.selecting.get()
                        && read().is_some_and(|c| c.history_key.is_some())
                },
                move || {
                    cover_close(
                        terminal,
                        "删除观看记录",
                        "cloud-history-remove",
                        move || {
                            self.shell.note_touch_input();
                            if let Some(key) = read().and_then(|c| c.history_key.clone()) {
                                self.cloud_history.delete_single(self, key);
                            }
                        },
                    )
                },
            ))
            .child(when(
                move || {
                    self.route.with(library::watch_later) && self.watch_later_batch.selecting.get()
                },
                move || self.watch_later_batch.mark(self, index),
            ))
            .child(when(
                move || {
                    self.route.with(library::cloud_history) && self.cloud_history.selecting.get()
                },
                move || self.cloud_history.mark(self, index),
            ));
        if ctx.get_untracked().is_tv() {
            return card;
        }
        card.child(when(
            move || self.history.editing.get(),
            move || self.history.mark(self, index),
        ))
        .child(when(
            move || self.favorites.selecting.get(),
            move || self.favorites.mark(self, index),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::platform::Os;
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use serde_json::json;

    #[component]
    fn PhoneCards() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            b.route.set(Browse::Home(Home::Recommended));
            on_host_event("test.videoGrid", move |page| {
                b.route.set(match page.as_str() {
                    Some("weekly") => Browse::Home(Home::Weekly),
                    Some("search") => Browse::Search(Default::default()),
                    Some("watch-later") => library::section(1),
                    Some("favorites") => library::section(2),
                    Some("history") => library::section(3),
                    Some("uploads") => Browse::Creator(nsh_client::creator::Query::mine(
                        std::num::NonZeroU64::MIN,
                        nsh_client::creator::Shelf::Uploads,
                    )),
                    _ => Browse::Home(Home::Recommended),
                });
            });
            let items = (1..=5)
                .map(|id| {
                    let mut card = super::super::tests::sample_page(id).items.remove(0);
                    card.title = match id {
                        4 => "《LIKE\u{a0}WOW》".into(),
                        5 => "一个需要折行显示的长标题".repeat(4),
                        _ => format!("短标题{id}"),
                    };
                    card.owner = format!("作者{id}");
                    card.views = Some(id * 100);
                    card.danmaku = Some(id * 10);
                    card.owner_id = (id != 2)
                        .then(|| std::num::NonZeroU64::new(id * 100))
                        .flatten();
                    card
                })
                .collect();
            b.display(catalog::Page { items, next: None }.into(), Load::Open);
            view()
                .size_full()
                .child(b.grid(false, false))
                .child(text(move || match b.route.get() {
                    Browse::Creator(query) => format!("space:{}", query.at.uid),
                    _ => "feed".into(),
                }))
        })
    }

    #[test]
    fn phone_recommendations_fit_titles_by_row_and_reflow_on_rotation() -> Result<(), String> {
        let root = windowed_root::<PhoneCards>()
            .app_id("io.github.giligili.phonecards")
            .capabilities_json(
                r#"{"host":["giligili.environment","giligili.getEnvironment","giligili.codecs","test.videoGrid"]}"#,
            );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(390.),
            height: px(844.),
        };
        let dir = crate::fixture_root();
        cfg.support_dir = Some(dir.runtime());
        cfg.data_dir = Some(dir.state());
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv":false, "smallest_width_dp":390, "secure_storage":false,
                "offline_replay":true, "files":dir.files(),"cache":dir.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|e| e.to_string())?;
        ui.first_render()?;
        ui.wait_for("id:video-card >> nth=4")?;
        let bounds = |ui: &Headless, id: &str| {
            ui.screen()
                .layout(id)?
                .map(|item| item.bounds)
                .ok_or_else(|| id.to_owned())
        };
        let first = bounds(&ui, "id:video-card >> nth=0")?;
        let left = bounds(&ui, "id:video-card >> nth=1")?;
        let right = bounds(&ui, "id:video-card >> nth=2")?;
        let mixed = bounds(&ui, "id:video-card >> nth=4")?;
        let title = ui.screen().span_style("text:短标题2")?;
        let owner = ui.screen().span_style("text:作者2")?;
        let views = ui.screen().span_style("text:200")?;
        assert!(ui.shows("《LIKE WOW》"));
        assert_eq!(title.font_size, px(13.));
        assert_eq!(title.font_weight, 500);
        assert_eq!(title.line_height, px(18.));
        assert_eq!(owner.font_size, px(11.5));
        assert_eq!(owner.font_weight, 400);
        assert_eq!(views.font_size, px(10.));
        assert_eq!(ui.screen().span_style("text:短标题1")?.font_size, px(16.));
        assert_eq!(
            owner.color,
            Rgba::from(title.color)
                .blend(Rgba::from(views.color).opacity(0.6))
                .into()
        );
        assert_eq!(first.origin.x, left.origin.x);
        assert!(first.size.width.0 >= left.size.width.0 * 2.);
        assert_eq!(left.origin.y, right.origin.y);
        let left_title = bounds(&ui, "text:短标题2")?;
        let right_title = bounds(&ui, "text:短标题3")?;
        assert_eq!(left_title.origin.x, px(6.));
        assert_eq!(right_title.origin.x - left_title.origin.x, px(192.));
        assert!(mixed.size.height.0 > left.size.height.0 + 12.);
        for (left, right) in [("作者4", "作者5"), ("400", "500"), ("40", "50")] {
            assert_eq!(
                bounds(&ui, &format!("text:{left}"))?.origin.y,
                bounds(&ui, &format!("text:{right}"))?.origin.y
            );
        }
        assert!(
            ui.screen()
                .id("id:video-card >> nth=0 >> id:card-owner")
                .is_ok()
        );
        assert!(
            ui.screen()
                .id("id:video-card >> nth=1 >> id:card-owner")
                .is_err()
        );
        for page in [
            "weekly",
            "search",
            "watch-later",
            "favorites",
            "history",
            "uploads",
        ] {
            ui.send_host_event("test.videoGrid", json!(page))?;
            ui.wait_for("text:短标题1")?;
            let first = bounds(&ui, "text:短标题1")?;
            let second = bounds(&ui, "text:短标题2")?;
            assert_eq!(first.origin.x, left_title.origin.x, "{page}");
            assert_eq!(second.origin.x, right_title.origin.x, "{page}");
            assert_eq!(
                ui.screen().span_style("text:短标题1")?.font_size,
                title.font_size
            );
            assert!(ui.shows("《LIKE WOW》"));
        }
        ui.send_host_event("test.videoGrid", json!("recommended"))?;
        ui.set_viewport(Size {
            width: px(844.),
            height: px(390.),
        })?;
        ui.wait_for("id:video-card >> nth=0")?;
        assert_eq!(
            bounds(&ui, "id:video-card >> nth=0")?.origin.y,
            bounds(&ui, "id:video-card >> nth=1")?.origin.y
        );
        ui.press("text:作者1")?;
        assert!(ui.shows("space:100"));
        Ok(())
    }
}
