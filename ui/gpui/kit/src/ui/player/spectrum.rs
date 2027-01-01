use gpui_kit::{
    App, Bounds, Context, Corners, Div, Entity, Hsla, Render, StyleRefinement, Subscription, Task,
    Window, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};
use media_output::OutputGate;
use ui_core::design::spectrum::{Style, Waveform};

use super::Palette;

const MAX_HEIGHT: f32 = 26.;

struct Spectrum {
    gate: Option<OutputGate>,
    wave: Waveform,
    style: Style,
    stream: Option<(async_channel::Receiver<f32>, Task<()>)>,
    _visibility: Subscription,
}

impl Drop for Spectrum {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Spectrum {
    fn stop(&mut self) {
        if let Some((rx, task)) = self.stream.take() {
            rx.close();
            drop(task);
        }
        self.wave = Waveform::default();
    }

    fn listen(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some(gate) = self.gate.as_ref().filter(|_| visible && !cx.reduce_motion()) else {
            self.stop();
            return;
        };
        if self.stream.is_none() {
            let rx = gate.subscribe_levels();
            let handle = rx.clone();
            let task = cx.spawn(async move |view, cx| {
                while let Ok(level) = rx.recv().await {
                    if view
                        .update(cx, |view, cx| {
                            if cx.reduce_motion() {
                                view.listen(false, cx);
                                cx.notify();
                            } else if view.wave.push(level) {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            self.stream = Some((handle, task));
        }
    }
}

impl Render for Spectrum {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let wave = self.wave;
        let style = self.style;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                for bar in wave.bars(bounds.size.width.into(), bounds.size.height.into(), style) {
                    let origin = point(bounds.left() + px(bar.left), bounds.bottom() - px(bar.height));
                    let bottom = Hsla::from(gpui_kit::rgb(bar.base_color));
                    let top = Hsla::from(gpui_kit::rgb(bar.tip_color));
                    let base = linear_color_stop(bottom.alpha(style.base), 1.);
                    let tip = linear_color_stop(top.alpha(bar.tip), 0.);
                    let gradient = linear_gradient(180., tip, base);
                    let radius = px(bar.radius);
                    let corners = Corners {
                        top_left: radius,
                        top_right: radius,
                        ..Default::default()
                    };
                    let bar = Bounds::new(origin, size(px(bar.width), px(bar.height)));
                    window.paint_quad(fill(bar, gradient).corner_radii(corners));
                }
            },
        )
        .size_full()
    }
}

pub fn spectrum(
    gate: Option<OutputGate>,
    palette: Palette,
    window: &mut Window,
    cx: &mut App,
) -> Option<Div> {
    let gate = gate.filter(|_| !cx.reduce_motion());
    let slot = window.use_keyed_state("audio-spectrum", cx, |_, _| None::<Entity<Spectrum>>);
    let Some(gate) = gate else {
        if let Some(child) = slot.read(cx).clone() {
            child.update(cx, |view, cx| {
                view.gate = None;
                view.listen(false, cx);
            });
        }
        return None;
    };
    let style = palette.spectrum_style();
    let child = if let Some(child) = slot.read(cx).clone() {
        child
    } else {
        let child = cx.new(|cx| Spectrum {
            gate: Some(gate.clone()),
            style,
            wave: Waveform::default(),
            stream: None,
            _visibility: cx.observe_window_visibility(
                window,
                |view: &mut Spectrum, visibility, _, cx| {
                    view.listen(visibility.is_visible(), cx);
                    cx.notify();
                },
            ),
        });
        slot.update(cx, |stored, _| *stored = Some(child.clone()));
        child
    };
    child.update(cx, |view, cx| {
        if !view.gate.as_ref().is_some_and(|current| current.same_player(&gate)) {
            view.stop();
            view.gate = Some(gate);
            cx.notify();
        }
        if view.style != style {
            view.style = style;
            cx.notify();
        }
        view.listen(window.is_visible(), cx);
    });
    Some(
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(MAX_HEIGHT))
            .child(child.cached(StyleRefinement::default().size_full())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_unsubscribes_immediately_when_gate_clears() {
        use gpui_kit::{TestAppContext, TestDispatcher, WindowVisibility};

        struct Host {
            gate: Option<OutputGate>,
        }

        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().children(spectrum(self.gate.clone(), Palette::DARK, window, cx))
            }
        }

        let mut app = TestAppContext::build(TestDispatcher::new(0), None);
        let gate = OutputGate::default();
        let (view, cx) = app.add_window_view(|_, _| Host { gate: Some(gate.clone()) });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(gate.levels_requested());

        cx.update(|window, cx| {
            view.update(cx, |host, cx| {
                host.gate = None;
                cx.notify();
            });
            let _ = window.draw(cx);
            assert!(!gate.levels_requested());
        });
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        cx.simulate_visibility_change(WindowVisibility::Visible);
        assert!(!gate.levels_requested());

        cx.update(|window, cx| {
            view.update(cx, |host, cx| {
                host.gate = Some(gate.clone());
                cx.notify();
            });
            let _ = window.draw(cx);
        });
        assert!(gate.levels_requested());
    }
}
