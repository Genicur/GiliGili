use super::*;

impl Room {
    pub(super) fn use_popover(self) -> bool {
        self.shell.family == UiFamily::LargeScreen
            && !self.full.get()
            && self.shell.ui_ctx.get().safe_width() >= 500.
    }

    pub(super) fn menu_popover(
        self,
        title: SharedString,
        anchor: ElementRef,
        rows: usize,
        kind: LiveMenuKind,
        has_parent: bool,
        body: impl IntoElement + 'static,
    ) -> View {
        crate::kit::sheet::Popover {
            id: "live-options",
            anchor,
            title,
            back: has_parent,
            width: if self.shell.tv {
                if kind == LiveMenuKind::AudioDelay {
                    380.
                } else {
                    330.
                }
            } else {
                270.
            },
            rows,
        }
        .view_with_row_height(
            self.shell.ui_ctx,
            (!self.shell.tv).then_some(match kind {
                LiveMenuKind::Volume | LiveMenuKind::AudioDelay => {
                    self.shell.ui_ctx.get_untracked().sheet_row_height()
                }
                LiveMenuKind::Danmaku | LiveMenuKind::Quality => 36.,
            }),
            body,
            |_| {},
            move || self.back(),
        )
    }

    pub(super) fn large_controls(self) -> View {
        let ctx = self.shell.ui_ctx;
        let terminal = crate::terminal();
        let tools: Vec<_> = self
            .tools
            .get()
            .into_iter()
            .filter(|tool| tool.in_bar() || terminal && *tool == Tool::Lock)
            .collect();
        let (transport, options) = tools.split_at(
            tools
                .iter()
                .position(|t| *t == Tool::Quality)
                .unwrap_or(tools.len()),
        );
        let buttons = move |items: &[Tool]| {
            view()
                .flex_row()
                .items_center()
                .gap(px(2.))
                .children(items.iter().copied().map(move |t| self.control(t)))
        };
        let narrow = move || !terminal && ctx.get().safe_width() < 500.;
        let compact =
            move || terminal && self.stage_size.get()[0] < crate::terminal_cell().width.0 * 72.;
        view()
            .test_id("live-controls-large")
            .w_full()
            .items_center()
            .style_when(move || !narrow(), |v| v.flex_row())
            .child(buttons(transport))
            .child(when(
                move || !narrow() && !compact(),
                move || {
                    self.stream_info()
                        .flex_1()
                        .min_w_0()
                        .mx(px(tokens::space::MD))
                },
            ))
            .when(terminal, |v| {
                v.child(when(compact, || view().flex_1().min_w_0()))
            })
            .child(
                buttons(options)
                    .when(terminal, |options| {
                        options.child(when(
                            move || {
                                !self.full.get()
                                    && !self.shell.terminal_modal()
                                    && self.stage_size.get()[0]
                                        >= crate::terminal_cell().width.0 * 55.
                            },
                            move || {
                                terminal::icon_action(
                                    ui_nsh_widgets::icons::PICTURE,
                                    "小窗",
                                    "小窗",
                                    move || self.shell.terminal_mini.set(true),
                                )
                            },
                        ))
                    })
                    .child((!self.shell.tv).then(|| {
                        if terminal {
                            self.terminal_expand()
                        } else {
                            self.expand_button()
                        }
                    })),
            )
    }
}
