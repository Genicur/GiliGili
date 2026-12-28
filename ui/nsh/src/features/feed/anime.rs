use super::*;
use crate::kit::{
    controls::divider,
    focus::reveal_focused,
    media::{TileState, Video, VideoCover, VideoTile},
};
use app_core::pgc_browse::BrowseKind;
use mobile_client::{
    catalog::channels::FollowQuery,
    series::{self, RecentAnime},
};
use std::{num::NonZeroU64, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    All,
    Season(NonZeroU64),
    Index,
}

#[derive(Clone, Copy)]
pub(super) struct Featured {
    items: [Signal<Rc<Vec<RecentAnime>>>; 2],
    loaded: [Stored<Option<Instant>>; 2],
    request: [Task; 2],
}

fn slot(kind: BrowseKind) -> usize {
    usize::from(kind == BrowseKind::Film)
}

impl Featured {
    pub(super) fn new() -> Self {
        Self {
            items: [signal(Rc::default()), signal(Rc::default())],
            loaded: [stored(None), stored(None)],
            request: [Task::new(), Task::new()],
        }
    }

    pub(super) fn cancel(self) {
        for request in self.request {
            request.cancel();
        }
    }

    pub(super) fn clear(self) {
        for i in 0..2 {
            self.request[i].cancel();
            self.loaded[i].replace(None);
            self.items[i].set(Rc::default());
        }
    }

    pub(super) fn listen(self, b: Browser) {
        let watching = stored(false);
        effect(move || {
            let series = b
                .detail
                .route
                .with(|route| matches!(route.target(), Some(Target::Series(_))));
            if watching.replace(series) && !series {
                match b.route.get_untracked() {
                    Browse::Home(Home::Anime) => {
                        self.loaded[slot(BrowseKind::Anime)].replace(None);
                        self.load(b, BrowseKind::Anime, true);
                    }
                    Browse::Home(Home::Film) => {
                        self.loaded[slot(BrowseKind::Film)].replace(None);
                        self.load(b, BrowseKind::Film, true);
                    }
                    _ => {}
                }
            }
        });
    }

    pub(super) fn load(self, b: Browser, kind: BrowseKind, refresh: bool) {
        let shell = b.shell;
        if !shell.secure_storage || shell.policy_untracked().is_tv() {
            return;
        }
        let i = slot(kind);
        if !refresh
            && self.loaded[i]
                .get()
                .is_some_and(|t| t.elapsed() < app_core::snapshots::FOLLOW_POLICY.fresh_for)
        {
            return;
        }
        let epoch = shell.identity_epoch.get_untracked();
        shell.load(
            self.request[i],
            Priority::Background,
            move |app| series::recent_follows(app, kind),
            move |result| {
                if epoch != shell.identity_epoch.get_untracked() {
                    return;
                }
                match result {
                    Ok(items) => {
                        self.loaded[i].replace(Some(Instant::now()));
                        self.items[i].set(Rc::new(items));
                    }
                    Err(e) if e.needs_sign_in() => self.clear(),
                    Err(e) => log::warn!("continue {kind:?}: {}", e.diagnostic()),
                }
                if let Focus::Anime(entry) = b.focus.get_untracked()
                    && !self.entries(kind).contains(&Focus::Anime(entry))
                {
                    b.focus.set(Focus::Anime(Entry::Index));
                }
            },
        );
    }

    pub(super) fn entries(self, kind: BrowseKind) -> Vec<Focus> {
        self.items[slot(kind)].with_untracked(|items| {
            let mut entries = vec![Focus::Anime(Entry::All)];
            entries.extend(
                items
                    .iter()
                    .map(|item| Focus::Anime(Entry::Season(item.id))),
            );
            entries.push(Focus::Anime(Entry::Index));
            entries
        })
    }

    pub(super) fn step(self, kind: BrowseKind, entry: Entry, key: &str, rail: Focus) -> Focus {
        use Entry::{All, Index, Season};
        let current = Focus::Anime(entry);
        let entries = self.entries(kind);
        let has_rail = entries.len() > 2;
        let Some(at) = entries.iter().position(|&e| e == current) else {
            return Focus::Anime(Index);
        };
        match (entry, key) {
            (Season(_), "left") if at > 1 => entries[at - 1],
            (Index, "left") if !has_rail => Focus::Anime(All),
            (_, "left") => rail,
            (All, "right") if !has_rail => Focus::Anime(Index),
            (Season(_), "right") if at + 2 < entries.len() => entries[at + 1],
            (All, "down") if has_rail => entries[1],
            (All, "down") => Focus::Card(0),
            (Season(_), "up") => Focus::Anime(All),
            (Season(_), "down") => Focus::Anime(Index),
            (Index, "up") if has_rail => entries[1],
            (_, "up") => Focus::Filter(0),
            (Index, "down") => Focus::Card(0),
            _ => current,
        }
    }

    pub(super) fn open(self, b: Browser, kind: BrowseKind, entry: Entry) {
        let home = if kind == BrowseKind::Anime {
            Home::Anime
        } else {
            Home::Film
        };
        match entry {
            Entry::All => {
                let route = Browse::Channel(Channel::Following(FollowQuery { kind, status: None }));
                if b.shell.family == UiFamily::Phone {
                    b.open_grid(route, None);
                } else {
                    b.go(route);
                }
            }
            Entry::Index => channels::activate(b, home, 1),
            Entry::Season(id) => self.open_season(b, kind, id, true),
        }
    }

    fn open_season(self, b: Browser, kind: BrowseKind, id: NonZeroU64, focus: bool) {
        if let Some(item) = self.items[slot(kind)]
            .get_untracked()
            .iter()
            .find(|item| item.id == id)
        {
            if focus {
                b.focus.set(Focus::Anime(Entry::Season(id)));
            }
            b.detail.resume_season(id, item.resume);
        }
    }

    fn rail(
        self,
        b: Browser,
        kind: BrowseKind,
        items: Rc<Vec<RecentAnime>>,
        list_id: &'static str,
        card_prefix: &'static str,
        focusable: bool,
    ) -> impl IntoElement {
        let ctx = b.shell.ui_ctx;
        let geo = b.geometry;
        let single = computed({
            let items = items.clone();
            move || {
                items
                    .iter()
                    .all(|item| geo.get().metrics.fits_title(&item.title))
            }
        });
        let cards = items.iter().enumerate().map(|(i, item)| {
            let id = item.id;
            let entry = Entry::Season(id);
            let focused = move || focusable && b.focused(Focus::Anime(entry));
            let items = items.clone();
            let cover = VideoCover::new(ctx, move || {
                let item = &items[i];
                Video {
                    title: item.title.clone(),
                    owner: item.progress.clone(),
                    badge: item.badge.clone(),
                    cover: catalog::cover_url(item.cover.as_deref(), 480, true),
                    ..Default::default()
                }
            });
            VideoTile {
                cover,
                metrics: computed(move || geo.get().metrics),
            }
            .grid(
                move || MAX_CARDS + i,
                move || TileState {
                    focused: focused(),
                    single_line: single.get(),
                    ..Default::default()
                },
                move || {
                    b.shell.note_touch_input();
                    self.open_season(b, kind, id, focusable);
                },
                || {},
                || {},
            )
            .test_id(&format!("{card_prefix}-{i}"))
            .element_ref(&reveal_focused(ctx, focused))
            .w(move || px(geo.get().width))
            .flex_none()
        });
        scroll()
            .horizontal()
            .scrollbar(false)
            .test_id(list_id)
            .w_full()
            .h(move || px(geo.get().estimated))
            .on_scroll_drag_start(move |_: &Point<Points>| b.shell.note_touch_input())
            .child(
                view()
                    .flex_row()
                    .gap(move || px(geo.get().spacing))
                    .children(cards),
            )
    }

    pub(super) fn header(self, b: Browser, kind: BrowseKind) -> View {
        if b.shell.family == UiFamily::Phone {
            return self.phone_header(b, kind);
        }
        let ctx = b.shell.ui_ctx;
        let (continue_title, follows_title, follows_id, index_id, list_id) = match kind {
            BrowseKind::Anime => (
                "继续追番",
                "我的追番",
                "anime-follows",
                "anime-index",
                "continue-anime",
            ),
            BrowseKind::Film => (
                "继续追剧",
                "我的追剧",
                "film-follows",
                "film-index",
                "continue-film",
            ),
        };
        let action_button = move |label: &'static str, entry: Entry, id: &'static str| {
            let focused = move || b.focused(Focus::Anime(entry));
            ui_nsh_widgets::controls::button(
                ctx,
                None,
                label,
                ui_nsh_widgets::controls::ButtonVariant::Subtle,
                focused,
                || false,
                || true,
                move || {
                    b.shell.note_touch_input();
                    self.open(b, kind, entry);
                },
            )
            .gap(px(3.))
            .child(icon(CHEVRON_RIGHT, 12., || tokens::MUTED.rgba()))
            .test_id(id)
            .element_ref(&reveal_focused(ctx, focused))
        };
        view()
            .w_full()
            .gap(px(tokens::space::SM))
            .child(dynamic(move || {
                let items = self.items[slot(kind)].get();
                if items.is_empty() {
                    return view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(tokens::space::XS))
                        .px(px(TileMetrics::INSET))
                        .child(
                            text("精选推荐")
                                .text_color(tokens::INK)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(move || {
                                    px(TypeScale::for_distance(ctx.get().distance).section)
                                })
                                .number_of_lines(1),
                        )
                        .child(view().flex_1())
                        .child(action_button(follows_title, Entry::All, follows_id))
                        .child(action_button("查看全部", Entry::Index, index_id));
                }
                view()
                    .w_full()
                    .gap(px(tokens::space::SM))
                    .child(
                        ui_nsh_widgets::browse::heading(
                            ctx,
                            continue_title,
                            "全部",
                            move || b.focused(Focus::Anime(Entry::All)),
                            move || {
                                b.shell.note_touch_input();
                                self.open(b, kind, Entry::All);
                            },
                            follows_id,
                        )
                        .px(px(TileMetrics::INSET)),
                    )
                    .child(self.rail(b, kind, items, list_id, list_id, true))
                    .child(divider())
                    .child(
                        ui_nsh_widgets::browse::heading(
                            ctx,
                            "精选推荐",
                            "查看全部",
                            move || b.focused(Focus::Anime(Entry::Index)),
                            move || {
                                b.shell.note_touch_input();
                                self.open(b, kind, Entry::Index);
                            },
                            index_id,
                        )
                        .px(px(TileMetrics::INSET)),
                    )
            }))
            .pb(px(tokens::space::XS))
    }

    fn phone_header(self, b: Browser, kind: BrowseKind) -> View {
        let ctx = b.shell.ui_ctx;
        let (continue_title, follows_title, follows_id, list_id) = match kind {
            BrowseKind::Anime => ("继续追番", "我的追番", "anime-follows", "continue-anime"),
            BrowseKind::Film => ("继续追剧", "我的追剧", "film-follows", "continue-film"),
        };
        let open_follows = move || {
            b.shell.note_touch_input();
            b.open_grid(
                Browse::Channel(Channel::Following(FollowQuery { kind, status: None })),
                None,
            );
        };
        view()
            .w_full()
            .gap(px(tokens::space::SM))
            .child(dynamic(move || {
                let items = self.items[slot(kind)].get();
                if items.is_empty() {
                    return ui_nsh_widgets::browse::heading(
                        ctx,
                        "精选推荐",
                        follows_title,
                        || false,
                        open_follows,
                        follows_id,
                    )
                    .px(px(TileMetrics::INSET));
                }
                view()
                    .gap(px(tokens::space::SM))
                    .child(
                        ui_nsh_widgets::browse::heading(
                            ctx,
                            continue_title,
                            "全部",
                            || false,
                            open_follows,
                            follows_id,
                        )
                        .px(px(TileMetrics::INSET)),
                    )
                    .child(self.rail(b, kind, items, list_id, list_id, false))
                    .child(divider())
            }))
            .pb(px(tokens::space::XS))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use app_core::pgc_browse::{FollowPosition, FollowResume};
    use nsh_core::platform::Os;
    use nsh_engine::EngineConfig;
    use nsh_testing::{DragOptions, Headless, windowed_root};
    use serde_json::json;

    #[component]
    fn FeaturedPage() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            b.route.set(Browse::Home(Home::Anime));
            b.anime.items[slot(BrowseKind::Anime)].set(Rc::new(
                (1..=8)
                    .map(|i| RecentAnime {
                        id: NonZeroU64::new(i).unwrap(),
                        title: format!("第{i}部超长标题的番剧 第三季"),
                        cover: None,
                        badge: None,
                        progress: "第3话 / 共12话".into(),
                        resume: FollowResume {
                            account: NonZeroU64::MIN,
                            position: Some(FollowPosition {
                                episode: 3.try_into().unwrap(),
                                elapsed: None,
                            }),
                            watch: None,
                        },
                    })
                    .collect(),
            ));
            on_host_event("giligili.key", move |value| b.key(value.as_str().unwrap()));
            view()
                .size_full()
                .child(b.large_workspace())
                .child(dynamic(move || {
                    let Some(Target::Series(app_core::pgc::SeasonLink::Season(id))) =
                        b.detail.route.with(|r| r.target().cloned())
                    else {
                        return None;
                    };
                    Some(text(format!("ss{id}")))
                }))
        })
    }

    #[test]
    fn tablet_scrolls_recent_anime_and_opens_the_focused_season() -> Result<(), String> {
        let private = tempfile::tempdir().unwrap();
        let dir = private.path();
        let root = windowed_root::<FeaturedPage>()
            .app_id("io.github.giligili.anime")
            .capabilities_json(
                r#"{"host":["giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs"]}"#,
            );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(800.),
            height: px(840.),
        };
        cfg.support_dir = Some(dir.join("runtime"));
        cfg.data_dir = Some(dir.join("state"));
        let launch = json!({
            "tv": false, "smallest_width_dp": 800, "secure_storage": false,
            "files": crate::fixture_storage().join("files"), "cache": crate::fixture_storage().join("cache")
        });
        cfg.host.send("giligili.environment", launch).unwrap();
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).unwrap();
        ui.first_render()?;
        ui.wait_for("id:continue-anime-0")?;
        assert!(ui.shows("继续追番") && ui.shows("第3话 / 共12话"));
        let first = |ui: &Headless| {
            ui.screen()
                .layout("id:continue-anime-0")
                .unwrap()
                .unwrap()
                .bounds
                .origin
                .x
                .0
        };
        let x = first(&ui);
        ui.drag(
            "id:continue-anime",
            point(px(-200.), px(2.)),
            DragOptions::default(),
        )?;
        assert!(
            ui.screen()
                .accessibility_state("id:channel-option-0")?
                .selected
        );
        assert!(first(&ui) < x);
        for key in ["up", "up"].into_iter().chain(["right"; 7]) {
            ui.send_host_event("giligili.key", json!(key))?;
        }
        ui.set_viewport(Size {
            width: px(480.),
            height: px(740.),
        })?;
        ui.send_host_event("giligili.key", json!("left"))?;
        ui.send_host_event("giligili.key", json!("ok"))?;
        ui.wait_for("text:ss7")?;
        ui.press("id:anime-follows")?;
        ui.wait_for("id:channel-bar")?;
        assert!(ui.shows("我的追番"));
        assert!(!ui.shows("继续追番"));
        Ok(())
    }
}
