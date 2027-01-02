use std::sync::Arc;

use app_core::{comments::Picture, dynamics::DynamicId};
use gpui_kit::{
    Div, ObjectFit,
    component::button::{Button, ButtonVariants},
    div,
    prelude::*,
    px,
};
use ui_core::dynamics::preview;
use ui_kit::{
    gallery::pictures,
    ui::{self, Palette},
};

use super::card::{Layout, preview_slot};

fn preview_row(text: Div, media: impl IntoElement, media_first: bool, scale: f32) -> Div {
    let row = div()
        .flex()
        .flex_auto()
        .items_stretch()
        .min_w_0()
        .gap(px(preview::PHOTO_GAP * scale));
    let text = text.flex_1();
    let row = if media_first {
        row.child(media).child(text)
    } else {
        row.child(text).child(media)
    };
    div().flex().flex_col().min_w_0().gap_2().child(row)
}

pub(super) struct CaptionPhoto {
    layout: Photos,
    repost: bool,
    gallery: Arc<[Picture]>,
    images: ui::ListImages,
    id: DynamicId,
    scale: f32,
    palette: Palette,
}

impl CaptionPhoto {
    pub(super) fn quote(self, text: Div) -> Div {
        self.images.clear();
        let slot = preview_slot(self.layout.height, move |width, height| {
            let photo = self.layout.fit_quote(width, height, self.scale);
            let tile = photo.thumbnail(self.gallery, 0, self.id, self.palette, Some(&self.images));
            preview_row(text, tile.flex_none(), true, self.scale).h(px(height))
        });
        div().flex().flex_col().min_w_0().gap_2().child(slot)
    }

    pub(super) fn compose(self, body: gpui_kit::AnyElement, lines: usize, content_scale: f32) -> Div {
        let text = div().flex().flex_col().min_w_0().child(body);
        let layout = self.layout;
        self.images.clear();
        let tile = move |photo: Photos| {
            photo.thumbnail(self.gallery, 0, self.id, self.palette, Some(&self.images))
        };
        if self.repost || lines > 2 {
            let layout = if lines <= 2 {
                layout.fit(layout.width, preview::REPOST_PHOTO_HEIGHT * content_scale, content_scale)
            } else {
                layout
            };
            return preview_row(text, tile(layout).flex_none(), false, self.scale).flex_auto();
        }
        text.flex_auto()
            .gap_2()
            .child(preview_slot(layout.height, move |width, height| {
                let photo = layout.fit(width, height, content_scale);
                div().child(tile(photo))
            }))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Photos {
    width: f32,
    height: f32,
    columns: usize,
    visible: usize,
    gap: f32,
    crop: bool,
    tall: bool,
    beside: bool,
    mode: Layout,
}

impl Photos {
    pub(super) fn layout(
        photos: &[Picture],
        mode: Layout,
        has_text: bool,
        available: f32,
        scale: f32,
        content_scale: f32,
    ) -> Option<Self> {
        let first = photos.first()?;
        let count = photos.len();
        let aspect = if first.width > 0 && first.height > 0 {
            first.width as f32 / first.height as f32
        } else {
            4. / 3.
        };
        let gap = 4. * scale;
        let columns = match count {
            1 => 1,
            2 | 4 => 2,
            _ => 3,
        };
        let compact = mode == Layout::Grid;
        let mut preview = Self {
            width: available,
            height: available / aspect,
            columns,
            visible: count,
            gap,
            crop: false,
            tall: false,
            beside: compact && has_text && available >= 480. * content_scale,
            mode,
        };
        if mode == Layout::Quote {
            preview.visible = 1;
            preview.columns = 1;
            preview.width = available.min(preview::QUOTE_PHOTO_MIN * content_scale);
            preview.height = preview.width;
            preview.crop = true;
            preview.beside = has_text;
            preview.tall = count == 1 && aspect < 0.5;
        } else if count > 1 {
            if compact {
                preview.visible = count.min(9);
                let rows = preview.visible.div_ceil(columns) as f32;
                let max_height = if preview.beside { 224. } else { 300. } * content_scale;
                let cell = (max_height + gap) / rows - gap;
                let limit = if preview.beside {
                    (available * 0.44).min(280. * content_scale)
                } else {
                    available.min(480. * content_scale)
                };
                preview.width = limit.min((cell + gap) * columns as f32 - gap);
            } else if mode == Layout::Feed {
                preview.visible = count.min(9);
                let limit = (available * 0.68).clamp(320. * scale, 432. * scale);
                preview.width = available.min(limit);
            }
            preview.height = preview.cell_width();
            preview.crop = true;
        } else if matches!(mode, Layout::Feed | Layout::Grid) {
            preview.tall = aspect < 0.5;
            let ratio = if preview.tall { 0.75 } else { aspect };
            if compact {
                let limit = if preview.beside {
                    preview.width = (available * 0.44).min(320. * content_scale);
                    180.
                } else {
                    preview::PHOTO_HEIGHT
                };
                preview.width = preview.width.min(limit * content_scale * ratio);
            } else {
                let max_width = (available * 0.72).clamp(320. * scale, 460. * scale);
                let max_height = 320. * scale;
                preview.width = available.min(max_width).min(max_height * ratio);
            }
            preview.height = preview.width / ratio;
            preview.crop = preview.tall;
        } else {
            let height = if aspect <= 1. {
                (available * 0.46).clamp(300. * scale, 660. * scale)
            } else {
                (available * 0.75).min(880. * scale)
            };
            preview.width = available.min(height * aspect);
            preview.height = preview.width / aspect;
        }
        Some(preview)
    }

    pub(super) fn beside(self) -> bool {
        self.beside
    }

    pub(super) fn caption(
        self,
        card: &crate::snapshot::CardContent<'_>,
        scale: f32,
        palette: Palette,
    ) -> CaptionPhoto {
        CaptionPhoto {
            layout: self,
            repost: card.post.original.is_some(),
            gallery: card.pictures().clone(),
            images: card.images().clone(),
            id: card.post.id,
            scale,
            palette,
        }
    }

    fn fit_quote(self, width: f32, height: f32, scale: f32) -> Self {
        let side = preview::quote_photo_side(width / scale, height / scale) * scale;
        Self { width: side, height: side, ..self }
    }

    fn fit(mut self, width: f32, height: f32, scale: f32) -> Self {
        let aspect = self.width / self.height;
        self.height = height.min(preview::PHOTO_HEIGHT * scale).min(width / aspect);
        self.width = self.height * aspect;
        self
    }

    fn cell_width(self) -> f32 {
        ((self.width + self.gap) / self.columns as f32 - self.gap).max(1.)
    }

    pub(super) fn text_width(self, available: f32, scale: f32) -> f32 {
        if self.beside {
            (available - self.width - preview::PHOTO_GAP * scale).max(1.)
        } else {
            available
        }
    }

    pub(super) fn compose(
        self,
        text: Div,
        card: &crate::snapshot::CardContent<'_>,
        scale: f32,
        palette: Palette,
    ) -> Div {
        let measured = (self.mode != Layout::Detail).then(|| card.images());
        if let Some(images) = measured {
            images.clear();
        }
        let rows = (0..self.visible).step_by(self.columns).map(|start| {
            let end = (start + self.columns).min(self.visible);
            div().flex().gap(px(self.gap)).children((start..end).map(|index| {
                self.thumbnail(card.pictures().clone(), index, card.post.id, palette, measured)
            }))
        });
        let images = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(self.gap))
            .w(px(self.width))
            .max_w_full()
            .when(self.mode == Layout::Detail, |images| images.mx_auto())
            .children(rows);
        if !self.beside {
            return text.child(images);
        }
        preview_row(text, images, self.mode == Layout::Quote, scale)
    }

    fn actions(self, photos: Arc<[Picture]>, index: usize, palette: Palette) -> Option<Div> {
        let actions = move || pictures::actions(photos, index, self.cell_width(), self.height, palette);
        if self.visible > 9 {
            Some(
                ui::deferred_content(move |_, _, _| div().size_full().children(actions()))
                    .absolute()
                    .inset_0(),
            )
        } else {
            actions()
        }
    }

    fn thumbnail(
        self,
        gallery: Arc<[Picture]>,
        index: usize,
        id: DynamicId,
        palette: Palette,
        measured: Option<&ui::ListImages>,
    ) -> Button {
        let actions = self.actions(gallery.clone(), index, palette);
        let badge = if index + 1 == self.visible && gallery.len() > self.visible {
            Some(format!("+{}", gallery.len() - self.visible))
        } else {
            self.tall.then(|| "长图".to_owned())
        };
        Button::new(format!("dynamic-image-{}-{index}", id.0))
            .ghost()
            .p_0()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(palette.panel_border())
            .w(px(self.cell_width()))
            .h(px(self.height))
            .accessibility_label(format!("查看图片 {}", index + 1))
            .child({
                let url = &gallery[index].url;
                let fit = if self.crop {
                    ObjectFit::Cover
                } else {
                    ObjectFit::Contain
                };
                match measured {
                    Some(images) if self.tall => images.top_cover(url),
                    Some(images) => images.cover(url, fit),
                    None if self.tall => ui::top_cover(Some(url)),
                    None => ui::cover(Some(url), fit),
                }
                .relative()
                .children(badge.map(ui::page::cover_badge))
                .children(actions)
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                pictures::open(gallery.clone(), index, window, cx);
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(width: u32, height: u32) -> Picture {
        Picture { url: String::new(), width, height, motion: None }
    }

    #[test]
    fn photos_layout_sizes_single_photos_and_albums_across_layouts() -> Result<(), &'static str> {
        let tall = [photo(100, 1200)];
        for (width, text, beside) in [(560., true, true), (360., true, false), (560., false, false)] {
            let grid = Photos::layout(&tall, Layout::Grid, text, width, 1., 1.)
                .ok_or("missing photo layout")?;
            assert_eq!(grid.beside, beside);
            assert!(grid.tall && grid.crop && grid.height <= 260.);
        }
        let portrait = Photos::layout(&[photo(800, 1200)], Layout::Grid, true, 580., 1., 1.)
            .ok_or("missing photo layout")?;
        assert!(portrait.beside && !portrait.tall && !portrait.crop);
        assert!((portrait.width / portrait.height - 2. / 3.).abs() < 0.001);
        let feed =
            Photos::layout(&tall, Layout::Feed, true, 560., 1., 1.).ok_or("missing photo layout")?;
        assert!(!feed.beside && feed.tall && feed.crop);
        assert_eq!((feed.width, feed.height), (240., 320.));
        let detail =
            Photos::layout(&tall, Layout::Detail, true, 560., 1., 1.).ok_or("missing photo layout")?;
        assert!(!detail.beside && !detail.crop);

        let landscape = [photo(1600, 900)];
        let grid = Photos::layout(&landscape, Layout::Grid, true, 880., 1., 1.)
            .ok_or("missing photo layout")?;
        assert!(grid.beside && !grid.crop && grid.height <= 190.);
        assert!(grid.text_width(880., 1.) > 440.);
        let fitted = grid.fit(288., 500., 1.);
        assert!((fitted.width - 288.).abs() < 0.01 && (fitted.height - 162.).abs() < 0.01);
        let narrow = Photos::layout(&landscape, Layout::Grid, true, 320., 1., 1.)
            .ok_or("missing photo layout")?;
        assert!(!narrow.beside && !narrow.crop && narrow.width <= 320.);
        assert!((grid.width / grid.height - 16. / 9.).abs() < 0.001);

        for count in [2, 3, 4, 6, 9, 18] {
            let album = vec![photo(1200, 800); count];
            let preview = Photos::layout(&album, Layout::Grid, true, 630., 1., 1.)
                .ok_or("missing photo layout")?;
            assert!(preview.beside);
            let rows = preview.visible.div_ceil(preview.columns) as f32;
            assert!(rows * preview.height + (rows - 1.) * preview.gap <= 225.);
            let quote = Photos::layout(&album, Layout::Quote, true, 580., 1., 1.)
                .ok_or("missing photo layout")?;
            assert!(quote.beside && quote.height <= 100.);
            assert_eq!(quote.fit_quote(580., 260., 1.).visible, 1);
            let feed = Photos::layout(&album, Layout::Feed, true, 630., 1., 1.)
                .ok_or("missing photo layout")?;
            assert_eq!(feed.visible, count.min(9));
            let detail = Photos::layout(&album, Layout::Detail, true, 630., 1., 1.)
                .ok_or("missing photo layout")?;
            assert_eq!(detail.visible, count);
        }

        for count in [2, 4, 7, 9, 12] {
            let album = vec![photo(800, 1200); count];
            let columns = if matches!(count, 2 | 4) { 2. } else { 3. };
            let wide = Photos::layout(&album, Layout::Feed, true, 978., 0.9, 1.125)
                .ok_or("missing photo layout")?;
            assert_eq!(wide.visible, count.min(9));
            assert!(!wide.beside);
            assert!((wide.width - 432. * 0.9).abs() < 0.01);
            assert!((columns * wide.height + (columns - 1.) * wide.gap - wide.width).abs() < 0.01);

            let standard = Photos::layout(&album, Layout::Feed, true, 562., 1., 1.)
                .ok_or("missing photo layout")?;
            assert!((standard.width - 562. * 0.68).abs() < 0.01);

            let narrow = Photos::layout(&album, Layout::Feed, true, 300., 1., 1.)
                .ok_or("missing photo layout")?;
            assert_eq!(narrow.width, 300.);
        }
        Ok(())
    }

    #[test]
    fn detail_uses_the_dragged_width_for_poster_and_text() -> Result<(), &'static str> {
        let poster = [photo(400, 1000)];
        let narrow =
            Photos::layout(&poster, Layout::Detail, true, 620., 1., 1.).ok_or("missing photo layout")?;
        let wide = Photos::layout(&poster, Layout::Detail, true, 1260., 1., 1.25)
            .ok_or("missing photo layout")?;
        assert!(!narrow.beside && !wide.beside);
        assert!(wide.width > narrow.width * 1.5 && wide.height < 600.);
        assert!(!wide.crop && wide.text_width(1260., 1.) == 1260.);
        let landscape = Photos::layout(&[photo(1920, 1080)], Layout::Detail, true, 1200., 1., 1.25)
            .ok_or("missing photo layout")?;
        assert_eq!(landscape.width, 1200.);
        assert!(!landscape.crop);
        Ok(())
    }

    #[test]
    fn single_column_single_photo_bounds_both_axes_without_distortion() -> Result<(), &'static str> {
        let landscape = Photos::layout(&[photo(1920, 1080)], Layout::Feed, true, 682., 1., 1.)
            .ok_or("missing photo layout")?;
        assert!(!landscape.crop && !landscape.tall);
        assert_eq!(landscape.width, 460.);
        assert!((landscape.width / landscape.height - 16. / 9.).abs() < 0.001);

        let portrait = Photos::layout(&[photo(900, 1200)], Layout::Feed, true, 682., 1., 1.)
            .ok_or("missing photo layout")?;
        assert!(!portrait.crop && !portrait.tall);
        assert_eq!((portrait.width, portrait.height), (240., 320.));

        let tall = Photos::layout(&[photo(400, 3200)], Layout::Feed, true, 682., 1., 1.)
            .ok_or("missing photo layout")?;
        assert!(tall.crop && tall.tall);
        assert_eq!((tall.width, tall.height), (240., 320.));
        Ok(())
    }

    #[test]
    fn large_album_actions_follow_the_picture_across_viewport_edges() -> Result<(), &'static str> {
        use gpui_kit::{Context, TestAppContext, TestDispatcher, Window, point};
        struct View {
            album: Arc<[Picture]>,
            layout: Photos,
            offset: f32,
            opens: usize,
        }
        impl Render for View {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().size(px(96.)).overflow_hidden().child(
                    div()
                        .id("photo")
                        .absolute()
                        .top(px(self.offset))
                        .size(px(96.))
                        .children(self.layout.actions(self.album.clone(), 12, Palette::LIGHT))
                        .on_click(cx.listener(|view, _, _, _| view.opens += 1)),
                )
            }
        }
        let mut app = TestAppContext::build(TestDispatcher::new(0), None);
        app.update(gpui_kit::init);
        let album: Arc<[Picture]> = vec![photo(800, 600); 18].into();
        let layout =
            Photos::layout(&album, Layout::Detail, true, 296., 1., 1.).ok_or("missing album layout")?;
        let (view, cx) = app.add_window_view(|window, _| {
            window.set_rem_size(ui::BASE_REM_SIZE);
            View { album, layout, offset: 100., opens: 0 }
        });
        cx.run_until_parked();
        for offset in [8., -100., 8.] {
            view.update(cx, |view, cx| {
                view.offset = offset;
                cx.notify();
            });
            cx.run_until_parked();
            let gap = point(px(43.), px(23.));
            cx.simulate_mouse_move(gap, None, Default::default());
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                assert_eq!(
                    window
                        .painted_quads()
                        .iter()
                        .any(|quad| quad.background == Palette::LIGHT.card_action_fill().into()),
                    offset == 8.
                );
            });
            cx.simulate_click(gap, Default::default());
        }
        cx.simulate_click(point(px(45.), px(64.)), Default::default());
        view.update(cx, |view, _| assert_eq!(view.opens, 1));
        Ok(())
    }
}
