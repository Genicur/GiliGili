use crate::{
    kit::sheet::{SheetConfig, adaptive_sheet},
    policy::UiContext,
    tokens,
};
use nsh_core::prelude::*;
use std::time::Duration;
pub use ui_nsh_widgets::player::*;

pub(crate) const AUTO_HIDE_DELAY: Duration = Duration::from_secs(2);

pub fn orientation_lock_entry(id: &'static str, locked: bool) -> ToolEntry {
    ToolEntry::toggle(id, tokens::icons::LOCK, "锁定屏幕方向", locked)
}

pub fn hud_bar_container(ctx: Memo<UiContext>, fullscreen: bool) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(move || {
            px(if ctx.get().is_tv() {
                tokens::space::SM
            } else {
                tokens::space::XS
            })
        })
        .pl(move || {
            let policy = ctx.get();
            px(if fullscreen {
                policy.fullscreen_hud_insets().left
            } else {
                tokens::space::SM
            })
        })
        .pr(move || {
            let policy = ctx.get();
            px(if fullscreen {
                policy.fullscreen_hud_insets().right
            } else {
                tokens::space::SM
            })
        })
        .py(move || {
            let policy = ctx.get();
            px(if fullscreen {
                if policy.is_tv() {
                    tokens::space::SM
                } else {
                    tokens::space::XS
                }
            } else {
                tokens::space::XS
            })
        })
}

pub fn transcript_row(
    ctx: Memo<UiContext>,
    at: Position,
    line: View,
    shareable: bool,
    focused: impl Fn(usize) -> bool + Copy + 'static,
    copy: impl Fn(usize) + 'static,
) -> View {
    let line = line.test_id("caption-line");
    if !shareable || !ctx.get_untracked().is_tablet() {
        return line;
    }
    view()
        .flex_row()
        .items_center()
        .child(view().flex_1().child(line))
        .child(
            super::controls::icon_button(
                ctx,
                crate::theme::icons::SHARE,
                "复制时间戳链接",
                move || focused(at.index()),
                || false,
                move || copy(at.index()),
            )
            .label(move || format!("复制第 {} 行的时间戳链接", at.index() + 1)),
        )
}

#[allow(clippy::too_many_arguments)]
pub fn more_tools_sheet_with_quick_actions(
    ctx: Memo<UiContext>,
    title: impl Into<SharedString>,
    quick_actions: Signal<Vec<QuickActionTile>>,
    entries: Signal<Vec<ToolEntry>>,
    focused: Signal<usize>,
    on_dismiss: impl Fn() + Copy + 'static,
    on_quick_action: impl Fn(usize) + Copy + 'static,
    on_select: impl Fn(usize) + Copy + 'static,
) -> View {
    tools_menu(
        ctx,
        title,
        None,
        quick_actions,
        entries,
        focused,
        on_dismiss,
        on_quick_action,
        on_select,
    )
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn tools_menu(
    ctx: Memo<UiContext>,
    title: impl Into<SharedString>,
    anchor: Option<ElementRef>,
    quick_actions: Signal<Vec<QuickActionTile>>,
    entries: Signal<Vec<ToolEntry>>,
    focused: Signal<usize>,
    on_dismiss: impl Fn() + Copy + 'static,
    on_quick_action: impl Fn(usize) + Copy + 'static,
    on_select: impl Fn(usize) + Copy + 'static,
) -> View {
    let title = title.into();
    let compact = !ctx.get_untracked().is_tv();
    let body = tools_body(
        ctx,
        move || ctx.get().into(),
        move || ctx.get().is_touch(),
        anchor.is_some(),
        quick_actions,
        entries,
        focused,
        on_quick_action,
        on_select,
    );
    if let Some(anchor) = anchor {
        super::sheet::Popover {
            id: "player-more-tools",
            anchor,
            title,
            back: false,
            width: if ctx.get_untracked().is_tv() {
                330.
            } else {
                276.
            },
            rows: entries.with_untracked(Vec::len) + 1,
        }
        .view_with_row_height(
            ctx,
            compact.then_some(tokens::MIN_TOUCH_TARGET),
            body,
            |_| {},
            on_dismiss,
        )
    } else {
        adaptive_sheet(
            ctx,
            if compact {
                SheetConfig::new("player-more-tools", title)
                    .translucent()
                    .without_header()
            } else {
                SheetConfig::new("player-more-tools", title).translucent()
            },
            on_dismiss,
            body,
        )
    }
}
