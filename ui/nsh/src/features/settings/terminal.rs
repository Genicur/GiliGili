use super::*;

impl Editor {
    pub(super) fn terminal_section(
        self,
        title: Option<&'static str>,
        aside: Option<View>,
        rows: impl IntoIterator<Item = View>,
    ) -> View {
        let cell = crate::terminal_cell();
        view()
            .w_full()
            .mt(move || {
                if self.shell.ui_ctx.get().safe_height() < cell.height.0 * 28. {
                    px(0.)
                } else {
                    cell.height
                }
            })
            .children(title.map(|label| {
                view()
                    .flex_row()
                    .items_center()
                    .gap(cell.width)
                    .child(text("─").text_color(tokens::ACCENT))
                    .child(
                        text(label)
                            .min_w_0()
                            .flex_1()
                            .font_weight(FontWeight::BOLD)
                            .number_of_lines(1)
                            .text_color(tokens::INK),
                    )
                    .children(aside)
            }))
            .child(view().w_full().bg(tokens::SURFACE).children(rows))
    }

    pub(super) fn terminal_hover(self, row: View, item: Setting) -> View {
        self.terminal_hover_help(row, move || self.terminal_hint(item))
    }

    pub(super) fn terminal_hover_help(
        self,
        row: View,
        help: impl Fn() -> &'static str + 'static,
    ) -> View {
        row.on_mouse_enter(move |_: &MouseEvent| self.hovered.set(Some(help())))
            .on_mouse_leave(move |_: &MouseEvent| self.hovered.set(None))
    }

    pub(super) fn terminal_row(self, row: View, item: Setting) -> View {
        self.terminal_hover(row, item).accessibility_state(move || {
            crate::style::selection(self.focused(FocusArea::Item(item)))
        })
    }

    pub(super) fn terminal_value(
        self,
        item: Setting,
        value: impl Fn() -> String + 'static,
        selector: bool,
    ) -> View {
        let static_value = matches!(
            item,
            Setting::SuperResolution | Setting::Visual(Visual::Font) | Setting::FontSize
        );
        let cell = crate::terminal_cell().width;
        view()
            .flex_row()
            .items_center()
            .gap(cell)
            .child(
                text(value)
                    .max_w(move || px((self.row_usable_width() * 0.5 - cell.0 * 2.).max(0.)))
                    .text_color(if selector { tokens::INK } else { tokens::MUTED })
                    .number_of_lines(1),
            )
            .children((!static_value).then(|| {
                text(if selector { "⌄" } else { "›" }).text_color(move || {
                    if self.focused(FocusArea::Item(item)) {
                        tokens::ACCENT.rgba()
                    } else {
                        tokens::MUTED.rgba()
                    }
                })
            }))
    }

    fn terminal_help(self) -> &'static str {
        if let Some(overlay) = self.overlay.get() {
            return if matches!(overlay, Overlay::Picker(_)) {
                "✓ 当前值　j / k 移动光标"
            } else {
                ""
            };
        }
        if let Some(help) = self.hovered.get() {
            return help;
        }
        match self.focus.get() {
            FocusArea::Item(item) if self.focused(FocusArea::Item(item)) => {
                self.terminal_hint(item)
            }
            FocusArea::Tab(_) => "h / l 切换页签　j 进入选项",
            FocusArea::Category(_) => "h / l 切换分类　j 进入设置",
            _ => "悬停查看说明　[ / ] 切换分类",
        }
    }

    fn terminal_hint(self, item: Setting) -> &'static str {
        if item == Setting::Remember && self.category.get() == Category::Accounts {
            return self.shell.preferences.with(|p| match p.history_mode {
                HistoryMode::Paused => "本次不记，下次启动恢复记录。打开此开关可保持无痕。",
                _ => "开启后立即暂停保存本机观看与搜索记录，下次启动仍生效。",
            });
        }
        let description = item.description(InputMode::PointerKeyboard, true, false);
        if !description.is_empty() {
            return description;
        }
        if self.grouped_row(item).is_some() {
            return "h / l 在同一行内切换选项";
        }
        if item.slider() {
            return "拖动滑块或点击数值精调　l 步进";
        }
        self.shell
            .preferences
            .with(|prefs| match item.field_for(prefs, false) {
                Field::Switch(..) => "点击整行切换开关",
                Field::Menu { .. } => "点击查看全部选项　l 切换到下一项",
                _ => "[ / ] 切换分类　h 顶部分类",
            })
    }

    pub(super) fn terminal_footer(self) -> View {
        let cell = crate::terminal_cell();
        let help = computed(move || self.terminal_help());
        view()
            .flex_none()
            .w_full()
            .max_w(move || px(self.detail_width()))
            .px(move || px(settings::detail_padding(self.detail_width())))
            .flex_row()
            .items_center()
            .gap(cell.width)
            .child(
                text(move || if help.get().is_empty() { "" } else { "ⓘ " })
                    .text_color(tokens::ACCENT),
            )
            .child(
                text(move || help.get())
                    .number_of_lines(1)
                    .min_w_0()
                    .flex_1()
                    .text_color(tokens::MUTED),
            )
    }
}
