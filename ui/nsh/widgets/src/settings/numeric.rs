use crate::{
    icons::{UNDO, icon},
    tokens,
};
use nsh_core::prelude::*;

pub(super) const RESET_WIDTH: f32 = 35.;

#[derive(Clone, Copy)]
pub enum ReadoutStyle {
    Trailing,
    Stepper,
}

impl ReadoutStyle {
    fn align<S: Styled>(self, field: S) -> S {
        match self {
            Self::Trailing => field.text_right(),
            Self::Stepper => field.text_center(),
        }
    }
}

pub fn numeric_readout(
    id: &str,
    title: &str,
    style: ReadoutStyle,
    value: impl Fn() -> String + Copy + 'static,
    raw: impl Fn() -> String + Copy + 'static,
    enabled: impl Fn() -> bool + Copy + 'static,
    commit: impl Fn(&str) + Copy + 'static,
) -> View {
    let terminal = crate::is_terminal();
    let cell = nsh_core::element::cell_size().unwrap_or(Size::new(px(8.), px(16.)));
    let editing = signal(false);
    let input_id = format!("{id}-input");
    let value_id = format!("{id}-value");
    let label = format!("精调{title}");
    let input_label = label.clone();
    view()
        .flex_none()
        .w(px(58.))
        .h(if terminal {
            cell.height
        } else {
            px(tokens::MIN_TOUCH_TARGET)
        })
        .text_color(tokens::INK)
        .child(
            when(editing, move || {
                let initial = untracked(raw);
                style
                    .align(nsh_core::element::input())
                    .test_id(&input_id)
                    .label(input_label.clone())
                    .size_full()
                    .min_w_0()
                    .px(px(if terminal { 0. } else { 2. }))
                    .rounded(px(tokens::radius::XS))
                    .bg(tokens::INPUT)
                    .when(!terminal, |v| v.border_1().border_color(tokens::FOCUS_RING))
                    .text_size(px(13.))
                    .tabular_nums()
                    .text_color(tokens::ACCENT)
                    .auto_correct(false)
                    .auto_focus(true)
                    .select_text_on_focus(true)
                    .keyboard_type(nsh_core::KeyboardType::NumbersAndPunctuation)
                    .return_key_type(ReturnKeyType::Done)
                    .max_length(24)
                    .placeholder(untracked(value))
                    .default_value(initial.clone())
                    .disabled(move || !enabled())
                    .on_submit(move |s: &str| {
                        if editing.get_untracked() {
                            editing.set(false);
                            if enabled() && s != initial {
                                commit(s);
                            }
                        }
                    })
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            editing.set(false);
                        }
                    })
                    .on_blur(move || editing.set(false))
            })
            .otherwise(move || {
                let label = label.clone();
                view()
                    .test_id(&value_id)
                    .role(AccessibilityRole::Button)
                    .label(move || format!("{label}，{}", value()))
                    .size_full()
                    .px(px(if terminal { 0. } else { 2. }))
                    .justify_center()
                    .rounded(px(tokens::radius::XS))
                    .hover(|v| v.bg(tokens::HOVER))
                    .active(|v| v.bg(tokens::PRESSED))
                    .when(!terminal, |v| {
                        v.focus_visible(|v| v.border_1().border_color(tokens::FOCUS_RING))
                    })
                    .when(terminal, |v| v.focus_visible(|v| v.bg(tokens::SELECTION)))
                    .disabled(move || !enabled())
                    .on_press(move || {
                        if enabled() {
                            editing.set(true);
                        }
                    })
                    .child(
                        style
                            .align(text(value))
                            .w_full()
                            .tabular_nums()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.))
                            .number_of_lines(1),
                    )
            }),
        )
}

pub fn numeric_reset(
    id: &str,
    title: &str,
    enabled: impl Fn() -> bool + Copy + 'static,
    reset: impl Fn() + 'static,
) -> View {
    if crate::is_terminal() {
        let cell = nsh_core::element::cell_size().unwrap_or(Size::new(px(8.), px(16.)));
        let caption = format!("恢复默认{title}");
        let button = view()
            .test_id(&format!("{id}-reset"))
            .role(AccessibilityRole::Button)
            .label(caption.clone())
            .tooltip(crate::controls::icon_hint(caption))
            .flex_none()
            .h(cell.height)
            .items_center()
            .justify_center()
            .hover(|v| v.bg(tokens::HOVER))
            .active(|v| v.bg(tokens::PRESSED))
            .focus_visible(|v| v.bg(tokens::SELECTION))
            .disabled(move || !enabled())
            .on_press(move || {
                if enabled() {
                    reset();
                }
            });
        return if crate::icons::terminal_graphics() {
            button
                .w(cell.width * 3.)
                .child(crate::icons::terminal_icon(UNDO, || tokens::MUTED.rgba()))
        } else {
            button
                .px(cell.width)
                .child(text("↺").number_of_lines(1).text_color(tokens::MUTED))
        };
    }
    view()
        .test_id(&format!("{id}-reset"))
        .role(AccessibilityRole::Button)
        .label(format!("恢复默认{title}"))
        .flex_none()
        .w(px(RESET_WIDTH))
        .h(px(tokens::MIN_TOUCH_TARGET))
        .items_center()
        .justify_center()
        .rounded(px(tokens::radius::XS))
        .hover(|v| v.bg(tokens::HOVER))
        .active(|v| v.bg(tokens::PRESSED))
        .focus_visible(|v| v.border_1().border_color(tokens::FOCUS_RING))
        .disabled(move || !enabled())
        .on_press(move || {
            if enabled() {
                reset();
            }
        })
        .child(icon(UNDO, 15., || tokens::MUTED.rgba()))
}
