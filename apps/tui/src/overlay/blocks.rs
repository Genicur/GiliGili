use std::{borrow::Cow, sync::Arc};

use ratatui_core::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{CaptionLayout, CaptionPosition, Overlay, Timeline};

pub(crate) struct Blocks {
    timeline: Arc<Timeline>,
    now: u64,
    danmaku: bool,
    captions: Option<CaptionLayout>,
}

impl Overlay {
    pub(crate) fn blocks(&mut self, now: u64) -> Option<Blocks> {
        self.last_ms = now;
        let timeline = self.timeline.as_ref()?;
        let danmaku = self.danmaku && timeline.style.opacity > 0 && !timeline.danmaku.is_empty();
        let captions = (self.subtitles && !timeline.subtitles.is_empty()).then_some(self.layout);
        (danmaku || captions.is_some()).then(|| Blocks {
            timeline: timeline.clone(),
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

impl Blocks {
    pub(crate) fn draw(&self, buffer: &mut Buffer, area: Rect) {
        let area = area.intersection(buffer.area);
        if area.is_empty() {
            return;
        }
        if self.danmaku {
            let comments = &self.timeline.danmaku;
            let end = comments.partition_point(|row| row.time_ms <= self.now);
            let count = (area.height / 4).min(3);
            for (i, row) in comments[..end]
                .iter()
                .rev()
                .take_while(|row| self.now - row.time_ms < 4000)
                .take(usize::from(count))
                .enumerate()
            {
                let [_, r, g, b] = row.color.to_be_bytes();
                let style = Style::new()
                    .fg(Color::Rgb(r.max(110), g.max(110), b.max(110)))
                    .bg(Color::Black);
                let clean = sanitize(&row.text);
                let label = crate::palette::find::elide(clean.trim(), usize::from(area.width));
                buffer.set_stringn(area.x, area.y + i as u16, &label, usize::from(area.width), style);
            }
        }
        if let Some(layout) = self.captions
            && let Some((_, line)) = self.timeline.caption(self.now)
        {
            caption(buffer, area, &line.text, layout);
        }
    }
}

pub(crate) fn caption(buffer: &mut Buffer, area: Rect, text: &str, layout: CaptionLayout) {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let mut lines: Vec<(String, usize)> = Vec::with_capacity(3);
    let max_lines = 3usize.min(usize::from(area.height));
    for line in text.lines() {
        let clean = sanitize(line);
        let mut remaining = clean.trim();
        while !remaining.is_empty() && lines.len() < max_lines {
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
            lines.push((remaining[..n].to_owned(), cols));
            remaining = &remaining[n..];
        }
    }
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
    for (i, (line, cols)) in lines.into_iter().enumerate() {
        let x = area.x + ((width - cols) / 2) as u16;
        buffer.set_stringn(x, area.y + top + i as u16, &line, cols, style);
    }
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
            "danmaku": [{"timeMs": 1000, "text":"弹幕", "mode":"scroll", "own":false, "color":0xffffff}],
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
                "mode": "scroll",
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
    fn half_block_overlays_stay_inside_fitted_video_cells() -> Result<(), String> {
        let data = json!({
            "id": 12,
            "style": CommentStyle::new(&Comments::default(), false),
            "danmaku": [{"timeMs": 1000, "text": "弹幕内容", "mode": "scroll", "own": false, "color": 0xffffff}],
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
}
