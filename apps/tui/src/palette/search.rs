use super::*;
use crossterm::event::{MouseEvent, MouseEventKind as Mouse};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Categories {
    labels: Vec<String>,
    selected: usize,
    targets: Vec<(Range<u16>, usize)>,
    hover: Option<usize>,
    pub(super) error: Option<String>,
}

impl Palette {
    pub fn with_categories(mut self, labels: &[String], selected: usize) -> Self {
        if self.mode == Mode::Search && selected < labels.len() {
            self.categories.labels = labels.to_vec();
            self.categories.selected = selected;
        }
        self
    }

    pub fn search_request(&self, term: &str, full: bool) -> serde_json::Value {
        let key = if full { "fullSearch" } else { "search" };
        let mut request = serde_json::json!({(key):term});
        if !self.categories.labels.is_empty() && LinkTarget::parse(term.trim()).is_none() {
            request["tab"] = self.categories.selected.into();
        }
        request
    }

    pub(super) fn history_entry(&self) -> Option<&str> {
        if self.mode != Mode::Search || !self.selection_active {
            return None;
        }
        self.history_at(self.selected)
    }

    pub(super) fn history_at(&self, index: usize) -> Option<&str> {
        self.results
            .get(index)
            .filter(|row| row.0 == "历史")
            .and_then(suggestion)
    }

    pub(super) fn first_result(&self) -> u16 {
        2 + u16::from(!self.categories.targets.is_empty())
    }
}

impl Categories {
    pub(super) fn visible(&self, width: u16, height: u16) -> bool {
        !self.labels.is_empty() && width >= 10 && height >= 5
    }

    pub(super) fn reset(&mut self) {
        self.targets.clear();
    }

    pub(super) fn hover(&self) -> Option<usize> {
        self.hover
    }

    pub(super) fn step(&mut self, delta: isize) {
        self.hover = None;
        let count = self.labels.len();
        if count > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(count as isize) as usize;
        }
    }

    pub(super) fn wheel(&mut self, area: Rect, column: u16, row: u16, delta: i16) -> bool {
        if self.targets.is_empty() || row != area.y + 2 || !area.contains((column, row).into()) {
            self.hover = None;
            return false;
        }
        self.step(isize::from(delta));
        true
    }

    pub(super) fn pointer(&mut self, area: Rect, mouse: MouseEvent) -> bool {
        if self.targets.is_empty()
            || mouse.row != area.y + 2
            || !area.contains((mouse.column, mouse.row).into())
        {
            self.hover = None;
            return false;
        }
        let hit = self
            .targets
            .iter()
            .find_map(|(span, index)| span.contains(&mouse.column).then_some(*index));
        match mouse.kind {
            Mouse::Moved => self.hover = hit,
            Mouse::Down(MouseButton::Left) => {
                if let Some(tab) = hit {
                    self.selected = tab;
                    self.hover = None;
                }
            }
            Mouse::ScrollLeft | Mouse::ScrollUp => self.step(-1),
            Mouse::ScrollRight | Mouse::ScrollDown => self.step(1),
            _ => {}
        }
        true
    }

    pub(super) fn paint(&mut self, area: Rect, buf: &mut Buffer, colors: theme::Palette) {
        let y = area.y + 2;
        let rgb = Color::from_u32;
        let muted = Style::new().fg(rgb(colors.base.muted)).bg(rgb(colors.base.popover));
        let accent = muted.fg(rgb(colors.accent_ink)).add_modifier(Modifier::BOLD);
        let max = self.labels.iter().map(|s| s.width()).max().unwrap_or(0) as u16;
        let hint = "Ctrl+←/→";
        let available = area.width - 2;
        let count = self.labels.len();
        let roomy = usize::from(available) >= count * usize::from(max + 2);
        let slot = (if roomy { max + 2 } else { max + 1 }).max(1);
        let fit = usize::from(available / slot).max(1).min(count);
        let first = self.selected.saturating_sub(fit / 2).min(count - fit);
        let used = slot * fit as u16;
        let total = available.saturating_sub(used);
        let show_hint = total >= hint.width() as u16 + 2;
        let gap =
            u16::from(total >= (fit - 1) as u16 + if show_hint { hint.width() as u16 + 2 } else { 0 });
        let mut x = area.x + 1;
        let mark = |buf: &mut Buffer, x, c, target, targets: &mut Vec<(Range<u16>, usize)>| {
            buf[(x, y)].set_char(c).set_style(accent);
            targets.push((x..x + 1, target));
        };
        if first > 0 {
            mark(buf, area.x, '‹', first - 1, &mut self.targets);
        }
        for i in first..first + fit {
            let style = if self.selected == i {
                accent.bg(rgb(colors.accent.selection))
            } else if self.hover == Some(i) {
                muted.fg(rgb(colors.base.ink)).bg(rgb(colors.base.hover))
            } else {
                muted
            };
            let label = &self.labels[i];
            let width = slot.min(area.right() - x - 1);
            let pad = width.saturating_sub(label.width() as u16) / 2;
            buf.set_style(Rect::new(x, y, width, 1), style);
            buf.set_stringn(x + pad, y, label, usize::from(width - pad), style);
            self.targets.push((x..x + width, i));
            x += width + gap;
        }
        if first + fit < count {
            mark(buf, area.right() - 1, '›', first + fit, &mut self.targets);
        } else if show_hint {
            buf.set_string(area.right() - 1 - hint.width() as u16, y, hint, muted);
        }
    }
}
