use super::*;
use crate::policy::UiContext;
use std::time::Duration;

#[derive(Clone)]
pub(super) struct CardOpening {
    anchor: ElementRef,
    cover: Option<String>,
    aspect: Option<f32>,
}

impl Navigation {
    pub(in crate::features) fn open_from_card(
        self,
        ctx: UiContext,
        anchor: ElementRef,
        cover: Option<String>,
        link: &app_core::links::VideoLink,
    ) {
        if ctx.phone_orientation() == Some(PhoneOrientation::Portrait)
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
                aspect: None,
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
        let fade = animated_value(1.);
        view()
            .flex_1()
            .style_when(move || self.opening_card(), |s| s.z_index(1).bg(tokens::BG))
            .bind_opacity(&fade)
            .child(feed)
            .child(when(
                move || self.opening_card(),
                move || self.card_overlay(ctx, fade),
            ))
    }

    fn card_overlay(self, ctx: Memo<UiContext>, fade: AnimatedValue) -> View {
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
                    )
                });
                origin.set(Some(position.unwrap_or((
                    policy.viewport.width.0 / 2.,
                    policy.viewport.height.0 / 2.,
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
                let position @ (x, y, width) = origin.get()?;
                if let Some(aspect) = card.aspect {
                    if width > 0.
                        && let Some(cover) = card.cover
                    {
                        return Some(self.expand_card(policy, position, aspect, cover, fade));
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
        (x, y, width): (f32, f32, f32),
        aspect: f32,
        cover: String,
        fade: AnimatedValue,
    ) -> View {
        let (above, below) = player::opening_insets(ctx, aspect);
        let w = ctx.viewport.width.0;
        let room = ctx.viewport.height.0 - above - below;
        let h = (w / aspect).min(room);
        let center = above + room / 2.;
        let progress = animated_value(0.);
        let scale = (width * 0.62 / w.min(h * aspect)).clamp(0.1, 0.65);
        let animation = progress.timing(1., 240., Easing::Bezier(0.32, 0., 0.18, 1.));
        spawn(async move {
            animation.await;
            fade.timing(0., 60., Easing::EaseOut).await;
            self.finish_opening();
        });
        cleanup(move || {
            progress.stop();
            fade.stop();
            fade.set(1.);
        });
        view()
            .test_id("opening-portrait")
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .bg(rgb(tokens::player::CANVAS))
                    .bind_opacity(&progress.interpolate(&[0., 0.9], &[0., 1.])),
            )
            .child(
                view()
                    .absolute()
                    .left(px((w - h * aspect) / 2.))
                    .top(px(center - h / 2.))
                    .w(px(h * aspect))
                    .h(px(h))
                    .bind_opacity(&progress.interpolate(&[0., 0.14], &[0., 1.]))
                    .bind_translate_x(&progress.interpolate(&[0., 1.], &[x - w / 2., 0.]))
                    .bind_translate_y(&progress.interpolate(&[0., 1.], &[y - center, 0.]))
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
            if !policy.auto_fullscreen_on_portrait(aspect) || reduce_motion() {
                nav.finish_opening();
            } else if player.is_fullscreen() && card.aspect.is_none() {
                card.aspect = Some(aspect);
                nav.opening.set(Some(card));
            }
        });
    }
}
