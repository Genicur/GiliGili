use super::*;
use crate::kit::media::{Video, VideoCover};
use mobile_client::live::{self, Browse as Section};
use std::{
    num::{NonZeroU32, NonZeroU64},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Idle,
    Loading,
    Failed(NonZeroU32),
}

#[derive(Clone, Copy)]
pub(super) struct Following {
    rooms: Signal<Vec<(NonZeroU64, Video)>>,
    next: Stored<Option<NonZeroU32>>,
    request: Task,
    loaded: Stored<Option<Instant>>,
    status: Signal<Status>,
    list: ElementRef,
    playing: Stored<Option<NonZeroU64>>,
}

impl Following {
    pub(super) fn new() -> Self {
        Self {
            rooms: signal(vec![]),
            next: stored(None),
            request: Task::new(),
            loaded: stored(None),
            status: signal(Status::Idle),
            list: element_ref(),
            playing: stored(None),
        }
    }

    pub(super) fn cancel(self) {
        self.request.cancel();
        if self.status.get_untracked() == Status::Loading {
            self.status.set(Status::Idle);
        }
    }

    pub(super) fn clear(self) {
        self.cancel();
        self.reset();
    }

    fn reset(self) {
        self.rooms.set(vec![]);
        self.next.replace(None);
        self.loaded.replace(None);
        self.status.set(Status::Idle);
        self.playing.replace(None);
    }

    pub(super) fn load(self, b: Browser, refresh: bool) {
        if !b.shell.secure_storage
            || (!refresh
                && self
                    .loaded
                    .get()
                    .is_some_and(|t| t.elapsed() < app_core::snapshots::FOLLOW_POLICY.fresh_for))
        {
            return;
        }
        self.fetch(b, NonZeroU32::MIN);
    }

    fn fetch(self, b: Browser, page: NonZeroU32) {
        self.status.set(Status::Loading);
        b.shell.load(
            self.request,
            Priority::Background,
            move |app| live::page(app, Section::Following, page),
            move |result| match result {
                Ok(data) => self.apply(data, page == NonZeroU32::MIN),
                Err(error) if error.needs_sign_in() => self.reset(),
                Err(error) => {
                    log::warn!("following live rooms: {}", error.diagnostic());
                    self.status.set(Status::Failed(page));
                }
            },
        );
    }

    pub(super) fn apply(self, data: live::Page, replace: bool) {
        self.status.set(Status::Idle);
        self.rooms.update(|rooms| {
            if replace {
                rooms.clear();
                self.loaded.replace(Some(Instant::now()));
            }
            let before = rooms.len();
            let mut seen: HashSet<_> = rooms.iter().map(|(id, _)| *id).collect();
            for card in data.rooms {
                if rooms.len() == MAX_CARDS {
                    break;
                }
                if !card.live || !seen.insert(card.room) {
                    continue;
                }
                let cover = card.cover.or(card.first_frame);
                rooms.push((
                    card.room,
                    Video {
                        title: card.title,
                        owner: card.streamer.unwrap_or_default(),
                        cover: catalog::thumbnail(cover.as_deref(), 352),
                        badge: card.area,
                        fallback: Some((LIVE, "直播中".into())),
                        ..Default::default()
                    },
                ));
            }
            self.next.replace(
                data.next
                    .filter(|_| rooms.len() > before && rooms.len() < MAX_CARDS),
            );
        });
        if replace {
            self.list.scroll_to_offset(px(0.), false);
        }
    }

    fn more(self, b: Browser) {
        if self.status.get_untracked() == Status::Idle
            && let Some(next) = self.next.get()
        {
            self.fetch(b, next);
        }
    }

    pub(super) fn finish_playback(self) {
        self.playing.replace(None);
    }

    pub(super) fn playing(self, room: NonZeroU64) -> bool {
        self.playing.get() == Some(room)
    }

    pub(super) fn adjacent(self, room: NonZeroU64, forward: bool) -> Option<usize> {
        self.rooms.with_untracked(|items| {
            let index = items.iter().position(|(id, _)| *id == room)?;
            if forward {
                (index + 1 < items.len()).then_some(index + 1)
            } else {
                index.checked_sub(1)
            }
        })
    }

    pub(super) fn open(self, b: Browser, index: usize) {
        if let Some(id) = self
            .rooms
            .with_untracked(|items| items.get(index).map(|(id, _)| *id))
        {
            self.playing.replace(Some(id));
            b.open(Target::Live(id));
            if index + 3 >= self.rooms.with_untracked(Vec::len) {
                self.more(b);
            }
        }
    }

    fn card(self, b: Browser, at: Position, width: impl Fn() -> f32 + 'static) -> View {
        let video = computed(move || {
            self.rooms.with(|items| {
                items
                    .get(at.index())
                    .map(|(_, video)| video.clone())
                    .unwrap_or_default()
            })
        });
        let cover = VideoCover::new(b.shell.ui_ctx, move || video.get());
        view()
            .w(move || px(width()))
            .gap(px(tokens::space::XS))
            .role(AccessibilityRole::Button)
            .label(move || video.with(Video::summary))
            .bind_test_id(move || format!("live-following-{}", at.index()))
            .active(|v| v.opacity(0.75))
            .on_press(move || {
                b.shell.note_touch_input();
                self.open(b, at.index());
            })
            .child(cover.thumbnail().w_full().flex_none())
            .child(
                label(
                    move || {
                        video.with(|v| {
                            if v.owner.is_empty() {
                                v.title.clone()
                            } else {
                                v.owner.clone()
                            }
                        })
                    },
                    13.,
                    tokens::INK,
                )
                .font_weight(FontWeight::MEDIUM),
            )
    }

    pub(super) fn header(self, b: Browser) -> impl IntoElement {
        let ctx = b.shell.ui_ctx;
        let width = move || (ctx.get().content_width() * 0.34).clamp(112., 154.);
        when(
            move || self.rooms.with(|items| !items.is_empty()),
            move || {
                view()
                    .w_full()
                    .pb(px(tokens::space::MD))
                    .gap(px(tokens::space::SM))
                    .test_id("live-following")
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(tokens::space::XS))
                            .child(icon(LIVE, 16., || tokens::ACCENT.rgba()))
                            .child(
                                text("关注直播")
                                    .text_size(px(15.))
                                    .font_weight(tokens::TITLE_WEIGHT)
                                    .text_color(tokens::INK),
                            )
                            .child(dynamic(move || {
                                let Status::Failed(page) = self.status.get() else {
                                    return None;
                                };
                                Some(crate::kit::controls::pill_button(
                                    ctx,
                                    None,
                                    "重试",
                                    || false,
                                    || false,
                                    move || self.fetch(b, page),
                                ))
                            })),
                    )
                    .child(
                        list(
                            move || self.rooms.with(Vec::len),
                            move |at| self.card(b, at, width),
                        )
                        .horizontal()
                        .test_id("live-following-list")
                        .key_at(move |i| self.rooms.with(|items| items.get(i).map(|(id, _)| *id)))
                        .element_ref(&self.list)
                        .w_full()
                        .h(move || px(width() * 9. / 16. + 4. + 19. * font_scale()))
                        .estimated_item_size(move || px(width()))
                        .column_gap(px(tokens::space::SM))
                        .scrollbar(false)
                        .on_scroll_drag_start(move |_: &Point<Points>| b.shell.note_touch_input())
                        .on_load_more(move || self.more(b)),
                    )
                    .child(crate::kit::controls::divider())
            },
        )
    }
}
