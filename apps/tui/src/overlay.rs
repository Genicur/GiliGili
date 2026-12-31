mod raster;
pub(crate) mod blocks;

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use app_core::danmaku::{Advanced, Coordinate, Layer, Polyline, Trajectory};
use danmaku_core::motion::{Mode, Placement, Planner};
use media_core::playback::Picture;
use mobile_client::{
    overlay::{AdvancedPayload, Style, TrajectoryPayload},
    preferences::{CaptionPosition, subtitles::CaptionStyle},
};
use ratatui_core::layout::Rect;
use serde::{Deserialize, Serialize};
use tiny_skia::{FilterQuality, PixmapMut, PixmapPaint, PixmapRef, Point, Transform};

use raster::{Fonts, RasterImage, Text};

const CUE_CACHE_MAX_ENTRIES: usize = 256;
const CUE_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const CUE_CACHE_MAX_ITEM_BYTES: usize = 256 * 1024;
const MAX_SPECIAL_ACTIVE: usize = 96;
const MAX_RASTERS_PER_FRAME: usize = 8;
const SPECIAL_BUF_SHRINK_THRESHOLD: usize = 512 * 1024;

fn default_caption_scale() -> u16 {
    100
}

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
    #[serde(default = "default_caption_scale")]
    caption_scale: u16,
    #[serde(default)]
    caption_style: CaptionStyle,
    #[serde(skip)]
    has_advanced: bool,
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

#[derive(Clone, PartialEq, Eq, Deserialize)]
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct CueStyleKey {
    color: u32,
    size_bits: u32,
    weight: u16,
    stroke_bits: u32,
    width_bits: u32,
    own: bool,
}

struct CueCacheEntry {
    style: CueStyleKey,
    tick: u64,
    measured: f32,
    image: Arc<RasterImage>,
    bytes: usize,
}

#[derive(Default)]
struct CueCache {
    entries: HashMap<Arc<str>, Vec<CueCacheEntry>>,
    count: usize,
    bytes: usize,
    tick: u64,
}

impl CueCache {
    fn get(&mut self, text: &str, style: CueStyleKey) -> Option<(f32, Arc<RasterImage>)> {
        let bucket = self.entries.get_mut(text)?;
        let entry = bucket.iter_mut().find(|entry| entry.style == style)?;
        self.tick = self.tick.wrapping_add(1);
        entry.tick = self.tick;
        Some((entry.measured, Arc::clone(&entry.image)))
    }

    fn insert(&mut self, text: &str, style: CueStyleKey, measured: f32, image: Arc<RasterImage>) {
        let bytes = image.pixmap.data().len() + image.spans.len() * std::mem::size_of::<(u16, u16)>();
        if bytes == 0 || bytes > CUE_CACHE_MAX_ITEM_BYTES {
            return;
        }
        if let Some(bucket) = self.entries.get_mut(text)
            && let Some(existing) = bucket.iter_mut().find(|entry| entry.style == style)
        {
            self.bytes = self.bytes.saturating_sub(existing.bytes);
            self.tick = self.tick.wrapping_add(1);
            existing.tick = self.tick;
            existing.measured = measured;
            existing.image = image;
            existing.bytes = bytes;
            self.bytes += bytes;
            return;
        }
        while self.count >= CUE_CACHE_MAX_ENTRIES || self.bytes + bytes > CUE_CACHE_MAX_BYTES {
            if !self.evict_oldest() {
                break;
            }
        }
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        self.entries.entry(Arc::from(text)).or_default().push(CueCacheEntry {
            style,
            tick,
            measured,
            image,
            bytes,
        });
        self.count += 1;
        self.bytes += bytes;
    }

    fn evict_oldest(&mut self) -> bool {
        let mut victim: Option<(Arc<str>, usize, u64)> = None;
        for (key, bucket) in &self.entries {
            for (idx, entry) in bucket.iter().enumerate() {
                if victim.as_ref().is_none_or(|(_, _, oldest)| entry.tick < *oldest) {
                    victim = Some((Arc::clone(key), idx, entry.tick));
                }
            }
        }
        let Some((key, idx, _)) = victim else {
            return false;
        };
        if let Some(bucket) = self.entries.get_mut(&key) {
            let removed = bucket.swap_remove(idx);
            self.count = self.count.saturating_sub(1);
            self.bytes = self.bytes.saturating_sub(removed.bytes);
            if bucket.is_empty() {
                self.entries.remove(&key);
            }
            return true;
        }
        false
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.count = 0;
        self.bytes = 0;
    }
}

fn next_timeline_gen() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) struct Overlay {
    picture: Option<Geometry>,
    timeline: Option<Arc<Timeline>>,
    timeline_gen: u64,
    stage: Option<Stage>,
    cue_cache: CueCache,
    danmaku: bool,
    subtitles: bool,
    layout: CaptionLayout,
    subjects: u64,
    last_ms: u64,
    last_live_seq: u64,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            picture: None,
            timeline: None,
            timeline_gen: 0,
            stage: None,
            cue_cache: CueCache::default(),
            danmaku: true,
            subtitles: true,
            layout: CaptionLayout::default(),
            subjects: 0,
            last_ms: 0,
            last_live_seq: 0,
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

pub(crate) fn clear_font_caches() {
    Fonts::clear_caches();
}

impl Overlay {
    pub(crate) fn release_stage(&mut self) {
        self.stage = None;
        self.cue_cache.clear();
    }

    pub(crate) fn timeline_style(&self) -> Option<Style> {
        self.timeline.as_ref().map(|t| t.style)
    }

    pub(crate) fn reset_live_clock(&mut self) {
        if let Some(timeline) = self.timeline.as_mut().filter(|t| t.live) {
            let timeline = Arc::make_mut(timeline);
            if let Some(last) = timeline.danmaku.last() {
                self.last_live_seq = self.last_live_seq.max(last.seq);
            }
            if !timeline.danmaku.is_empty() {
                timeline.danmaku.clear();
                self.timeline_gen = next_timeline_gen();
            }
            self.stage = None;
            self.last_ms = 0;
        }
    }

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

    pub(crate) fn set_timeline_for(&mut self, id: i64, json: &str) -> Result<bool, serde_json::Error> {
        if json.is_empty() {
            let changed = self.timeline.take().is_some();
            if changed {
                self.timeline_gen = next_timeline_gen();
                self.stage = None;
                self.cue_cache.clear();
                self.last_ms = 0;
                self.last_live_seq = 0;
            }
            return Ok(changed);
        }
        let mut next: Timeline = serde_json::from_str(json)?;
        if next.id != id {
            return Ok(false);
        }
        next.has_advanced = next.danmaku.iter().any(|c| c.advanced.is_some());
        if next.live {
            if !self.timeline.as_ref().is_some_and(|old| old.live && old.id == next.id) {
                self.last_live_seq = 0;
            }
            let existing = self
                .timeline
                .as_mut()
                .filter(|old| old.live && old.id == next.id)
                .map(Arc::make_mut);
            let seq = existing
                .as_ref()
                .and_then(|old| old.danmaku.last())
                .map_or(self.last_live_seq, |c| c.seq.max(self.last_live_seq));
            next.danmaku.retain(|row| row.seq > seq);
            if let Some(last) = next.danmaku.last() {
                self.last_live_seq = self.last_live_seq.max(last.seq);
            }
            let start = existing
                .as_ref()
                .and_then(|old| old.danmaku.last())
                .map_or(self.last_ms, |c| c.time_ms.max(self.last_ms));
            let count = next.danmaku.len() as u64;
            for (i, row) in next.danmaku.iter_mut().enumerate() {
                row.time_ms = start.saturating_add(i as u64 * 500 / count);
            }
            if let Some(old) = existing {
                let mutated = old.style != next.style || !next.danmaku.is_empty();
                if old.style != next.style {
                    old.style = next.style;
                    self.stage = None;
                }
                old.has_advanced |= next.has_advanced;
                old.danmaku.extend(next.danmaku);
                let drop = old.danmaku.len().saturating_sub(256);
                old.danmaku.drain(..drop);
                if let Some(stage) = &mut self.stage {
                    stage.cursor = stage.cursor.saturating_sub(drop);
                }
                if mutated {
                    self.timeline_gen = next_timeline_gen();
                }
                return Ok(mutated);
            }
        } else {
            self.last_live_seq = 0;
            next.danmaku.sort_by_key(|c| (c.time_ms, !c.own));
            let mut unchanged = false;
            let preserved = if let (Some(old), Some(stage)) = (&self.timeline, &mut self.stage)
                && !old.live
                && old.id == next.id
                && old.style == next.style
                && old.subtitles.is_empty() == next.subtitles.is_empty()
                && !old.danmaku.is_empty()
                && !next.danmaku.is_empty()
                && let Some(ingested) = stage.ingested_ms
            {
                let old_first = old.danmaku[0].time_ms;
                let next_first = next.danmaku[0].time_ms;
                let covered = old_first <= ingested
                    && (old_first <= ingested.saturating_sub(stage.max_age) || next_first >= old_first);
                let cutoff = ingested.min(old.danmaku.last().map_or(0, |c| c.time_ms));
                let old_own = old.danmaku.iter().filter(|c| c.own && c.time_ms <= cutoff).count();
                let next_own = next.danmaku.iter().filter(|c| c.own && c.time_ms <= cutoff).count();
                if covered && old_own == next_own {
                    let subs_same = old.subtitles == next.subtitles
                        && old.caption_scale == next.caption_scale
                        && old.caption_style == next.caption_style;
                    if !subs_same {
                        stage.subtitle = None;
                    }
                    unchanged = subs_same
                        && old.danmaku.len() == next.danmaku.len()
                        && old.danmaku.first().map(|c| (c.time_ms, c.text.as_str()))
                            == next.danmaku.first().map(|c| (c.time_ms, c.text.as_str()))
                        && old.danmaku.last().map(|c| (c.time_ms, c.text.as_str()))
                            == next.danmaku.last().map(|c| (c.time_ms, c.text.as_str()));
                    stage.cursor = next.danmaku.partition_point(|r| r.time_ms <= cutoff);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if unchanged {
                return Ok(false);
            }
            self.timeline = Some(Arc::new(next));
            self.timeline_gen = next_timeline_gen();
            if !preserved {
                self.stage = None;
            }
            return Ok(true);
        }
        self.timeline = Some(Arc::new(next));
        self.timeline_gen = next_timeline_gen();
        self.stage = None;
        Ok(true)
    }

    pub(crate) fn set_enabled(&mut self, danmaku: bool, subtitles: bool) -> bool {
        if (self.danmaku, self.subtitles) != (danmaku, subtitles) {
            self.stage = None;
            self.danmaku = danmaku;
            self.subtitles = subtitles;
            return true;
        }
        false
    }

    pub(crate) fn set_layout(&mut self, layout: CaptionLayout, subjects: u64) -> bool {
        if self.layout == layout && self.subjects == subjects {
            return false;
        }
        let prev_top = self.layout.custom.is_some_and(|c| c < 0.3);
        let next_top = layout.custom.is_some_and(|c| c < 0.3);
        if self.layout.position != layout.position || prev_top != next_top {
            self.stage = None;
        }
        self.layout = layout;
        self.subjects = subjects;
        true
    }

    pub(crate) fn draw(
        &mut self,
        rgb: &mut [u8],
        width: u32,
        height: u32,
        position_ms: u64,
    ) -> Option<CaptionBounds> {
        if self.timeline.as_ref().is_some_and(|t| t.live)
            && self.last_ms > position_ms.saturating_add(2000)
        {
            self.reset_live_clock();
        } else if position_ms < self.last_ms || position_ms - self.last_ms > 2000 {
            self.stage = None;
        }
        self.last_ms = position_ms;
        let timeline = self.timeline.as_ref()?;
        let captions = self.subtitles && !timeline.subtitles.is_empty();
        let comments = self.danmaku && timeline.style.opacity > 0 && !timeline.danmaku.is_empty();
        if !captions && !comments {
            return None;
        }
        if rgb.len() != (width as usize).saturating_mul(height as usize).saturating_mul(3) {
            return None;
        }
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
            self.stage = Stage::new(size, content, timeline, captions, self.layout, self.picture);
        }
        let stage = self.stage.as_mut()?;
        if comments {
            stage.advance(timeline, position_ms, &mut self.cue_cache);
            stage.paint(rgb, width, height, position_ms, self.subjects);
        }
        if !captions {
            return None;
        }
        stage.caption(timeline, rgb, width, height, position_ms, self.layout)
    }
}

struct Stage {
    size: [f32; 2],
    content: VideoRect,
    picture: Geometry,
    base: f32,
    max_age: u64,
    step: f32,
    opacity: f32,
    opacity_u8: u32,
    planner: Planner,
    cursor: usize,
    ingested_ms: Option<u64>,
    active: Vec<Cue>,
    special: Vec<Animated>,
    special_buf: Option<Vec<u8>>,
    subtitle: Option<(usize, RasterImage)>,
}

struct Cue {
    start: u64,
    placement: Placement,
    image: Arc<RasterImage>,
    mask: Option<Box<Mask>>,
}

struct Mask {
    key: u64,
    intervals: [f64; 32],
}

struct Animated {
    start: u64,
    motion: Advanced,
    image: RasterImage,
}

fn usable_danmaku_height(
    height: f32,
    base: f32,
    step: f32,
    area_pct: u16,
    captions: bool,
    layout: CaptionLayout,
    bottom_margin_pct: u16,
) -> f32 {
    let area = height * f32::from(area_pct) / 100.;
    let usable = if !captions
        || matches!(layout.position, CaptionPosition::Top)
        || layout.custom.is_some_and(|c| c < 0.3)
    {
        area
    } else {
        let margin = height * f32::from(bottom_margin_pct) / 100.;
        let reserved = match layout.position {
            CaptionPosition::Raised => height * 0.22 + base * 2.4 + margin,
            _ => base * 3.8 + margin,
        };
        area.min(height - reserved)
    };
    usable.max(step)
}

impl Stage {
    fn new(
        size: [f32; 2],
        content: VideoRect,
        timeline: &Timeline,
        captions: bool,
        layout: CaptionLayout,
        picture: Option<Geometry>,
    ) -> Option<Self> {
        let style = timeline.style;
        let width = content.width as f32;
        let height = content.height as f32;
        let base = (height / 21.).clamp(12., 32.);
        let font = font_size(base, style);
        let step = (font * (f32::from(style.line_height) / 10.).max(1.4) + 2.).ceil();
        let usable = usable_danmaku_height(
            height,
            base,
            step,
            style.area,
            captions,
            layout,
            timeline.caption_style.bottom_margin,
        );
        let viewport = style.viewport(width.into(), usable.into(), step.into());
        let travel = viewport.scroll_ms * if viewport.fixed_speed { 3. } else { 1. };
        let opacity = (f32::from(style.opacity) / 100.).min(1.);
        Some(Self {
            size,
            content,
            picture: picture.unwrap_or(Geometry {
                size: [content.width, content.height],
                matrix: Picture::default().matrix(),
            }),
            max_age: travel.max(viewport.fixed_ms) as u64,
            base,
            step,
            opacity,
            opacity_u8: (opacity * 255.).round().clamp(0., 255.) as u32,
            planner: Planner::new(viewport)?,
            cursor: 0,
            ingested_ms: None,
            active: Vec::new(),
            special: Vec::new(),
            special_buf: None,
            subtitle: None,
        })
    }

    fn advance(&mut self, timeline: &Timeline, now: u64, cue_cache: &mut CueCache) {
        self.active.retain(|c| now - c.start < c.placement.duration_ms);
        self.special
            .retain(|c| ((now - c.start) as f64) < c.motion.duration * 1000.);
        if self.special.is_empty() && self.special_buf.is_some() {
            self.special_buf = None;
        }
        if self.ingested_ms.is_none() && !timeline.has_advanced {
            self.cursor = timeline
                .danmaku
                .partition_point(|r| r.time_ms < now.saturating_sub(self.max_age));
        }
        let style = timeline.style;
        let size = font_size(self.base, style);
        let content_size = [self.content.width as f32, self.content.height as f32];
        if timeline.danmaku.get(self.cursor).is_none_or(|row| row.time_ms > now) {
            self.ingested_ms = Some(now);
            return;
        }
        let mut fonts: Option<std::sync::MutexGuard<'static, Fonts>> = None;
        let mut reordered = false;
        let mut rasterized = 0usize;
        let mut hit_budget = false;
        let mut last_consumed_ms = self.ingested_ms;
        for row in timeline.danmaku[self.cursor..].iter().take_while(|r| r.time_ms <= now) {
            let age = now - row.time_ms;
            if let Some(payload) = row.advanced.as_deref() {
                if age < payload.duration_ms && self.special.len() < MAX_SPECIAL_ACTIVE {
                    if rasterized >= MAX_RASTERS_PER_FRAME && !row.own {
                        hit_budget = true;
                        break;
                    }
                    let fonts = fonts.get_or_insert_with(Fonts::shared);
                    if let Some(item) = Animated::new(row, payload, fonts, content_size) {
                        self.special.push(item);
                        reordered = true;
                        rasterized += 1;
                    }
                }
                self.cursor += 1;
                last_consumed_ms = Some(row.time_ms);
                continue;
            }
            if age >= self.max_age {
                self.cursor += 1;
                last_consumed_ms = Some(row.time_ms);
                continue;
            }
            let mode = match row.mode.as_str() {
                "top" => Mode::Top,
                "bottom" => Mode::Bottom,
                "reverse" => Mode::Reverse,
                "scroll" => Mode::Scroll,
                _ => {
                    self.cursor += 1;
                    last_consumed_ms = Some(row.time_ms);
                    continue;
                }
            };
            let width = content_size[0]
                * if matches!(mode, Mode::Top | Mode::Bottom) {
                    0.98
                } else {
                    1.5
                };
            let stroke = f32::from(style.outline) * size / 320.;
            let untruncated_key = CueStyleKey {
                color: row.color,
                size_bits: size.to_bits(),
                weight: style.weight,
                stroke_bits: stroke.to_bits(),
                width_bits: 0,
                own: row.own,
            };
            let truncated_key = CueStyleKey { width_bits: width.to_bits(), ..untruncated_key };
            if let Some((measured, image)) = cue_cache
                .get(&row.text, untruncated_key)
                .or_else(|| cue_cache.get(&row.text, truncated_key))
            {
                self.cursor += 1;
                last_consumed_ms = Some(row.time_ms);
                let Some(placement) = self.planner.place(row.time_ms, mode, measured.into(), row.own)
                else {
                    continue;
                };
                if age < placement.duration_ms {
                    self.active
                        .push(Cue { start: row.time_ms, placement, image, mask: None });
                }
                continue;
            }
            if rasterized >= MAX_RASTERS_PER_FRAME && !row.own {
                hit_budget = true;
                break;
            }
            self.cursor += 1;
            last_consumed_ms = Some(row.time_ms);
            let text = Text {
                size,
                weight: style.weight,
                family: None,
                color: row.color,
                stroke,
                lines: 1,
                width,
                caption: None,
                own: row.own,
                shadow: true,
            };
            let fonts = fonts.get_or_insert_with(Fonts::shared);
            let Some(line_w) = fonts.shape_width(&row.text, &text) else {
                continue;
            };
            let pad_x = stroke.clamp(0., 5.).ceil() + 2. + if row.own { 4. } else { 0. };
            let measured = (line_w.min(width) + 2. * pad_x).ceil();
            let Some(placement) = self.planner.place(row.time_ms, mode, measured.into(), row.own) else {
                continue;
            };
            if age < placement.duration_ms
                && let Some(image) = fonts.raster_shaped(&text)
            {
                rasterized += 1;
                let image = Arc::new(image);
                let store_key = if line_w <= width {
                    untruncated_key
                } else {
                    truncated_key
                };
                cue_cache.insert(&row.text, store_key, measured, Arc::clone(&image));
                self.active
                    .push(Cue { start: row.time_ms, placement, image, mask: None });
            }
        }
        self.ingested_ms = if hit_budget { last_consumed_ms } else { Some(now) };
        if reordered {
            self.special.sort_by_key(|c| c.motion.layer);
        }
    }

    fn paint(&mut self, rgb: &mut [u8], fw: u32, fh: u32, now: u64, subjects: u64) {
        let ox = f64::from(self.content.x);
        let oy = f64::from(self.content.y);
        let content_size = [self.content.width as f32, self.content.height as f32];
        for cue in &mut self.active {
            let placement = cue.placement;
            let x = placement.left + placement.velocity * (now - cue.start) as f64;
            let y = placement.y + ((self.step - cue.image.pixmap.height() as f32) / 2.).max(0.) as f64;
            if subjects > 0 && cue.hidden(subjects, content_size, self.picture, y, now) {
                continue;
            }
            blit_premul_rgb24(
                rgb,
                fw,
                fh,
                self.content,
                cue.image.pixmap.as_ref(),
                Some(&cue.image.spans),
                (x + ox).round() as i32,
                (y + oy).round() as i32,
                self.opacity_u8,
            );
        }
        if !self.special.is_empty() {
            let mut draws: Vec<(usize, Transform, f32)> = Vec::with_capacity(self.special.len());
            let mut dirty: Option<[u32; 4]> = None;
            let cw = self.content.width as f32;
            let ch = self.content.height as f32;
            for (idx, item) in self.special.iter().enumerate() {
                let motion = &item.motion;
                if motion.horizontal_scale.abs() < 1e-3 {
                    continue;
                }
                let w = item.image.pixmap.width() as f32;
                let h = item.image.pixmap.height() as f32;
                let elapsed = (now - item.start) as f64 / 1000.;
                let ([x, y], opacity) = motion.sample(elapsed, content_size, [w, h]);
                let eff_opacity = (opacity * self.opacity).clamp(0., 1.);
                if eff_opacity <= 0. {
                    continue;
                }
                let cx = w * 0.5;
                let transform = Transform::from_translate(-cx, 0.)
                    .post_scale(motion.horizontal_scale, 1.)
                    .post_translate(cx, 0.)
                    .post_rotate(motion.rotation)
                    .post_translate(x, y);
                let mut corners = [
                    Point::from_xy(0., 0.),
                    Point::from_xy(w, 0.),
                    Point::from_xy(0., h),
                    Point::from_xy(w, h),
                ];
                transform.map_points(&mut corners);
                let min_x = corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min) - 1.;
                let min_y = corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min) - 1.;
                let max_x = corners.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max) + 1.;
                let max_y = corners.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max) + 1.;
                let x0 = min_x.floor().clamp(0., cw) as u32;
                let y0 = min_y.floor().clamp(0., ch) as u32;
                let x1 = max_x.ceil().clamp(0., cw) as u32;
                let y1 = max_y.ceil().clamp(0., ch) as u32;
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                dirty = Some(match dirty {
                    Some([dx0, dy0, dx1, dy1]) => [dx0.min(x0), dy0.min(y0), dx1.max(x1), dy1.max(y1)],
                    None => [x0, y0, x1, y1],
                });
                draws.push((idx, transform, eff_opacity));
            }
            if let Some([bx0, by0, bx1, by1]) = dirty {
                let bw = bx1 - bx0;
                let bh = by1 - by0;
                let len = (bw as usize).saturating_mul(bh as usize).saturating_mul(4);
                let buf = self.special_buf.get_or_insert_with(|| vec![0; len]);
                if buf.len() != len {
                    buf.resize(len, 0);
                }
                buf.fill(0);
                if let Some(mut canvas) = PixmapMut::from_bytes(buf, bw, bh) {
                    let shift_x = -(bx0 as f32);
                    let shift_y = -(by0 as f32);
                    for (idx, transform, opacity) in draws {
                        let paint = PixmapPaint {
                            opacity,
                            quality: FilterQuality::Bilinear,
                            ..Default::default()
                        };
                        canvas.draw_pixmap(
                            0,
                            0,
                            self.special[idx].image.pixmap.as_ref(),
                            &paint,
                            transform.post_translate(shift_x, shift_y),
                            None,
                        );
                    }
                    blit_premul_rgb24(
                        rgb,
                        fw,
                        fh,
                        self.content,
                        canvas.as_ref(),
                        None,
                        (self.content.x + bx0) as i32,
                        (self.content.y + by0) as i32,
                        255,
                    );
                }
                if buf.capacity() > SPECIAL_BUF_SHRINK_THRESHOLD && len * 4 < buf.capacity() {
                    buf.shrink_to(SPECIAL_BUF_SHRINK_THRESHOLD);
                }
            }
        }
    }

    fn caption(
        &mut self,
        timeline: &Timeline,
        rgb: &mut [u8],
        fw: u32,
        fh: u32,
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
                own: false,
                shadow: true,
            };
            self.subtitle = fonts.raster_text(&line.text, &text).map(|image| (i, image));
        }
        let (_, image) = self.subtitle.as_ref()?;
        let img_w = image.pixmap.width() as f32;
        let img_h = image.pixmap.height() as f32;
        let margin = height * f32::from(style.bottom_margin) / 100.;
        let available = height - img_h;
        let target = match layout.custom.or(layout.position.fraction()) {
            Some(fraction) => margin + fraction * (available - 2. * margin),
            None => match layout.position {
                CaptionPosition::Top => height * 0.05 + margin,
                CaptionPosition::Raised => available - height * 0.22 - margin,
                _ => available - height * 0.04 - margin,
            },
        };
        let min_y = top.max(self.size[1] * layout.top);
        let max_y = (top + height - img_h)
            .min(self.size[1] * (1. - layout.bottom) - img_h)
            .max(min_y);
        let y = (target + top).clamp(min_y, max_y).max(0.);
        let x = left + (width - img_w) / 2.;
        blit_premul_rgb24(
            rgb,
            fw,
            fh,
            self.content,
            image.pixmap.as_ref(),
            Some(&image.spans),
            x.round() as i32,
            y.round() as i32,
            255,
        );
        let travel = available - 2. * margin;
        let [w, h] = self.size;
        (layout.draggable && travel > 1.).then(|| CaptionBounds {
            id: timeline.id,
            rect: [
                (x / w).max(0.),
                y / h,
                ((x + img_w) / w).min(1.),
                ((y + img_h) / h).min(1.),
            ],
            start: ((y - top - margin) / travel).clamp(0., 1.),
            travel: travel / h,
        })
    }
}

#[inline]
fn div255(x: u32) -> u32 {
    (x + 128 + ((x + 128) >> 8)) >> 8
}

#[allow(clippy::too_many_arguments)]
fn blit_premul_rgb24(
    dst: &mut [u8],
    fw: u32,
    fh: u32,
    clip: VideoRect,
    src: PixmapRef<'_>,
    spans: Option<&[(u16, u16)]>,
    dx: i32,
    dy: i32,
    opacity: u32,
) {
    if opacity == 0 || fw == 0 || fh == 0 {
        return;
    }
    let sw = src.width() as usize;
    let sh = src.height() as usize;
    if sw == 0 || sh == 0 {
        return;
    }
    let clip_x0 = clip.x.min(fw) as i32;
    let clip_y0 = clip.y.min(fh) as i32;
    let clip_x1 = clip.x.saturating_add(clip.width).min(fw) as i32;
    let clip_y1 = clip.y.saturating_add(clip.height).min(fh) as i32;
    let x0 = dx.max(clip_x0);
    let y0 = dy.max(clip_y0);
    let x1 = dx.saturating_add(sw as i32).min(clip_x1);
    let y1 = dy.saturating_add(sh as i32).min(clip_y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let sx0 = (x0 - dx) as usize;
    let sy0 = (y0 - dy) as usize;
    let cols = (x1 - x0) as usize;
    let rows = (y1 - y0) as usize;
    let sx1 = sx0 + cols;
    let src_data = src.data();
    let dst_stride = fw as usize * 3;
    let src_stride = sw * 4;
    let dst_x0 = x0 as usize;
    let row_range = |row: usize| -> Option<(usize, usize)> {
        if let Some(spans) = spans
            && let Some(&(min_x, max_x)) = spans.get(sy0 + row)
        {
            let r0 = usize::from(min_x).max(sx0);
            let r1 = usize::from(max_x).min(sx1);
            return (r0 < r1).then_some((r0, r1));
        }
        Some((sx0, sx1))
    };
    if opacity >= 255 {
        for row in 0..rows {
            let Some((r0, r1)) = row_range(row) else {
                continue;
            };
            let span = r1 - r0;
            let s_off = (sy0 + row) * src_stride + r0 * 4;
            let d_off = (y0 as usize + row) * dst_stride + (dst_x0 + (r0 - sx0)) * 3;
            let s_row = &src_data[s_off..s_off + span * 4];
            let d_row = &mut dst[d_off..d_off + span * 3];
            for (d, s) in d_row.as_chunks_mut::<3>().0.iter_mut().zip(s_row.as_chunks::<4>().0) {
                let sa = u32::from(s[3]);
                if sa == 0 {
                    continue;
                }
                if sa == 255 {
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                } else {
                    let inv = 255 - sa;
                    d[0] = (u32::from(s[0]) + div255(u32::from(d[0]) * inv)).min(255) as u8;
                    d[1] = (u32::from(s[1]) + div255(u32::from(d[1]) * inv)).min(255) as u8;
                    d[2] = (u32::from(s[2]) + div255(u32::from(d[2]) * inv)).min(255) as u8;
                }
            }
        }
    } else {
        let inv_op = 255 - opacity;
        for row in 0..rows {
            let Some((r0, r1)) = row_range(row) else {
                continue;
            };
            let span = r1 - r0;
            let s_off = (sy0 + row) * src_stride + r0 * 4;
            let d_off = (y0 as usize + row) * dst_stride + (dst_x0 + (r0 - sx0)) * 3;
            let s_row = &src_data[s_off..s_off + span * 4];
            let d_row = &mut dst[d_off..d_off + span * 3];
            for (d, s) in d_row.as_chunks_mut::<3>().0.iter_mut().zip(s_row.as_chunks::<4>().0) {
                let sa = u32::from(s[3]);
                if sa == 0 {
                    continue;
                }
                let inv = if sa == 255 {
                    inv_op
                } else {
                    255 - div255(sa * opacity)
                };
                d[0] =
                    (div255(u32::from(s[0]) * opacity) + div255(u32::from(d[0]) * inv)).min(255) as u8;
                d[1] =
                    (div255(u32::from(s[1]) * opacity) + div255(u32::from(d[1]) * inv)).min(255) as u8;
                d[2] =
                    (div255(u32::from(s[2]) * opacity) + div255(u32::from(d[2]) * inv)).min(255) as u8;
            }
        }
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
                f64::from(self.image.pixmap.width()) / w,
                (y + dy) / h,
                (y + dy + f64::from(self.image.pixmap.height())) / h,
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
        let font_size = (payload.font_size as f32).clamp(8., 128.);
        let stroke = if motion.outline {
            (font_size * 0.08).clamp(1.5, 3.0)
        } else {
            0.
        };
        let text = Text {
            size: font_size,
            weight: 700,
            family: motion.family.as_deref(),
            color: row.color,
            stroke,
            lines: 12,
            width: size[0],
            caption: None,
            own: false,
            shadow: motion.outline,
        };
        let image = fonts.raster_text(&motion.text, &text)?;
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
    use tiny_skia::Pixmap;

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
        let mut pixels = vec![0; 320 * 180 * 3];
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
        let mut small = vec![0; 240 * 135 * 3];
        assert!(
            overlay
                .draw(&mut small, 240, 135, 2500)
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
        assert!(overlay.draw(&mut small, 240, 135, 2500).is_some());
        overlay.set_timeline_for(7, "")?;
        assert!(overlay.draw(&mut small, 240, 135, 2500).is_none());
        Ok(())
    }

    #[test]
    fn caption_scale_defaults_to_100_when_omitted() -> Result<(), serde_json::Error> {
        let json = json!({
            "id": 15,
            "style": Style::new(&Comments::default(), false),
            "danmaku": [],
            "subtitles": [{"startMs": 1000, "endMs": 3000, "text": "默认缩放"}]
        });
        let timeline: Timeline = serde_json::from_str(&json.to_string())?;
        assert_eq!(timeline.caption_scale, 100);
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
        let mut pixels = vec![0; 320 * 180 * 3];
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
    fn live_reconnect_clock_rollback_clears_old_timestamps_and_preserves_seq_dedup() -> Result<(), String>
    {
        let mut overlay = Overlay::default();
        let row = |seq| LiveComment {
            seq,
            text: format!("重连弹幕 {seq}"),
            mode: "top",
            color: 0xffffff,
            own: false,
        };
        let mut pixels = vec![0; 320 * 180 * 3];
        let first = live_frame(9, &[row(1), row(2)], &Comments::default(), false)?;
        overlay.set_timeline_for(9, &first).map_err(|e| e.to_string())?;
        overlay.draw(&mut pixels, 320, 180, 600_000);

        let before_reconnect = live_frame(9, &[row(1), row(2), row(3)], &Comments::default(), false)?;
        overlay
            .set_timeline_for(9, &before_reconnect)
            .map_err(|e| e.to_string())?;
        overlay.draw(&mut pixels, 320, 180, 600_100);
        assert_eq!(overlay.stage.as_ref().map(|s| s.active.len()), Some(1));

        overlay.draw(&mut pixels, 320, 180, 100);
        assert!(overlay.stage.is_none());

        let after_reconnect =
            live_frame(9, &[row(1), row(2), row(3), row(4)], &Comments::default(), false)?;
        let changed = overlay
            .set_timeline_for(9, &after_reconnect)
            .map_err(|e| e.to_string())?;
        assert!(changed);
        pixels.fill(0);
        overlay.draw(&mut pixels, 320, 180, 200);
        assert_eq!(overlay.stage.as_ref().map(|s| s.active.len()), Some(1));
        assert!(pixels.iter().any(|&b| b != 0));

        overlay.reset_live_clock();
        let replay = live_frame(9, &[row(3), row(4)], &Comments::default(), false)?;
        assert!(!overlay.set_timeline_for(9, &replay).map_err(|e| e.to_string())?);
        let fresh = live_frame(9, &[row(4), row(5)], &Comments::default(), false)?;
        assert!(overlay.set_timeline_for(9, &fresh).map_err(|e| e.to_string())?);
        let blocks = overlay.blocks(150);
        assert!(blocks.is_some());
        let area = Rect::new(0, 0, 24, 8);
        let mut buf = ratatui_core::buffer::Buffer::empty(area);
        if let Some(b) = blocks {
            b.draw(&mut buf, area);
        }
        let rendered: String = buf.content.iter().map(|c| c.symbol()).filter(|s| *s != " ").collect();
        assert!(rendered.contains("重连弹幕5"), "{rendered}");
        assert!(!rendered.contains("重连弹幕4"), "{rendered}");
        Ok(())
    }

    #[test]
    fn custom_caption_crossing_threshold_rebuilds_stage_and_setters_report_changes()
    -> Result<(), serde_json::Error> {
        let mut overlay = Overlay::default();
        assert!(!overlay.set_enabled(true, true));
        assert!(overlay.set_enabled(false, true));
        assert!(overlay.set_enabled(true, true));

        let timeline = json!({
            "id": 70,
            "style": Style::new(&Comments::default(), false),
            "danmaku": [{"timeMs": 1000, "text": "测试", "mode": "top", "own": false, "color": 0xffffff}],
            "subtitles": [{"startMs": 1000, "endMs": 3000, "text": "字幕"}],
        });
        assert!(overlay.set_timeline_for(70, &timeline.to_string())?);
        let mut pixels = vec![0; 320 * 180 * 3];
        overlay.draw(&mut pixels, 320, 180, 1500);
        assert!(overlay.stage.is_some());

        let mut layout = CaptionLayout { custom: Some(0.5), ..Default::default() };
        assert!(overlay.set_layout(layout, 0));
        assert!(!overlay.set_layout(layout, 0));
        assert!(overlay.stage.is_some());

        layout.custom = Some(0.2);
        assert!(overlay.set_layout(layout, 0));
        assert!(overlay.stage.is_none());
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
        let mut pixels = vec![0u8; 320 * 360 * 3];
        letterbox.draw(&mut pixels, 320, 360, 2000);
        let top_bar = &pixels[..320 * 90 * 3];
        let bottom_bar = &pixels[320 * 270 * 3..];
        let inside = &pixels[320 * 90 * 3..320 * 270 * 3];
        assert!(top_bar.iter().all(|&b| b == 0));
        assert!(bottom_bar.iter().all(|&b| b == 0));
        assert!(inside.iter().any(|&b| b != 0));

        let mut pillarbox = Overlay::default();
        pillarbox.set_timeline_for(11, &timeline.to_string())?;
        pillarbox.set_picture([240, 180], 0, false);
        let mut wide = vec![0u8; 400 * 180 * 3];
        pillarbox.draw(&mut wide, 400, 180, 2000);
        let mut inside_painted = false;
        for y in 0..180usize {
            let row = &wide[y * 400 * 3..(y + 1) * 400 * 3];
            assert!(row[..80 * 3].iter().all(|&b| b == 0));
            assert!(row[320 * 3..].iter().all(|&b| b == 0));
            inside_painted |= row[80 * 3..320 * 3].iter().any(|&b| b != 0);
        }
        assert!(inside_painted);
        Ok(())
    }

    #[test]
    fn rgb24_blitter_clips_and_sparse_spans_match_full_blit_exactly() {
        let Some(mut src) = Pixmap::new(6, 3) else {
            return;
        };
        let samples = [
            [0, 0, 0, 0],
            [200, 100, 50, 255],
            [100, 60, 30, 128],
            [50, 40, 20, 64],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 255],
            [180, 180, 180, 200],
            [255, 0, 0, 255],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
        ];
        for (dst, px) in src.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(samples) {
            *dst = px;
        }
        let spans = raster::compute_spans(&src);
        assert_eq!(&*spans, &[(1, 4), (0, 0), (1, 4)]);
        let clip = VideoRect { x: 1, y: 1, width: 4, height: 3 };
        for opacity in [0_u32, 128, 255] {
            let mut full = vec![120u8; 8 * 5 * 3];
            let mut sparse = vec![120u8; 8 * 5 * 3];
            blit_premul_rgb24(&mut full, 8, 5, clip, src.as_ref(), None, 0, 1, opacity);
            blit_premul_rgb24(&mut sparse, 8, 5, clip, src.as_ref(), Some(&spans), 0, 1, opacity);
            assert_eq!(full, sparse, "sparse mismatch at opacity={opacity}");
        }
    }

    #[test]
    fn special_dirty_rect_allocates_small_buffer_and_skips_invisible_cues()
    -> Result<(), serde_json::Error> {
        let style = Style::new(&Comments::default(), false);
        let timeline = json!({
            "id": 55,
            "style": style,
            "danmaku": [
                {
                    "timeMs": 1000,
                    "text": "高级",
                    "mode": "advanced",
                    "own": false,
                    "color": 0xffffff,
                    "advanced": {
                        "durationMs": 3000,
                        "travelMs": 0,
                        "delayMs": 0,
                        "alphaStart": 1.0,
                        "alphaEnd": 1.0,
                        "easeIn": false,
                        "outline": true,
                        "rotateZ": 0.0,
                        "horizontalScale": -1.0,
                        "fontSize": 24,
                        "layerSegment": 1,
                        "layerOrder": 1,
                        "trajectory": {
                            "kind": "line",
                            "fromX": 100.0, "fromXRel": false,
                            "fromY": 80.0, "fromYRel": false,
                            "toX": 100.0, "toXRel": false,
                            "toY": 80.0, "toYRel": false
                        }
                    }
                },
                {
                    "timeMs": 1000,
                    "text": "隐藏",
                    "mode": "advanced",
                    "own": false,
                    "color": 0xffffff,
                    "advanced": {
                        "durationMs": 3000,
                        "travelMs": 0,
                        "delayMs": 0,
                        "alphaStart": 0.0,
                        "alphaEnd": 0.0,
                        "easeIn": false,
                        "outline": true,
                        "rotateZ": 0.0,
                        "horizontalScale": 1.0,
                        "fontSize": 24,
                        "layerSegment": 1,
                        "layerOrder": 2,
                        "trajectory": {
                            "kind": "line",
                            "fromX": 500.0, "fromXRel": false,
                            "fromY": 300.0, "fromYRel": false,
                            "toX": 500.0, "toXRel": false,
                            "toY": 300.0, "toYRel": false
                        }
                    }
                }
            ]
        });
        let mut overlay = Overlay::default();
        overlay.set_timeline_for(55, &timeline.to_string())?;
        let (w, h) = (640u32, 360u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        overlay.draw(&mut rgb, w, h, 1500);
        let buf_len = overlay
            .stage
            .as_ref()
            .and_then(|s| s.special_buf.as_ref())
            .map_or(0, Vec::len);
        let full_frame_rgba = (w * h * 4) as usize;
        assert!(buf_len > 0 && buf_len < full_frame_rgba / 4, "buf_len={buf_len}");
        assert!(rgb.iter().any(|&v| v > 0));
        Ok(())
    }

    #[test]
    fn per_frame_raster_budget_caps_burst_and_prioritizes_own() -> Result<(), serde_json::Error> {
        let mut style = Style::new(&Comments::default(), false);
        style.area = 100;
        let mut comments: Vec<serde_json::Value> = (0..16)
            .map(|i| {
                json!({
                    "timeMs": 1000,
                    "text": format!("突发弹幕-{i}"),
                    "mode": "scroll",
                    "own": false,
                    "color": 0xffffff
                })
            })
            .collect();
        comments.push(json!({
            "timeMs": 1000,
            "text": "我自己发的",
            "mode": "scroll",
            "own": true,
            "color": 0xffffff
        }));
        let timeline = json!({
            "id": 66,
            "style": style,
            "danmaku": comments
        });
        let mut overlay = Overlay::default();
        overlay.set_timeline_for(66, &timeline.to_string())?;
        let mut rgb = vec![0u8; 640 * 360 * 3];
        overlay.draw(&mut rgb, 640, 360, 1050);
        let first_frame = overlay.stage.as_ref().map_or(0, |s| s.active.len());
        assert_eq!(first_frame, MAX_RASTERS_PER_FRAME);

        overlay.draw(&mut rgb, 640, 360, 1083);
        let second_frame = overlay.stage.as_ref().map_or(0, |s| s.active.len());
        assert!(second_frame > first_frame, "deferred cues should land on next frame");
        Ok(())
    }

    #[test]
    fn vod_window_refresh_preserves_stage_without_duplicates_or_drops() -> Result<(), serde_json::Error>
    {
        let style = Style::new(&Comments::default(), false);
        let first = json!({
            "id": 42,
            "style": style,
            "danmaku": [
                {"timeMs": 1000, "text": "第一条", "mode": "top", "own": false, "color": 0xffffff},
                {"timeMs": 2000, "text": "第二条", "mode": "top", "own": false, "color": 0xffffff}
            ]
        });
        let mut overlay = Overlay::default();
        overlay.set_timeline_for(42, &first.to_string())?;
        let mut rgb = vec![0u8; 320 * 180 * 3];
        overlay.draw(&mut rgb, 320, 180, 2100);
        let before_ptrs: Vec<*const RasterImage> = overlay
            .stage
            .as_ref()
            .map(|s| s.active.iter().map(|c| Arc::as_ptr(&c.image)).collect())
            .unwrap_or_default();
        assert_eq!(before_ptrs.len(), 2);

        let second = json!({
            "id": 42,
            "style": style,
            "danmaku": [
                {"timeMs": 1000, "text": "第一条", "mode": "top", "own": false, "color": 0xffffff},
                {"timeMs": 2000, "text": "第二条", "mode": "top", "own": false, "color": 0xffffff},
                {"timeMs": 2500, "text": "第三条", "mode": "top", "own": false, "color": 0xffffff}
            ]
        });
        overlay.set_timeline_for(42, &second.to_string())?;
        overlay.draw(&mut rgb, 320, 180, 2600);
        let after_ptrs: Vec<*const RasterImage> = overlay
            .stage
            .as_ref()
            .map(|s| s.active.iter().map(|c| Arc::as_ptr(&c.image)).collect())
            .unwrap_or_default();
        assert_eq!(after_ptrs.len(), 3);
        assert_eq!(&after_ptrs[..2], &before_ptrs[..]);
        Ok(())
    }

    #[test]
    fn vod_backward_seek_across_windows_rebuilds_stage_for_earlier_danmaku()
    -> Result<(), serde_json::Error> {
        let style = Style::new(&Comments::default(), false);
        let later = json!({
            "id": 43,
            "style": style,
            "danmaku": [
                {"timeMs": 55_000, "text": "后段A", "mode": "scroll", "own": false, "color": 0xffffff},
                {"timeMs": 60_000, "text": "后段B", "mode": "scroll", "own": false, "color": 0xffffff},
                {"timeMs": 105_000, "text": "后段C", "mode": "scroll", "own": false, "color": 0xffffff}
            ]
        });
        let mut overlay = Overlay::default();
        overlay.set_timeline_for(43, &later.to_string())?;
        let mut rgb = vec![0u8; 320 * 180 * 3];
        overlay.draw(&mut rgb, 320, 180, 60_500);
        assert!(overlay.stage.as_ref().is_some_and(|s| !s.active.is_empty()));

        overlay.draw(&mut rgb, 320, 180, 10_000);
        assert!(overlay.stage.as_ref().is_some_and(|s| s.active.is_empty()));

        let earlier = json!({
            "id": 43,
            "style": style,
            "danmaku": [
                {"timeMs": 8_000, "text": "前段活跃A", "mode": "scroll", "own": false, "color": 0xffffff},
                {"timeMs": 9_500, "text": "前段活跃B", "mode": "top", "own": false, "color": 0xffffff},
                {"timeMs": 55_000, "text": "后段A", "mode": "scroll", "own": false, "color": 0xffffff}
            ]
        });
        overlay.set_timeline_for(43, &earlier.to_string())?;
        assert!(overlay.stage.is_none());
        rgb.fill(0);
        overlay.draw(&mut rgb, 320, 180, 10_000);
        let active_count = overlay.stage.as_ref().map_or(0, |s| s.active.len());
        assert_eq!(active_count, 2);
        assert!(rgb.iter().any(|&v| v > 0));
        Ok(())
    }

    #[test]
    fn cue_cache_shares_untruncated_cues_across_modes_and_isolates_own() -> Result<(), serde_json::Error>
    {
        let style = Style::new(&Comments::default(), false);
        let timeline = json!({
            "id": 99,
            "style": style,
            "danmaku": [
                {"timeMs": 1000, "text": "2333", "mode": "scroll", "own": false, "color": 0xffffff},
                {"timeMs": 1100, "text": "2333", "mode": "top", "own": false, "color": 0xffffff},
                {"timeMs": 1150, "text": "2333", "mode": "top", "own": true, "color": 0xffffff}
            ]
        });
        let mut overlay = Overlay::default();
        overlay.set_timeline_for(99, &timeline.to_string())?;
        let mut rgb = vec![0u8; 320 * 180 * 3];
        overlay.draw(&mut rgb, 320, 180, 1200);
        let active = &overlay.stage.as_ref().map(|s| &s.active);
        assert_eq!(active.map(|v| v.len()), Some(3));
        if let Some(cues) = active {
            assert!(Arc::ptr_eq(&cues[0].image, &cues[1].image));
            assert!(!Arc::ptr_eq(&cues[0].image, &cues[2].image));
        }

        let mut cache = CueCache::default();
        if let Some(pixmap) = Pixmap::new(32, 16) {
            let spans = raster::compute_spans(&pixmap);
            let pix = Arc::new(RasterImage { pixmap, spans });
            let skey = CueStyleKey {
                color: 0xffffff,
                size_bits: 16.0_f32.to_bits(),
                weight: 400,
                stroke_bits: 1.0_f32.to_bits(),
                width_bits: 0,
                own: false,
            };
            for i in 0..320usize {
                cache.insert(&format!("k{i}"), skey, 32.0, Arc::clone(&pix));
            }
            assert!(cache.count <= CUE_CACHE_MAX_ENTRIES);
            assert!(cache.bytes <= CUE_CACHE_MAX_BYTES);
        }
        Ok(())
    }
}
