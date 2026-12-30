mod raster;
pub(crate) mod blocks;

use std::sync::Arc;

use app_core::danmaku::{Advanced, Coordinate, Layer, Polyline, Trajectory};
use danmaku_core::motion::{Mode, Placement, Planner};
use media_core::playback::Picture;
use mobile_client::{
    overlay::{AdvancedPayload, Style, TrajectoryPayload},
    preferences::{CaptionPosition, subtitles::CaptionStyle},
};
use ratatui_core::layout::Rect;
use serde::{Deserialize, Serialize};
use tiny_skia::{FilterQuality, Mask as ClipMask, Pixmap, PixmapMut, PixmapPaint, Transform};

use raster::{Fonts, Text};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VideoRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl VideoRect {
    pub(crate) fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width: width.max(1),
            height: height.max(1),
        }
    }

    pub(crate) fn fitted(stage: [u32; 2], picture: [u32; 2]) -> Self {
        let sw = stage[0].max(1);
        let sh = stage[1].max(1);
        let width = picture[0].clamp(1, sw);
        let height = picture[1].clamp(1, sh);
        Self {
            x: (sw - width) / 2,
            y: (sh - height) / 2,
            width,
            height,
        }
    }

    pub(crate) fn cell_rect(self, area: Rect, frame: [u32; 2]) -> Rect {
        if area.is_empty() || frame[0] == 0 || frame[1] == 0 {
            return area;
        }
        let fw = u64::from(frame[0]);
        let fh = u64::from(frame[1]);
        let aw = u64::from(area.width);
        let ah = u64::from(area.height);
        let left = ((u64::from(self.x) * aw).div_ceil(fw)).min(aw) as u16;
        let top = ((u64::from(self.y) * ah).div_ceil(fh)).min(ah) as u16;
        let right = ((u64::from(self.x.saturating_add(self.width)) * aw) / fw).min(aw) as u16;
        let bottom = ((u64::from(self.y.saturating_add(self.height)) * ah) / fh).min(ah) as u16;
        if right <= left || bottom <= top {
            return area;
        }
        Rect::new(area.x + left, area.y + top, right - left, bottom - top)
    }

    fn is_full(self, width: u32, height: u32) -> bool {
        self.x == 0 && self.y == 0 && self.width == width && self.height == height
    }

    fn clip_mask(self, width: u32, height: u32) -> Option<ClipMask> {
        if self.is_full(width, height) {
            return None;
        }
        let mut mask = ClipMask::new(width, height)?;
        let w = width as usize;
        let x0 = (self.x as usize).min(w);
        let x1 = (self.x.saturating_add(self.width) as usize).min(w);
        let y0 = (self.y as usize).min(height as usize);
        let y1 = (self.y.saturating_add(self.height) as usize).min(height as usize);
        let data = mask.data_mut();
        for row in y0..y1 {
            data[row * w + x0..row * w + x1].fill(255);
        }
        Some(mask)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct CaptionLayout {
    position: CaptionPosition,
    custom: Option<f32>,
    top: f32,
    bottom: f32,
    draggable: bool,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub(crate) struct CaptionBounds {
    id: i64,
    rect: [f32; 4],
    start: f32,
    travel: f32,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Timeline {
    id: i64,
    #[serde(default)]
    live: bool,
    danmaku: Vec<Comment>,
    style: Style,
    #[serde(default)]
    subtitles: Vec<Subtitle>,
    #[serde(default)]
    caption_scale: u16,
    #[serde(default)]
    caption_style: CaptionStyle,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    time_ms: u64,
    text: String,
    color: u32,
    mode: String,
    own: bool,
    advanced: Option<Box<AdvancedPayload>>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Subtitle {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

impl Timeline {
    fn caption(&self, now: u64) -> Option<(usize, &Subtitle)> {
        let i = self.subtitles.partition_point(|line| line.end_ms <= now);
        self.subtitles
            .get(i)
            .filter(|line| line.start_ms <= now)
            .map(|line| (i, line))
    }
}

pub(crate) struct Overlay {
    picture: Option<Geometry>,
    timeline: Option<Arc<Timeline>>,
    stage: Option<Stage>,
    danmaku: bool,
    subtitles: bool,
    layout: CaptionLayout,
    subjects: u64,
    last_ms: u64,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            picture: None,
            timeline: None,
            stage: None,
            danmaku: true,
            subtitles: true,
            layout: CaptionLayout::default(),
            subjects: 0,
            last_ms: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    size: [u32; 2],
    matrix: [i8; 4],
}

pub(crate) fn warm_up() {
    let _ = std::thread::Builder::new().name("tui-fonts".into()).spawn(|| {
        drop(Fonts::shared());
    });
}

impl Overlay {
    pub(crate) fn set_picture(&mut self, size: [u32; 2], angle: i64, mirrored: bool) {
        let mut picture = Picture::default();
        picture.rotate_to(angle.rem_euclid(360) as u16);
        picture.set_mirrored(mirrored);
        let next = Geometry { size, matrix: picture.matrix() };
        if self.picture != Some(next) {
            self.picture = Some(next);
            self.stage = None;
        }
    }

    pub(crate) fn set_timeline_for(&mut self, id: i64, json: &str) -> Result<(), serde_json::Error> {
        if json.is_empty() {
            self.timeline = None;
            self.stage = None;
            self.last_ms = 0;
            return Ok(());
        }
        let mut next: Timeline = serde_json::from_str(json)?;
        if next.id != id {
            return Ok(());
        }
        if next.live {
            let existing = self
                .timeline
                .as_mut()
                .filter(|old| old.live && old.id == next.id)
                .map(Arc::make_mut);
            let seq = existing
                .as_ref()
                .and_then(|old| old.danmaku.last())
                .map_or(0, |c| c.seq);
            next.danmaku.retain(|row| row.seq > seq);
            let start = existing
                .as_ref()
                .and_then(|old| old.danmaku.last())
                .map_or(self.last_ms, |c| c.time_ms.max(self.last_ms));
            let count = next.danmaku.len() as u64;
            for (i, row) in next.danmaku.iter_mut().enumerate() {
                row.time_ms = start.saturating_add(i as u64 * 500 / count);
            }
            if let Some(old) = existing {
                if old.style != next.style {
                    old.style = next.style;
                    self.stage = None;
                }
                old.danmaku.extend(next.danmaku);
                let drop = old.danmaku.len().saturating_sub(256);
                old.danmaku.drain(..drop);
                if let Some(stage) = &mut self.stage {
                    stage.cursor = stage.cursor.saturating_sub(drop);
                }
                return Ok(());
            }
        } else {
            next.danmaku.sort_by_key(|c| c.time_ms);
        }
        self.timeline = Some(Arc::new(next));
        self.stage = None;
        Ok(())
    }

    pub(crate) fn set_enabled(&mut self, danmaku: bool, subtitles: bool) {
        if (self.danmaku, self.subtitles) != (danmaku, subtitles) {
            self.stage = None;
            self.danmaku = danmaku;
            self.subtitles = subtitles;
        }
    }

    pub(crate) fn set_layout(&mut self, layout: CaptionLayout, subjects: u64) {
        self.layout = layout;
        self.subjects = subjects;
    }

    pub(crate) fn draw(
        &mut self,
        pixels: &mut [u8],
        width: u32,
        height: u32,
        position_ms: u64,
    ) -> Option<CaptionBounds> {
        if position_ms < self.last_ms || position_ms - self.last_ms > 2000 {
            self.stage = None;
        }
        self.last_ms = position_ms;
        let timeline = self.timeline.as_ref()?;
        let captions = self.subtitles && !timeline.subtitles.is_empty();
        let comments = self.danmaku && timeline.style.opacity > 0 && !timeline.danmaku.is_empty();
        if !captions && !comments {
            return None;
        }
        let mut canvas = PixmapMut::from_bytes(pixels, width, height)?;
        let size = [width as f32, height as f32];
        let content = self.picture.map_or_else(
            || VideoRect::full(width, height),
            |p| VideoRect::fitted([width, height], p.size),
        );
        if self
            .stage
            .as_ref()
            .is_none_or(|s| s.size != size || s.content != content)
        {
            self.stage = Stage::new(size, content, timeline, captions, self.picture);
        }
        let stage = self.stage.as_mut()?;
        if comments {
            stage.advance(timeline, position_ms);
            stage.paint(&mut canvas, position_ms, self.subjects);
        }
        if !captions {
            return None;
        }
        stage.caption(timeline, &mut canvas, position_ms, self.layout)
    }
}

struct Stage {
    size: [f32; 2],
    content: VideoRect,
    clip: Option<ClipMask>,
    picture: Geometry,
    base: f32,
    max_age: u64,
    step: f32,
    opacity: f32,
    planner: Planner,
    cursor: usize,
    active: Vec<Cue>,
    special: Vec<Animated>,
    subtitle: Option<(usize, Pixmap)>,
}

struct Cue {
    start: u64,
    placement: Placement,
    image: Pixmap,
    mask: Option<Box<Mask>>,
}

struct Mask {
    key: u64,
    intervals: [f64; 32],
}

struct Animated {
    start: u64,
    motion: Advanced,
    image: Pixmap,
}

impl Stage {
    fn new(
        size: [f32; 2],
        content: VideoRect,
        timeline: &Timeline,
        captions: bool,
        picture: Option<Geometry>,
    ) -> Option<Self> {
        let style = timeline.style;
        let width = content.width as f32;
        let height = content.height as f32;
        let base = (height / 21.).clamp(12., 32.);
        let font = font_size(base, style);
        let step = (font * (f32::from(style.line_height) / 10.).max(1.4) + 2.).ceil();
        let area = height * f32::from(style.area) / 100.;
        let usable = if captions {
            area.min(height - base * 3.8)
        } else {
            area
        };
        let viewport = style.viewport(width.into(), usable.max(step).into(), step.into());
        let travel = viewport.scroll_ms * if viewport.fixed_speed { 3. } else { 1. };
        Some(Self {
            size,
            content,
            clip: content.clip_mask(size[0] as u32, size[1] as u32),
            picture: picture.unwrap_or(Geometry {
                size: [content.width, content.height],
                matrix: Picture::default().matrix(),
            }),
            max_age: travel.max(viewport.fixed_ms) as u64,
            base,
            step,
            opacity: (f32::from(style.opacity) / 100.).min(1.),
            planner: Planner::new(viewport)?,
            cursor: 0,
            active: Vec::new(),
            special: Vec::new(),
            subtitle: None,
        })
    }

    fn advance(&mut self, timeline: &Timeline, now: u64) {
        self.active.retain(|c| now - c.start < c.placement.duration_ms);
        self.special
            .retain(|c| ((now - c.start) as f64) < c.motion.duration * 1000.);
        let style = timeline.style;
        let size = font_size(self.base, style);
        let content_size = [self.content.width as f32, self.content.height as f32];
        if timeline.danmaku.get(self.cursor).is_none_or(|row| row.time_ms > now) {
            return;
        }
        let mut fonts = Fonts::shared();
        let mut reordered = false;
        for row in timeline.danmaku[self.cursor..].iter().take_while(|r| r.time_ms <= now) {
            self.cursor += 1;
            let age = now - row.time_ms;
            if let Some(payload) = row.advanced.as_deref() {
                if age < payload.duration_ms
                    && self.special.len() < 16
                    && let Some(item) = Animated::new(row, payload, &mut fonts, content_size)
                {
                    self.special.push(item);
                    reordered = true;
                }
                continue;
            }
            if age >= self.max_age {
                continue;
            }
            let mode = match row.mode.as_str() {
                "top" => Mode::Top,
                "bottom" => Mode::Bottom,
                "reverse" => Mode::Reverse,
                "scroll" => Mode::Scroll,
                _ => continue,
            };
            let width = content_size[0]
                * if matches!(mode, Mode::Top | Mode::Bottom) {
                    0.98
                } else {
                    1.5
                };
            let text = Text {
                size,
                weight: style.weight,
                family: None,
                color: row.color,
                stroke: f32::from(style.outline) * size / 320.,
                lines: 1,
                width,
                caption: None,
            };
            let buffer = fonts.shape(&row.text, &text);
            let Some(line) = buffer.layout_runs().next() else {
                continue;
            };
            let measured = (line.line_w.min(width) + 2. * (text.stroke.ceil() + 1.)).ceil();
            let Some(placement) = self.planner.place(row.time_ms, mode, measured.into(), row.own) else {
                continue;
            };
            if age < placement.duration_ms
                && let Some(image) = fonts.raster(&buffer, &text)
            {
                self.active
                    .push(Cue { start: row.time_ms, placement, image, mask: None });
            }
        }
        if reordered {
            self.special.sort_by_key(|c| c.motion.layer);
        }
    }

    fn paint(&mut self, canvas: &mut PixmapMut<'_>, now: u64, subjects: u64) {
        let paint = PixmapPaint { opacity: self.opacity, ..Default::default() };
        let clip = self.clip.as_ref();
        let ox = f64::from(self.content.x);
        let oy = f64::from(self.content.y);
        let content_size = [self.content.width as f32, self.content.height as f32];
        for cue in &mut self.active {
            let placement = cue.placement;
            let x = placement.left + placement.velocity * (now - cue.start) as f64;
            let y = placement.y + ((self.step - cue.image.height() as f32) / 2.).max(0.) as f64;
            if subjects > 0 && cue.hidden(subjects, content_size, self.picture, y, now) {
                continue;
            }
            canvas.draw_pixmap(
                (x + ox).round() as i32,
                (y + oy).round() as i32,
                cue.image.as_ref(),
                &paint,
                Transform::identity(),
                clip,
            );
        }
        for item in &self.special {
            let motion = &item.motion;
            let dimensions = [item.image.width() as f32, item.image.height() as f32];
            let elapsed = (now - item.start) as f64 / 1000.;
            let ([x, y], opacity) = motion.sample(elapsed, content_size, dimensions);
            let transform = Transform::from_scale(motion.horizontal_scale, 1.)
                .post_rotate(motion.rotation)
                .post_translate(x + self.content.x as f32, y + self.content.y as f32);
            let paint = PixmapPaint {
                opacity: (opacity * self.opacity).clamp(0., 1.),
                quality: FilterQuality::Bilinear,
                ..Default::default()
            };
            canvas.draw_pixmap(0, 0, item.image.as_ref(), &paint, transform, clip);
        }
    }

    fn caption(
        &mut self,
        timeline: &Timeline,
        canvas: &mut PixmapMut<'_>,
        now: u64,
        layout: CaptionLayout,
    ) -> Option<CaptionBounds> {
        let (i, line) = timeline.caption(now)?;
        let left = self.content.x as f32;
        let top = self.content.y as f32;
        let width = self.content.width as f32;
        let height = self.content.height as f32;
        let style = timeline.caption_style;
        if self.subtitle.as_ref().is_none_or(|(index, _)| *index != i) {
            let mut fonts = Fonts::shared();
            let size =
                (height / 21.).clamp(12., 32.) * 1.12 * f32::from(timeline.caption_scale.clamp(80, 140))
                    / 100.;
            let text = Text {
                size,
                weight: style.weight,
                family: None,
                color: 0xffffff,
                stroke: size * 0.05 * f32::from(style.outline),
                lines: 3,
                width: (width * (1. - f32::from(style.side_margin) / 50.) - 12.).max(1.),
                caption: Some(style.opacity),
            };
            let buffer = fonts.shape(&line.text, &text);
            self.subtitle = fonts.raster(&buffer, &text).map(|image| (i, image));
        }
        let (_, image) = self.subtitle.as_ref()?;
        let margin = height * f32::from(style.bottom_margin) / 100.;
        let available = height - image.height() as f32;
        let target = match layout.custom.or(layout.position.fraction()) {
            Some(fraction) => margin + fraction * (available - 2. * margin),
            None => match layout.position {
                CaptionPosition::Top => height * 0.05 + margin,
                CaptionPosition::Raised => available - height * 0.22 - margin,
                _ => available - height * 0.04 - margin,
            },
        };
        let min_y = top.max(self.size[1] * layout.top);
        let max_y = (top + height - image.height() as f32)
            .min(self.size[1] * (1. - layout.bottom) - image.height() as f32)
            .max(min_y);
        let y = (target + top).clamp(min_y, max_y).max(0.);
        let x = left + (width - image.width() as f32) / 2.;
        canvas.draw_pixmap(
            x.round() as i32,
            y.round() as i32,
            image.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            self.clip.as_ref(),
        );
        let travel = available - 2. * margin;
        let [w, h] = self.size;
        (layout.draggable && travel > 1.).then(|| CaptionBounds {
            id: timeline.id,
            rect: [
                (x / w).max(0.),
                y / h,
                ((x + image.width() as f32) / w).min(1.),
                ((y + image.height() as f32) / h).min(1.),
            ],
            start: ((y - top - margin) / travel).clamp(0., 1.),
            travel: travel / h,
        })
    }
}

fn font_size(base: f32, style: Style) -> f32 {
    (base * f32::from(style.scale) / 100.).clamp(9., 64.)
}

impl Cue {
    fn hidden(&mut self, key: u64, size: [f32; 2], picture: Geometry, y: f64, now: u64) -> bool {
        let mask = self
            .mask
            .get_or_insert_with(|| Box::new(Mask { key: 0, intervals: [0.; 32] }));
        if mask.key != key {
            let [w, h] = picture.size.map(f64::from);
            let [dx, dy] = [(w - f64::from(size[0])) / 2., (h - f64::from(size[1])) / 2.];
            let mut data = [0.; 42];
            data[..6].copy_from_slice(&[4., key as f64, 0., 0., 1., 1.]);
            data[6..10].copy_from_slice(&picture.matrix.map(f64::from));
            data[10..17].copy_from_slice(&[
                self.start as f64,
                (self.start + self.placement.duration_ms) as f64,
                (self.placement.left + dx) / w,
                self.placement.velocity / w,
                f64::from(self.image.width()) / w,
                (y + dy) / h,
                (y + dy + f64::from(self.image.height())) / h,
            ]);
            mask.key = key;
            if danmaku_core::batch::plan(&mut data) {
                mask.intervals.copy_from_slice(&data[10..]);
            } else {
                mask.intervals[0] = 0.;
            }
        }
        let n = mask.intervals[0] as usize;
        mask.intervals[1..=n]
            .as_chunks::<2>()
            .0
            .iter()
            .any(|pair| (pair[0]..pair[1]).contains(&(now as f64)))
    }
}

impl Animated {
    fn new(row: &Comment, payload: &AdvancedPayload, fonts: &mut Fonts, size: [f32; 2]) -> Option<Self> {
        let coordinate = |value, relative| {
            if relative {
                Coordinate::Relative(value)
            } else {
                Coordinate::Absolute(value)
            }
        };
        let trajectory = match &payload.trajectory {
            TrajectoryPayload::Line {
                from_x,
                from_x_rel,
                from_y,
                from_y_rel,
                to_x,
                to_x_rel,
                to_y,
                to_y_rel,
            } => Trajectory::Line {
                from: [coordinate(*from_x, *from_x_rel), coordinate(*from_y, *from_y_rel)],
                to: [coordinate(*to_x, *to_x_rel), coordinate(*to_y, *to_y_rel)],
            },
            TrajectoryPayload::Path { points } => {
                Trajectory::Path(Polyline::new(points.iter().copied())?)
            }
        };
        let motion = Advanced {
            layer: Layer {
                segment: payload.layer_segment,
                order: payload.layer_order,
            },
            trajectory,
            text: row.text.clone(),
            family: payload.family.clone(),
            alpha: (payload.alpha_start, payload.alpha_end),
            duration: payload.duration_ms as f64 / 1000.,
            travel: payload.travel_ms as f64 / 1000.,
            delay: payload.delay_ms as f64 / 1000.,
            ease_in: payload.ease_in,
            outline: payload.outline,
            rotation: payload.rotate_z,
            horizontal_scale: payload.horizontal_scale,
        };
        let text = Text {
            size: (payload.font_size as f32).clamp(8., 96.),
            weight: 500,
            family: motion.family.as_deref(),
            color: row.color,
            stroke: if motion.outline { 1. } else { 0. },
            lines: 12,
            width: size[0],
            caption: None,
        };
        let buffer = fonts.shape(&motion.text, &text);
        let image = fonts.raster(&buffer, &text)?;
        Some(Self { start: row.time_ms, motion, image })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mobile_client::{
        comments::Comments,
        overlay::{LiveComment, live_frame},
    };
    use serde_json::json;

    #[test]
    fn seeking_and_resizing_restore_the_current_caption_and_comment() -> Result<(), serde_json::Error> {
        let timeline = json!({
            "id": 7,
            "style": Style::new(&Comments::default(), false),
            "captionScale": 100,
            "danmaku": [{"timeMs":1000, "text":"一起看", "mode":"scroll", "own":false, "color":0xffffff}],
            "subtitles": [{"startMs":2000, "endMs":3000, "text":"双语字幕\nCaptions"}],
        });
        let mut overlay = Overlay::default();
        overlay.set_timeline_for(7, &timeline.to_string())?;
        let mut layout = CaptionLayout { draggable: true, ..Default::default() };
        overlay.set_layout(layout, 0);
        let mut pixels = vec![0; 320 * 180 * 4];
        let bounds = overlay.draw(&mut pixels, 320, 180, 2500);
        assert!(bounds.is_some_and(|b| b.id == 7 && b.start > 0.5));
        assert_eq!(overlay.stage.as_ref().map(|s| s.active.len()), Some(1));
        let original = pixels.clone();
        assert!(overlay.draw(&mut pixels, 320, 180, 8000).is_none());
        assert!(overlay.stage.as_ref().is_some_and(|s| s.active.is_empty()));
        pixels.fill(0);
        assert_eq!(overlay.draw(&mut pixels, 320, 180, 2500), bounds);
        assert_eq!(pixels, original);
        layout.custom = Some(0.15);
        overlay.set_layout(layout, 0);
        overlay.set_enabled(false, true);
        assert!(
            overlay
                .draw(&mut pixels, 240, 135, 2500)
                .is_some_and(|b| (b.start - 0.15).abs() < 0.01)
        );
        assert!(overlay.stage.as_ref().is_some_and(|s| s.active.is_empty()));
        overlay.set_timeline_for(
            7,
            &json!({
                "id": 6, "style": Style::new(&Comments::default(), false), "danmaku": [],
            })
            .to_string(),
        )?;
        assert!(overlay.draw(&mut pixels, 240, 135, 2500).is_some());
        overlay.set_timeline_for(7, "")?;
        assert!(overlay.draw(&mut pixels, 240, 135, 2500).is_none());
        Ok(())
    }

    #[test]
    fn live_refresh_keeps_active_cues_and_skips_replayed_sequences() -> Result<(), String> {
        let mut overlay = Overlay::default();
        let row = |seq| LiveComment {
            seq,
            text: format!("直播 {seq}"),
            mode: "top",
            color: 0xffffff,
            own: false,
        };
        let mut pixels = vec![0; 320 * 180 * 4];
        for count in [1, 2, 2] {
            let rows = (1..=count).map(row).collect::<Vec<_>>();
            let timeline = live_frame(3, &rows, &Comments::default(), false)?;
            overlay.set_timeline_for(3, &timeline).map_err(|e| e.to_string())?;
            overlay.draw(&mut pixels, 320, 180, count * 100);
        }
        assert_eq!(overlay.stage.as_ref().map(|s| s.active.len()), Some(2));
        overlay.draw(&mut pixels, 320, 180, 4500);
        assert!(overlay.stage.as_ref().is_some_and(|s| s.active.is_empty()));
        Ok(())
    }

    #[test]
    fn letterboxed_and_pillarboxed_danmaku_stay_inside_fitted_video_rect()
    -> Result<(), serde_json::Error> {
        let timeline = json!({
            "id": 11,
            "style": Style::new(&Comments::default(), false),
            "danmaku": [
                {"timeMs": 1000, "text": "顶部弹幕不应出现在黑边", "mode": "top", "own": false, "color": 0xffffff},
                {"timeMs": 1000, "text": "滚动弹幕限制在画面内", "mode": "scroll", "own": false, "color": 0xff4444},
                {"timeMs": 1000, "text": "底部弹幕也不超出黑边", "mode": "bottom", "own": false, "color": 0x44ff44}
            ],
            "subtitles": [{"startMs": 1000, "endMs": 4000, "text": "测试字幕"}],
        });

        let mut letterbox = Overlay::default();
        letterbox.set_timeline_for(11, &timeline.to_string())?;
        letterbox.set_picture([320, 180], 0, false);
        let mut pixels = vec![0u8; 320 * 360 * 4];
        letterbox.draw(&mut pixels, 320, 360, 2000);
        let top_bar = &pixels[..320 * 90 * 4];
        let bottom_bar = &pixels[320 * 270 * 4..];
        let inside = &pixels[320 * 90 * 4..320 * 270 * 4];
        assert!(top_bar.iter().all(|&b| b == 0));
        assert!(bottom_bar.iter().all(|&b| b == 0));
        assert!(inside.iter().any(|&b| b != 0));

        let mut pillarbox = Overlay::default();
        pillarbox.set_timeline_for(11, &timeline.to_string())?;
        pillarbox.set_picture([240, 180], 0, false);
        let mut wide = vec![0u8; 400 * 180 * 4];
        pillarbox.draw(&mut wide, 400, 180, 2000);
        let mut inside_painted = false;
        for y in 0..180usize {
            let row = &wide[y * 400 * 4..(y + 1) * 400 * 4];
            assert!(row[..80 * 4].iter().all(|&b| b == 0));
            assert!(row[320 * 4..].iter().all(|&b| b == 0));
            inside_painted |= row[80 * 4..320 * 4].iter().any(|&b| b != 0);
        }
        assert!(inside_painted);
        Ok(())
    }
}
