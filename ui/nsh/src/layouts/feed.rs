use crate::{
    kit::media::TileMetrics,
    policy::{UiContext, UiFamily, WindowClass},
};
use ui_model::grid::{CardDensity, GridKind};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Geometry {
    pub(crate) compact: bool,
    pub(crate) featured: bool,
    pub(crate) bottom: bool,
    pub(crate) portrait: bool,
    pub(crate) columns: usize,
    pub(crate) spacing: f32,
    pub(crate) margin: f32,
    pub(crate) metrics: TileMetrics,
    pub(crate) estimated: f32,
    pub(crate) width: f32,
}

impl Geometry {
    pub(crate) fn fit_two_column_phone(&mut self) {
        let width = 2. * (self.margin + self.width) + self.spacing;
        let inset = crate::tokens::focus::POINTER_BORDER;
        self.margin = 6. - inset;
        self.spacing = 6. - 2. * inset;
        self.width = (width - 2. * self.margin - self.spacing) / 2.;
        self.metrics = TileMetrics::two_column_phone(self.width);
        self.estimated = self.metrics.estimated;
    }

    pub(crate) fn row_spacing(self) -> f32 {
        if self.metrics.two_column_phone {
            self.metrics.row_gap()
        } else {
            self.spacing
        }
    }

    pub(crate) fn list_index(self, index: usize) -> usize {
        index.saturating_sub(usize::from(self.featured))
    }

    pub(crate) fn card_index(self, index: usize) -> usize {
        index + usize::from(self.featured)
    }

    pub(crate) fn row(self, index: usize) -> std::ops::Range<usize> {
        if self.featured && index == 0 {
            return 0..1;
        }
        let start = self.card_index(self.list_index(index) / self.columns * self.columns);
        start..start.saturating_add(self.columns)
    }

    pub(crate) fn feature_first(&mut self, ctx: UiContext, count: usize) {
        if !ctx.is_phone() || !self.compact || self.columns == 1 {
            return;
        }
        self.featured = count > 1;
        if count == 1 {
            self.metrics = self.full_width_metrics(ctx);
            self.width = self.metrics.width;
            self.estimated = self.metrics.estimated;
            self.columns = 1;
        }
    }

    fn full_width_metrics(self, ctx: UiContext) -> TileMetrics {
        let width = self.columns as f32 * (self.width + self.spacing) - self.spacing;
        TileMetrics::new(ctx, width, false)
    }

    pub(crate) fn card_metrics(self, ctx: UiContext, index: usize) -> TileMetrics {
        if self.featured && index == 0 {
            self.full_width_metrics(ctx)
        } else {
            self.metrics
        }
    }

    pub(crate) fn terminal_minimum(_ctx: UiContext, preferred: f32) -> f32 {
        let cell = crate::terminal_cell().width.0;
        let floor = if preferred <= 175. { 16. } else { 22. };
        let scaled = preferred * 0.83;
        cell * (scaled / cell).round().max(floor)
    }

    pub(crate) fn fit_width(
        &mut self,
        ctx: UiContext,
        width: f32,
        minimum: f32,
        density: CardDensity,
        previous: Option<u16>,
    ) {
        let gap = ctx.grid_spacing();
        if crate::terminal() {
            let room = (ctx.content_height() - ctx.top_bar_height()).max(1.);
            let ratio = f32::from(CardDensity::Standard.widths().0) / f32::from(density.widths().0);
            let tile =
                ui_model::design::browse_tile_width(room, minimum, ratio, self.portrait, |w| {
                    let m = TileMetrics::new(ctx, w, self.portrait);
                    m.estimated + m.row_gap()
                });
            let (_, preferred) = ui_model::design::browse_grid_fit(
                width,
                tile,
                minimum,
                ratio,
                gap,
                self.portrait,
                false,
            );
            let cell_w = crate::terminal_cell().width.0.max(1.);
            let raw_margin = ((ctx.content_width() - ctx.rail_width() - width) * 0.5).max(0.);
            self.margin = (raw_margin / cell_w).floor() * cell_w;
            let usable = (ctx.content_width() - ctx.rail_width() - 2. * self.margin).max(1.);
            self.columns = usize::from(ui_model::design::browse_columns(
                usable, preferred, gap, previous, 1.,
            ));
            self.width = (usable + self.spacing) / self.columns as f32 - self.spacing;
        } else {
            self.columns = usize::from(ui_model::design::grid_columns(width, minimum, gap));
            self.margin =
                (ctx.content_width() - ctx.rail_width() - width) * 0.5 - TileMetrics::INSET;
            self.width = (width + gap) / self.columns as f32 - self.spacing;
        }
        self.metrics = TileMetrics::new(ctx, self.width, self.portrait);
        self.estimated = self.metrics.estimated;
    }

    #[cfg(test)]
    pub(crate) fn from_policy(
        ctx: UiContext,
        portrait: bool,
        primary_count: usize,
        density: CardDensity,
    ) -> Self {
        Self::for_pane(
            0.,
            ctx,
            if portrait {
                GridKind::Posters
            } else {
                GridKind::Home
            },
            primary_count,
            density,
            None,
        )
    }

    pub(crate) fn for_pane(
        inset: f32,
        ctx: UiContext,
        kind: GridKind,
        primary_count: usize,
        density: CardDensity,
        previous: Option<u16>,
    ) -> Self {
        let portrait = kind == GridKind::Posters;
        let bottom = primary_count > 0 && ctx.uses_bottom_nav();
        let compact = ctx.window == WindowClass::Compact;
        let rail = if bottom || primary_count == 0 {
            0.
        } else {
            ctx.rail_width()
        };
        let margin = ctx.grid_margin();
        let spacing = ctx.grid_spacing();
        let usable = (ctx.content_width() - rail - inset - 2. * margin).max(1.);
        let standard = if ctx.is_phone() && compact && !portrait {
            if usable >= 2. * ctx.metrics().compact_card_width + spacing {
                2
            } else {
                1
            }
        } else {
            ctx.grid_columns(usable, portrait, CardDensity::Standard)
        };
        let mut columns = match density {
            CardDensity::Standard => standard,
            CardDensity::Compact => {
                let raw = ctx.grid_columns(usable, portrait, CardDensity::Compact);
                let floor = ctx.metrics().compact_card_width;
                let max_fit = ((usable + spacing) / (floor + spacing)).floor() as usize;
                raw.max(standard + 1).min(max_fit).max(standard)
            }
            CardDensity::Spacious => ctx
                .grid_columns(usable, portrait, CardDensity::Spacious)
                .min(standard.saturating_sub(1))
                .max(1),
        };
        let (margin, spacing) = if crate::terminal() {
            let base_margin = ctx.terminal_grid_margin();
            let usable = (ctx.content_width() - rail - inset - 2. * base_margin).max(1.);
            let minimum = Self::terminal_minimum(ctx, kind.minimum_width(density.widths().0));
            let room = (ctx.content_height() - ctx.top_bar_height()).max(1.);
            let ratio = f32::from(CardDensity::Standard.widths().0) / f32::from(density.widths().0);
            let tile =
                ui_model::design::browse_tile_width(room, minimum, ratio, portrait, |width| {
                    let m = TileMetrics::new(ctx, width, portrait);
                    m.estimated + m.row_gap()
                });
            let (stage, preferred) = ui_model::design::browse_grid_fit(
                usable, tile, minimum, ratio, spacing, portrait, true,
            );
            let cell_w = crate::terminal_cell().width.0.max(1.);
            let margin = (((base_margin + (usable - stage) * 0.5) / cell_w).floor() * cell_w)
                .max(base_margin);
            let snapped_stage = (ctx.content_width() - rail - inset - 2. * margin).max(1.);
            columns = usize::from(ui_model::design::browse_columns(
                snapped_stage,
                preferred,
                spacing,
                previous,
                1.,
            ));
            (margin, spacing)
        } else if ctx.family() == UiFamily::LargeScreen {
            let scale = if ctx.is_tv() { 1.2 } else { 1. };
            let minimum = kind.minimum_width(density.widths().0) * scale;
            let room = ctx.content_height() - ctx.top_bar_height();
            let ratio = f32::from(CardDensity::Standard.widths().0) / f32::from(density.widths().0);
            let tile =
                ui_model::design::browse_tile_width(room, minimum, ratio, portrait, |width| {
                    let m = TileMetrics::new(ctx, width + 2. * TileMetrics::INSET, portrait);
                    m.estimated + m.row_gap() - if portrait { 0. } else { 0.5 * m.title_line }
                });
            let stage = if ctx.is_tablet() {
                let (stage, preferred) = ui_model::design::browse_grid_fit(
                    usable, tile, minimum, ratio, spacing, portrait, true,
                );
                columns = usize::from(ui_model::design::browse_columns(
                    stage, preferred, spacing, previous, scale,
                ));
                stage
            } else {
                usable
            };
            let inner = stage.min(columns as f32 * (tile + spacing) - spacing);
            (
                margin + (usable - inner) * 0.5 - TileMetrics::INSET,
                spacing - 2. * TileMetrics::INSET,
            )
        } else {
            (margin, spacing)
        };
        let usable = (ctx.content_width() - rail - inset - 2. * margin).max(1.);
        let card_width = (usable + spacing) / columns as f32 - spacing;
        let metrics = TileMetrics::new(ctx, card_width, portrait);
        Self {
            compact,
            featured: false,
            bottom,
            portrait,
            columns,
            spacing,
            margin,
            metrics,
            estimated: metrics.estimated,
            width: card_width,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{DeviceKind, InputMode, Inset};
    use nsh_core::prelude::{Size, px};

    #[test]
    fn live_cards_use_the_desktop_room_minimum() {
        for (width, expected) in [(1280., 4), (1120., 3), (390., 1)] {
            let ctx = UiContext::from_metrics(
                DeviceKind::Handheld,
                InputMode::Touch,
                Size {
                    width: px(width),
                    height: px(800.),
                },
                Inset::ZERO,
                Some(800.),
            );
            let grid = Geometry::for_pane(0., ctx, GridKind::Live, 7, CardDensity::Standard, None);
            assert_eq!(grid.columns, expected);
            assert!(grid.width >= GridKind::Live.minimum_width(CardDensity::Standard.widths().0));
        }
    }

    #[test]
    fn live_grid_holds_three_columns_when_the_pane_narrows_from_four() {
        let ctx = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(960.),
                height: px(540.),
            },
            Inset::ZERO,
            Some(800.),
        );
        let layout = |previous| {
            Geometry::for_pane(
                0.,
                ctx,
                GridKind::Live,
                7,
                CardDensity::Standard,
                Some(previous),
            )
        };
        assert_eq!(layout(4).columns, 3);
        assert_eq!(layout(3).columns, 3);
        assert_eq!(layout(2).columns, 2);
    }

    #[test]
    fn standard_tablet_keeps_the_desktop_video_frame() {
        let ctx = UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::Touch,
            Size {
                width: px(1280.),
                height: px(800.),
            },
            Inset::ZERO,
            Some(800.),
        );
        let grid = Geometry::from_policy(ctx, false, 7, CardDensity::Standard);
        assert_eq!(grid.columns, 4);
        assert_eq!(grid.margin + ctx.rail_width(), 175.);
        assert_eq!(grid.spacing, 6.);
        assert_eq!(grid.width, 242.);
        assert_eq!(grid.metrics.row_gap(), 14.);
        assert!((grid.estimated - 218.5).abs() < 0.01);
    }

    fn terminal_ctx(cols: u16, rows: u16) -> UiContext {
        let cell = crate::terminal_cell();
        let width = f32::from(cols) * cell.width.0;
        let height = f32::from(rows.saturating_sub(1)) * cell.height.0;
        UiContext::from_metrics(
            DeviceKind::Handheld,
            InputMode::PointerKeyboard,
            Size {
                width: px(width),
                height: px(height),
            },
            Inset::ZERO,
            Some(width.min(height).max(600.)),
        )
    }

    #[test]
    fn terminal_grid_adapts_columns_and_centering_across_viewport_sizes() {
        crate::with_terminal_for_test(|| {
            let cell_w = crate::terminal_cell().width.0;
            let layout = |cols, rows| {
                let ctx = terminal_ctx(cols, rows);
                (
                    ctx,
                    Geometry::for_pane(0., ctx, GridKind::Home, 7, CardDensity::Standard, None),
                )
            };

            let (c80, g80) = layout(80, 24);
            let (c120, g120) = layout(120, 36);
            let (_, g120_tall) = layout(120, 70);
            let (c160, g160) = layout(160, 45);
            let (c240, g240) = layout(240, 45);
            let (_, g160_tall) = layout(160, 70);

            assert_eq!(g80.columns, 2);
            assert_eq!(g120.columns, 4);
            assert!(g120_tall.columns < g120.columns);
            assert_eq!(g160.columns, 4);
            assert_eq!(g240.columns, 4);
            assert!(g160_tall.width > g160.width);
            assert!(g160_tall.margin < g160.margin);

            assert!(g240.margin > c240.terminal_grid_margin());
            assert!((g240.width - g160.width).abs() <= cell_w);

            for (ctx, g) in [(c80, g80), (c120, g120), (c160, g160), (c240, g240)] {
                assert_eq!(g.margin % cell_w, 0.);
                assert!(g.margin >= ctx.terminal_grid_margin());
                assert_eq!(g.spacing, ctx.grid_spacing());
            }
        });
    }

    #[test]
    fn terminal_grid_hysteresis_holds_columns_near_breakpoint() {
        crate::with_terminal_for_test(|| {
            let ctx = terminal_ctx(112, 36);
            let growing =
                Geometry::for_pane(0., ctx, GridKind::Home, 7, CardDensity::Standard, Some(3));
            let shrinking =
                Geometry::for_pane(0., ctx, GridKind::Home, 7, CardDensity::Standard, Some(4));
            assert_eq!(growing.columns, 3);
            assert_eq!(shrinking.columns, 4);
        });
    }

    #[test]
    fn terminal_fit_width_continues_from_for_pane_without_jump() {
        crate::with_terminal_for_test(|| {
            for (cols, rows) in [(80, 24), (120, 36), (160, 45), (240, 45), (160, 70)] {
                let ctx = terminal_ctx(cols, rows);
                let density = CardDensity::Standard;
                let adaptive = Geometry::for_pane(0., ctx, GridKind::Home, 7, density, None);
                let stage_width = ctx.content_width() - ctx.rail_width() - 2. * adaptive.margin;
                let minimum = Geometry::terminal_minimum(
                    ctx,
                    GridKind::Home.minimum_width(density.widths().0),
                );

                let mut dragged = adaptive;
                dragged.fit_width(
                    ctx,
                    stage_width,
                    minimum,
                    density,
                    Some(adaptive.columns as u16),
                );

                assert_eq!(dragged.columns, adaptive.columns, "{cols}x{rows}");
                assert_eq!(dragged.margin, adaptive.margin, "{cols}x{rows}");
                assert!(
                    (dragged.width - adaptive.width).abs() < 0.01,
                    "{cols}x{rows}"
                );
            }
        });
    }
}
