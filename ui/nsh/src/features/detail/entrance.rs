use super::*;
use crate::policy::UiContext;
use std::time::Duration;

#[derive(Clone)]
pub(super) struct CardOpening {
    anchor: ElementRef,
    cover: Option<String>,
    target: Option<OpeningTarget>,
}

#[derive(Clone, Copy)]
struct OpeningTarget {
    layout: Layout,
    aspect: f32,
    fullscreen: bool,
}

impl Navigation {
    pub(in crate::features) fn open_from_card(
        self,
        ctx: UiContext,
        anchor: ElementRef,
        cover: Option<String>,
        link: &app_core::links::VideoLink,
    ) {
        if ctx.phone_orientation().is_some()
            && !ctx.multi_window
            && self.route.with_untracked(|route| {
                matches!(route, DetailRoute::Open {
                    target: Target::Online(target),
                    launch: LaunchMode::Fresh { start_audio: false, .. },
                    ..
                } if target == link)
            })
        {
            self.opening.set(Some(CardOpening {
                anchor,
                cover,
                target: None,
            }));
        }
    }

    pub(in crate::features) fn opening_card(self) -> bool {
        self.opening.with(Option::is_some)
    }

    pub(super) fn finish_opening(self) {
        if self.opening.with_untracked(Option::is_some) {
            self.opening.set(None);
        }
    }

    pub(in crate::features) fn card_layer(self, ctx: Memo<UiContext>, feed: View) -> View {
        if !ctx.get_untracked().is_phone() || crate::terminal() {
            return feed;
        }
        let progress = animated_value(0.);
        view()
            .flex_1()
            .style_when(move || self.opening_card(), |s| s.z_index(1))
            .child(
                view()
                    .flex_1()
                    .style_when(move || self.opening_card(), |s| s.bg(tokens::BG))
                    .bind_opacity(&progress.interpolate(&[0., 0.8], &[1., 0.]))
                    .child(feed),
            )
            .child(when(
                move || self.opening_card(),
                move || self.card_overlay(ctx, progress),
            ))
    }

    fn card_overlay(self, ctx: Memo<UiContext>, progress: AnimatedValue) -> View {
        let policy = ctx.get_untracked();
        let origin = signal(None);
        let show_spinner = signal(false);
        if let Some(anchor) = self
            .opening
            .with_untracked(|card| card.as_ref().map(|c| c.anchor))
        {
            spawn(async move {
                let position = anchor.measure().await.map(|bounds| {
                    let size = bounds.frame.size;
                    (
                        bounds.page.x.0 + size.width.0 / 2.,
                        bounds.page.y.0 + size.height.0 / 2.,
                        size.width.0,
                        size.height.0,
                    )
                });
                origin.set(Some(position.unwrap_or((
                    policy.viewport.width.0 / 2.,
                    policy.viewport.height.0 / 2.,
                    0.,
                    0.,
                ))));
                timer(Duration::from_millis(140)).await;
                show_spinner.set(true);
            });
        }
        effect(move || {
            if ctx.get().viewport != policy.viewport || lifecycle() == Lifecycle::Background {
                self.finish_opening();
            }
        });
        view()
            .absolute()
            .inset_0()
            .test_id("opening-card")
            .role(AccessibilityRole::Button)
            .label("取消打开视频")
            .on_press(|| {
                kit::back::dispatch();
            })
            .child(dynamic(move || {
                let card = self.opening.get()?;
                let position @ (x, y, width, height) = origin.get()?;
                if let Some(target) = card.target {
                    if width > 0.
                        && height > 0.
                        && let Some(cover) = card.cover
                    {
                        return Some(self.expand_card(policy, position, target, cover, progress));
                    }
                    self.finish_opening();
                    return None;
                }
                show_spinner.get().then(|| {
                    view()
                        .absolute()
                        .left(px(x - 18.))
                        .top(px(y - 18.))
                        .size(px(36.))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(rgb(tokens::player::CANVAS).opacity(0.6))
                        .child(kit::controls::loading_spinner(22., || {
                            rgb(tokens::player::INK)
                        }))
                })
            }))
    }

    fn expand_card(
        self,
        ctx: UiContext,
        (x, y, width, height): (f32, f32, f32, f32),
        target: OpeningTarget,
        cover: String,
        progress: AnimatedValue,
    ) -> View {
        let OpeningTarget {
            layout,
            aspect,
            fullscreen,
        } = target;
        let portrait = fullscreen && ctx.portrait_player(aspect);
        let (above, below) = if portrait {
            player::opening_insets(ctx, aspect)
        } else {
            (0., 0.)
        };
        let room = layout.player_h - above - below;
        let (w, h) = if fullscreen {
            let h = (layout.player_w / aspect).min(room);
            (h * aspect, h)
        } else {
            (layout.player_w, room)
        };
        let center_x = layout.x + layout.player_w / 2.;
        let center_y = layout.y + above + room / 2.;
        let scale = (width / w).min(height / h).clamp(0.1, 1.);
        let animation = progress.timing(1., 240., Easing::Bezier(0.32, 0., 0.18, 1.));
        spawn(async move {
            animation.await;
            self.finish_opening();
        });
        cleanup(move || {
            progress.stop();
            progress.set(0.);
        });
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .child(
                view()
                    .test_id(if portrait {
                        "opening-portrait"
                    } else if fullscreen {
                        "opening-fullscreen"
                    } else {
                        "opening-inline"
                    })
                    .absolute()
                    .left(px(center_x - w / 2.))
                    .top(px(center_y - h / 2.))
                    .w(px(w))
                    .h(px(h))
                    .bind_opacity(&progress.interpolate(&[0., 0.14, 0.8, 1.], &[0., 1., 1., 0.]))
                    .bind_translate_x(&progress.interpolate(&[0., 1.], &[x - center_x, 0.]))
                    .bind_translate_y(&progress.interpolate(&[0., 1.], &[y - center_y, 0.]))
                    .child(
                        view()
                            .size_full()
                            .overflow_hidden()
                            .bind_scale(&progress.interpolate(&[0., 1.], &[scale, 1.]))
                            .child(
                                image(ImageSrc::from(cover))
                                    .size_full()
                                    .object_fit(ResizeMode::Cover)
                                    .fade_duration(0.)
                                    .on_error(move |_: &str| self.finish_opening())
                                    .bind_scale(&progress.interpolate(&[0., 1.], &[1.12, 1.])),
                            ),
                    ),
            )
    }
}

impl Details {
    pub(super) fn bind_card_opening(self) {
        let nav = self.nav;
        if !nav.opening.with_untracked(Option::is_some) {
            return;
        }
        let detail = self.data.get();
        if !detail.is_upload() || detail.video.interactive {
            nav.finish_opening();
            return;
        }
        let known = detail.opening_aspect();
        effect(move || {
            let Some(mut card) = nav.opening.get() else {
                return;
            };
            let policy = self.shell.policy();
            let player = self.player;
            if player.opening_stopped()
                || player.audio_only()
                || self.shell.in_pip.get()
                || keyboard_height().0 > policy.safe_area.bottom
            {
                nav.finish_opening();
                return;
            }
            let Some(aspect) = player.rendered_aspect().or(known) else {
                return;
            };
            if reduce_motion() || !aspect.is_finite() || aspect <= 0. {
                nav.finish_opening();
            } else if card.target.is_none()
                && (!policy.auto_fullscreen_on_portrait(aspect) || player.is_fullscreen())
            {
                card.target = Some(OpeningTarget {
                    layout: self.layout.get(),
                    aspect,
                    fullscreen: self.player_fills_window(),
                });
                nav.opening.set(Some(card));
            }
        });
    }
}
