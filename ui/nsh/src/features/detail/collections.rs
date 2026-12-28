//! Collections contain uploads with their own details and history. Seasons
//! change the current work. Each uses the same card focus and virtual list.
use mobile_client::playlist::{LIMIT, Queue};

use super::*;

pub(super) fn watch_title(
    history: &app_core::list::EpisodeHistory,
    index: usize,
    title: String,
) -> String {
    match watch_label(history, index) {
        Some(label) => format!("{label} · {title}"),
        None => title,
    }
}

pub(super) fn watch_label(
    history: &app_core::list::EpisodeHistory,
    index: usize,
) -> Option<String> {
    match history.status(index)? {
        app_core::list::Progress::Completed => Some("已看完".into()),
        app_core::list::Progress::Elapsed(time) if !time.is_zero() => {
            let prefix = if history.latest() == Some(index) {
                "上次看到"
            } else {
                "看到"
            };
            Some(format!("{prefix} {}", clock(time.as_secs())))
        }
        _ => None,
    }
}

impl Details {
    pub(super) fn load_collection_history(self) {
        let Some(session) = self.data.get().history else {
            return;
        };
        let Some(entries) = self
            .data
            .get()
            .video
            .collection
            .as_ref()
            .map(|c| c.episodes.clone())
        else {
            return;
        };
        if !self.shell.preferences.with_untracked(|p| p.watch_sync) {
            return;
        }
        let epoch = self.shell.identity_epoch.get_untracked();
        let task = Task::new();
        effect(move || {
            if self.shell.identity_epoch.get() != epoch {
                task.cancel();
                self.collection_history.set(Default::default());
            }
        });
        self.shell.load(
            task,
            Priority::Background,
            move |app| app.episode_history(&entries, session.identity, true),
            move |result| {
                if session.recording.is_current()
                    && epoch == self.shell.identity_epoch.get_untracked()
                    && let Ok(history) = result
                {
                    self.collection_history.set(history);
                }
            },
        );
    }

    pub(super) fn collection_row(self, index: usize) {
        let data = self.data.get();
        let Some(collection) = &data.video.collection else {
            return;
        };
        if index == 0 {
            let continuation = self
                .collection_history
                .with_untracked(|history| history.continuation());
            if let Some(queue) = Queue::collection(collection, continuation) {
                self.play_collection(queue);
            }
            return;
        }
        if let Some(episode) = collection.episodes.get(index - 1) {
            if data.collection_index(self.player.part.get_untracked()) == Some(index - 1) {
                self.focus.set(Focus::Player);
                self.player.key("play");
            } else {
                let mut link = episode.playback_link(false);
                if let Some(app_core::list::Progress::Elapsed(time)) = self
                    .collection_history
                    .with_untracked(|history| history.status(index - 1))
                {
                    link.start.get_or_insert(time);
                }
                if self.nav.audio.get_untracked().is_some() {
                    self.player.select_episode(Target::Online(link));
                } else {
                    self.follow(Target::Online(link), index);
                }
            }
        }
    }

    pub(super) fn collection_style(self) -> impl IntoElement {
        let owner = Owner::current();
        dynamic(move || {
            let plain = self.nav.plain_collection.get();
            crate::kit::controls::sized_icon_button(
                self.shell.ui_ctx,
                if plain { MEDIA_IMAGE } else { LIST },
                if plain {
                    "切换为图文列表"
                } else {
                    "切换为纯文字列表"
                },
                32.,
                || false,
                move || plain,
                move || {
                    self.nav.plain_collection.set(!plain);
                    if let Some(index) = self.active_row(Tab::Collection) {
                        spawn_in(owner, async move {
                            next_frame().await;
                            if self.tab.get_untracked() != Tab::Collection
                                || self.nav.plain_collection.get_untracked() == plain
                            {
                                return;
                            }
                            self.panel.scroll_to_index(
                                index as u32,
                                Percentage(0.5),
                                px(0.),
                                false,
                            );
                        });
                    }
                },
            )
            .test_id("collection-style")
        })
    }

    pub(super) fn collection_list(self) -> impl IntoElement {
        let selected = computed(move || self.data.get().collection_index(self.player.part.get()));
        let data = self.data.get();
        let tv = self.shell.tv;
        let large = self.shell.family == UiFamily::LargeScreen;
        let plain = self.nav.plain_collection.get();
        let height = if plain {
            PART_HEIGHT
        } else if large {
            if tv { 62. } else { 50. }
        } else {
            78.
        };
        let collection = data.video.collection.as_ref();
        let title = collection.map_or_else(String::new, |c| c.title.clone());
        let count = collection.map_or(0, |c| c.episodes.len());
        let action = move || {
            self.collection_history.with(|history| {
                if history.latest().is_some() {
                    history.continuation().label()
                } else if count > LIMIT {
                    format!("连播前 {LIMIT} 个视频")
                } else if large {
                    "连播".to_owned()
                } else {
                    format!("顺序连播  ·  {count} 个视频")
                }
            })
        };
        list(count + 1, move |at| {
            let episode = move || {
                let index = at.index().checked_sub(1)?;
                let data = self.data.get();
                let mut item = data.video.collection.as_ref()?.episodes.get(index)?.clone();
                item.title = self
                    .collection_history
                    .with(|history| watch_title(history, index, item.title));
                Some(item)
            };
            let active = move || at.index() > 0 && selected.get() == at.index().checked_sub(1);
            let title = title.clone();
            self.row(at)
                .role(AccessibilityRole::Button)
                .accessibility_state(move || selection(active()))
                .h(move || {
                    px(if large && at.index() == 0 {
                        if tv { 44. } else { 38. }
                    } else {
                        height
                    })
                })
                .flex_row()
                .items_center()
                .gap(px(10.))
                .bg(move || {
                    if active() {
                        ACTIVE.rgba()
                    } else {
                        transparent()
                    }
                })
                .child(
                    when(
                        move || at.index() == 0,
                        move || {
                            if large {
                                return view()
                                    .flex_1()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.))
                                    .test_id("play-collection")
                                    .child(
                                        label(title.clone(), if tv { 16. } else { 13. }, PRIMARY)
                                            .flex_1(),
                                    )
                                    .child(label(
                                        action,
                                        if tv { 16. } else { 13. },
                                        ACCENT,
                                    ));
                            }
                            view()
                                .flex_1()
                                .flex_row()
                                .items_center()
                                .gap(px(10.))
                                .test_id("play-collection")
                                .child(icon(PLAY, 24., || ACCENT.rgba()))
                                .child(
                                    view()
                                        .flex_1()
                                        .gap(px(5.))
                                        .child(label(title.clone(), 15., PRIMARY))
                                        .child(label(action, 14., ACCENT)),
                                )
                        },
                    )
                    .otherwise(move || {
                        if plain {
                            return view()
                                .flex_1()
                                .bind_test_id(move || format!("collection-text-{}", at.index()))
                                .child(dynamic(move || {
                                    let v = episode()?;
                                    Some(
                                        widgets::Episode {
                                            number: format!("{:02}", at.index()),
                                            title: v.title,
                                            duration: v.duration.map(|d| clock(d.as_secs())),
                                            selected: active(),
                                            ..Default::default()
                                        }
                                        .render(),
                                    )
                                }));
                        }
                        if large {
                            let cover = VideoCover::new(self.shell.ui_ctx, move || {
                                episode().map_or_else(Default::default, |v| kit::media::Video {
                                    title: v.title,
                                    cover: catalog::thumbnail(v.cover.as_deref(), 224),
                                    duration: v.duration,
                                    ..Default::default()
                                })
                            });
                            return cover.playlist_entry(active);
                        }
                        view()
                            .flex_1()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                image(move || {
                                    ImageSrc::from(
                                        episode()
                                            .and_then(|v| {
                                                catalog::cover_url(v.cover.as_deref(), 320, false)
                                            })
                                            .unwrap_or_default(),
                                    )
                                })
                                .w(px(96.))
                                .aspect_ratio(16. / 9.)
                                .bg(RAISED)
                                .rounded(px(4.)),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .gap(px(4.))
                                    .child(
                                        text(move || {
                                            episode().map_or_else(String::new, |v| v.title)
                                        })
                                        .text_size(px(14.))
                                        .text_color(move || {
                                            (if active() { ACCENT } else { PRIMARY }).rgba()
                                        })
                                        .number_of_lines(2),
                                    )
                                    .child(label(
                                        move || {
                                            let duration = episode()
                                                .and_then(|v| v.duration)
                                                .map(|d| clock(d.as_secs()))
                                                .unwrap_or_default();
                                            format!("{}    {duration}", at.index())
                                        },
                                        13.,
                                        MUTED,
                                    )),
                            )
                    }),
                )
        })
        .element_ref(&self.panel)
        .scrollable(move || !self.modal_open())
        .on_scroll(move |event: &ScrollEvent| {
            self.scroll.replace(*event);
        })
        .flex_1()
        .initial_scroll_index(
            selected
                .get_untracked()
                .map_or(0, |index| index.saturating_sub(1)),
        )
        .estimated_item_size(px(height))
        .scrollable(move || !self.modal_open())
        .row_gap(px(4.))
        .content_padding(px(8.))
    }

    pub(super) fn seasons(self) -> impl IntoElement {
        let selected = self.data.get().series().and_then(|s| s.active_season());
        let tv = self.shell.tv;
        list(self.count(), move |at| {
            let active = move || selected == Some(at.index());
            self.row(at)
                .role(AccessibilityRole::Button)
                .accessibility_state(move || selection(active()))
                .min_h(px(58.))
                .justify_center()
                .bg(move || {
                    if active() {
                        ACTIVE.rgba()
                    } else {
                        transparent()
                    }
                })
                .child(
                    text(move || {
                        let i = at.index();
                        self.data
                            .get()
                            .series()
                            .and_then(|s| s.info.seasons.get(i))
                            .map(|s| {
                                s.progress_label().map_or_else(
                                    || s.title.clone(),
                                    |progress| format!("{} · {progress}", s.title),
                                )
                            })
                            .unwrap_or_default()
                    })
                    .number_of_lines(2)
                    .text_size(px(if tv { 18. } else { 15. }))
                    .text_color(move || (if active() { ACCENT } else { PRIMARY }).rgba()),
                )
        })
        .element_ref(&self.panel)
        .scrollable(move || !self.modal_open())
        .on_scroll(move |event: &ScrollEvent| {
            self.scroll.replace(*event);
        })
        .flex_1()
        .initial_scroll_index(selected.unwrap_or_default())
        .estimated_item_size(px(58.))
        .content_padding(px(10.))
        .row_gap(px(4.))
    }
}
