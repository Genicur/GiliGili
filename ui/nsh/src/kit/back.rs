use super::{UiContext, sheet::SheetPresentation};
use nsh_core::{
    platform::{Lifecycle, Os},
    prelude::*,
};
use std::rc::Rc;
use ui_nsh_widgets::sheet::SheetLayout;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Layer {
    Bottom,
    Drawer,
    Dialog,
}

impl From<SheetPresentation> for Layer {
    fn from(value: SheetPresentation) -> Self {
        match value {
            SheetPresentation::BottomSheet => Self::Bottom,
            SheetPresentation::RightDrawer => Self::Drawer,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Stationary(Memo<bool>),
    Animated(Preview),
}

#[derive(Clone, Copy, PartialEq)]
struct Preview {
    gate: AnimatedValue,
    page: Option<Memo<bool>>,
}

type Handler = Rc<dyn Fn() -> bool>;

#[derive(Clone, Copy)]
struct Back {
    handlers: Stored<Vec<Handler>>,
    layers: Stored<Vec<Target>>,
    active: Signal<Option<Preview>>,
    drag: AnimatedValue,
    direction: AnimatedValue,
    committing: Stored<bool>,
    returning: Stored<bool>,
}

const DISTANCE: f32 = 200.;

pub(crate) fn root(
    view: View,
    ctx: Memo<UiContext>,
    enabled: impl Fn() -> bool + Copy + 'static,
    blocked: impl Fn() -> bool + Copy + 'static,
) -> View {
    if ctx.get_untracked().is_tv() {
        return view;
    }
    let back = Back {
        handlers: stored(Vec::new()),
        layers: stored(Vec::new()),
        active: signal(None),
        drag: animated_value(0.),
        direction: animated_value(1.),
        committing: stored(false),
        returning: stored(false),
    };
    provide_context(back);
    let start = move |edge| back.start(!blocked() && !reduce_motion(), edge);
    let window = computed(move || (ctx.get().viewport, lifecycle(), reduce_motion()));
    let previous = stored(window.get_untracked());
    effect(move || {
        let next = window.get();
        if previous.replace(next) != next {
            back.reset();
        }
    });
    let os = try_os();
    if os == Some(Os::Ios) {
        nsh_core::prelude::on_back_press(move || back.press());
        return view
            .pan_enabled(enabled)
            .pan_activation(PanActivation::default().edge(PanEdge::Left))
            .pan_values(Some(&back.drag), None)
            .on_pan_start(move |_: &PanEvent| start(Some(PanEdge::Left)))
            .on_pan_end(move |event: &PanEvent| {
                if commits(event.translation.x.0, event.velocity_x, event.cancelled) {
                    back.press();
                } else {
                    back.cancel();
                }
            });
    }
    let owner = Owner::current();
    effect(move || {
        if os == Some(Os::Android) && !enabled() {
            back.reset();
            return;
        }
        nsh_core::prelude::on_back_press(move || owner.run(|| back.press()));
        on_back_progress(move |event| match event.phase {
            BackPhase::Start => start(event.edge),
            BackPhase::Move if back.active.get_untracked().is_some() && !back.committing.get() => {
                back.drag.set(event.progress.0.clamp(0., 1.) * DISTANCE);
            }
            BackPhase::Cancel => back.cancel(),
            _ => {}
        });
    });
    view
}

fn commits(dx: f32, velocity: f32, cancelled: bool) -> bool {
    !cancelled && dx >= 14. && velocity > -180. && (dx >= 76. || velocity >= 650.)
}

impl Back {
    fn reset(self) {
        if let Some(target) = self.active.get_untracked() {
            target.gate.set(0.);
            self.active.set(None);
        }
        self.committing.replace(false);
        self.drag.set(0.);
    }

    fn register(self, target: Target) {
        self.layers.with(|layers| layers.push(target));
        cleanup(move || {
            self.layers.with(|v| v.retain(|t| *t != target));
            if let Target::Animated(preview) = target
                && self.active.get_untracked() == Some(preview)
            {
                self.reset();
            }
        });
    }

    fn top(self) -> Option<Preview> {
        self.layers.with(|layers| {
            for target in layers.iter().rev() {
                match target {
                    Target::Stationary(visible) if visible.get_untracked() => break,
                    Target::Stationary(_) => continue,
                    Target::Animated(preview) => {
                        return preview
                            .page
                            .is_none_or(|enabled| enabled.get_untracked())
                            .then_some(*preview);
                    }
                }
            }
            None
        })
    }

    fn start(self, animate: bool, edge: Option<PanEdge>) {
        self.reset();
        if animate && let Some(target) = self.top() {
            if target.page.is_some() {
                self.direction.set(if edge == Some(PanEdge::Right) {
                    -1.
                } else {
                    1.
                });
            }
            target.gate.set(1.);
            self.active.set(Some(target));
        }
    }

    fn cancel(self) {
        if self.active.get_untracked().is_none() {
            self.drag.set(0.);
            return;
        }
        let end = self.drag.timing(0., 125., Easing::EaseOut);
        spawn(async move {
            if end.await {
                self.reset();
            }
        });
    }

    fn dispatch(self) -> bool {
        self.returning.replace(true);
        after_answer(move || {
            self.returning.replace(false);
        });
        self.handlers.get().iter().rev().any(|f| f())
    }

    fn press(self) -> bool {
        if self.committing.get() {
            return true;
        }
        let Some(target) = self.active.get_untracked() else {
            self.drag.set(0.);
            return self.dispatch();
        };
        if self.top() != Some(target) {
            self.reset();
            return true;
        }
        self.committing.replace(true);
        let handlers = self.handlers.get();
        let exit = self
            .drag
            .timing(DISTANCE * 2., 130., Easing::Bezier(0.2, 0., 0., 1.));
        spawn(async move {
            if exit.await && self.active.get_untracked() == Some(target) {
                self.reset();
                if lifecycle() != Lifecycle::Background
                    && self.top() == Some(target)
                    && self.handlers.with(|current| {
                        current.len() == handlers.len()
                            && current.iter().zip(&handlers).all(|(a, b)| Rc::ptr_eq(a, b))
                    })
                {
                    self.dispatch();
                }
            }
        });
        true
    }
}

pub(crate) fn on_back_press(f: impl Fn() -> bool + 'static) {
    let Some(back) = use_context::<Back>() else {
        return nsh_core::prelude::on_back_press(f);
    };
    let owner = Owner::current();
    let handler: Handler = Rc::new(move || owner.is_live() && owner.run(&f));
    back.handlers.with(|v| v.push(handler.clone()));
    cleanup(move || {
        back.handlers
            .with(|v| v.retain(|h| !Rc::ptr_eq(h, &handler)))
    });
}

pub(crate) fn dispatch() -> bool {
    use_context::<Back>().is_some_and(Back::press)
}

pub(super) fn returning() -> bool {
    use_context::<Back>().is_some_and(|back| back.returning.get())
}

pub(crate) fn stationary(visible: impl Fn() -> bool + 'static) {
    if let Some(back) = use_context::<Back>() {
        back.register(Target::Stationary(computed(visible)));
    }
}

pub(crate) fn page(view: View) -> View {
    stationary(|| true);
    view
}

pub(crate) fn previewing_page() -> bool {
    use_context::<Back>().is_some_and(|back| {
        back.active
            .get()
            .is_some_and(|target| target.page.is_some())
    })
}

pub(crate) fn sliding_page(view: View, enabled: impl Fn() -> bool + 'static) -> View {
    let Some(back) = use_context::<Back>() else {
        return view;
    };
    let eligible = computed(move || keyboard_height().0 <= 0. && enabled());
    let progress = progress(back, Some(eligible));
    let offset = progress.interpolate(&[0., 1., 2.], &[0., 48., 120.]);
    view.bind_translate_x(&offset.mul(&back.direction))
        .bind_scale(&progress.interpolate(&[0., 1., 2.], &[1., 0.96, 0.94]))
        .bind_opacity(&progress.interpolate(&[0., 1., 2.], &[1., 1., 0.]))
}

fn progress(back: Back, page: Option<Memo<bool>>) -> AnimatedNode {
    let gate = animated_value(0.);
    back.register(Target::Animated(Preview { gate, page }));
    back.drag
        .mul(&gate)
        .interpolate(&[-2. * DISTANCE, 0., 2. * DISTANCE], &[2., 0., 2.])
}

fn overlay_progress() -> Option<AnimatedNode> {
    use_context::<Back>().map(|back| progress(back, None))
}

pub(crate) fn sheet(
    ctx: Memo<UiContext>,
    layout: Memo<SheetLayout>,
    build: impl FnOnce(View) -> View,
) -> View {
    let presentation = layout.get_untracked().presentation;
    let panel = super::transition::enter_sheet(ctx, presentation);
    let Some(progress) = overlay_progress() else {
        return build(panel);
    };
    let vertical = animated_value(0.);
    effect(move || {
        vertical.set(
            if layout.get().presentation == SheetPresentation::BottomSheet {
                1.
            } else {
                0.
            },
        );
    });
    let offset = progress.interpolate(&[0., 1., 2.], &[0., 44., 126.]);
    let y = offset.mul(&vertical);
    build(panel.bind_translate_x(&offset.sub(&y)).bind_translate_y(&y))
        .bind_opacity(&progress.interpolate(&[0., 1., 2.], &[1., 0.96, 0.]))
}

pub(crate) fn layer(view: View, kind: Layer) -> View {
    let Some(progress) = overlay_progress() else {
        return view;
    };
    match kind {
        Layer::Bottom | Layer::Drawer => {
            let movement = progress.interpolate(&[0., 1., 2.], &[0., 44., 126.]);
            let view = view.bind_opacity(&progress.interpolate(&[0., 1., 2.], &[1., 1., 0.]));
            if kind == Layer::Bottom {
                view.bind_translate_y(&movement)
            } else {
                view.bind_translate_x(&movement)
            }
        }
        Layer::Dialog => view
            .bind_scale(&progress.interpolate(&[0., 1., 2.], &[1., 0.97, 0.93]))
            .bind_opacity(&progress.interpolate(&[0., 1., 2.], &[1., 0.95, 0.])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{DeviceKind, InputMode, Inset};
    use nsh_core::{MountItem, animation::AnimationOp};
    use nsh_engine::EngineConfig;
    use nsh_testing::{DragOptions, Headless, windowed_root};

    fn phone() -> Memo<UiContext> {
        computed(|| {
            UiContext::from_metrics(
                DeviceKind::Handheld,
                InputMode::Touch,
                Size {
                    width: px(390.),
                    height: px(820.),
                },
                Inset::ZERO,
                None,
            )
        })
    }

    #[component]
    fn Fixture() -> impl IntoElement {
        let ctx = phone();
        let open = signal(true);
        let returned = signal(false);
        let root = root(view().size_full(), ctx, || true, || false);
        on_back_press(move || {
            returned.set(true);
            true
        });
        root.child(
            page(view())
                .map(crate::kit::transition::changes(
                    ctx,
                    move || returned.get(),
                    crate::kit::transition::ordered,
                ))
                .size_full()
                .child(view().test_id("edge").w(px(12.)).h(px(80.)))
                .child(when(returned, move || {
                    text("returned").on_press(move || returned.set(false))
                }))
                .child(when(open, move || {
                    on_back_press(move || {
                        open.set(false);
                        true
                    });
                    layer(view(), Layer::Drawer)
                        .test_id("drawer")
                        .size(px(100.))
                })),
        )
    }

    fn watch_animations(ui: &mut Headless) -> std::sync::mpsc::Receiver<()> {
        let (send, animations) = std::sync::mpsc::channel();
        ui.observe(move |_, batch| {
            for item in &batch.items {
                if matches!(
                    item,
                    MountItem::Animation(
                        AnimationOp::Start { .. } | AnimationOp::StartComposite { .. }
                    )
                ) {
                    let _ = send.send(());
                }
            }
        });
        animations
    }

    #[test]
    fn predictive_back_animates_only_the_drawer() -> Result<(), String> {
        let mut config = EngineConfig::new(windowed_root::<Fixture>());
        config.environment.os = Os::Android;
        let mut ui = Headless::start(config).map_err(|e| e.to_string())?;
        ui.first_render()?;
        let animations = watch_animations(&mut ui);
        let swipe = |ui: &mut Headless, edge, end| {
            for (phase, progress) in [(BackPhase::Start, 0.), (BackPhase::Move, 0.7), (end, 0.7)] {
                ui.engine().control().dispatch_event(
                    nsh_core::ROOT_ID,
                    nsh_core::EventKind::BackProgress,
                    BackProgressEvent::new(phase, Percentage(progress), Some(edge)).payload(),
                );
            }
            ui.settle()
        };
        assert!(swipe(&mut ui, PanEdge::Right, BackPhase::End));
        ui.back()?;
        assert!(!ui.screen().matches("id:drawer")?);
        assert!(animations.try_iter().count() > 0);
        assert!(swipe(&mut ui, PanEdge::Left, BackPhase::Cancel));
        assert!(!ui.screen().matches("text:returned")?);
        assert!(swipe(&mut ui, PanEdge::Right, BackPhase::End));
        ui.back()?;
        assert!(ui.screen().matches("text:returned")?);
        assert!(animations.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn edge_drag_cancels_or_closes_only_the_top_layer() -> Result<(), String> {
        let mut config = EngineConfig::new(windowed_root::<Fixture>());
        config.environment.os = Os::Ios;
        let mut ui = Headless::start(config).map_err(|e| e.to_string())?;
        ui.first_render()?;
        ui.drag_and_hold("id:edge", point(px(32.), px(0.)), DragOptions::default())?;
        ui.drop_held()?;
        ui.wait(std::time::Duration::from_millis(200))?;
        assert!(ui.screen().matches("id:drawer")?);
        ui.drag("id:edge", point(px(142.), px(1.)), DragOptions::default())?;
        ui.wait_for_gone("id:drawer", std::time::Duration::from_secs(1))?;
        assert!(!ui.screen().matches("text:returned")?);
        let animations = watch_animations(&mut ui);
        ui.drag_and_hold("id:edge", point(px(32.), px(0.)), DragOptions::default())?;
        ui.drop_held()?;
        assert!(!ui.screen().matches("text:returned")?);
        ui.drag_and_hold("id:edge", point(px(142.), px(0.)), DragOptions::default())?;
        assert!(!ui.screen().matches("text:returned")?);
        ui.drop_held()?;
        ui.wait_for("text:returned")?;
        assert!(animations.try_recv().is_err());
        ui.press("text:returned")?;
        assert!(animations.try_recv().is_ok());
        ui.back()?;
        ui.wait_for("text:returned")?;
        Ok(())
    }

    #[test]
    fn ios_page_preview_follows_the_drag_and_respects_reduced_motion() -> Result<(), String> {
        #[component]
        fn Page() -> impl IntoElement {
            let root = root(view().size_full(), phone(), || true, || false);
            let open = signal(true);
            on_back_press(move || {
                open.set(false);
                true
            });
            root.child(when(open, || {
                sliding_page(view(), || true)
                    .size_full()
                    .child(view().test_id("edge").w(px(12.)).h(px(80.)))
                    .child(when(previewing_page, || text("preview")))
            }))
        }
        let mut config = EngineConfig::new(windowed_root::<Page>());
        config.environment.os = Os::Ios;
        let mut ui = Headless::start(config).map_err(|e| e.to_string())?;
        ui.first_render()?;
        ui.drag_and_hold("id:edge", point(px(32.), px(0.)), DragOptions::default())?;
        ui.wait_for("text:preview")?;
        ui.drop_held()?;
        ui.wait_for_gone("text:preview", std::time::Duration::from_secs(1))?;
        ui.set_environment("reduce motion", |env| env.reduce_motion = true)?;
        ui.drag_and_hold("id:edge", point(px(142.), px(0.)), DragOptions::default())?;
        assert!(!ui.screen().matches("text:preview")?);
        ui.drop_held()?;
        ui.wait_for_gone("id:edge", std::time::Duration::from_secs(1))?;
        Ok(())
    }

    #[test]
    fn returning_to_the_edge_or_losing_the_touch_never_commits() {
        assert!(!commits(160., -300., false));
        assert!(!commits(160., 1200., true));
        assert!(!commits(4., 1100., false));
        assert!(commits(90., 20., false));
        assert!(commits(32., 920., false));
    }
}
