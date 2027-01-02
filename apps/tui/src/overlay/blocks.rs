use std::{borrow::Cow, sync::Arc};

use danmaku_core::motion::{Mode, Placement, Planner};
use mobile_client::overlay::Style as CommentStyle;
use ratatui_core::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{CaptionLayout, CaptionPosition, Overlay, Timeline};

const BLOCK_TICK_MS: u64 = 100;
const MAX_BLOCK_TRACKS: usize = 8;
const OWN_COLOR: Color = Color::Rgb(0x49, 0xd6, 0x87);

struct ActiveBlockCue {
    start: u64,
    mode: Mode,
    placement: Placement,
    text: String,
    cols: usize,
    fg: Color,
    own: bool,
}

struct BlocksStage {
    timeline_gen: u64,
    width: u16,
    tracks: usize,
    style: CommentStyle,
    max_age: u64,
    fixed_ms: u64,
    planner: Planner,
    cursor: usize,
    seeded: bool,
    last_ms: u64,
    active: Vec<ActiveBlockCue>,
}

impl BlocksStage {
    fn new(
        timeline_gen: u64,
        width: u16,
        tracks: usize,
        style: CommentStyle,
        tick_ms: u64,
    ) -> Option<Self> {
        let viewport = style.viewport(f64::from(width), tracks as f64, 1.0);
        let max_age = (viewport.scroll_ms * if viewport.fixed_speed { 3. } else { 1. })
            .max(viewport.fixed_ms)
            .min(20_000.) as u64;
        Some(Self {
            timeline_gen,
            width,
            tracks,
            style,
            max_age,
            fixed_ms: viewport.fixed_ms as u64,
            planner: Planner::new(viewport)?,
            cursor: 0,
            seeded: false,
            last_ms: tick_ms,
            active: Vec::new(),
        })
    }

    fn advance(&mut self, timeline: &Timeline, tick_ms: u64) {
        if self.seeded && tick_ms == self.last_ms {
            return;
        }
        self.active
            .retain(|cue| tick_ms.saturating_sub(cue.start) < cue.placement.duration_ms);
        let comments = &timeline.danmaku;
        if !self.seeded {
            self.cursor =
                comments.partition_point(|row| row.time_ms < tick_ms.saturating_sub(self.max_age));
            self.seeded = true;
        }
        let max_cols = usize::from(self.width);
        for row in comments[self.cursor..].iter().take_while(|row| row.time_ms <= tick_ms) {
            self.cursor += 1;
            let mode = match row.mode.as_str() {
                "top" => Mode::Top,
                "bottom" => Mode::Bottom,
                "reverse" => Mode::Reverse,
                "scroll" => Mode::Scroll,
                _ => continue,
            };
            let age = tick_ms - row.time_ms;
            if age >= self.max_age || (matches!(mode, Mode::Top | Mode::Bottom) && age >= self.fixed_ms)
            {
                continue;
            }
            let clean = sanitize(&row.text);
            let trimmed = clean.trim();
            if trimmed.is_empty() {
                continue;
            }
            let text_limit = max_cols.saturating_sub(usize::from(row.own)).max(1);
            let label = crate::palette::find::elide(trimmed, text_limit).into_owned();
            let cols = label.width() + usize::from(row.own);
            if cols == 0 {
                continue;
            }
            let Some(placement) = self.planner.place(row.time_ms, mode, cols as f64, row.own) else {
                continue;
            };
            if age >= placement.duration_ms {
                continue;
            }
            self.active.push(ActiveBlockCue {
                start: row.time_ms,
                mode,
                placement,
                text: label,
                cols,
                fg: blocks_color(row.color),
                own: row.own,
            });
        }
        self.last_ms = tick_ms;
    }
}

#[derive(Default)]
pub(crate) struct BlocksCache {
    stage: Option<BlocksStage>,
    caption_key: Option<(u64, usize, u16, u16)>,
    caption_lines: Vec<(String, usize)>,
}

#[derive(Default)]
pub(crate) struct CaptionCache {
    text: String,
    width: u16,
    height: u16,
    lines: Vec<(String, usize)>,
    valid: bool,
}

pub(crate) struct Blocks {
    timeline: Arc<Timeline>,
    timeline_gen: u64,
    now: u64,
    danmaku: bool,
    captions: Option<CaptionLayout>,
}

impl Overlay {
    pub(crate) fn blocks(&mut self, now: u64) -> Option<Blocks> {
        if self.timeline.as_ref().is_some_and(|t| t.live) && self.last_ms > now.saturating_add(2000) {
            self.reset_live_clock();
        }
        self.last_ms = now;
        let timeline = self.timeline.as_ref()?;
        let danmaku = self.danmaku && timeline.style.opacity > 0 && !timeline.danmaku.is_empty();
        let captions = (self.subtitles && !timeline.subtitles.is_empty()).then_some(self.layout);
        (danmaku || captions.is_some()).then(|| Blocks {
            timeline: timeline.clone(),
            timeline_gen: self.timeline_gen,
            now,
            danmaku,
            captions,
        })
    }
}

fn sanitize(text: &str) -> Cow<'_, str> {
    let dirty =
        |ch: char| ch.is_control() || matches!(ch, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    if !text.chars().any(dirty) {
        return text.into();
    }
    text.chars()
        .map(|ch| if dirty(ch) { ' ' } else { ch })
        .collect::<String>()
        .into()
}

fn blocks_color(color: u32) -> Color {
    let [_, r, g, b] = color.to_be_bytes();
    let luma = (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000;
    if luma >= 56 {
        return Color::Rgb(r, g, b);
    }
    let max_c = r.max(g).max(b);
    if max_c == 0 {
        return Color::Rgb(176, 176, 176);
    }
    let lift = (56 - luma).min(56);
    let lr = (u32::from(r) + lift).min(255) as u8;
    let lg = (u32::from(g) + lift).min(255) as u8;
    let lb = (u32::from(b) + lift).min(255) as u8;
    Color::Rgb(lr, lg, lb)
}

fn draw_clipped_cue(buffer: &mut Buffer, area: Rect, x: i16, y: u16, cue: &ActiveBlockCue) {
    let y = area.y + y;
    if y >= area.bottom() {
        return;
    }
    let width = i32::from(area.width);
    let mut col = i32::from(x);
    let base_style = if cue.own {
        Style::new().fg(cue.fg).bg(Color::Black).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(cue.fg).bg(Color::Black)
    };
    if cue.own {
        if col >= 0 && col < width {
            let marker_style = Style::new().fg(OWN_COLOR).bg(Color::Black).add_modifier(Modifier::BOLD);
            buffer.set_stringn(area.x + col as u16, y, "▍", 1, marker_style);
        }
        col += 1;
    }
    if col >= width {
        return;
    }
    let mut start_byte = 0usize;
    let mut cur_col = col;
    if cur_col < 0 {
        for (byte_idx, grapheme) in cue.text.grapheme_indices(true) {
            let gw = grapheme.width() as i32;
            if cur_col + gw > 0 {
                if cur_col < 0 {
                    cur_col += gw;
                    start_byte = byte_idx + grapheme.len();
                } else {
                    start_byte = byte_idx;
                }
                break;
            }
            cur_col += gw;
            start_byte = byte_idx + grapheme.len();
        }
    }
    if cur_col >= width || start_byte >= cue.text.len() {
        return;
    }
    let avail = (width - cur_col) as usize;
    buffer.set_stringn(area.x + cur_col as u16, y, &cue.text[start_byte..], avail, base_style);
}

impl Blocks {
    #[cfg(test)]
    pub(crate) fn draw(&self, buffer: &mut Buffer, area: Rect) {
        let mut cache = BlocksCache::default();
        self.draw_cached(buffer, area, &mut cache);
    }

    pub(crate) fn draw_cached(&self, buffer: &mut Buffer, area: Rect, cache: &mut BlocksCache) {
        let area = area.intersection(buffer.area);
        if area.is_empty() {
            return;
        }
        let timeline_gen = self.timeline_gen;
        let active_caption = self
            .captions
            .and_then(|layout| self.timeline.caption(self.now).map(|(idx, line)| (layout, idx, line)));
        let caption_rows = if let Some((_, idx, line)) = active_caption {
            let key = (timeline_gen, idx, area.width, area.height);
            if cache.caption_key != Some(key) {
                wrap_caption(&line.text, area.width, area.height, &mut cache.caption_lines);
                cache.caption_key = Some(key);
            }
            cache.caption_lines.len()
        } else {
            0
        };
        if self.danmaku {
            let tick_ms = (self.now / BLOCK_TICK_MS) * BLOCK_TICK_MS;
            let style = self.timeline.style;
            let reserved = if active_caption.is_some_and(|(layout, _, _)| !layout.is_top()) {
                caption_rows
            } else {
                0
            };
            let usable_h = usize::from(area.height).saturating_sub(reserved);
            let area_rows = ((usize::from(area.height) * usize::from(style.area.clamp(10, 100)))
                .div_ceil(100))
            .max(1);
            let tracks = area_rows.min(MAX_BLOCK_TRACKS).min(usable_h);
            if tracks == 0 {
                cache.stage = None;
            } else {
                let needs_rebuild = cache.stage.as_ref().is_none_or(|stage| {
                    stage.timeline_gen != timeline_gen
                        || stage.width != area.width
                        || stage.tracks != tracks
                        || stage.style != style
                        || tick_ms < stage.last_ms
                        || tick_ms - stage.last_ms > 2000
                });
                if needs_rebuild {
                    cache.stage = BlocksStage::new(timeline_gen, area.width, tracks, style, tick_ms);
                }
                if let Some(stage) = &mut cache.stage {
                    stage.advance(&self.timeline, tick_ms);
                    let bottom_base = usable_h.saturating_sub(stage.tracks);
                    for cue in &stage.active {
                        let age = tick_ms.saturating_sub(cue.start);
                        let x =
                            (cue.placement.left + cue.placement.velocity * age as f64).round() as i16;
                        if i32::from(x) + cue.cols as i32 <= 0 || i32::from(x) >= i32::from(area.width) {
                            continue;
                        }
                        let lane = cue.placement.y.round() as usize;
                        let y = if cue.mode == Mode::Bottom {
                            bottom_base + lane
                        } else {
                            lane
                        } as u16;
                        draw_clipped_cue(buffer, area, x, y, cue);
                    }
                }
            }
        }
        if let Some((layout, _, _)) = active_caption {
            draw_caption_lines(buffer, area, &cache.caption_lines, layout);
        }
    }
}

fn wrap_caption(text: &str, width: u16, height: u16, out: &mut Vec<(String, usize)>) {
    out.clear();
    let width = usize::from(width);
    let max_lines = 3usize.min(usize::from(height));
    for line in text.lines() {
        let clean = sanitize(line);
        let mut remaining = clean.trim();
        while !remaining.is_empty() && out.len() < max_lines {
            let mut n = 0;
            let mut cols = 0;
            for grapheme in remaining.graphemes(true) {
                let cells = grapheme.width();
                if cols + cells > width {
                    break;
                }
                cols += cells;
                n += grapheme.len();
            }
            if n == 0 {
                break;
            }
            out.push((remaining[..n].to_owned(), cols));
            remaining = &remaining[n..];
        }
    }
}

fn draw_caption_lines(
    buffer: &mut Buffer,
    area: Rect,
    lines: &[(String, usize)],
    layout: CaptionLayout,
) {
    let width = usize::from(area.width);
    let count = lines.len();
    let height = f32::from(area.height);
    let available = height - count as f32;
    let fraction = layout
        .custom
        .or(layout.position.fraction())
        .unwrap_or(match layout.position {
            CaptionPosition::Top => 0.05,
            CaptionPosition::Raised => 0.75,
            _ => 0.95,
        });
    let top = (available * fraction)
        .max(layout.top * height)
        .min(available - layout.bottom * height)
        .clamp(0., available)
        .round() as u16;
    let style = Style::new()
        .fg(Color::White)
        .bg(Color::Black)
        .add_modifier(Modifier::BOLD);
    for (i, (line, cols)) in lines.iter().enumerate() {
        let x = area.x + ((width - *cols) / 2) as u16;
        buffer.set_stringn(x, area.y + top + i as u16, line, *cols, style);
    }
}

pub(crate) fn caption_cached(
    buffer: &mut Buffer,
    area: Rect,
    text: &str,
    layout: CaptionLayout,
    cache: &mut CaptionCache,
) {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    if !cache.valid || cache.width != area.width || cache.height != area.height || cache.text != text {
        cache.text.clear();
        cache.text.push_str(text);
        cache.width = area.width;
        cache.height = area.height;
        wrap_caption(text, area.width, area.height, &mut cache.lines);
        cache.valid = true;
    }
    draw_caption_lines(buffer, area, &cache.lines, layout);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mobile_client::{comments::Comments, overlay::Style as CommentStyle};
    use serde_json::json;

    #[test]
    fn half_blocks_use_the_current_caption_and_filter_expired_comments() -> Result<(), String> {
        let data = json!({
            "id": 9,
            "style": CommentStyle::new(&Comments::default(), false),
            "danmaku": [{"timeMs": 1000, "text":"弹幕", "mode":"top", "own":false, "color":0xffffff}],
            "subtitles": [{"startMs":1200, "endMs":3200, "text":"字幕\nsecond"}],
        });
        let mut overlay = Overlay::default();
        overlay
            .set_timeline_for(9, &data.to_string())
            .map_err(|e| e.to_string())?;
        let paint = |text: Option<Blocks>| {
            let area = Rect::new(1, 2, 8, 6);
            let mut buffer = Buffer::empty(area);
            if let Some(text) = text {
                text.draw(&mut buffer, area);
            }
            buffer.content.iter().map(|cell| cell.symbol()).collect::<String>()
        };
        let active = paint(overlay.blocks(2000));
        assert!(active.contains('弹') && active.contains('字') && active.contains("second"));
        assert!(!paint(overlay.blocks(3300)).contains('字'));
        assert!(!paint(overlay.blocks(5500)).contains('弹'));
        overlay.set_enabled(false, true);
        let seek = paint(overlay.blocks(2000));
        assert!(!seek.contains('弹') && seek.contains("second"));
        Ok(())
    }

    #[test]
    fn block_overlays_sanitize_controls_and_elide_long_comments() -> Result<(), String> {
        let data = json!({
            "id": 10,
            "style": CommentStyle::new(&Comments::default(), false),
            "danmaku": [{
                "timeMs": 1000,
                "text": "第一行\n\x1b第二行\u{202e}超长弹幕内容",
                "mode": "top",
                "own": false,
                "color": 0xffffff
            }],
            "subtitles": [{"startMs": 1000, "endMs": 3000, "text": "字幕\x1b\t内容"}],
        });
        let mut overlay = Overlay::default();
        overlay
            .set_timeline_for(10, &data.to_string())
            .map_err(|e| e.to_string())?;
        let area = Rect::new(0, 0, 12, 6);
        let mut buffer = Buffer::empty(area);
        if let Some(blocks) = overlay.blocks(1500) {
            blocks.draw(&mut buffer, area);
        }
        let all: String = buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(!all.contains('\x1b') && !all.contains('\n') && !all.contains('\u{202e}'));
        let top: String = (0..area.width).map(|x| buffer[(x, 0)].symbol()).collect();
        assert!(top.contains('…'), "{top}");
        Ok(())
    }

    #[test]
    fn blocks_color_preserves_saturated_primaries_and_lifts_dark_colors() {
        assert_eq!(blocks_color(0xff0000), Color::Rgb(255, 0, 0));
        assert_eq!(blocks_color(0x00ff00), Color::Rgb(0, 255, 0));
        assert_eq!(blocks_color(0xffff00), Color::Rgb(255, 255, 0));
        let blue = blocks_color(0x0000ff);
        assert!(
            matches!(blue, Color::Rgb(r, g, 255) if r < 60 && g < 60),
            "blue should remain vibrant: {blue:?}"
        );
        assert_eq!(blocks_color(0x000000), Color::Rgb(176, 176, 176));
    }

    #[test]
    fn blocks_separates_top_bottom_scroll_tracks_and_highlights_own() -> Result<(), String> {
        let mut style = CommentStyle::new(&Comments::default(), false);
        style.area = 100;
        let data = json!({
            "id": 19,
            "style": style,
            "danmaku": [
                {"timeMs": 1000, "text": "顶", "mode": "top", "own": false, "color": 0xff0000},
                {"timeMs": 1000, "text": "底", "mode": "bottom", "own": true, "color": 0xffffff},
                {"timeMs": 1000, "text": "滚", "mode": "scroll", "own": false, "color": 0x00ff00}
            ]
        });
        let mut overlay = Overlay::default();
        overlay
            .set_timeline_for(19, &data.to_string())
            .map_err(|e| e.to_string())?;
        let area = Rect::new(0, 0, 20, 6);
        let mut buffer = Buffer::empty(area);
        if let Some(blocks) = overlay.blocks(3500) {
            blocks.draw(&mut buffer, area);
        }
        let row_text = |y: u16| -> String { (0..area.width).map(|x| buffer[(x, y)].symbol()).collect() };
        assert!(row_text(0).contains('顶'), "top row: {}", row_text(0));
        assert!(row_text(5).contains('底'), "bottom row: {}", row_text(5));
        assert!(row_text(5).contains('▍'), "own marker missing: {}", row_text(5));
        let scroll_present = (1..5).any(|y| row_text(y).contains('滚'));
        assert!(scroll_present, "scroll cue missing from middle tracks");
        Ok(())
    }

    #[test]
    fn half_block_overlays_stay_inside_fitted_video_cells() -> Result<(), String> {
        let data = json!({
            "id": 12,
            "style": CommentStyle::new(&Comments::default(), false),
            "danmaku": [{"timeMs": 1000, "text": "弹幕内容", "mode": "top", "own": false, "color": 0xffffff}],
            "subtitles": [{"startMs": 1000, "endMs": 3000, "text": "字幕"}],
        });
        let mut overlay = Overlay::default();
        overlay
            .set_timeline_for(12, &data.to_string())
            .map_err(|e| e.to_string())?;
        let area = Rect::new(0, 0, 20, 20);
        let content =
            super::super::VideoRect::fitted([320, 360], [320, 180]).cell_rect(area, [320, 360]);
        assert_eq!(content, Rect::new(0, 5, 20, 10));
        let mut buffer = Buffer::empty(area);
        if let Some(blocks) = overlay.blocks(1500) {
            blocks.draw(&mut buffer, content);
        }
        for y in (0..5).chain(15..20) {
            let row: String = (0..area.width).map(|x| buffer[(x, y)].symbol()).collect();
            assert!(row.trim().is_empty(), "row {y} leaked: {row}");
        }
        let body: String = (5..15)
            .flat_map(|y| (0..area.width).map(move |x| (x, y)))
            .map(|(x, y)| buffer[(x, y)].symbol())
            .collect();
        assert!(body.contains('弹') && body.contains('字'));
        Ok(())
    }

    #[test]
    fn blocks_cache_invalidates_on_live_extend_drain_past_256_and_overlay_switch() -> Result<(), String>
    {
        let style = CommentStyle::new(&Comments::default(), false);
        let batch = |range: std::ops::RangeInclusive<u64>, prefix: &str| {
            let items: Vec<_> = range
                .map(|seq| {
                    json!({
                        "seq": seq,
                        "timeMs": 0,
                        "text": format!("{prefix}-{seq}"),
                        "mode": "top",
                        "own": false,
                        "color": 0xffffff
                    })
                })
                .collect();
            json!({
                "id": 77,
                "live": true,
                "style": style,
                "danmaku": items
            })
        };

        let mut overlay = Overlay::default();
        let mut cache = BlocksCache::default();
        let area = Rect::new(0, 0, 24, 12);
        let render = |overlay: &mut Overlay, now: u64, cache: &mut BlocksCache| {
            let mut buffer = Buffer::empty(area);
            if let Some(blocks) = overlay.blocks(now) {
                blocks.draw_cached(&mut buffer, area, cache);
            }
            buffer.content.iter().map(|c| c.symbol()).collect::<String>()
        };

        overlay
            .set_timeline_for(77, &batch(1..=256, "old").to_string())
            .map_err(|e| e.to_string())?;
        let before = render(&mut overlay, 1000, &mut cache);
        assert!(before.contains("old-"), "{before}");

        overlay
            .set_timeline_for(77, &batch(257..=260, "new").to_string())
            .map_err(|e| e.to_string())?;
        let after = render(&mut overlay, 4600, &mut cache);
        assert!(after.contains("new-"), "{after}");
        assert!(!after.contains("old-"), "{after}");

        let mut switched = Overlay::default();
        let next_video = json!({
            "id": 88,
            "live": false,
            "style": style,
            "danmaku": [{"timeMs": 1000, "text": "video-b", "mode": "top", "own": false, "color": 0xffffff}]
        });
        switched
            .set_timeline_for(88, &next_video.to_string())
            .map_err(|e| e.to_string())?;
        let switched_out = render(&mut switched, 1500, &mut cache);
        assert!(switched_out.contains("video-b"), "{switched_out}");
        Ok(())
    }

    #[test]
    fn blocks_stage_preserves_tracks_mid_flight_and_anchors_bottom_near_usable_bottom()
    -> Result<(), String> {
        let mut style = CommentStyle::new(&Comments::default(), false);
        style.area = 100;
        let data = json!({
            "id": 23,
            "style": style,
            "danmaku": [
                {"timeMs": 1000, "text": "先发滚动", "mode": "scroll", "own": false, "color": 0xffffff},
                {"timeMs": 1200, "text": "后发滚动", "mode": "scroll", "own": false, "color": 0x00ff00},
                {"timeMs": 1200, "text": "底弹一", "mode": "bottom", "own": false, "color": 0xff0000},
                {"timeMs": 1200, "text": "底弹二", "mode": "bottom", "own": false, "color": 0xffff00}
            ],
            "subtitles": [{"startMs": 3000, "endMs": 4000, "text": "底部字幕"}]
        });
        let mut overlay = Overlay::default();
        overlay
            .set_timeline_for(23, &data.to_string())
            .map_err(|e| e.to_string())?;
        let mut cache = BlocksCache::default();
        let area = Rect::new(0, 0, 24, 20);
        let row_of = |buffer: &Buffer, needle: char| -> Option<u16> {
            (0..area.height).find(|&y| {
                (0..area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains(needle)
            })
        };

        let mut buf1 = Buffer::empty(area);
        if let Some(blocks) = overlay.blocks(2200) {
            blocks.draw_cached(&mut buf1, area, &mut cache);
        }
        let trailing_y1 = row_of(&buf1, '后').ok_or("missing trailing scroll at 2200ms")?;
        assert_eq!(row_of(&buf1, '一'), Some(19));
        assert_eq!(row_of(&buf1, '二'), Some(18));

        let mut buf2 = Buffer::empty(area);
        if let Some(blocks) = overlay.blocks(3500) {
            blocks.draw_cached(&mut buf2, area, &mut cache);
        }
        let trailing_y2 = row_of(&buf2, '后').ok_or("missing trailing scroll at 3500ms")?;
        assert_eq!(trailing_y1, trailing_y2);
        assert_eq!(row_of(&buf2, '二'), Some(17));

        overlay.set_layout(
            CaptionLayout {
                position: CaptionPosition::Bottom,
                custom: Some(0.15),
                ..Default::default()
            },
            0,
        );
        let mut buf3 = Buffer::empty(area);
        if let Some(blocks) = overlay.blocks(3500) {
            blocks.draw_cached(&mut buf3, area, &mut cache);
        }
        assert_eq!(row_of(&buf3, '后'), Some(trailing_y1));
        assert_eq!(row_of(&buf3, '字'), Some(3));
        assert_eq!(row_of(&buf3, '一'), Some(19));
        assert_eq!(row_of(&buf3, '二'), Some(18));
        Ok(())
    }
}
