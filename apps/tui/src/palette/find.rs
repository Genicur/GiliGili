use super::*;
use nsh_platform_tui::HostChannel;
use serde_json::json;
use std::sync::{Arc, Mutex};

pub const CHANNEL: &str = "giligili.terminalFind";

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Hit {
    key: String,
    index: usize,
    title: String,
    owner: String,
}

#[derive(serde::Deserialize)]
struct Matches {
    id: u64,
    total: usize,
    hits: Vec<Hit>,
}

#[derive(Default)]
pub(super) struct Find {
    pub(super) query: String,
    pub(super) request: Option<u64>,
    pub(super) total: Option<usize>,
    pub(super) submit: bool,
}

#[derive(Default)]
pub struct Finder {
    id: u64,
    matches: Arc<Mutex<Option<Matches>>>,
}

impl Finder {
    pub fn install(host: &HostChannel, wake: crate::output::Wake) -> Self {
        let finder = Self::default();
        let matches = finder.matches.clone();
        host.handle(CHANNEL, move |mut call| {
            if let Ok(response) = serde_json::from_value::<Matches>(call.take_data()) {
                let mut found = matches.lock().unwrap_or_else(|e| e.into_inner());
                if found.as_ref().is_none_or(|old| old.id < response.id) {
                    *found = Some(response);
                    wake.notify();
                }
            }
            call.resolve(serde_json::Value::Null);
        });
        finder
    }

    pub fn poll(&mut self, panel: &mut Option<Palette>, host: &HostChannel, enabled: bool) -> bool {
        let Some(active) = panel.as_mut().filter(|p| p.mode == Mode::Find) else {
            return false;
        };
        if !enabled {
            *panel = None;
            return true;
        }
        if active.find.request.is_none() {
            self.id = self.id.wrapping_add(1);
            active.find.request = Some(self.id);
            let query = json!({"id": self.id, "term": active.find.query});
            if host.send(CHANNEL, query).is_err() {
                active.error = Some("无法读取当前列表");
                return true;
            }
        }
        let reply = self.matches.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(reply) = reply.filter(|m| Some(m.id) == active.find.request) else {
            return false;
        };
        if let Some(Action::Hit(hit)) = active.resolve(reply) {
            let _ = host.send(CHANNEL, active.selection(&hit));
            *panel = None;
        }
        true
    }
}

impl Palette {
    pub(super) fn apply_find(&mut self, enabled: bool, finding: bool) -> bool {
        if !enabled {
            return false;
        }
        let key = if matches!(self.playing, Playback::Mini | Playback::MiniLive) {
            "Shift+F"
        } else {
            "f"
        };
        self.commands.push(cmd(
            "页内查找",
            "find",
            "页内 查找 定位 搜索",
            key,
            Action::Find(String::new()),
        ));
        self.commands.push(cmd(
            "按屏幕标签跳转",
            "jump hints",
            "标签 跳转 字母",
            ";",
            Action::Navigate("jump"),
        ));
        if finding {
            self.commands.extend([
                cmd("下一处匹配", "findnext", "查找 下一个 匹配", "n", Action::RepeatFind(false)),
                cmd("上一处匹配", "findprev", "查找 上一个 匹配", "N", Action::RepeatFind(true)),
            ]);
        }
        true
    }

    #[cfg(test)]
    pub fn with_find(mut self, enabled: bool, finding: bool) -> Self {
        if self.apply_find(enabled, finding) {
            self.filter();
        }
        self
    }

    pub fn find(playing: Playback, seed: &str) -> Self {
        let mut panel = Self::open_unfiltered(playing, Mode::Find, &[]);
        panel.paste(seed);
        panel
    }

    fn resolve(&mut self, reply: Matches) -> Option<Action> {
        self.find.total = Some(reply.total);
        self.results = reply
            .hits
            .into_iter()
            .map(|hit| cmd("", "", "", "", Action::Hit(hit)))
            .collect();
        if std::mem::take(&mut self.find.submit) {
            return self.submit(0);
        }
        None
    }

    pub fn selection(&self, hit: &Hit) -> serde_json::Value {
        json!({"term": self.find.query, "index": hit.index, "key": hit.key})
    }
}

pub(crate) fn grapheme_width(grapheme: &str) -> usize {
    use ratatui_core::buffer::CellWidth;
    if grapheme.contains(char::is_control) {
        return 0;
    }
    usize::from(grapheme.cell_width())
}

pub(crate) fn display_width(text: &str) -> usize {
    text.graphemes(true).map(grapheme_width).sum()
}

pub(crate) fn elide(text: &str, width: usize) -> std::borrow::Cow<'_, str> {
    if width == 0 {
        return "".into();
    }
    if display_width(text) <= width {
        return text.into();
    }
    let mut left = width.saturating_sub(1);
    let mut label = String::new();
    for grapheme in text.graphemes(true) {
        if grapheme.contains(char::is_control) {
            continue;
        }
        let Some(rest) = left.checked_sub(grapheme_width(grapheme)) else {
            break;
        };
        label.push_str(grapheme);
        left = rest;
    }
    label.push('…');
    label.into()
}

impl Hit {
    pub(super) fn draw(
        &self,
        buf: &mut Buffer,
        row: Rect,
        style: Style,
        secondary: Style,
        query: &str,
        accent: Color,
    ) {
        let index = format!("{:>3}", self.index);
        let start = row.x + 1;
        let end = row.right() - 1;
        let (start, _) = buf.set_stringn(start, row.y, index, usize::from(row.width - 4), secondary);
        let start = start + 1;
        let mut width = usize::from(end.saturating_sub(start));
        let mut display = |x: u16, text: &str, max_cols: usize, ink: Style| {
            buf.set_stringn(x, row.y, text, max_cols, ink);
            let span =
                Rect::new(x, row.y, max_cols.min(usize::from(u16::MAX)) as u16, 1).intersection(row);
            highlight(buf, span, x, text, query, ink.fg(accent));
        };
        if width >= 26 && !self.owner.is_empty() {
            let max_owner = (width / 3).min(16);
            let owner = elide(&self.owner, max_owner);
            let size = display_width(&owner).min(max_owner);
            let owner_x = end.saturating_sub(size as u16);
            display(owner_x, &owner, size, secondary.remove_modifier(Modifier::BOLD));
            width = width.saturating_sub(size + 2);
        }
        if width > 0 {
            let title = elide(&self.title, width);
            display(start, &title, width, style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn hits() -> Matches {
        let hits = [2, 4, 11].map(|index| Hit {
            index,
            key: format!("card{index}"),
            title: "自然观察 · 最后的冰川和森林".into(),
            owner: "城市地理杂志".into(),
        });
        Matches { id: 1, total: hits.len(), hits: hits.into() }
    }

    #[test]
    fn jump_returns_original_index_and_identity_after_changing_selection() {
        let mut panel = Palette::find(Playback::Idle, "自然");
        assert!(panel.hint_term().is_none());
        assert_eq!(panel.resolve(hits()), None);
        panel.handle(key(KeyCode::Down));
        panel.handle(key(KeyCode::Left));
        let action = panel.handle(key(KeyCode::Enter));
        let chosen = action.and_then(|action| match action {
            Action::Hit(hit) => Some(panel.selection(&hit)),
            _ => None,
        });
        assert_eq!(chosen, Some(json!({"index": 4, "key": "card4", "term": "自然"})));
    }

    #[test]
    fn early_enter_waits_for_one_query_and_cannot_trigger_an_online_search() {
        let mut panel = Palette::find(Playback::Idle, "");
        panel.handle(Event::Paste("12".into()));
        assert_eq!(panel.handle(key(KeyCode::Enter)), None);
        panel.handle(key(KeyCode::Backspace));
        assert!(!panel.find.submit);
        panel.handle(key(KeyCode::Enter));
        let reply = Matches { id: 1, total: 0, hits: vec![] };
        assert_eq!(panel.resolve(reply), None);
        assert_eq!(panel.handle(key(KeyCode::Enter)), None);
        panel.handle(key(KeyCode::Char('1')));
        panel.handle(key(KeyCode::Enter));
        assert!(matches!(panel.resolve(hits()), Some(Action::Hit(_))));
        assert_eq!(panel.handle(key(KeyCode::Esc)), Some(Action::Dismiss));
    }

    #[test]
    fn find_verb_never_falls_through_to_search_and_respects_the_active_view() {
        for enabled in [false, true] {
            for verb in ["find", "Find", "FIND", "查找"] {
                let mut panel = Palette::commands(Playback::Idle, false, &[]).with_find(enabled, false);
                panel.handle(Event::Paste(format!("{verb} 本机历史")));
                let action = panel.handle(key(KeyCode::Enter));
                assert_eq!(action, enabled.then(|| Action::Find("本机历史".into())));
                assert_eq!(panel.hint_term(), None);
            }
        }
        let mini = Palette::commands(Playback::Mini, true, &[]).with_find(true, true);
        assert!(
            mini.results
                .iter()
                .any(|row| row.2 == "Shift+F" && matches!(row.3, Action::Find(_)))
        );
        assert!(
            mini.results
                .iter()
                .any(|row| row.2 == "n" && row.3 == Action::RepeatFind(false))
        );
    }

    #[test]
    fn emoji_and_dakuten_titles_keep_author_column_right_aligned() {
        let area = Rect::new(0, 0, 64, 1);
        let style = Style::new().fg(Color::White).bg(Color::Black);
        let secondary = Style::new().fg(Color::Gray).bg(Color::Black);
        for (title, owner) in [
            ("\"什么工作，八岁就退休？！\"😭🙏 明日方舟测试标题很长很长", "小庄的主人_披萨"),
            ("A👩‍🚀❤️⚠️🇨🇳1️⃣ 超长混合测试标题用来检查截断与对齐边界", "ｶﾞｷﾞｸﾞ"),
            ("ｶﾞｷﾞｸﾞｹﾞｺﾞ ﾊﾟﾋﾟﾌﾟﾍﾟﾎﾟ 半角假名带浊点超长标题测试截断", "测试作者A"),
        ] {
            let hit = Hit {
                key: "k".into(),
                index: 12,
                title: title.into(),
                owner: owner.into(),
            };
            let mut buf = Buffer::empty(area);
            buf[(area.right() - 1, 0)].set_char('|');
            hit.draw(&mut buf, area, style, secondary, "测试", Color::Cyan);
            assert_eq!(buf[(area.right() - 1, 0)].symbol(), "|");
            let expected_owner = elide(owner, 16);
            let owner_cols = display_width(&expected_owner) as u16;
            let owner_x = area.right() - 1 - owner_cols;
            assert_eq!(buf[(owner_x - 1, 0)].symbol(), " ");
            assert_eq!(buf[(owner_x - 2, 0)].symbol(), " ");
            let mut rendered = String::new();
            let mut x = owner_x;
            while x < area.right() - 1 {
                let sym = buf[(x, 0)].symbol();
                rendered.push_str(sym);
                x += grapheme_width(sym).max(1) as u16;
            }
            assert_eq!(rendered, expected_owner);
        }
    }

    #[test]
    fn compact_matches_preserve_graphemes_and_selection_across_resize() {
        assert_eq!(elide("A👩‍🚀科学", 4), "A👩‍🚀…");
        let mut panel = Palette::find(Playback::Idle, "");
        panel.resolve(hits());
        panel.handle(key(KeyCode::Up));
        for width in [70, 34, 12, 19] {
            let area = Rect::new(0, 0, width, 9);
            let mut buffer = Buffer::empty(area);
            let colors =
                theme::Palette::new(Default::default(), Default::default(), Default::default(), false);
            assert!(panel.draw(area, &mut buffer, colors).is_some());
            assert_eq!(panel.selected, 2);
        }
    }
}
