use media_core::playback::Phase;
use ratatui_core::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    terminal::Frame,
};
use ui_model::design::theme::{LightSegmentPalette, Palette, shade};
use unicode_width::UnicodeWidthStr;

use crate::input::Controls;

pub fn shield(frame: &mut Frame, theme: Palette) {
    let area = frame.area();
    let buf = frame.buffer_mut();
    buf.reset();
    if !area.is_empty() {
        let style = Style::new()
            .fg(Color::from_u32(theme.base.ink))
            .bg(Color::from_u32(theme.base.background));
        buf.set_style(area, style);
        let label = ["GiliGili   ·   已隐藏账号页", "已隐藏账号页", "GiliGili"]
            .into_iter()
            .find(|text| text.width() <= usize::from(area.width))
            .unwrap_or("…");
        buf.set_stringn(
            area.x + area.width.saturating_sub(label.width() as u16) / 2,
            area.y + area.height / 2,
            label,
            area.width as usize,
            style,
        );
    }
}

pub fn apply_theme(buffer: &mut Buffer, area: Rect, theme: Palette, video: &[Rect]) {
    let area = area.intersection(buffer.area);
    let buf_width = usize::from(buffer.area.width);
    if area.is_empty() || buf_width == 0 {
        return;
    }
    let rgb = Color::from_u32;
    let base = theme.base;
    let light = theme.divider == 0;
    let selection = if light {
        rgb(
            LightSegmentPalette::new(base.popover, theme.accent.selection, theme.accent_ink, base.ink)
                .selected,
        )
    } else {
        rgb(shade(base.surface, theme.accent_ink, 18))
    };
    let accent = rgb(theme.accent_ink);
    let on_accent = rgb(theme.on_accent);
    let background = rgb(base.background);
    let chrome = rgb(base.chrome);
    let surface = rgb(base.surface);
    let hover = rgb(base.hover);
    let pressed = rgb(base.pressed);
    let ink = rgb(base.ink);
    let muted = rgb(base.muted);
    let danger_ink = rgb(theme.status.danger.ink);
    let warning_ink = rgb(theme.status.warning.ink);
    let success_ink = rgb(theme.status.success.ink);
    let info_ink = rgb(theme.status.info.ink);
    let danger_tint = rgb(theme.status.danger.tint);
    let warning_tint = rgb(theme.status.warning.tint);
    let success_tint = rgb(theme.status.success.tint);
    let x_start = usize::from(area.x - buffer.area.x);
    let x_end = usize::from(area.right() - buffer.area.x);
    let y_start = usize::from(area.y - buffer.area.y);
    let y_end = usize::from(area.bottom() - buffer.area.y);
    for row_idx in y_start..y_end {
        let row_y = buffer.area.y + row_idx as u16;
        let row_has_video = video.iter().any(|rect| row_y >= rect.y && row_y < rect.bottom());
        let row_offset = row_idx * buf_width;
        let row = &mut buffer.content[row_offset + x_start..row_offset + x_end];
        for (dx, cell) in row.iter_mut().enumerate() {
            let sym = cell.symbol();
            if matches!(sym, "▀" | "▄") {
                continue;
            }
            let cell_x = area.x + dx as u16;
            if row_has_video
                && (cell.bg == Color::Black
                    || (cell.bg == Color::Reset && sym == " " && cell.fg == Color::Reset))
                && video.iter().any(|rect| rect.contains((cell_x, row_y).into()))
            {
                continue;
            }
            let is_kgp = sym.starts_with('\u{10eeee}');
            if !is_kgp {
                cell.fg = match cell.fg {
                    Color::Blue | Color::Rgb(143, 155, 255) | Color::Rgb(79, 70, 229) => accent,
                    Color::Red => danger_ink,
                    Color::Yellow => warning_ink,
                    Color::Green => success_ink,
                    Color::Cyan => info_ink,
                    Color::Reset => ink,
                    Color::White | Color::Gray if light => ink,
                    Color::Rgb(r, g, b)
                        if r.abs_diff(b) <= 14 && g.abs_diff(b) <= 12 && (96..=165).contains(&r) =>
                    {
                        muted
                    }
                    fg => fg,
                };
            }
            cell.bg = match cell.bg {
                Color::Reset => background,
                Color::Rgb(143, 155, 255) | Color::Rgb(79, 70, 229) => {
                    if !is_kgp {
                        cell.fg = on_accent;
                    }
                    accent
                }
                Color::Rgb(r, g, b) if r.abs_diff(g) <= 12 && r.abs_diff(b) <= 18 => match r {
                    0..=33 => background,
                    34..=42 => chrome,
                    43..=53 => surface,
                    54..=62 => hover,
                    63..=81 => selection,
                    _ if light && r <= 130 => pressed,
                    _ => continue,
                },
                Color::Rgb(r, g, b) if light && r.max(g).max(b) <= 150 => {
                    if b > r + 15 && b >= g {
                        selection
                    } else if r > g + 15 && r > b + 10 {
                        danger_tint
                    } else if r > b + 15 && g > b + 10 {
                        warning_tint
                    } else if g > r + 10 && g > b + 10 {
                        success_tint
                    } else {
                        let tint = u32::from_be_bytes([0, r, g, b]);
                        rgb(shade(base.surface, tint, 15))
                    }
                }
                other => other,
            };
        }
    }
}

#[derive(Default)]
pub struct Rate {
    sample: Option<(std::time::Instant, u64)>,
    label: String,
}

impl Rate {
    pub fn next_deadline(&self) -> Option<std::time::Instant> {
        self.sample.map(|(last, _)| last + std::time::Duration::from_secs(1))
    }

    pub fn update(&mut self, frame: Option<(u64, u32, u32)>) -> bool {
        let Some((serial, width, height)) = frame else {
            self.sample = None;
            return !std::mem::take(&mut self.label).is_empty();
        };
        let now = std::time::Instant::now();
        let Some((last, start)) = self.sample else {
            self.sample = Some((now, serial));
            return false;
        };
        let seconds = now.duration_since(last).as_secs_f32();
        if seconds < 1. && serial >= start {
            return false;
        }
        self.sample = Some((now, serial));
        let rate = serial.saturating_sub(start) as f32 / seconds.max(0.001);
        let text = format!(" {width}×{height} {rate:.1} fps ");
        if self.label == text {
            return false;
        }
        self.label = text;
        true
    }

    pub fn width(&self) -> u16 {
        self.label.width() as u16
    }

    pub fn draw(&self, buf: &mut Buffer, theme: Palette, offset: u16) {
        let width = self.label.width() as u16;
        if width > 0 && buf.area.width >= width + offset && buf.area.height > 0 {
            let x = buf.area.right() - offset - width;
            let style = Style::new()
                .fg(Color::from_u32(theme.accent_ink))
                .bg(Color::from_u32(theme.base.chrome));
            buf.set_string(x, buf.area.y, &self.label, style);
        }
    }
}

fn phase_label(phase: &Phase, live: bool) -> &'static str {
    match phase {
        Phase::Playing if live => "直播中",
        Phase::Playing => "播放中",
        Phase::Loading => "加载中",
        Phase::Buffering => "缓冲中",
        Phase::Paused => "已暂停",
        Phase::Ended => "已结束",
        Phase::Failed(_) => "播放失败",
    }
}

fn fill_row(buffer: &mut Buffer, area: Rect, y: u16, style: Style) {
    for x in area.left()..area.right() {
        let cell = &mut buffer[(x, y)];
        cell.reset();
        cell.set_style(style);
    }
}

pub fn paint_quit_confirm(frame: &mut Frame, input: &mut Controls) {
    let area = frame.area();
    input.hints.clear();
    if area.is_empty() {
        return;
    }
    let theme = input.theme;
    let buffer = frame.buffer_mut();
    let y = area.bottom() - 1;
    let rgb = Color::from_u32;
    let style = Style::new().bg(rgb(theme.base.chrome)).fg(rgb(theme.base.muted));
    let wide = area.width >= 100;
    let label = if wide {
        "   再按 q 退出   "
    } else {
        " 再按 q 退出 "
    };
    fill_row(buffer, area, y, style);
    let (mut x, _) = buffer.set_stringn(
        0,
        y,
        label,
        area.width as usize,
        Style::new()
            .fg(rgb(theme.on_accent))
            .bg(rgb(theme.status.warning.ink))
            .add_modifier(Modifier::BOLD),
    );
    let reason = if input.page.mini {
        "将停止迷你小窗"
    } else {
        "将停止当前播放"
    };
    let gap = if area.width >= 120 { 3 } else { 2 };
    let reason_w = reason.width() as u16;
    if x + gap + reason_w < area.width {
        buffer.set_string(x + gap, y, reason, style.fg(rgb(theme.base.ink)));
        x += gap + reason_w;
    }
    for &(key, action, binding) in &[("q", "确认退出", 'q'), ("Esc", "取消", '\x1b')] {
        let end = x + gap + 1 + key.width() as u16 + action.width() as u16;
        if end >= area.width {
            continue;
        }
        let start = x + gap;
        input.hints.push((start..end, binding));
        let (next, _) = buffer.set_stringn(
            start,
            y,
            key,
            key.width(),
            style.fg(rgb(theme.base.ink)).add_modifier(Modifier::BOLD),
        );
        buffer.set_string(next + 1, y, action, style);
        x = end;
    }
    if input.palette.is_none()
        && let Some(col) = input.hint_hover
        && let Some((range, _)) = input.hints.iter().find(|(hit, _)| hit.contains(&col))
    {
        for col in range.clone() {
            buffer[(col, y)]
                .set_bg(rgb(theme.base.hover))
                .set_fg(rgb(theme.accent_ink));
        }
    }
}

pub fn paint(
    frame: &mut Frame,
    input: &mut Controls,
    (phase, requested): (Phase, bool),
    rate: &Rate,
    picker: &crate::picker::Picker,
) {
    let area = frame.area();
    input.hints.clear();
    if area.is_empty() {
        return;
    }
    let palette = picker.footer().or_else(|| input.palette.as_ref().map(|p| p.footer()));
    if input.pending_quit() && palette.is_none() && !input.page.scan && input.page.jump.is_none() {
        paint_quit_confirm(frame, input);
        return;
    }
    let theme = input.theme;
    let page = &input.page;
    let buffer = frame.buffer_mut();
    let y = area.bottom() - 1;
    let rgb = Color::from_u32;
    let style = Style::new().bg(rgb(theme.base.chrome)).fg(rgb(theme.base.muted));
    let wide = area.width >= 100;
    let label = if let Some((mode, _)) = palette {
        mode
    } else if page.scan {
        if wide { "   S 分镜   " } else { " S 分镜 " }
    } else if page.jump.is_some() {
        if wide { "  ; 跳转    " } else { " ; 跳转 " }
    } else if input.editing {
        if wide { "   输入中   " } else { " 输入中 " }
    } else if input.tab {
        if wide { "   Tab 焦点 " } else { " Tab    " }
    } else if input.pending_g() {
        if wide { "   g 转到   " } else { " g 转到 " }
    } else if wide {
        "   : 命令   "
    } else {
        " : 命令 "
    };
    fill_row(buffer, area, y, style);
    let (mut x, _) = buffer.set_stringn(
        0,
        y,
        label,
        area.width as usize,
        Style::new()
            .fg(rgb(theme.on_accent))
            .bg(rgb(theme.accent_ink))
            .add_modifier(Modifier::BOLD),
    );
    if let Some(prefix) = page.jump.as_deref()
        && palette.is_none()
    {
        let mut text = if !prefix.is_empty() {
            format!(" {prefix} … 输入第二个字母    退格 重选    Esc 取消")
        } else if area.width >= 54 {
            " 输入字母定位    Shift + 字母打开    Esc 取消".into()
        } else if area.width >= 36 {
            " 字母定位  Shift 打开  Esc 取消".into()
        } else {
            " 字母定位  Esc 取消".into()
        };
        if page.mini && text.width() + 12 <= usize::from(area.width.saturating_sub(x)) {
            text.push_str("    Tab 换角");
        }
        buffer.set_stringn(
            x,
            y,
            &text,
            area.width.saturating_sub(x) as usize,
            style.fg(rgb(theme.base.ink)),
        );
        return;
    }
    if !input.editing && !input.tab && palette.is_none() && !page.scan {
        input.hints.push((0..x, if input.pending_g() { 'g' } else { ':' }));
    }
    let notice = page.notice.as_ref().filter(|text| !text.is_empty());
    let tooltip = page
        .tooltip
        .as_ref()
        .filter(|text| !text.is_empty() && palette.is_none() && !page.scan);
    let right = if let Some(text) = notice {
        format!(" {text}  ")
    } else if let Some(tip) = tooltip {
        format!(" ⓘ {tip}  ")
    } else if page.panel && page.readonly_panel {
        " 统计  ".to_owned()
    } else if input.playing && !page.mini {
        format!(" {}  ", phase_label(&phase, page.live))
    } else if page.count > 0 && page.index > 0 {
        format!(" {}  {} / {}  ", page.label, page.index, page.count)
    } else {
        format!(" {}  ", page.label)
    };
    let right = if rate.label.is_empty() || notice.is_some() || tooltip.is_some() {
        right
    } else {
        format!("{}{right}", rate.label)
    };
    let right_style = if notice.is_some() {
        style.fg(rgb(theme.accent_ink)).add_modifier(Modifier::BOLD)
    } else if tooltip.is_some() {
        style.fg(rgb(theme.accent_ink))
    } else {
        style.fg(rgb(theme.base.ink))
    };
    let at = area
        .width
        .saturating_sub(right.width().min(usize::from(u16::MAX)) as u16)
        .max(x);
    if at < area.width {
        let room = usize::from(area.width - at);
        let text = if right.width() > room && room >= 2 {
            format!(" {}", crate::palette::find::elide(right.trim(), room - 1))
        } else {
            right
        };
        buffer.set_stringn(at, y, text, room, right_style);
    }
    if let Some((_, help)) = palette {
        for &part in help {
            let width = part.width() as u16;
            if at.saturating_sub(x) < width + 3 {
                break;
            }
            buffer.set_string(x + 2, y, part, style);
            x += width + 2;
        }
        return;
    }
    let play = match phase {
        Phase::Ended => "重播",
        Phase::Failed(_) => "播放",
        _ if requested => "暂停",
        _ => "播放",
    };
    let preview_space = if page.preview_playing {
        "停止预览"
    } else {
        "静音预览"
    };
    let mut is_browse = false;
    let items: &[(&str, &str, char)] = if page.scan {
        &[
            ("h", "回退", 'h'),
            ("l", "快进", 'l'),
            ("j", "+1分", 'j'),
            ("k", "-1分", 'k'),
            ("Enter", "跳转", '\r'),
            ("Esc", "取消", '\x1b'),
            ("0123456789", "百分比", '0'),
            ("Space", play, ' '),
            ("g", "片头", 'g'),
            ("G", "片尾", 'G'),
        ]
    } else if input.editing {
        &[("Esc", "完成输入", '\x1b')]
    } else if input.tab {
        &[
            ("Tab", "下一项", '\t'),
            ("Enter", "执行", '\r'),
            ("Esc", "普通模式", '\x1b'),
        ]
    } else if input.pending_g() {
        &[
            ("g", "首项", 'g'),
            ("t", "下一标签", 't'),
            ("T", "上一标签", 'T'),
            ("Esc", "取消", '\x1b'),
        ]
    } else if page.gallery {
        &[
            ("[ ]", "切图", ']'),
            ("-", "缩小", '-'),
            ("+", "放大", '+'),
            ("Enter", "适应", '\r'),
            ("r", "旋转", 'r'),
            ("Esc", "关闭", '\x1b'),
        ]
    } else if page.history_batch && !page.panel {
        &[
            ("Space", "选中", ' '),
            ("a", "全选", 'a'),
            ("x", "删除所选", 'x'),
            ("Esc", "完成", '\x1b'),
            ("hjkl", "移动", '?'),
        ]
    } else if page.preview {
        &[
            ("Space", preview_space, ' '),
            ("Enter", "打开", '\r'),
            ("h", "上一个", 'h'),
            ("l", "下一个", 'l'),
            ("Esc", "关闭", '\x1b'),
            ("u", "作者", 'u'),
            ("y", "复制", 'y'),
        ]
    } else if page.panel && page.readonly_panel {
        &[("jk", "滚动", '?'), ("Shift+I", "关闭", 'I'), ("Esc", "关闭", '\x1b')]
    } else if page.panel && page.mini {
        &[
            ("hjkl", "移动", '?'),
            ("Enter", "选择", '\r'),
            ("Esc", "返回", '\x1b'),
            ("Tab", "切换焦点", '\t'),
            ("p", "还原", 'p'),
            ("P", "换角", 'P'),
            ("+", "放大", '+'),
            ("-", "缩小", '-'),
        ]
    } else if page.panel {
        &[
            ("hjkl", "移动", '?'),
            ("Enter", "选择", '\r'),
            ("Esc", "返回", '\x1b'),
            ("Tab", "切换焦点", '\t'),
        ]
    } else if page.reading && page.mini {
        &[
            ("jk", "浏览", '?'),
            ("h", "正文", 'h'),
            ("l", "评论", 'l'),
            ("o", "排序", 'o'),
            ("Enter", "打开", '\r'),
            ("x", "更多", 'x'),
            ("Esc", "返回", '\x1b'),
            ("p", "还原", 'p'),
            ("P", "换角", 'P'),
            ("+", "放大", '+'),
            ("-", "缩小", '-'),
        ]
    } else if page.reading {
        &[
            ("jk", "浏览", '?'),
            ("h", "正文", 'h'),
            ("l", "评论", 'l'),
            ("o", "排序", 'o'),
            ("Enter", "打开", '\r'),
            ("x", "更多", 'x'),
            ("Esc", "返回", '\x1b'),
        ]
    } else if page.mini {
        &[
            ("Space", play, ' '),
            ("p", "还原", 'p'),
            ("P", "换角", 'P'),
            ("+", "放大", '+'),
            ("-", "缩小", '-'),
            ("=", "适应", '='),
            ("F", "查找", 'F'),
            (";", "跳转", ';'),
            ("n", "下一处", 'n'),
            ("N", "上一处", 'N'),
            ("/", "搜索", '/'),
            ("o", "筛选", 'o'),
            ("hjkl", "移动", '?'),
            ("Enter", "打开", '\r'),
            ("d", "弹幕", 'd'),
            ("q", "退出", 'q'),
        ]
    } else if input.playing && page.live {
        &[
            ("Space", play, ' '),
            ("f", "全屏", 'f'),
            ("p", "迷你", 'p'),
            ("d", "弹幕", 'd'),
            ("Q", "画质", 'Q'),
            ("↑↓", "音量", 'x'),
            ("r", "重连", 'r'),
            ("Esc", "返回", '\x1b'),
        ]
    } else if input.playing {
        &[
            ("Space", play, ' '),
            ("t", "影院", 't'),
            ("b", "侧栏", 'b'),
            ("f", "全屏", 'f'),
            ("p", "迷你", 'p'),
            ("d", "弹幕", 'd'),
            ("c", "字幕", 'c'),
            ("S", "分镜", 'S'),
            ("Q", "画质", 'Q'),
            ("←→", "进度", 'x'),
            ("↑↓", "音量", 'x'),
            ("Esc", "返回", '\x1b'),
        ]
    } else {
        is_browse = true;
        &[
            ("hjkl", "移动", '?'),
            ("Enter", "打开", '\r'),
            ("/", "搜索", '/'),
            ("o", "筛选", 'o'),
            ("i", "速览", 'i'),
            ("f", "查找", 'f'),
            (";", "跳转", ';'),
            ("n", "下一处", 'n'),
            ("N", "上一处", 'N'),
            ("[ ]", "标签", ']'),
            ("x", "操作", 'x'),
            ("u", "作者", 'u'),
            ("v", "稍后", 'v'),
            ("y", "复制", 'y'),
            ("r", "刷新", 'r'),
            ("?", "帮助", '?'),
            ("Esc", "返回", '\x1b'),
            ("q", "退出", 'q'),
        ]
    };
    for &(key, action, binding) in items {
        if matches!(binding, 'n' | 'N') && !page.finding
            || matches!(binding, 'F' | ';') && !page.find
            || binding == 'f' && !input.playing && !page.find
            || binding == 't' && input.playing && !page.mini && !page.can_theater
            || binding == 'b' && input.playing && !page.mini && !page.can_sidebar
            || binding == 'o' && !page.reading && !page.search_filters
            || binding == '\x1b' && is_browse && !page.back
        {
            continue;
        }
        if !page.preview
            && matches!(binding, 'i' | 'u' | 'v' | 'y')
            && page.card.as_ref().and_then(|card| card.shortcut(binding)).is_none()
        {
            continue;
        }
        let action = if binding == 'v' && page.card.as_ref().is_some_and(|card| card.later == Some(true))
        {
            "移出"
        } else {
            action
        };
        let gap = if area.width >= 120 { 3 } else { 2 };
        let end = x + gap + 1 + key.width() as u16 + action.width() as u16;
        if end >= at {
            continue;
        }
        let start = x + gap;
        match key {
            "hjkl" | "jk" | "0123456789" => {
                for (i, ch) in (start..).zip(key.chars()) {
                    input.hints.push((i..i + 1, ch));
                }
            }
            "↑↓" | "←→" | "[ ]" => {
                let (first, last) = match key {
                    "↑↓" => ('↑', '↓'),
                    "←→" => ('←', '→'),
                    _ => ('[', ']'),
                };
                let middle = start + u16::from(key == "[ ]") + 1;
                input.hints.push((start..middle, first));
                input.hints.push((middle..end, last));
            }
            _ => input.hints.push((start..end, binding)),
        }
        let (next, _) = buffer.set_stringn(
            start,
            y,
            key,
            key.width(),
            style.fg(rgb(theme.base.ink)).add_modifier(Modifier::BOLD),
        );
        buffer.set_string(next + 1, y, action, style);
        x = end;
    }
    if input.palette.is_none()
        && let Some(col) = input.hint_hover
        && let Some((range, _)) = input.hints.iter().find(|(hit, _)| hit.contains(&col))
    {
        for col in range.clone() {
            let cell = &mut buffer[(col, y)];
            if range.start == 0 {
                cell.set_bg(rgb(shade(theme.accent_ink, theme.on_accent, 15)));
            } else {
                cell.set_bg(rgb(theme.base.hover)).set_fg(rgb(theme.accent_ink));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_badge_only_claims_playback_while_playing() {
        assert_eq!(phase_label(&Phase::Playing, true), "直播中");
        assert_eq!(phase_label(&Phase::Playing, false), "播放中");
        for live in [false, true] {
            assert_eq!(phase_label(&Phase::Loading, live), "加载中");
            assert_eq!(phase_label(&Phase::Buffering, live), "缓冲中");
            assert_eq!(phase_label(&Phase::Paused, live), "已暂停");
            assert_eq!(phase_label(&Phase::Ended, live), "已结束");
            assert_eq!(phase_label(&Phase::Failed(String::new()), live), "播放失败");
        }
    }

    #[test]
    fn light_ui_never_recolors_captions_or_kgp_ids() {
        let theme = Palette::new(Default::default(), Default::default(), Default::default(), false);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        buffer[(0, 0)].set_char('字').set_fg(Color::White).set_bg(Color::Black);
        buffer[(2, 0)].set_char('\u{10eeee}').set_fg(Color::Rgb(112, 112, 112));
        buffer[(3, 0)].set_char('!').set_fg(Color::Red);
        let area = buffer.area;
        apply_theme(&mut buffer, area, theme, &[Rect::new(0, 0, 2, 1)]);
        assert_eq!(buffer[(0, 0)].fg, Color::White);
        assert_eq!(buffer[(0, 0)].bg, Color::Black);
        assert_eq!(buffer[(2, 0)].fg, Color::Rgb(112, 112, 112));
        assert_eq!(buffer[(3, 0)].fg, Color::from_u32(theme.status.danger.ink));
    }

    #[test]
    fn light_mode_lifts_dark_tints_but_keeps_media_surfaces_transparent() {
        let theme = Palette::new(Default::default(), Default::default(), Default::default(), false);
        let expected = LightSegmentPalette::new(
            theme.base.popover,
            theme.accent.selection,
            theme.accent_ink,
            theme.base.ink,
        )
        .selected;
        let mut buffer = Buffer::empty(Rect::new(0, 0, 6, 1));
        buffer[(0, 0)].set_bg(Color::Rgb(41, 59, 74)).set_fg(Color::Blue);
        buffer[(2, 0)].set_char('▀').set_bg(Color::Rgb(41, 59, 74));
        buffer[(5, 0)].set_bg(Color::Rgb(70, 74, 79));
        let area = buffer.area;
        apply_theme(&mut buffer, area, theme, &[Rect::new(1, 0, 1, 1), Rect::new(4, 0, 1, 1)]);
        assert_eq!(buffer[(0, 0)].fg, Color::from_u32(theme.accent_ink));
        assert_eq!(buffer[(0, 0)].bg, Color::from_u32(expected));
        assert_eq!(buffer[(1, 0)].bg, Color::Reset);
        assert_eq!(buffer[(2, 0)].bg, Color::Rgb(41, 59, 74));
        assert_eq!(buffer[(3, 0)].bg, Color::from_u32(theme.base.background));
        assert_eq!(buffer[(4, 0)].bg, Color::Reset);
        assert_eq!(buffer[(5, 0)].bg, Color::from_u32(expected));
    }

    #[test]
    fn overlay_glyphs_over_video_receive_opaque_background() {
        let theme = Palette::new(Default::default(), Default::default(), Default::default(), true);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 3, 1));
        buffer[(0, 0)].set_char('╭').set_fg(Color::Gray).set_bg(Color::Reset);
        buffer[(2, 0)].set_char('字').set_fg(Color::White).set_bg(Color::Black);
        let area = buffer.area;
        apply_theme(&mut buffer, area, theme, &[Rect::new(0, 0, 3, 1)]);
        assert_eq!(buffer[(0, 0)].bg, Color::from_u32(theme.base.background));
        assert_eq!(buffer[(1, 0)].bg, Color::Reset);
        assert_eq!(buffer[(2, 0)].bg, Color::Black);
    }

    #[test]
    fn lower_half_blocks_and_kgp_placeholders_on_accent_preserve_fg() {
        for dark in [false, true] {
            let theme = Palette::new(Default::default(), Default::default(), Default::default(), dark);
            let mut buffer = Buffer::empty(Rect::new(0, 0, 6, 1));
            buffer[(0, 0)]
                .set_char('▄')
                .set_fg(Color::Rgb(120, 120, 120))
                .set_bg(Color::Rgb(79, 70, 229));
            buffer[(1, 0)]
                .set_char('\u{10eeee}')
                .set_fg(Color::Rgb(1, 2, 3))
                .set_bg(Color::Rgb(79, 70, 229));
            buffer[(2, 0)]
                .set_char('\u{10eeee}')
                .set_fg(Color::Rgb(4, 5, 6))
                .set_bg(Color::Rgb(143, 155, 255));
            buffer[(3, 0)]
                .set_char('\u{10eeee}')
                .set_fg(Color::Rgb(7, 8, 9))
                .set_bg(Color::Reset);
            buffer[(4, 0)]
                .set_char('\u{10eeee}')
                .set_fg(Color::Rgb(10, 11, 12))
                .set_bg(Color::Rgb(38, 38, 38));
            buffer[(5, 0)]
                .set_char('\u{10eeee}')
                .set_fg(Color::Rgb(13, 14, 15))
                .set_bg(Color::Rgb(48, 48, 48));
            let area = buffer.area;
            apply_theme(&mut buffer, area, theme, &[]);
            assert_eq!(buffer[(0, 0)].fg, Color::Rgb(120, 120, 120));
            assert_eq!(buffer[(0, 0)].bg, Color::Rgb(79, 70, 229));
            assert_eq!(buffer[(1, 0)].fg, Color::Rgb(1, 2, 3));
            assert_eq!(buffer[(1, 0)].bg, Color::from_u32(theme.accent_ink));
            assert_eq!(buffer[(2, 0)].fg, Color::Rgb(4, 5, 6));
            assert_eq!(buffer[(2, 0)].bg, Color::from_u32(theme.accent_ink));
            assert_eq!(buffer[(3, 0)].fg, Color::Rgb(7, 8, 9));
            assert_eq!(buffer[(3, 0)].bg, Color::from_u32(theme.base.background));
            assert_eq!(buffer[(4, 0)].fg, Color::Rgb(10, 11, 12));
            assert_eq!(buffer[(4, 0)].bg, Color::from_u32(theme.base.chrome));
            assert_eq!(buffer[(5, 0)].fg, Color::Rgb(13, 14, 15));
            assert_eq!(buffer[(5, 0)].bg, Color::from_u32(theme.base.surface));
        }
    }

    #[test]
    fn privacy_shield_uses_active_theme_background_and_fits_narrow_terminals() {
        use ratatui_core::{backend::TestBackend, terminal::Terminal};
        for dark in [false, true] {
            let theme = Palette::new(Default::default(), Default::default(), Default::default(), dark);
            for (w, expected) in [
                (40, "GiliGili   ·   已隐藏账号页"),
                (16, "已隐藏账号页"),
                (8, "GiliGili"),
            ] {
                let mut terminal =
                    Terminal::new(TestBackend::new(w, 3)).unwrap_or_else(|never| match never {});
                let _ = terminal.draw(|frame| shield(frame, theme));
                let buf = terminal.backend().buffer();
                assert_eq!(buf[(0, 0)].bg, Color::from_u32(theme.base.background));
                let mut row = String::new();
                let mut x = 0;
                while x < w {
                    let sym = buf[(x, 1)].symbol();
                    row.push_str(sym);
                    x += sym.width().max(1) as u16;
                }
                assert!(row.contains(expected), "{w}: {row}");
            }
        }
    }

    #[test]
    fn apply_theme_respects_area_bounds_and_skips_status_row() {
        let theme = Palette::new(Default::default(), Default::default(), Default::default(), true);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 3));
        buffer[(1, 0)].set_char('A').set_fg(Color::Reset).set_bg(Color::Reset);
        buffer[(1, 1)].set_char('B').set_fg(Color::Reset).set_bg(Color::Reset);
        buffer[(1, 2)].set_char('S').set_fg(Color::Red).set_bg(Color::Reset);
        apply_theme(&mut buffer, Rect::new(0, 0, 4, 2), theme, &[]);
        assert_eq!(buffer[(1, 0)].bg, Color::from_u32(theme.base.background));
        assert_eq!(buffer[(1, 1)].bg, Color::from_u32(theme.base.background));
        assert_eq!(buffer[(1, 2)].fg, Color::Red);
        assert_eq!(buffer[(1, 2)].bg, Color::Reset);
    }
}
