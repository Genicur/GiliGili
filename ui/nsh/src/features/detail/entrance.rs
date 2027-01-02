use super::*;
use crate::policy::UiContext;
use nsh_core::TransformKind;

impl Navigation {
    pub(in crate::features) fn open_from_card(
        self,
        ctx: UiContext,
        anchor: ElementRef,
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
            self.opening.set(Some(anchor));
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

    pub(super) fn card_page(self, ctx: Memo<UiContext>, page: View) -> View {
        let Some(anchor) = self.opening.get_untracked() else {
            return page;
        };
        let viewport = ctx.get_untracked().viewport;
        if untracked(reduce_motion) || viewport.width.0 <= 0. || viewport.height.0 <= 0. {
            self.finish_opening();
            return page;
        }
        let transition = motion();
        let sx = transition.value(MotionChannel::ScaleX);
        let sy = transition.value(MotionChannel::ScaleY);
        transition.value(MotionChannel::Opacity).set(0.);
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::BoxNone)
            .child(
                view()
                    .test_id("card-window")
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .pointer_events(PointerEvents::BoxNone)
                    .bind_translate_x(&transition.value(MotionChannel::TranslateX))
                    .bind_translate_y(&transition.value(MotionChannel::TranslateY))
                    .bind_transform(TransformKind::ScaleX, &sx)
                    .bind_transform(TransformKind::ScaleY, &sy)
                    .bind_opacity(&transition.value(MotionChannel::Opacity))
                    .child(
                        page.origin_top_left()
                            .bind_transform(TransformKind::ScaleY, &sx.div(&sy)),
                    ),
            )
            .child(when(
                move || self.opening_card(),
                move || {
                    cleanup(move || transition.reset());
                    effect(move || {
                        if ctx.get().viewport != viewport
                            || lifecycle() == Lifecycle::Background
                            || reduce_motion()
                        {
                            self.finish_opening();
                        }
                    });
                    spawn(async move {
                        if let Some(bounds) = anchor.measure().await
                            && bounds.frame.size.width.0 > 0.
                            && bounds.frame.size.height.0 > 0.
                        {
                            let size = bounds.frame.size;
                            let dx = bounds.page.x.0 + (size.width.0 - viewport.width.0) / 2.;
                            let dy = bounds.page.y.0 + (size.height.0 - viewport.height.0) / 2.;
                            let timing = KeyframeTiming::new(240.)
                                .easing(Easing::Bezier(0.32, 0., 0.18, 1.));
                            let enter = MotionSpec::new(timing)
                                .values(MotionChannel::TranslateX, [dx, 0.])
                                .values(MotionChannel::TranslateY, [dy, 0.])
                                .values(
                                    MotionChannel::ScaleX,
                                    [size.width.0 / viewport.width.0, 1.],
                                )
                                .values(
                                    MotionChannel::ScaleY,
                                    [size.height.0 / viewport.height.0, 1.],
                                )
                                .values(MotionChannel::Opacity, [0., 1., 1., 1.]);
                            transition.play(enter).await;
                        }
                        self.finish_opening();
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
                },
            ))
    }
}

pub(super) fn loading(
    ctx: Memo<UiContext>,
    aspect: Option<f32>,
    can_rotate: Memo<bool>,
    nav: Navigation,
    back: impl Fn() + 'static,
) -> View {
    let layout = computed(move || {
        let policy = ctx.get();
        let full = aspect.is_none_or(|aspect| {
            policy.player_starts_fullscreen()
                || policy.auto_fullscreen_on_portrait(aspect)
                || policy.auto_fullscreen_on_landscape(can_rotate.get(), aspect)
        });
        Layout::read(
            policy,
            full,
            aspect.unwrap_or(media_core::playback::ASPECT_RATIO),
        )
    });
    view()
        .test_id("opening-canvas")
        .absolute()
        .left(move || px(layout.get().x))
        .top(move || px(layout.get().y))
        .w(move || px(layout.get().player_w))
        .h(move || px(layout.get().player_h))
        .bg(rgb(tokens::player::CANVAS))
        .items_center()
        .justify_center()
        .child(when(
            move || !nav.opening_card(),
            || kit::controls::loading_spinner(24., || rgb(tokens::player::INK)),
        ))
        .child(
            ui_nsh_widgets::player::hud_icon_button(ctx, BACK, "返回", || false, || false, back)
                .absolute()
                .left(move || px(ctx.get().safe_area.left + tokens::space::XS))
                .top(move || px((ctx.get().safe_area.top - layout.get().y).max(0.))),
        )
}
