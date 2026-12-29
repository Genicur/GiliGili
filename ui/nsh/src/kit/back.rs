use super::{UiContext, sheet::SheetPresentation};
use nsh_core::{
    platform::{Lifecycle, Os},
    prelude::*,
};
use std::rc::Rc;
use ui_nsh_widgets::sheet::SheetLayout;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Layer {
    Still(Memo<bool>),
    PaneWhen(Memo<bool>),
    Route,
    Page,
    Pane,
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

type Handler = Rc<dyn Fn() -> bool>;

#[derive(Clone, Copy)]
struct Back {
    handlers: Stored<Vec<Handler>>,
    layers: Stored<Vec<(AnimatedValue, Layer)>>,
    active: Stored<Option<(AnimatedValue, Layer)>>,
    drag: AnimatedValue,
    committing: Stored<bool>,
    preview: Signal<bool>,
    edge: Stored<f32>,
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
        active: stored(None),
        drag: animated_value(0.),
        committing: stored(false),
        preview: signal(false),
        edge: stored(1.),
    };
    provide_context(back);
    nsh_core::prelude::on_back_press(move || back.press());
    let start = move |edge| back.start(!blocked() && !reduce_motion(), edge);
    let window = computed(move || (ctx.get().viewport, lifecycle(), reduce_motion()));
    let previous = stored(window.get_untracked());
    effect(move || {
        let next = window.get();
        if previous.replace(next) != next {
            back.reset();
        }
    });
    if try_os() == Some(Os::Ios) {
        return view
            .pan_enabled(enabled)
            .pan_activation(PanActivation::default().edge(PanEdge::Left))
            .pan_values(Some(&back.drag), None)
            .on_pan_start(move |_: &PanEvent| start(None))
            .on_pan_end(move |event: &PanEvent| {
                if commits(event.translation.x.0, event.velocity_x, event.cancelled) {
                    back.press();
                } else {
                    back.cancel();
                }
            });
    }
    on_back_progress(move |event| match event.phase {
        BackPhase::Start => start(event.edge),
        BackPhase::Move if back.active.get().is_some() && !back.committing.get() => {
            back.drag
                .set(back.edge.get() * event.progress.0.clamp(0., 1.) * DISTANCE);
        }
        BackPhase::Cancel => back.cancel(),
        _ => {}
    });
    view
}

fn commits(dx: f32, velocity: f32, cancelled: bool) -> bool {
    !cancelled && dx >= 14. && velocity > -180. && (dx >= 76. || velocity >= 650.)
}

impl Back {
    fn reset(self) {
        if let Some((gate, _)) = self.active.replace(None) {
            gate.set(0.);
        }
        self.committing.replace(false);
        self.drag.set(0.);
        self.preview.set(false);
    }

    fn top(self) -> Option<(AnimatedValue, Layer)> {
        self.layers.with(|layers| {
            layers.iter().rev().copied().find(|(_, layer)| match layer {
                Layer::Still(visible) | Layer::PaneWhen(visible) => visible.get_untracked(),
                _ => true,
            })
        })
    }

    fn start(self, animate: bool, edge: Option<PanEdge>) {
        self.reset();
        if animate
            && let Some(target) = self.top()
            && !matches!(target.1, Layer::Still(_))
        {
            self.edge.replace(if edge == Some(PanEdge::Right) {
                -1.
            } else {
                1.
            });
            target.0.set(1.);
            self.active.replace(Some(target));
            self.preview.set(target.1 == Layer::Page);
        }
    }

    fn cancel(self) {
        let end = self.drag.timing(0., 125., Easing::EaseOut);
        spawn(async move {
            if end.await {
                self.reset();
            }
        });
    }

    fn dispatch(self) -> bool {
        self.handlers.get().iter().rev().any(|f| f())
    }

    fn press(self) -> bool {
        if self.committing.get() {
            return true;
        }
        let Some(target) = self.active.get() else {
            self.drag.set(0.);
            return self.dispatch();
        };
        if self.top() != Some(target) {
            self.reset();
            return true;
        }
        if matches!(
            target.1,
            Layer::Page | Layer::Bottom | Layer::Drawer | Layer::Dialog
        ) {
            self.committing.replace(true);
            let handlers = self.handlers.get();
            let duration = if target.1 == Layer::Page { 155. } else { 130. };
            let exit = self.drag.timing(
                self.edge.get() * DISTANCE * 2.,
                duration,
                Easing::Bezier(0.2, 0., 0., 1.),
            );
            spawn(async move {
                if exit.await && self.active.get() == Some(target) {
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
        } else {
            let handled = self.dispatch();
            self.cancel();
            handled
        }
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

pub(crate) fn previewing() -> bool {
    use_context::<Back>().is_some_and(|back| back.preview.get())
}

pub(crate) fn stationary(visible: impl Fn() -> bool + 'static) {
    let _ = register(Layer::Still(computed(visible)));
}

pub(crate) fn page(view: View) -> View {
    layer(view, Layer::Page)
}

pub(crate) fn route(view: View) -> View {
    layer(view, Layer::Route)
}

pub(crate) fn pane(view: View) -> View {
    layer(view, Layer::Pane)
}

fn register(kind: Layer) -> Option<AnimatedNode> {
    let back = use_context::<Back>()?;
    let gate = animated_value(0.);
    let target = (gate, kind);
    back.layers.with(|layers| layers.push(target));
    cleanup(move || {
        back.layers.with(|v| v.retain(|t| *t != target));
        if back.active.get() == Some(target) {
            back.reset();
        }
    });
    Some(back.drag.mul(&gate).div(DISTANCE))
}

pub(crate) fn sheet(
    ctx: Memo<UiContext>,
    layout: Memo<SheetLayout>,
    build: impl FnOnce(View) -> View,
) -> View {
    let presentation = layout.get_untracked().presentation;
    let panel = super::transition::enter_sheet(ctx, presentation);
    let Some(delta) = register(presentation.into()) else {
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
    let progress = delta.interpolate(&[-2., 0., 2.], &[2., 0., 2.]);
    let offset = progress.interpolate(&[0., 1., 2.], &[0., 44., 126.]);
    let y = offset.mul(&vertical);
    build(panel.bind_translate_x(&offset.sub(&y)).bind_translate_y(&y))
        .bind_opacity(&progress.interpolate(&[0., 1., 2.], &[1., 0.96, 0.]))
}

pub(crate) fn layer(view: View, kind: Layer) -> View {
    let Some(delta) = register(kind) else {
        return view;
    };
    let progress = delta.interpolate(&[-2., 0., 2.], &[2., 0., 2.]);
    match kind {
        Layer::Still(_) => view,
        Layer::Page | Layer::Route => {
            let apple = kind == Layer::Page && try_os() == Some(Os::Ios);
            let travel = if apple { 180. } else { 22. };
            let scale = if apple { 1. } else { 0.965 };
            let view = view
                .bind_translate_x(&delta.mul(travel))
                .bind_scale(&progress.interpolate(&[0., 1.], &[1., scale]));
            if kind == Layer::Page {
                view.bind_opacity(&progress.interpolate(&[0., 1., 2.], &[1., 1., 0.]))
                    .rounded(move || px(if !apple && previewing() { 12. } else { 0. }))
                    .overflow_hidden()
            } else {
                view
            }
        }
        Layer::Pane | Layer::PaneWhen(_) => view.bind_translate_x(&delta.mul(16.)),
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
    use nsh_engine::EngineConfig;
    use nsh_testing::{DragOptions, Headless, windowed_root};

    #[component]
    fn Fixture() -> impl IntoElement {
        let ctx = computed(|| {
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
        });
        let open = signal(true);
        let returned = signal(false);
        let root = root(view().size_full(), ctx, || true, || false);
        on_back_press(move || {
            returned.set(true);
            true
        });
        root.child(
            page(view())
                .size_full()
                .child(view().test_id("edge").w(px(12.)).h(px(80.)))
                .child(when(returned, || text("returned")))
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
        ui.back()?;
        ui.wait_for("text:returned")?;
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
