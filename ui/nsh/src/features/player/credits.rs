use app_core::segments::{
    Behavior, Clip as Segment, Clips, Effect, PgcKind, Preferences, SegmentRun,
};
use ui_model::format::format_time;

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Credits {
    prefs: Stored<Preferences>,
    run: Stored<SegmentRun>,
    request: Task,
    revision: Signal<u64>,
    pub(super) muted: Signal<bool>,
    targets: Stored<(i64, Vec<f64>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Manual {
    label: &'static str,
    behavior: Behavior,
}

#[derive(Clone, Copy)]
struct SkipGate {
    is_tv: bool,
    fullscreen: bool,
    surface: PlayerSurface,
    tool_focused: bool,
    access_limited: bool,
    scrubbing: bool,
    has_error: bool,
    in_pip: bool,
    downloading: bool,
    pending_seek: bool,
}

impl SkipGate {
    fn allows_overlay(self) -> bool {
        !self.access_limited
            && self.surface == PlayerSurface::None
            && !self.scrubbing
            && !self.has_error
            && !self.tool_focused
            && !self.in_pip
            && !self.downloading
            && !self.pending_seek
            && (!self.is_tv || self.fullscreen)
    }

    fn allows_confirm_skip(self) -> bool {
        self.is_tv && self.allows_overlay()
    }
}

fn manual_candidate(
    run: &SegmentRun,
    clips: &Clips,
    prefs: &Preferences,
    position: f64,
    duration: f64,
) -> Option<Manual> {
    run.manual(clips, prefs, position, duration)
        .find(|(_, behavior)| {
            behavior
                .interval()
                .is_some_and(|span| span.end() - position > 1.)
        })
        .map(|(clip, behavior)| Manual {
            label: short_label(clip),
            behavior,
        })
}

fn skip_button_label(ctx: crate::policy::UiContext, title: &str) -> String {
    if ctx.is_tv() {
        format!("按确认  {title}")
    } else if ctx.shows_focus_ring() {
        format!("↑  {title}")
    } else {
        title.to_owned()
    }
}

fn short_label(clip: Segment<'_>) -> &'static str {
    match clip {
        Segment::Pgc(pgc) => match pgc.kind {
            PgcKind::Opening => "片头",
            PgcKind::Ending => "片尾",
        },
        _ => clip.label(),
    }
}

impl Credits {
    pub(super) fn new(prefs: Preferences) -> Self {
        Self {
            prefs: stored(prefs),
            run: stored(SegmentRun::default()),
            request: Task::new(),
            revision: signal(0),
            muted: signal(false),
            targets: stored((0, Vec::new())),
        }
    }

    pub(super) fn reset(self, changed: bool) {
        self.request.cancel();
        self.targets.replace((0, Vec::new()));
        if changed {
            self.run.replace(SegmentRun::default());
        } else {
            self.run.with(|run| run.set_muted(false));
        }
        self.muted.set(false);
    }

    pub(super) fn release(self) {
        self.run.with(|run| run.clear_mutes());
        self.set_muted(false);
    }

    pub(super) fn seek_started(self) {
        self.run.with(|run| run.seek_started());
        self.set_muted(false);
    }

    fn set_muted(self, muted: bool) {
        if self.run.with(|run| run.set_muted(muted)) {
            self.muted.set(muted);
        }
    }

    fn manual(self, clips: &Clips, position: f64, duration: f64) -> Option<Manual> {
        self.prefs.with(|prefs| {
            self.run
                .with(|run| manual_candidate(run, clips, prefs, position, duration))
        })
    }
}

impl Player {
    pub(super) fn load_community(self) {
        if !self.credits.prefs.with(|p| p.enabled) {
            return;
        }
        let detail = self.detail.get();
        let Some(target) = self.with_catalog(|session| session?.community_target(&detail)) else {
            return;
        };
        let client = self.shell.client.get();
        self.credits.request.start(async move {
            let clips = match client.community_segments(target.clone()).await {
                Ok(segments) if !segments.is_empty() => segments,
                Ok(_) => return,
                Err(error) => {
                    log::warn!("community segments unavailable ({})", error.diagnostic());
                    return;
                }
            };
            let attached = self.with_catalog_mut(|session| {
                session.is_some_and(|s| s.set_community(&self.detail.get(), &target, clips))
            });
            if attached {
                self.credits.revision.update(|r| *r += 1);
                self.check_credits();
            }
        });
    }

    pub(super) fn check_credits(self) {
        if self
            .session
            .with_untracked(SessionState::pending_seek)
            .is_some()
            || self.scrub.with_untracked(Option::is_some)
            || self.has_error_untracked()
            || self.downloading.get_untracked()
            || self.access.get_untracked().is_limited()
            || self.shell.in_pip.get_untracked()
            || self.selecting()
            || untracked(lifecycle) == Lifecycle::Background
        {
            self.credits.set_muted(false);
            return;
        }
        let result = self.with_catalog(|session| {
            let clips = session?.segments();
            if clips.pgc.is_empty() && clips.community.is_empty() {
                return None;
            }
            self.with_native_untracked(|s| {
                let s = s?;
                if !s.is_ready()
                    || !s.output_ready()
                    || !s.foreground
                    || s.is_released()
                    || s.duration_ms == 0
                {
                    return None;
                }
                let revision = s.external_seek_revision;
                let position = s.position_ms as f64 / 1000.;
                let duration = s.duration_ms as f64 / 1000.;
                self.credits.prefs.with(|prefs| {
                    self.credits.run.with(|run| {
                        let effect =
                            run.effect_at(clips, prefs, position, duration, revision, s.playing);
                        Some((effect, revision))
                    })
                })
            })
        });
        match result {
            Some((Effect::Skip(end), revision)) => {
                self.seek_to(end);
                self.credits.run.with(|run| run.did_skip(end, revision));
                self.message("已自动跳过标记片段");
            }
            Some((Effect::Mute(muted), _)) => self.credits.set_muted(muted),
            None => {}
        }
    }

    fn skip_gate(self) -> SkipGate {
        SkipGate {
            is_tv: self.shell.policy().is_tv(),
            fullscreen: self.is_fullscreen(),
            surface: self.surface.get(),
            tool_focused: self.tool.get().is_some(),
            access_limited: self.access.get().is_limited(),
            scrubbing: self.scrub.with(Option::is_some),
            has_error: self.has_error(),
            in_pip: self.shell.in_pip.get(),
            downloading: self.downloading.get(),
            pending_seek: self.session.with(SessionState::pending_seek).is_some(),
        }
    }

    fn active_skip(self) -> Option<Manual> {
        if !self.skip_gate().allows_overlay() {
            return None;
        }
        let (position, duration) = self.with_native(|s| {
            let s = s?;
            (s.output_ready() && !s.is_released() && s.is_ready())
                .then_some((s.position_ms as f64 / 1000., s.duration_ms as f64 / 1000.))
        })?;
        self.credits.revision.get();
        self.credits.muted.get();
        self.with_catalog(|session| self.credits.manual(session?.segments(), position, duration))
    }

    pub(super) fn credit_marks(self) -> impl IntoElement {
        let media = computed(move || {
            self.with_native(|s| {
                let s = s?;
                (s.output_ready() && !s.is_released() && s.duration_ms > 0)
                    .then_some((s.id, s.duration_ms))
            })
        });
        dynamic(move || {
            let (_, duration) = media.get()?;
            self.credits.revision.get();
            let duration = duration as f64 / 1000.;
            self.with_catalog(|session| {
                let clips = session?.segments();
                self.credits.prefs.with(|prefs| {
                    let mut marks = clips
                        .visible(prefs, duration)
                        .take(96)
                        .filter_map(|(clip, behavior, _)| {
                            let (id, color) = match clip {
                                Segment::Pgc(pgc) => (
                                    match pgc.kind {
                                        PgcKind::Opening => "credit-opening",
                                        PgcKind::Ending => "credit-ending",
                                    },
                                    0x47d4be,
                                ),
                                Segment::Community(segment) => (
                                    "credit-community",
                                    ui_model::design::theme::segment_color(segment.spec.category()),
                                ),
                            };
                            let [start, end] = behavior.times(duration);
                            Some(
                                ui_nsh_widgets::player::timeline::Span::new(
                                    start, end, duration, 0.003,
                                )?
                                .view(rgb(color))
                                .test_id(id),
                            )
                        })
                        .peekable();
                    marks.peek()?;
                    Some(view().absolute().inset_0().children(marks))
                })
            })
        })
    }

    pub(super) fn has_markers(self) -> bool {
        let duration = self.duration_ms_untracked() as f64 / 1000.;
        self.with_catalog(|session| {
            session.is_some_and(|s| {
                self.credits
                    .prefs
                    .with(|p| s.segments().visible(p, duration).next().is_some())
            })
        })
    }

    pub(super) fn marker_labels(self) -> Vec<String> {
        let (id, duration) = self
            .with_native_untracked(|s| s.map_or((0, 0.), |s| (s.id, s.duration_ms as f64 / 1000.)));
        let mut items: Vec<_> = self.with_catalog(|session| {
            let Some(session) = session else {
                return Vec::new();
            };
            self.credits.prefs.with(|prefs| {
                session
                    .segments()
                    .visible(prefs, duration)
                    .take(96)
                    .map(|(clip, behavior, policy)| {
                        let [start, end] = behavior.times(duration);
                        let time = match behavior {
                            Behavior::Full => "整段".into(),
                            Behavior::Poi(_) => format_time(start),
                            _ => format!("{}–{}", format_time(start), format_time(end)),
                        };
                        let action = policy.action_label(behavior.action());
                        (start, format!("{time}  {} · {action}", short_label(clip)))
                    })
                    .collect()
            })
        });
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (starts, labels) = items.into_iter().unzip();
        self.credits.targets.replace((id, starts));
        labels
    }

    pub(super) fn choose_marker(self, index: usize) {
        let (id, starts) = self.credits.targets.replace((0, Vec::new()));
        if Some(id) == self.session_id()
            && let Some(&seconds) = starts.get(index)
        {
            self.seek_to(seconds);
        }
    }

    pub(super) fn skip_credits_on_confirm(self) -> bool {
        untracked(move || self.skip_gate().allows_confirm_skip()) && self.skip_credits()
    }

    pub(super) fn skip_credits(self) -> bool {
        let Some(segment) = untracked(move || self.active_skip()) else {
            return false;
        };
        match segment.behavior {
            Behavior::Skip(interval) => self.seek_to(interval.end()),
            Behavior::Mute(interval) => {
                self.credits.run.with(|run| run.manual_mute(interval));
                self.credits.set_muted(true);
            }
            _ => return false,
        }
        self.message(format!(
            "已{}{}",
            segment.behavior.action().label(),
            segment.label
        ));
        true
    }

    pub(super) fn skip_button(self) -> impl IntoElement {
        let ctx = self.shell.ui_ctx;
        let active = computed(move || self.active_skip());
        dynamic(move || {
            let segment = active.get()?;
            let title = format!("{}{}", segment.behavior.action().label(), segment.label);
            Some(
                view()
                    .test_id("skip-credits")
                    .absolute()
                    .right(move || {
                        px(if self.is_fullscreen() {
                            ctx.get().playback_hud_insets().right
                        } else {
                            tokens::space::LG
                        })
                    })
                    .bottom(move || {
                        let base = if self.is_fullscreen() {
                            ctx.get().playback_hud_insets().bottom
                        } else {
                            0.
                        };
                        px(base + if self.chrome.is_visible() { 96. } else { 22. })
                    })
                    .role(AccessibilityRole::Button)
                    .label(title.clone())
                    .rounded(px(tokens::radius::MD))
                    .border(move || px(kit::focus::focus_border_width(ctx.get())))
                    .border_color(tokens::FOCUS_RING)
                    .bg(rgb(tokens::player::SCRIM).opacity(tokens::player::DRAWER_ALPHA))
                    .px(px(tokens::space::MD + 2.))
                    .h(move || {
                        px(tokens::ControlScale::for_distance(ctx.get().distance).pill_height)
                    })
                    .justify_center()
                    .on_press(move || {
                        self.skip_credits();
                    })
                    .child(
                        text(move || skip_button_label(ctx.get(), &title))
                            .text_size(move || {
                                px(tokens::TypeScale::for_distance(ctx.get().distance).label)
                            })
                            .text_color(rgb(tokens::player::INK))
                            .number_of_lines(1),
                    ),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{DeviceKind, InputMode, Inset, UiContext};
    use app_core::segments::{
        Action, Category, CommunitySegment, Interval, PgcSegment, Policy, SegmentSpec,
    };

    fn tv_fullscreen_gate() -> SkipGate {
        SkipGate {
            is_tv: true,
            fullscreen: true,
            surface: PlayerSurface::None,
            tool_focused: false,
            access_limited: false,
            scrubbing: false,
            has_error: false,
            in_pip: false,
            downloading: false,
            pending_seek: false,
        }
    }

    fn policy_ctx(device: DeviceKind, input: InputMode, width: f32, height: f32) -> UiContext {
        UiContext::from_metrics(
            device,
            input,
            Size {
                width: px(width),
                height: px(height),
            },
            Inset::ZERO,
            Some(height),
        )
    }

    #[test]
    fn confirm_skip_gate_allows_only_unobstructed_tv_fullscreen() {
        let base = tv_fullscreen_gate();
        assert!(base.allows_overlay());
        assert!(base.allows_confirm_skip());

        let tv_inline = SkipGate {
            fullscreen: false,
            ..base
        };
        assert!(!tv_inline.allows_overlay());
        assert!(!tv_inline.allows_confirm_skip());

        let tablet_full = SkipGate {
            is_tv: false,
            fullscreen: true,
            ..base
        };
        assert!(tablet_full.allows_overlay());
        assert!(!tablet_full.allows_confirm_skip());

        let tablet_inline = SkipGate {
            is_tv: false,
            fullscreen: false,
            ..base
        };
        assert!(tablet_inline.allows_overlay());
        assert!(!tablet_inline.allows_confirm_skip());

        let blocking_surfaces = [
            PlayerSurface::LockShield,
            PlayerSurface::Settings,
            PlayerSurface::Story,
            PlayerSurface::SleepTimer,
            PlayerSurface::Statistics,
            PlayerSurface::MoreTools,
            PlayerSurface::Drawer(FullscreenDrawerTab::Episodes),
            PlayerSurface::Drawer(FullscreenDrawerTab::Related),
            PlayerSurface::Drawer(FullscreenDrawerTab::Comments),
            PlayerSurface::Drawer(FullscreenDrawerTab::Danmaku),
            PlayerSurface::Menu {
                kind: Menu::Speed,
                parent: None,
            },
            PlayerSurface::Transcript { restore_full: true },
        ];
        for surface in blocking_surfaces {
            let blocked = SkipGate { surface, ..base };
            assert!(!blocked.allows_overlay(), "surface={surface:?}");
            assert!(!blocked.allows_confirm_skip(), "surface={surface:?}");
        }

        for blocked in [
            SkipGate {
                tool_focused: true,
                ..base
            },
            SkipGate {
                access_limited: true,
                ..base
            },
            SkipGate {
                scrubbing: true,
                ..base
            },
            SkipGate {
                has_error: true,
                ..base
            },
            SkipGate {
                in_pip: true,
                ..base
            },
            SkipGate {
                downloading: true,
                ..base
            },
            SkipGate {
                pending_seek: true,
                ..base
            },
        ] {
            assert!(!blocked.allows_overlay());
            assert!(!blocked.allows_confirm_skip());
        }
    }

    #[test]
    fn skip_button_label_matches_platform_and_input_mode() {
        let android_tv = policy_ctx(DeviceKind::AndroidTv, InputMode::DpadRemote, 960., 540.);
        let apple_tv = policy_ctx(DeviceKind::AppleTv, InputMode::SiriRemote, 1038., 584.);
        let tablet_kb = policy_ctx(
            DeviceKind::Handheld,
            InputMode::PointerKeyboard,
            1024.,
            768.,
        );
        let touch = policy_ctx(DeviceKind::Handheld, InputMode::Touch, 1024., 768.);

        assert_eq!(
            skip_button_label(android_tv, "跳过片头"),
            "按确认  跳过片头"
        );
        assert_eq!(skip_button_label(apple_tv, "跳过赞助"), "按确认  跳过赞助");
        assert!(!skip_button_label(apple_tv, "跳过片头").contains("按上键"));
        assert_eq!(skip_button_label(tablet_kb, "跳过片头"), "↑  跳过片头");
        assert_eq!(skip_button_label(touch, "跳过片头"), "跳过片头");
    }

    #[test]
    fn manual_candidate_covers_pgc_and_community_skip_and_mute_segments() -> Result<(), &'static str>
    {
        let mut prefs = Preferences {
            enabled: true,
            opening: Policy::Manual,
            ending: Policy::Manual,
            ..Preferences::default()
        };
        prefs.categories.insert(Category::Sponsor, Policy::Manual);
        prefs.categories.insert(Category::Jumpscare, Policy::Manual);

        let opening = Interval::new(10., 90.).ok_or("opening")?;
        let sponsor = Interval::new(120., 160.).ok_or("sponsor")?;
        let mute = Interval::new(200., 220.).ok_or("mute")?;
        let clips = Clips {
            pgc: vec![PgcSegment {
                kind: PgcKind::Opening,
                interval: opening,
            }],
            community: vec![
                CommunitySegment {
                    spec: SegmentSpec::new(Category::Sponsor, Action::Skip, [120., 160.])
                        .ok_or("sponsor spec")?,
                    uuid: Some("sponsor-1".into()),
                    description: None,
                },
                CommunitySegment {
                    spec: SegmentSpec::new(Category::Jumpscare, Action::Mute, [200., 220.])
                        .ok_or("mute spec")?,
                    uuid: Some("mute-1".into()),
                    description: None,
                },
            ],
        };

        let mut run = SegmentRun::default();
        assert_eq!(manual_candidate(&run, &clips, &prefs, 9.5, 300.), None);
        assert_eq!(
            manual_candidate(&run, &clips, &prefs, 12., 300.),
            Some(Manual {
                label: "片头",
                behavior: Behavior::Skip(opening),
            })
        );
        assert_eq!(manual_candidate(&run, &clips, &prefs, 89.2, 300.), None);
        assert_eq!(manual_candidate(&run, &clips, &prefs, 90., 300.), None);

        assert_eq!(
            manual_candidate(&run, &clips, &prefs, 125., 300.),
            Some(Manual {
                label: "赞助",
                behavior: Behavior::Skip(sponsor),
            })
        );

        assert_eq!(
            manual_candidate(&run, &clips, &prefs, 205., 300.),
            Some(Manual {
                label: "惊吓片段",
                behavior: Behavior::Mute(mute),
            })
        );
        run.manual_mute(mute);
        assert_eq!(manual_candidate(&run, &clips, &prefs, 205., 300.), None);
        Ok(())
    }
}
