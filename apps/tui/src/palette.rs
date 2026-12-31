pub mod find;
mod search;
use find::{Find, Hit};
use app_core::links::LinkTarget;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use media_core::playback::{Volume, parse_rate};
use mobile_client::preferences::{format_rate, keyboard, navigation::Primary};
use ratatui_core::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ui_model::{
    design::theme,
    format::{format_time, parse_time},
    navigation::HomeTab,
    shortcuts::Shortcut,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Dismiss,
    Quit,
    Search(String),
    Settings(String),
    RemoveHistory(String),
    Find(String),
    Hit(Hit),
    RepeatFind(bool),
    FullSearch(String),
    Seek { seconds: f64, relative: bool },
    Speed(u16),
    Volume(u16),
    Card(&'static str, String),
    Navigate(&'static str),
    Shortcut(&'static str),
    Key(&'static str),
    Press(KeyCode, KeyModifiers),
}

#[derive(serde::Deserialize)]
pub struct Hints {
    pub id: u64,
    #[serde(default)]
    history: Vec<String>,
    #[serde(default)]
    suggestions: Vec<String>,
    #[serde(default)]
    hot: Vec<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(serde::Deserialize, Clone)]
pub struct Card {
    pub id: String,
    pub copy: bool,
    pub creator: bool,
    #[serde(default)]
    pub preview: bool,
    pub later: Option<bool>,
}

impl Card {
    fn entries(&self) -> impl Iterator<Item = Command> + '_ {
        [
            self.preview
                .then_some(("视频速览", "preview inspect", "速览 预览", "i", "preview")),
            self.creator
                .then_some(("打开 UP 主空间", "author up", "作者 主页 空间", "u", "author")),
            self.copy
                .then_some(("复制视频链接", "yank copy", "复制 链接", "y", "copy")),
            self.later.map(|saved| {
                if saved {
                    ("移出稍后再看", "unwatch", "稍后再看 移除 取消", "v", "remove")
                } else {
                    ("加入稍后再看", "watch", "稍后再看 添加", "v", "add")
                }
            }),
        ]
        .into_iter()
        .flatten()
        .map(|(label, alias, keywords, key, name)| {
            cmd(label, alias, keywords, key, Action::Card(name, self.id.clone()))
        })
    }

    pub fn shortcut(&self, key: char) -> Option<Action> {
        self.entries()
            .find(|entry| entry.2.starts_with(key))
            .map(|entry| entry.3)
    }
}

const STORYBOARD: Action = Action::Press(KeyCode::Char('S'), KeyModifiers::SHIFT);

#[derive(Clone)]
pub(super) struct Command(
    pub(super) &'static str,
    pub(super) &'static str,
    pub(super) &'static str,
    pub(super) Action,
    pub(super) &'static str,
);

pub(super) const fn cmd(
    label: &'static str,
    alias: &'static str,
    keywords: &'static str,
    key: &'static str,
    action: Action,
) -> Command {
    Command(label, alias, key, action, keywords)
}

const fn plain(label: &'static str, alias: &'static str, key: &'static str, action: Action) -> Command {
    Command(label, alias, key, action, "")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Idle,
    Video,
    Live,
    Mini,
    MiniLive,
    Gallery,
    Preview,
    HistoryBatch,
    Reading,
    File { subtitles: bool },
}

impl Playback {
    fn can_search(self) -> bool {
        !matches!(self, Self::File { .. } | Self::Preview | Self::HistoryBatch)
    }
}

fn playback_command(playback: Playback, query: &str) -> Result<Option<Action>, &'static str> {
    let (verb, value) = query
        .split_once(char::is_whitespace)
        .map_or((query, ""), |(verb, arg)| (verb, arg.trim()));
    let video = matches!(playback, Playback::Video | Playback::Mini | Playback::File { .. });
    let live = matches!(playback, Playback::Live | Playback::MiniLive);
    let verb = verb.to_ascii_lowercase();
    let time = match verb.as_str() {
        "play" | "播放" | "继续" if (video || live) && value.is_empty() => {
            return Ok(Some(Action::Key("play")));
        }
        "pause" | "暂停" if (video || live) && value.is_empty() => {
            return Ok(Some(Action::Key("pause")));
        }
        "volume" => {
            if !video && !live {
                return Err("请先打开视频或直播");
            }
            let level = value.strip_suffix(['%', '％']).unwrap_or(value).trim_end();
            let volume = level
                .parse::<u16>()
                .ok()
                .filter(|level| *level <= Volume::default().limit)
                .ok_or("请输入 0 到 100 的整数，如 volume 35")?;
            return Ok(Some(Action::Volume(volume)));
        }
        "speed" => {
            if !video {
                return Err("仅点播视频可设置倍速");
            }
            return parse_rate(value).map(|rate| Some(Action::Speed(rate)));
        }
        "seek" => value,
        _ if query.contains("://") => return Ok(None),
        _ if query.starts_with(['+', '-'])
            || query.starts_with(|c: char| c.is_ascii_digit())
                && (query.contains([':', '：'])
                    || (video && query.bytes().all(|c| c.is_ascii_digit() || c == b'.'))) =>
        {
            query
        }
        _ => return Ok(None),
    };
    if !video {
        return Err("仅点播视频可跳转进度");
    }
    let relative = time.starts_with(['+', '-']);
    let magnitude = time.strip_prefix(['+', '-']).unwrap_or(time).trim();
    let seconds = parse_time(magnitude)
        .filter(|seconds| *seconds <= (i64::MAX / 1000) as f64)
        .filter(|_| !magnitude.contains(['+', '-', 'e', 'E']))
        .ok_or("时间无效，请输入 14:45、1:02:03.5 或 +30")?;
    let seconds = if time.starts_with('-') { -seconds } else { seconds };
    Ok(Some(Action::Seek { seconds, relative }))
}

fn playback_preview(action: &Action) -> Option<String> {
    match *action {
        Action::Seek { seconds, relative } => {
            let label = if !relative {
                "跳转到"
            } else if seconds.is_sign_negative() {
                "后退"
            } else {
                "前进"
            };
            Some(format!("{label}  {}", format_time(seconds.abs())))
        }
        Action::Key("play") => Some("播放".into()),
        Action::Key("pause") => Some("暂停".into()),
        Action::Speed(rate) => Some(format!("播放速度  {}", format_rate(rate))),
        Action::Volume(level) => Some(format!("音量  {level}%")),
        _ => None,
    }
}

fn commands(playback: Playback, rail: &[String]) -> Vec<Command> {
    let playing = matches!(playback, Playback::Video | Playback::Live);
    let mini = matches!(playback, Playback::Mini | Playback::MiniLive);
    let live = matches!(playback, Playback::Live | Playback::MiniLive);
    use Action::{Key, Navigate, Quit};
    let mut rows = Vec::new();
    if playback == Playback::Preview {
        return vec![
            plain("静音预览 / 停止", "preview toggle", "Space", Key("toggle")),
            plain("打开视频", "play", "Enter", Key("ok")),
            plain("上一个视频", "previous", "h / k", Key("left")),
            plain("下一个视频", "next", "l / j", Key("right")),
            plain("复制视频链接", "yank copy", "y", Key("copy")),
            plain("进入 UP 主空间", "author up", "u", Key("author")),
            plain("关闭速览", "close back", "i / Esc", Navigate("back")),
        ];
    }
    if playback == Playback::HistoryBatch {
        return vec![
            plain("切换选中", "select", "Space", Key("ok")),
            plain("全选 / 取消全选已加载记录", "all", "a", Key("all")),
            plain("删除所选记录…", "delete", "x", Key("menu")),
            plain("完成管理", "close back", "Esc", Navigate("back")),
        ];
    }
    if let Playback::File { subtitles } = playback {
        let press = |key| Action::Press(KeyCode::Char(key), KeyModifiers::NONE);
        rows.extend([
            plain("播放 / 暂停", "play pause", "Space", press(' ')),
            plain("切换全屏", "fullscreen", "f", press('f')),
            plain("快退", "rewind", "h / ←", press('h')),
            plain("快进", "forward", "l / →", press('l')),
            plain("回到开头", "start", "g / 0", press('g')),
            plain("静音", "mute", "m", press('m')),
            plain("增大音量", "louder", "k / ↑", press('k')),
            plain("减小音量", "quieter", "j / ↓", press('j')),
            plain("提高倍速", "faster speed", ".", press('.')),
            plain("降低倍速", "slower speed", ",", press(',')),
            plain("恢复原速", "normal speed", "z", press('z')),
        ]);
        if subtitles {
            rows.push(plain("切换字幕", "subtitles cc", "c", press('c')));
        }
        rows.extend([
            plain("命令面板", "palette", ": / Ctrl+K", Key("palette")),
            plain("快捷键速查", "help", "?", Key("help")),
            cmd("退出 GiliGili", "quit exit", "退出 关闭 离开", "q / Ctrl+C", Quit),
        ]);
        return rows;
    }
    if playback == Playback::Gallery {
        rows.extend([
            plain("上一张图片", "previous", "[", Key("pageUp")),
            plain("下一张图片", "next", "]", Key("pageDown")),
            plain("放大", "zoom in", "+", Key("+")),
            plain("缩小", "zoom out", "-", Key("-")),
            plain("旋转", "rotate", "r", Key("r")),
            plain("切换缩放", "fit", "Enter", Key("ok")),
        ]);
    }
    if playing || mini {
        rows.extend([
            cmd("播放 / 暂停", "play pause", "播放 暂停 继续", "Space", Key("toggle")),
            cmd(
                if mini {
                    "还原播放器"
                } else {
                    "迷你播放器"
                },
                "mini pip",
                "迷你 小窗 浮窗 画中画 还原 恢复 退出小窗",
                "p",
                Navigate("mini"),
            ),
        ]);
        if mini {
            rows.extend([
                cmd(
                    "小窗换角",
                    "corner",
                    "迷你 小窗 浮窗 画中画 换角 角落 位置 移动 mini pip",
                    "Shift+P",
                    Navigate("miniCorner"),
                ),
                cmd(
                    "放大小窗",
                    "larger zoom in",
                    "迷你 小窗 浮窗 画中画 放大 变大 调大 mini pip",
                    "+",
                    Navigate("miniLarger"),
                ),
                cmd(
                    "缩小小窗",
                    "smaller zoom out",
                    "迷你 小窗 浮窗 画中画 缩小 变小 调小 mini pip",
                    "-",
                    Navigate("miniSmaller"),
                ),
                cmd(
                    "恢复小窗自动宽度",
                    "autosize",
                    "迷你 小窗 浮窗 画中画 自动 宽度 默认 重置 mini pip",
                    "=",
                    Navigate("miniAuto"),
                ),
            ]);
        } else if !live {
            rows.push(cmd(
                "页内查找",
                "locate find",
                "页内 查找 定位",
                "Shift+F",
                Navigate("locate"),
            ));
            rows.push(cmd("分镜预览", "storyboard", "分镜 缩略图 预览", "Shift+S", STORYBOARD));
        }
        for (action, alias, keywords, hint) in [
            (Shortcut::Quality, "quality", "画质 清晰度 分辨率", "Shift+Q"),
            (Shortcut::RateUp, "faster speed", "倍速 加速 提高 速度", "."),
            (Shortcut::RateDown, "slower speed", "倍速 减速 降低 速度", ","),
            (Shortcut::RateNormal, "normal speed", "倍速 原速 正常 速度", "z"),
            (Shortcut::SkipSegment, "skip segment", "跳过 片段 片头 片尾", "Shift+→"),
            (Shortcut::Rotate, "rotate", "旋转 画面", "Shift+R"),
            (Shortcut::Danmaku, "danmaku dm", "弹幕 开关", "d"),
            (Shortcut::Captions, "subtitles cc", "字幕 开关", "c"),
            (Shortcut::Theater, "theater", "影院 宽屏", "t"),
            (Shortcut::Fullscreen, "fullscreen", "全屏 放大", "f"),
            (Shortcut::Mute, "mute", "静音 声音", "m"),
            (Shortcut::PlayerSidebar, "sidebar", "侧栏 抽屉 播放列表", "b"),
            (Shortcut::PreviousEpisode, "previous", "上一集 上一P", "["),
            (Shortcut::NextEpisode, "next", "下一集 下一P", "]"),
            (Shortcut::Repeat, "repeat", "循环 单集循环", ""),
            (Shortcut::AudioOnly, "audio", "听视频 音频 纯音频", "a"),
            (Shortcut::Stats, "stats", "统计 信息 参数", "Shift+I"),
            (Shortcut::OwnerProfile, "author up", "作者 主页 空间", "u"),
            (Shortcut::VideoDetails, "details", "详情 简介", "o"),
            (Shortcut::WatchLater, "watch later", "稍后再看", "v"),
            (Shortcut::ComposeDanmaku, "send", "发弹幕 发送弹幕", ""),
            (Shortcut::Like, "like", "点赞", ""),
            (Shortcut::Coin, "coin", "投币", "w"),
            (Shortcut::Favorite, "favorite", "收藏", "e"),
            (Shortcut::ToggleOwnerFollow, "follow", "关注 取消关注", ""),
            (Shortcut::CopyTimeLink, "copy link", "复制 链接 时间", "Shift+C"),
        ] {
            if mini
                && !matches!(
                    action,
                    Shortcut::Mute
                        | Shortcut::RateUp
                        | Shortcut::RateDown
                        | Shortcut::RateNormal
                        | Shortcut::Danmaku
                        | Shortcut::Captions
                        | Shortcut::Fullscreen
                        | Shortcut::Theater
                        | Shortcut::Repeat
                )
            {
                continue;
            }
            if live
                && !matches!(
                    action,
                    Shortcut::Quality
                        | Shortcut::Danmaku
                        | Shortcut::Fullscreen
                        | Shortcut::Mute
                        | Shortcut::PreviousEpisode
                        | Shortcut::NextEpisode
                        | Shortcut::AudioOnly
                        | Shortcut::Stats
                )
            {
                continue;
            }
            if let Some((_, mut label, keys)) = keyboard::spec(action)
                && let Some(&key) = keys.last()
            {
                if live {
                    label = match action {
                        Shortcut::PreviousEpisode => "上一个直播间",
                        Shortcut::NextEpisode => "下一个直播间",
                        _ => label,
                    };
                }
                rows.push(cmd(label, alias, keywords, hint, Action::Shortcut(key)));
            }
        }
        if !live {
            rows.push(cmd(
                "保存视频截图",
                "screenshot capture",
                "截图 截屏",
                "s",
                Navigate("screenshot"),
            ));
        }
    }
    if playing {
        rows.extend([
            cmd("播放选项", "menu", "选项 菜单 设置", "x", Key("menu")),
            plain(if live { "下一个控件" } else { "快进" }, "forward", "→", Key("forward")),
            plain(if live { "上一个控件" } else { "快退" }, "rewind", "←", Key("rewind")),
            cmd("提高音量", "volume up", "音量 调大 增大 声音", "↑ / =", Key("volumeUp")),
            cmd("降低音量", "volume down", "音量 调小 减小 声音", "↓ / -", Key("volumeDown")),
        ]);
    }
    rows.push(cmd(
        "搜索视频或打开链接",
        "search bv",
        "搜索 打开 链接",
        "/",
        Action::Search(String::new()),
    ));
    let browsing = !playing && !matches!(playback, Playback::Gallery | Playback::Reading);
    if playback == Playback::Reading {
        rows.push(cmd("评论排序", "sort comments", "评论 排序", "o", Key("sort")));
        rows.push(cmd("更多操作", "menu", "菜单 更多", "x", Key("menu")));
    }
    if browsing {
        rows.extend([
            cmd(
                "完整搜索页",
                "search filters",
                "搜索 筛选",
                "Ctrl+F",
                Action::Shortcut("secondary-f"),
            ),
            plain("上一标签", "previous", "[ / gT", Navigate("previousTab")),
            plain("下一标签", "next", "] / gt", Navigate("nextTab")),
            plain("打开菜单", "menu", "x", Key("menu")),
            cmd(
                "切换导航侧栏",
                "rail sidebar",
                "侧栏 导航",
                "Ctrl+B",
                Action::Shortcut("secondary-b"),
            ),
        ]);
    }
    if playback != Playback::Gallery {
        rows.push(plain("刷新当前页", "refresh", "r", Navigate("refresh")));
    }
    for (tab, name) in HomeTab::ALL
        .into_iter()
        .zip(["home", "popular", "ranking", "weekly", "classics"])
    {
        rows.push(plain(tab.label(), name, "", Navigate(name)));
    }
    for (label, name, item) in [
        ("首页", "start", Primary::Home),
        ("动态", "social", Primary::Social),
        ("直播", "live", Primary::Live),
        ("番剧", "anime", Primary::Anime),
        ("影视", "film", Primary::Film),
        ("观看历史", "history", Primary::History),
        ("稍后再看", "later", Primary::WatchLater),
        ("收藏夹", "favorites", Primary::Favorites),
        ("下载管理", "downloads", Primary::Downloads),
        ("消息", "messages", Primary::Notifications),
        ("我的", "mine", Primary::Mine),
        ("账号与登录", "account", Primary::Account),
        ("设置", "settings", Primary::Settings),
    ] {
        let hint = rail
            .iter()
            .position(|label| label == item.label())
            .and_then(|n| ["1", "2", "3", "4", "5", "6", "7", "8", "9"].get(n).copied())
            .unwrap_or("");
        rows.push(plain(
            label,
            name,
            if playing || playback == Playback::Gallery {
                ""
            } else {
                hint
            },
            Navigate(name),
        ));
    }
    if playback != Playback::Gallery {
        rows.push(cmd(
            "查找设置",
            "set preferences",
            "设置 偏好",
            ":set …",
            Action::Settings(String::new()),
        ));
    }
    if browsing {
        rows.extend([
            plain("回到顶部", "first top", "gg", Navigate("first")),
            plain("跳到底部", "last bottom", "G", Navigate("last")),
        ]);
    }
    if playback != Playback::Gallery {
        rows.extend([
            plain("向左移动", "left", "h", Key("left")),
            plain("向下移动", "down", "j", Key("down")),
            plain("向上移动", "up", "k", Key("up")),
            plain("向右移动", "right", "l", Key("right")),
            plain("确认选中项", "confirm", "Enter", Key("ok")),
            plain(
                "下一控件",
                "next control",
                "Tab",
                Action::Press(KeyCode::Tab, KeyModifiers::NONE),
            ),
            plain(
                "上一控件",
                "previous control",
                "Shift+Tab",
                Action::Press(KeyCode::BackTab, KeyModifiers::SHIFT),
            ),
        ]);
    }
    rows.extend([
        plain("命令面板", "palette", "Ctrl+K / Ctrl+P", Key("palette")),
        plain("快捷键速查", "help", "?", Key("help")),
        plain(
            "向下翻页",
            "page down",
            "Ctrl+D",
            Action::Press(KeyCode::Char('d'), KeyModifiers::CONTROL),
        ),
        plain(
            "向上翻页",
            "page up",
            "Ctrl+U",
            Action::Press(KeyCode::Char('u'), KeyModifiers::CONTROL),
        ),
        plain("返回上一级", "back", "Esc / H", Navigate("back")),
        plain("前进", "forward", "L", Navigate("forward")),
        cmd("退出 GiliGili", "quit exit", "退出 关闭 离开", "q / Ctrl+C", Quit),
    ]);
    rows
}

fn suggestion(command: &Command) -> Option<&str> {
    match &command.3 {
        Action::Search(term) if command.2.is_empty() => Some(term),
        _ => None,
    }
}

fn category(command: &Command, playback: Playback) -> &'static str {
    if suggestion(command).is_some() {
        return command.0;
    }
    match command.3 {
        Action::Card(..) => "卡片",
        Action::Key(_) if playback == Playback::Preview => "速览",
        Action::Key(_) if playback == Playback::HistoryBatch => "历史",
        Action::Key("palette" | "help") => "应用",
        Action::Press(KeyCode::Char('S'), _) => "播放",
        Action::Press(..) if matches!(playback, Playback::File { .. }) => "播放",
        Action::Press(KeyCode::Char('d' | 'u'), KeyModifiers::CONTROL) => "页面",
        Action::Press(..) | Action::Key("left" | "right" | "down" | "up") => "导航",
        Action::Key("forward" | "rewind") if playback == Playback::Live => "导航",
        Action::Key("ok") if playback != Playback::Gallery => "导航",
        Action::Settings(_) => "设置",
        Action::Search(_)
        | Action::RemoveHistory(_)
        | Action::Find(_)
        | Action::Hit(_)
        | Action::RepeatFind(_)
        | Action::FullSearch(_)
        | Action::Shortcut("secondary-f")
        | Action::Navigate("locate") => "搜索",
        Action::Navigate("home" | "popular" | "ranking" | "weekly" | "classics") => "发现",
        Action::Navigate("history" | "later" | "favorites" | "downloads") => "媒体",
        Action::Navigate("mine" | "messages" | "account" | "settings") => "个人",
        Action::Navigate(
            "mini" | "miniCorner" | "miniLarger" | "miniSmaller" | "miniAuto" | "screenshot",
        )
        | Action::Seek { .. }
        | Action::Volume(_)
        | Action::Speed(_) => "播放",
        Action::Navigate("refresh" | "first" | "last" | "previousTab" | "nextTab") => "页面",
        Action::Navigate(_) | Action::Shortcut("secondary-b") => "导航",
        Action::Key(_) if playback == Playback::Gallery => "图片",
        Action::Key("sort") => "页面",
        Action::Key("menu") if !matches!(playback, Playback::Video | Playback::Live) => "页面",
        Action::Shortcut(_)
            if matches!(command.1, "like" | "coin" | "favorite" | "follow" | "send" | "copy link") =>
        {
            "互动"
        }
        Action::Key(_) | Action::Shortcut(_) => "播放",
        Action::Dismiss | Action::Quit => "应用",
    }
}

fn score(text: &str, query: &str) -> Option<usize> {
    let mut chars = text.chars().map(|c| c.to_ascii_lowercase());
    let mut penalty = 0;
    for ch in query.chars().filter(|ch| !ch.is_whitespace()) {
        penalty += chars.position(|c| c == ch.to_ascii_lowercase())?;
    }
    Some(penalty)
}

fn match_rank(row: &Command, query: &str, hint: &str, playback: Playback) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    if row.1.eq_ignore_ascii_case(query)
        || row.0 == query
        || (!hint.is_empty() && hint.eq_ignore_ascii_case(query))
    {
        return Some(0);
    }
    let fields = [row.0, row.1, row.4, hint, category(row, playback)];
    let mut total = 0usize;
    for token in query.split_whitespace() {
        let best = fields.iter().filter_map(|field| score(field, token)).min()?;
        total = total.saturating_add(best);
    }
    Some(total + 1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Commands,
    Search,
    Find,
    Help,
}

#[derive(Default)]
pub(crate) struct Line {
    pub text: String,
    cursor: usize,
    start: usize,
}

impl Line {
    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.cursor, |g| self.cursor + g.len())
    }

    fn edit(&mut self, range: std::ops::Range<usize>, value: &str) {
        if self.text.len() - range.len() + value.len() > 16384 {
            return;
        }
        let next = range.start + value.len();
        self.text.replace_range(range.clone(), value);
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|&i| i >= next)
            .unwrap_or(self.text.len());
        self.start = self.start.min(range.start).min(self.cursor);
    }

    pub fn insert(&mut self, value: &str) {
        self.edit(self.cursor..self.cursor, value);
    }

    pub fn click(&mut self, mut cells: usize) {
        self.cursor = self.start;
        for g in self.text[self.start..].graphemes(true) {
            let Some(rest) = cells.checked_sub(find::grapheme_width(g)) else {
                break;
            };
            cells = rest;
            self.cursor += g.len();
        }
    }

    pub fn visible(&mut self, inner: usize) -> (&str, usize) {
        if inner == 0 {
            self.start = self.cursor;
            return ("", 0);
        }
        if self.cursor < self.start || !self.text.is_char_boundary(self.start) {
            self.start = self.cursor;
        }
        let mut cells = find::display_width(&self.text[self.start..self.cursor]);
        if cells >= inner {
            cells = 0;
            self.start = self.cursor;
            for (i, g) in self.text[..self.cursor].grapheme_indices(true).rev() {
                let w = find::grapheme_width(g);
                if cells + w >= inner {
                    break;
                }
                self.start = i;
                cells += w;
            }
        } else if self.start > 0 {
            let mut shown = find::display_width(&self.text[self.start..]);
            for (i, g) in self.text[..self.start].grapheme_indices(true).rev() {
                let w = find::grapheme_width(g);
                if shown + w >= inner || cells + w >= inner {
                    break;
                }
                self.start = i;
                shown += w;
                cells += w;
            }
        }
        (&self.text[self.start..], cells)
    }

    pub fn key(&mut self, code: KeyCode, ctrl: bool, modifiers: KeyModifiers) -> bool {
        use KeyCode::*;
        match (code, ctrl) {
            (Char('u'), true) => self.edit(0..self.cursor, ""),
            (Left, _) | (Char('b'), true) => self.cursor = self.previous(),
            (Right, _) | (Char('f'), true) => self.cursor = self.next(),
            (Home, _) | (Char('a'), true) => self.cursor = 0,
            (End, _) | (Char('e'), true) => self.cursor = self.text.len(),
            (Backspace, _) => self.edit(self.previous()..self.cursor, ""),
            (Delete, _) => self.edit(self.cursor..self.next(), ""),
            (Char('w'), true) => {
                let start = self.text[..self.cursor]
                    .trim_end()
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + self.text[i..].chars().next().map_or(0, char::len_utf8));
                self.edit(start..self.cursor, "");
            }
            (Char(c), false)
                if !c.is_control() && !modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER) =>
            {
                self.insert(c.encode_utf8(&mut [0; 4]))
            }
            _ => return false,
        }
        true
    }
}

pub(crate) fn resize_notice(area: Rect, buffer: &mut Buffer, colors: theme::Palette) {
    let area = if area.is_empty() { buffer.area } else { area };
    if area.is_empty() {
        return;
    }
    let style = Style::new()
        .fg(Color::from_u32(colors.base.ink))
        .bg(Color::from_u32(colors.base.popover));
    let row = area.y + area.height / 2;
    for x in area.x..area.right() {
        buffer[(x, row)].reset();
        buffer[(x, row)].set_style(style);
    }
    let message = ["请放大窗口   Esc 取消", "请放大窗口", "放大窗口", "Esc", "↔"]
        .into_iter()
        .find(|text| text.width() <= usize::from(area.width))
        .unwrap_or("!");
    let x = area.x + (area.width - message.width() as u16) / 2;
    buffer.set_string(x, row, message, style);
}

pub struct Palette {
    commands: Vec<Command>,
    results: Vec<Command>,
    error: Option<&'static str>,
    line: Line,
    selected: usize,
    offset: usize,
    bounds: Rect,
    too_small: bool,
    select_all: bool,
    selection_active: bool,
    footer: Vec<(std::ops::Range<u16>, KeyCode, KeyModifiers)>,
    mode: Mode,
    find: Find,
    categories: search::Categories,
    playing: Playback,
}

pub struct CommandContext<'a> {
    pub playing: Playback,
    pub help: bool,
    pub rail: &'a [String],
    pub reading: bool,
    pub storyboard: bool,
    pub card: Option<&'a Card>,
    pub find: bool,
    pub finding: bool,
}

impl Palette {
    #[cfg(test)]
    pub fn new(playing: Playback, search: bool) -> Self {
        Self::open(playing, if search { Mode::Search } else { Mode::Commands }, &[])
    }

    pub fn search(playing: Playback, query: &str) -> Self {
        let mut panel = Self::open_unfiltered(playing, Mode::Search, &[]);
        panel.paste(query);
        panel.select_all = !panel.line.text.is_empty();
        panel
    }

    pub fn needs_layout(&self) -> bool {
        self.bounds.is_empty()
    }

    pub fn footer(&self) -> (&'static str, &'static [&'static str]) {
        match self.mode {
            Mode::Find => (" f 查找 ", &["空格组合关键词", "定位后用 n / N 切换匹配"]),
            Mode::Search => (" / 搜索 ", &["Ctrl+←/→ 分类", "↑ ↓ 选择", "Tab 补全", "Ctrl+N 下一条"]),
            Mode::Commands => {
                (" : 命令 ", &["直接输入筛选", "↑↓ / Ctrl+N/P 选择", "Ctrl+D / Ctrl+U 翻页"])
            }
            Mode::Help => (
                " ? 速查 ",
                &["输入按键或功能名", "↑↓ / Ctrl+N/P 选择", "Ctrl+D / Ctrl+U 翻页"],
            ),
        }
    }

    pub fn hover_state(&self) -> (usize, bool, Option<usize>) {
        (self.selected, self.selection_active, self.categories.hover())
    }

    pub fn hint_term(&self) -> Option<&str> {
        (self.mode == Mode::Search).then(|| self.line.text.trim())
    }

    pub fn set_hints(&mut self, hints: Hints) {
        let Some(query) = self.hint_term() else {
            return;
        };
        let empty = query.is_empty();
        let term = query.to_lowercase();
        self.categories.error = hints
            .error
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control));
        let selected = self
            .results
            .get(self.selected)
            .filter(|_| self.selection_active)
            .and_then(suggestion)
            .map(str::to_lowercase);
        self.results.truncate(usize::from(!empty));
        let mut seen = std::collections::HashSet::from([term]);
        let directory = if empty {
            ("热搜", hints.hot)
        } else {
            ("联想", hints.suggestions)
        };
        for (group, items) in [("历史", hints.history), directory] {
            for value in items {
                let text = value.trim();
                if text.is_empty() || text.len() > 16384 || text.chars().any(char::is_control) {
                    continue;
                }
                if !seen.insert(text.to_lowercase()) {
                    continue;
                }
                self.results.push(plain(group, "", "", Action::Search(text.to_owned())));
            }
        }
        self.selected = selected
            .and_then(|key| {
                self.results
                    .iter()
                    .position(|row| suggestion(row).is_some_and(|text| text.to_lowercase() == key))
            })
            .unwrap_or_else(|| {
                self.selection_active = !empty;
                0
            });
    }

    pub fn commands(playing: Playback, help: bool, rail: &[String]) -> Self {
        Self::open(playing, if help { Mode::Help } else { Mode::Commands }, rail)
    }

    pub fn commands_for(ctx: CommandContext<'_>) -> Self {
        let mut panel = Self::open_unfiltered(
            ctx.playing,
            if ctx.help { Mode::Help } else { Mode::Commands },
            ctx.rail,
        );
        panel.apply_reading(ctx.reading);
        panel.apply_storyboard(ctx.storyboard);
        panel.apply_card(ctx.card);
        panel.apply_find(ctx.find, ctx.finding);
        panel.filter();
        panel
    }

    fn apply_reading(&mut self, reading: bool) -> bool {
        if reading && matches!(self.playing, Playback::Mini | Playback::MiniLive) {
            let index = self
                .commands
                .iter()
                .position(|item| item.3 == Action::Key("menu"))
                .unwrap_or(self.commands.len());
            self.commands
                .insert(index, cmd("评论排序", "sort comments", "评论 排序", "o", Action::Key("sort")));
            return true;
        }
        false
    }

    fn apply_storyboard(&mut self, enabled: bool) -> bool {
        if !enabled && self.playing == Playback::Video {
            self.commands.retain(|row| row.3 != STORYBOARD);
            return true;
        }
        false
    }

    fn apply_card(&mut self, card: Option<&Card>) -> bool {
        if let Some(card) = card {
            let index = self
                .commands
                .iter()
                .position(|item| item.3 == Action::Key("menu"))
                .map_or(self.commands.len(), |i| i + 1);
            self.commands.splice(index..index, card.entries());
            return true;
        }
        false
    }

    #[cfg(test)]
    pub fn with_reading(mut self, reading: bool) -> Self {
        if self.apply_reading(reading) {
            self.filter();
        }
        self
    }

    #[cfg(test)]
    pub fn with_storyboard(mut self, enabled: bool) -> Self {
        if self.apply_storyboard(enabled) {
            self.filter();
        }
        self
    }

    #[cfg(test)]
    pub fn with_card(mut self, card: Option<&Card>) -> Self {
        if self.apply_card(card) {
            self.filter();
        }
        self
    }

    fn open_unfiltered(playing: Playback, mode: Mode, rail: &[String]) -> Self {
        let commands = if matches!(mode, Mode::Search | Mode::Find) {
            Vec::new()
        } else {
            commands(playing, rail)
        };
        Self {
            results: Vec::new(),
            error: None,
            commands,
            line: Line::default(),
            selected: 0,
            offset: 0,
            bounds: Rect::default(),
            too_small: false,
            select_all: false,
            selection_active: mode != Mode::Search,
            footer: Vec::new(),
            mode,
            find: Find::default(),
            categories: search::Categories::default(),
            playing,
        }
    }

    fn open(playing: Playback, mode: Mode, rail: &[String]) -> Self {
        let mut panel = Self::open_unfiltered(playing, mode, rail);
        panel.filter();
        panel
    }

    fn paste(&mut self, value: &str) {
        let text: String = value
            .trim_matches(char::is_control)
            .chars()
            .take(4096)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if text.is_empty() {
            return;
        }
        if std::mem::take(&mut self.select_all) {
            self.line = Line::default();
        }
        self.line.insert(&text);
        self.filter();
    }

    fn edit_key(&mut self, code: KeyCode, ctrl: bool, modifiers: KeyModifiers) -> bool {
        if self.select_all {
            match (code, ctrl) {
                (KeyCode::Backspace | KeyCode::Delete, _) | (KeyCode::Char('u' | 'w'), true) => {
                    self.line = Line::default();
                    self.select_all = false;
                    return true;
                }
                (KeyCode::Char(_), false) => {
                    let mut replacement = Line::default();
                    if !replacement.key(code, ctrl, modifiers) {
                        return false;
                    }
                    self.line = replacement;
                    self.select_all = false;
                    return true;
                }
                _ => {}
            }
        }
        let handled = self.line.key(code, ctrl, modifiers);
        if handled {
            self.select_all = false;
        }
        handled
    }

    fn filter(&mut self) {
        let query = self.line.text.trim();
        let query = if self.mode == Mode::Commands {
            query.strip_prefix([':', '：']).unwrap_or(query).trim_start()
        } else {
            query
        };
        if self.mode == Mode::Find {
            if self.find.query != query {
                self.find = Find { query: query.to_owned(), ..Find::default() };
                self.selected = 0;
                self.offset = 0;
                self.results.clear();
                self.error = None;
            }
            return;
        }
        if self.mode == Mode::Search {
            let current = self.results.first().and_then(|row| match &row.3 {
                Action::Search(term) if suggestion(row).is_none() => Some(term.as_str()),
                _ => None,
            });
            if current.unwrap_or_default() == query {
                return;
            }
            self.categories.error = None;
            self.selection_active = !query.is_empty();
        }
        self.selected = 0;
        self.offset = 0;
        self.results.clear();
        self.error = None;
        if self.mode == Mode::Commands {
            let (verb, value) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
            if (query.eq_ignore_ascii_case("storyboard") || query == "分镜预览")
                && !self.commands.iter().any(|row| row.3 == STORYBOARD)
            {
                self.error = Some("请在点播视频的普通模式下使用分镜预览");
                return;
            }
            if verb.eq_ignore_ascii_case("set")
                || !value.is_empty() && (verb.eq_ignore_ascii_case("settings") || verb == "设置")
            {
                if !self.commands.iter().any(|row| matches!(row.3, Action::Settings(_))) {
                    self.error = Some("请返回浏览或播放页查找设置");
                } else if value.trim().chars().count() > 64 {
                    self.error = Some("搜索设置最多输入 64 个字符");
                } else {
                    self.results.push(plain(
                        "查找设置",
                        "",
                        "Enter",
                        Action::Settings(value.trim().to_owned()),
                    ));
                }
                return;
            }
            if let Some((verb, arg)) = query.split_once(char::is_whitespace)
                && (verb.eq_ignore_ascii_case("find") || verb == "查找")
            {
                if self.commands.iter().any(|row| matches!(row.3, Action::Find(_))) {
                    self.results.push(plain(
                        "在当前列表中查找",
                        "",
                        "Enter",
                        Action::Find(arg.trim().to_owned()),
                    ));
                } else {
                    self.error = Some("当前页面没有可查找的列表");
                }
                return;
            }
            match playback_command(self.playing, query) {
                Ok(Some(action)) => {
                    self.results.push(plain("", "", "Enter", action));
                    return;
                }
                Err(message) => {
                    self.error = Some(message);
                    return;
                }
                Ok(None) => {}
            }
            if matches!(query.to_ascii_lowercase().as_str(), "q" | "q!" | "quit" | "exit")
                || query == "退出"
            {
                self.results.push(plain("退出 GiliGili", "", "Enter", Action::Quit));
                return;
            }
            if self.playing.can_search()
                && let Some((verb, arg)) = query.split_once(char::is_whitespace)
                && matches!(verb, "open" | "search" | "打开" | "搜索")
            {
                self.results.push(plain(
                    "搜索或打开链接",
                    "",
                    "Enter",
                    Action::Search(arg.trim().to_owned()),
                ));
                return;
            }
        }
        let link = !query.is_empty() && LinkTarget::parse(query).is_some();
        if self.mode != Mode::Search && !link {
            let mut matches: Vec<_> = self
                .commands
                .iter()
                .filter_map(|row| {
                    if (self.mode == Mode::Help && (row.2.is_empty() || row.3 == Action::Key("help")))
                        || (self.mode != Mode::Help && row.3 == Action::Key("palette"))
                    {
                        return None;
                    }
                    if self.mode != Mode::Help && !query.is_empty() && matches!(row.3, Action::Search(_))
                    {
                        return None;
                    }
                    let hint = if self.mode == Mode::Help { row.2 } else { "" };
                    let rank = if self.mode == Mode::Help && query.is_empty() {
                        match row.3 {
                            Action::Key("left" | "right" | "down" | "up" | "ok")
                                if self.playing == Playback::Idle =>
                            {
                                0
                            }
                            Action::Search(_) | Action::Card(..) | Action::Key("menu")
                                if self.playing == Playback::Idle =>
                            {
                                1
                            }
                            Action::Key("palette") | Action::Press(KeyCode::Tab, _) => 2,
                            _ => 3,
                        }
                    } else {
                        match_rank(row, query, hint, self.playing)?
                    };
                    if !query.is_empty() && matches!(row.3, Action::Quit) && self.mode != Mode::Help {
                        return None;
                    }
                    Some((rank, row))
                })
                .collect();
            matches.sort_by_key(|(rank, _)| *rank);
            self.results.extend(matches.into_iter().map(|(_, row)| row.clone()));
        }
        if !self.playing.can_search() {
            if self.mode == Mode::Commands && self.results.is_empty() {
                self.error = Some(if matches!(self.playing, Playback::File { .. }) {
                    "没有匹配的本地播放命令"
                } else {
                    "当前页面没有匹配的命令"
                });
            }
            return;
        }
        if !query.is_empty() && self.mode != Mode::Help {
            let label = if link {
                "打开哔哩哔哩链接"
            } else {
                "搜索哔哩哔哩"
            };
            self.results
                .push(plain(label, "", "Enter", Action::Search(query.to_owned())));
        }
    }

    pub fn reject(&mut self, message: &'static str) {
        self.results.clear();
        self.error = Some(message);
    }

    fn submit(&mut self, index: usize) -> Option<Action> {
        let action = &self.results.get(index)?.3;
        if matches!(action, Action::Key("palette" | "help")) {
            self.mode = if *action == Action::Key("help") {
                Mode::Help
            } else {
                Mode::Commands
            };
            self.line = Line::default();
            self.filter();
            return None;
        }
        Some(action.clone())
    }

    fn complete(&mut self) {
        let Some(text) = self
            .results
            .get(self.selected)
            .and_then(suggestion)
            .or_else(|| self.results.iter().find_map(suggestion))
        else {
            return;
        };
        self.line = Line::default();
        self.line.insert(text);
        self.select_all = false;
        self.filter();
    }

    fn step(&mut self, delta: isize) {
        if !self.results.is_empty() && !self.selection_active {
            self.selection_active = true;
            self.selected = if delta < 0 { self.results.len() - 1 } else { 0 };
        } else if !self.results.is_empty() {
            self.selected =
                (self.selected as isize + delta).rem_euclid(self.results.len() as isize) as usize;
        }
    }

    fn page(&mut self, delta: isize) {
        if self.results.is_empty() {
            return;
        }
        let last = self.results.len() - 1;
        if !self.selection_active {
            self.selection_active = true;
            self.selected = if delta < 0 { last } else { 0 };
        } else if delta < 0 {
            self.selected = self.selected.saturating_sub(delta.unsigned_abs());
        } else {
            self.selected = (self.selected + delta as usize).min(last);
        }
    }

    pub fn handle_wheel(&mut self, column: u16, row: u16, delta: i16) {
        if self.too_small || delta == 0 {
            return;
        }
        let area = self.bounds;
        if self.categories.wheel(area, column, row, delta) {
            return;
        }
        if area.contains((column, row).into()) {
            self.step(isize::from(delta));
        }
    }

    pub fn handle(&mut self, event: Event) -> Option<Action> {
        use KeyCode::*;
        if let Event::Key(k) = event
            && k.kind != KeyEventKind::Release
        {
            match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
                (Esc, _) | (Char('['), true) => return Some(Action::Dismiss),
                (Char('c'), true) => return Some(Action::Quit),
                _ => {}
            }
        }
        if self.too_small {
            return None;
        }
        match event {
            Event::Paste(value) => self.paste(&value),
            Event::Mouse(m) => {
                let area = self.bounds;
                if self.categories.pointer(area, m) {
                    return None;
                }
                let start = self.first_result();
                if !area.contains((m.column, m.row).into()) {
                    return matches!(m.kind, MouseEventKind::Down(MouseButton::Left))
                        .then_some(Action::Dismiss);
                }
                match m.kind {
                    MouseEventKind::ScrollDown => self.step(1),
                    MouseEventKind::ScrollUp => self.step(-1),
                    MouseEventKind::Moved if m.row >= area.y + start && m.row < area.bottom() - 1 => {
                        let index = self.offset + usize::from(m.row - area.y - start);
                        if index < self.results.len() {
                            self.selection_active = true;
                            self.selected = index;
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        let row = m.row - area.y;
                        if row == area.height - 1
                            && let Some(&(_, key, modifiers)) =
                                self.footer.iter().find(|(columns, _, _)| columns.contains(&m.column))
                        {
                            return self
                                .handle(Event::Key(crossterm::event::KeyEvent::new(key, modifiers)));
                        }
                        if row == 0 && m.column >= area.right().saturating_sub(4) {
                            return Some(Action::Dismiss);
                        }
                        if row == 1 {
                            self.select_all = false;
                            self.line.click(usize::from(m.column.saturating_sub(area.x + 3)));
                        } else if row >= start && row + 1 < area.height {
                            if self.mode == Mode::Search && self.results.is_empty() {
                                return Some(Action::FullSearch(self.line.text.clone()));
                            }
                            let index = self.offset + usize::from(row - start);
                            if area.width >= 20
                                && m.column >= area.right() - 4
                                && let Some(term) = self.history_at(index)
                            {
                                return Some(Action::RemoveHistory(term.to_owned()));
                            }
                            return self.submit(index);
                        }
                    }
                    _ => {}
                }
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                let page = self.bounds.height.saturating_sub(self.first_result() + 1) as isize;
                match (k.code, ctrl) {
                    (Char('f'), true) if self.mode == Mode::Search => {
                        return Some(Action::FullSearch(self.line.text.clone()));
                    }
                    (Left | Right, true) if self.mode == Mode::Search => {
                        self.categories.step(if k.code == Left { -1 } else { 1 });
                    }
                    (Delete, _)
                        if self.mode == Mode::Search && k.modifiers.contains(KeyModifiers::SHIFT) =>
                    {
                        return self.history_entry().map(|term| Action::RemoveHistory(term.to_owned()));
                    }
                    (Tab, _) if self.mode == Mode::Search => self.complete(),
                    (Enter, _) if self.mode == Mode::Find && self.find.total.is_none() => {
                        self.find.submit = true;
                    }
                    (Enter, _) if self.selection_active => return self.submit(self.selected),
                    (Up | BackTab, _) | (Char('p' | 'k'), true) => self.step(-1),
                    (Down | Tab, _) | (Char('n' | 'j'), true) => self.step(1),
                    (PageDown, _) | (Char('d'), true) => self.page(page),
                    (PageUp, _) | (Char('u'), true) if k.code == PageUp || self.line.text.is_empty() => {
                        self.page(-page)
                    }
                    _ if self.edit_key(k.code, ctrl, k.modifiers) => {
                        self.filter();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        None
    }

    pub fn draw(
        &mut self,
        area: Rect,
        buffer: &mut Buffer,
        colors: theme::Palette,
    ) -> Option<(u16, u16)> {
        self.footer.clear();
        self.categories.reset();
        let area = area.intersection(buffer.area);
        let width = area.width.saturating_sub(4).min(64);
        let border = u16::from(area.height >= 7);
        let max_rows = match self.playing {
            Playback::Video | Playback::Live | Playback::File { .. } => (area.height / 2).clamp(5, 15),
            _ => 15,
        };
        let limit = (area.height - border * 2).min(max_rows);
        let tabs = self.categories.visible(width, limit);
        let height = limit.min(3 + u16::from(tabs) + self.results.len().clamp(1, 12) as u16);
        self.too_small = width < 8 || height < 4;
        if self.too_small {
            self.bounds = Rect::default();
            resize_notice(area, buffer, colors);
            return None;
        }
        let x = area.x + (area.width - width) / 2;
        let y = area.y + border + (area.height - limit - border * 2) / 4;
        let panel = Rect::new(x, y, width, height);
        self.bounds = panel;
        let base = colors.base;
        let rgb = Color::from_u32;
        let style = Style::new().fg(rgb(base.ink)).bg(rgb(base.popover));
        let muted = style.fg(rgb(base.muted));
        let accent = style.fg(rgb(colors.accent_ink)).add_modifier(Modifier::BOLD);
        let input = style.bg(rgb(base.chrome));
        let edge = style.fg(rgb(theme::shade(base.border, base.muted, 35)));
        for row in y - border..panel.bottom() + border {
            if buffer[(x - border - 1, row)].symbol().width() > 1 {
                buffer[(x - border - 1, row)].set_char(' ');
            }
            for col in x - border..panel.right() + border {
                let cell = &mut buffer[(col, row)];
                cell.reset();
                if row < y || row >= panel.bottom() {
                    let (left, right) = if row < y { ('╭', '╮') } else { ('╰', '╯') };
                    let glyph = if col < x {
                        left
                    } else if col >= panel.right() {
                        right
                    } else {
                        '─'
                    };
                    cell.set_char(glyph).set_style(edge);
                } else if col < x || col >= panel.right() {
                    cell.set_char('│').set_style(edge);
                } else {
                    cell.set_style(if row == y + 1 { input } else { style });
                }
            }
        }
        let inner = usize::from(width - 4);
        let title = match self.mode {
            Mode::Search => "快速搜索",
            Mode::Find => "页内查找",
            Mode::Commands => "命令面板",
            Mode::Help => "快捷键速查",
        };
        let context = match self.mode {
            Mode::Search if self.categories.error.is_some() => "历史异常",
            Mode::Search if self.select_all => "已全选",
            Mode::Search => "",
            Mode::Find => "已加载",
            _ => match self.playing {
                Playback::Idle => "浏览",
                Playback::Gallery => "图片",
                Playback::Reading => "阅读",
                Playback::Preview => "速览",
                Playback::HistoryBatch => "管理历史",
                Playback::File { .. } => "本地视频",
                Playback::Video => "视频",
                Playback::Live => "直播",
                Playback::Mini | Playback::MiniLive => "小窗",
            },
        };
        let (mut end, _) = buffer.set_stringn(x + 1, y, title, usize::from(width - 5), accent);
        if width >= 35 && !context.is_empty() {
            buffer.set_string(end + 1, y, "·", muted);
            (end, _) = buffer.set_stringn(
                end + 3,
                y,
                context,
                usize::from(panel.right().saturating_sub(end + 7)),
                muted,
            );
        }
        if width >= 35 && !self.results.is_empty() && (self.results.len() > 1 || self.mode == Mode::Find)
        {
            let count = if let Some(total) = self.find.total.filter(|n| *n > self.results.len()) {
                format!("前 {} / {total}", self.results.len())
            } else if self.selection_active {
                format!("{} / {}", self.selected + 1, self.results.len())
            } else {
                format!("{} 项", self.results.len())
            };
            let count_x = panel.right().saturating_sub(6 + count.width() as u16);
            if count_x >= end + 2 {
                buffer.set_string(count_x, y, count, muted);
            }
        }
        buffer.set_string(panel.right() - 3, y, "×", muted);
        buffer.set_string(
            x + 1,
            y + 1,
            match self.mode {
                Mode::Search => "/",
                Mode::Find => "f",
                _ => ":",
            },
            input.fg(rgb(colors.accent_ink)).add_modifier(Modifier::BOLD),
        );
        let (visible_text, cells) = self.line.visible(inner);
        if visible_text.is_empty() {
            let hint = match self.mode {
                Mode::Search => " 输入关键词、BV 号或视频链接",
                Mode::Help => " 按功能或快捷键筛选",
                Mode::Find => " 输入标题、作者或序号",
                Mode::Commands => match self.playing {
                    Playback::Video | Playback::Mini | Playback::File { .. } => match inner {
                        0..25 => " 14:45   +30",
                        25..37 => " 14:45   +30   speed 1.25",
                        37..51 => " 14:45   +30   speed 1.25   volume 35",
                        _ => " 14:45   +30   speed 1.25   volume 35   或输入命令",
                    },
                    Playback::Live | Playback::MiniLive => " volume 35 调整音量，或输入命令",
                    _ => " 输入命令、关键词或链接",
                },
            };
            buffer.set_stringn(x + 3, y + 1, hint, inner, input.fg(rgb(base.muted)));
        } else {
            let text = if self.select_all {
                input.bg(rgb(colors.accent.fill)).fg(rgb(colors.on_accent))
            } else {
                input
            };
            buffer.set_stringn(x + 3, y + 1, visible_text, inner, text);
        }
        if tabs {
            self.categories.paint(panel, buffer, colors);
        }
        let start = self.first_result();
        let visible = usize::from(height - start - 1);
        self.offset = self
            .offset
            .min(self.results.len().saturating_sub(visible))
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(visible));
        for (i, command) in self.results.iter().skip(self.offset).take(visible).enumerate() {
            let row = Rect::new(x, y + start + i as u16, width, 1);
            draw_command(
                buffer,
                row,
                colors,
                self.playing,
                command,
                self.selection_active && self.offset + i == self.selected,
                if self.mode == Mode::Search {
                    self.line.text.trim()
                } else {
                    &self.find.query
                },
            );
        }
        if let Some(message) = self.error {
            buffer.set_stringn(
                x + 1,
                y + 2,
                message,
                usize::from(width - 2),
                style.fg(rgb(colors.status.warning.ink)),
            );
        }
        if self.find.total == Some(0) {
            buffer.set_stringn(x + 1, y + 2, "已加载内容中没有匹配项", inner, muted);
        }
        if self.mode == Mode::Help && self.results.is_empty() && visible > 0 {
            buffer.set_stringn(x + 1, y + 2, "没有匹配的快捷键", inner, muted);
        }
        if self.mode == Mode::Search && self.results.is_empty() {
            draw_command(
                buffer,
                Rect::new(x, y + start, width, 1),
                colors,
                self.playing,
                &plain("打开完整搜索页", "", "Ctrl+F", Action::Shortcut("secondary-f")),
                false,
                "",
            );
        }
        self.draw_footer(buffer, colors);
        Some((x + 3 + cells as u16, y + 1))
    }

    fn draw_footer(&mut self, buffer: &mut Buffer, colors: theme::Palette) {
        use KeyCode::*;
        let area = self.bounds;
        let y = area.bottom() - 1;
        let base = colors.base;
        let style = Style::new()
            .fg(Color::from_u32(base.muted))
            .bg(Color::from_u32(theme::shade(base.popover, base.chrome, 65)));
        for col in area.x..area.right() {
            buffer[(col, y)].set_style(style);
        }
        let mut col = area.x + 1;
        if let Some(message) = &self.categories.error {
            buffer.set_stringn(
                col,
                y,
                message,
                usize::from(area.width - 2),
                style.fg(Color::from_u32(colors.status.warning.ink)),
            );
            return;
        }
        let history = self.history_entry().is_some();
        let mut hint = |key: &str, label: &str, code: KeyCode, modifiers| {
            let width = key.width() + label.width() + 1;
            if usize::from(area.right().saturating_sub(col)) <= width {
                return;
            }
            let ink = style.fg(Color::from_u32(base.ink));
            let (next, _) = buffer.set_stringn(col, y, key, key.width(), ink);
            let (end, _) = buffer.set_stringn(next + 1, y, label, label.width(), style);
            self.footer.push((col..end, code, modifiers));
            col = end.saturating_add(3);
        };
        let plain = KeyModifiers::NONE;
        if !self.results.is_empty() && self.mode != Mode::Search {
            hint(
                "Enter",
                if self.mode == Mode::Find {
                    "定位"
                } else {
                    "执行"
                },
                Enter,
                plain,
            );
        }
        if self.error.is_some() {
            hint("Ctrl+U", "清至行首", Char('u'), KeyModifiers::CONTROL);
        } else if self.mode == Mode::Search {
            if history {
                hint("Shift+Del", "移除", Delete, KeyModifiers::SHIFT);
            }
            if self.results.iter().any(|row| suggestion(row).is_some()) {
                hint("Tab", "补全", Tab, plain);
            }
            if !self.results.is_empty() {
                hint("Ctrl+F", "完整搜索", Char('f'), KeyModifiers::CONTROL);
            }
            if !history && !self.line.text.is_empty() && area.width >= 60 {
                hint("Ctrl+U", "清至行首", Char('u'), KeyModifiers::CONTROL);
            }
        } else if area.width >= 36 {
            hint("↑", "上移", Up, plain);
            hint("↓", "下移", Down, plain);
        }
        hint("Esc", "关闭", Esc, plain);
    }
}

fn draw_command(
    buffer: &mut Buffer,
    row: Rect,
    colors: theme::Palette,
    playing: Playback,
    command: &Command,
    selected: bool,
    query: &str,
) {
    let (label, alias, key) = (command.0, command.1, command.2);
    let term = suggestion(command);
    let preview = playback_preview(&command.3);
    let label = match &command.3 {
        Action::Search(text)
            if term.is_none() && !query.is_empty() && LinkTarget::parse(text).is_none() =>
        {
            text
        }
        _ => preview.as_deref().or(term).unwrap_or(label),
    };
    let base = colors.base;
    let rgb = Color::from_u32;
    let normal = Style::new().fg(rgb(base.ink)).bg(rgb(base.popover));
    let style = if selected {
        let style = normal.bg(rgb(colors.accent.selection));
        for x in row.x..row.right() {
            buffer[(x, row.y)].set_style(style);
        }
        buffer.set_string(
            row.x,
            row.y,
            "▸",
            style.fg(rgb(colors.accent_ink)).add_modifier(Modifier::BOLD),
        );
        style
    } else {
        normal
    };
    let mut start = row.x + 1;
    let mut end = row.right() - 1;
    let secondary = style.fg(rgb(if selected { colors.accent_ink } else { base.muted }));
    if let Action::Hit(hit) = &command.3 {
        let title = if selected {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        };
        hit.draw(buffer, row, title, secondary, query, rgb(colors.accent_ink));
        return;
    }
    if row.width >= 34 || (term.is_some() && row.width >= 16) {
        buffer.set_string(start + 1, row.y, category(command, playing), secondary);
        start += 7;
    }
    if command.0 == "历史" && row.width >= 20 {
        buffer.set_string(end - 3, row.y, " × ", secondary);
        end -= 4;
    }
    let hint = if !query.is_empty() && matches!(command.3, Action::Search(_)) && !selected {
        ""
    } else if term.is_some() && selected {
        "Enter"
    } else if key.is_empty() {
        alias
    } else {
        key
    };
    let width = find::display_width(hint) as u16;
    if !hint.is_empty() && end - start >= width + 9 {
        if key.is_empty() && term.is_none() {
            buffer.set_string(end - width - 1, row.y, ":", secondary);
            buffer.set_string(end - width, row.y, hint, secondary);
            end -= width + 2;
        } else {
            let cap = if selected {
                secondary
            } else {
                normal.bg(rgb(base.chrome))
            };
            end -= width + 2;
            buffer.set_string(end, row.y, " ", cap);
            buffer.set_string(end + 1, row.y, hint, cap);
            buffer.set_string(end + 1 + width, row.y, " ", cap);
            end -= 1;
        }
    }
    let line = if selected {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    };
    let width = usize::from(end - start);
    if let Some(term) = term {
        let text = find::elide(term, width);
        buffer.set_stringn(start, row.y, &text, width, line);
        let span = Rect::new(start, row.y, width.min(usize::from(u16::MAX)) as u16, 1).intersection(row);
        highlight(buffer, span, start, &text, query, line.fg(rgb(colors.accent_ink)));
    } else {
        let text = find::elide(label, width);
        buffer.set_stringn(start, row.y, &text, width, line);
    }
}

fn find_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    let first = n[0].to_ascii_lowercase();
    let mut i = 0;
    let limit = h.len() - n.len();
    while i <= limit {
        if h[i].to_ascii_lowercase() == first
            && h[i..i + n.len()].eq_ignore_ascii_case(n)
            && haystack.is_char_boundary(i)
            && haystack.is_char_boundary(i + n.len())
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn highlight(buf: &mut Buffer, row: Rect, x: u16, text: &str, query: &str, ink: Style) {
    if query.is_empty() || text.is_empty() {
        return;
    }
    let style = ink.add_modifier(Modifier::BOLD);
    for word in query.split_whitespace() {
        if word.len() > text.len() {
            continue;
        }
        let mut offset = 0;
        let mut col = x;
        let mut word_width = None;
        while let Some(rel) = find_ignore_ascii_case(&text[offset..], word) {
            let start = offset + rel;
            let end = start + word.len();
            col = col.saturating_add(find::display_width(&text[offset..start]) as u16);
            let w = *word_width.get_or_insert_with(|| find::display_width(&text[start..end]) as u16);
            let span = Rect::new(col, row.y, w, 1).intersection(row);
            if !span.is_empty() {
                buf.set_style(span, style);
            }
            col = col.saturating_add(w);
            offset = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, MouseEvent};

    fn colors() -> theme::Palette {
        theme::Palette::new(Default::default(), Default::default(), Default::default(), true)
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE })
    }

    fn hints(history: &[&str], suggestions: &[&str], hot: &[&str]) -> Hints {
        let list = |values: &[&str]| values.iter().map(|s| (*s).to_owned()).collect();
        Hints {
            id: 1,
            history: list(history),
            suggestions: list(suggestions),
            hot: list(hot),
            error: None,
        }
    }

    fn ctrl(ch: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
    }

    #[test]
    fn highlight_matches_ascii_case_insensitively_across_cjk_without_rescanning() {
        let row = Rect::new(0, 0, 24, 1);
        let text = "中文 Abc 与 ABC 测试";
        let mut buf = Buffer::empty(row);
        buf.set_stringn(0, 0, text, 24, Style::new());
        let accent = Style::new().fg(Color::Cyan);
        highlight(&mut buf, row, 0, text, "abc 测试", accent);
        for col in [5, 6, 7, 12, 13, 14, 16, 17, 18, 19] {
            assert_eq!(buf[(col, 0)].fg, Color::Cyan, "col {col}");
            assert!(buf[(col, 0)].modifier.contains(Modifier::BOLD), "col {col}");
        }
        assert_eq!(buf[(0, 0)].fg, Color::Reset);
        assert_eq!(buf[(8, 0)].fg, Color::Reset);
    }

    #[test]
    fn storyboard_is_only_available_on_the_primary_video_surface() {
        for alias in [":storyboard", "分镜预览"] {
            let mut panel = Palette::commands(Playback::Video, false, &[]);
            panel.handle(Event::Paste(alias.into()));
            assert_eq!(panel.handle(key(KeyCode::Enter)), Some(STORYBOARD));
        }
        let help = Palette::commands(Playback::Video, true, &[]);
        assert!(help.results.iter().any(|row| row.2 == "Shift+S" && row.3 == STORYBOARD));
        for context in [
            Playback::Idle,
            Playback::Live,
            Playback::Mini,
            Playback::MiniLive,
            Playback::Preview,
            Playback::File { subtitles: false },
            Playback::Video,
        ] {
            let mut panel = Palette::commands(context, false, &[]).with_storyboard(false);
            assert!(!panel.commands.iter().any(|row| row.3 == STORYBOARD));
            panel.handle(Event::Paste("storyboard".into()));
            assert!(panel.error.is_some());
            assert_eq!(panel.handle(key(KeyCode::Enter)), None);
        }
    }

    #[test]
    fn explicit_play_and_pause_set_the_requested_state_in_every_player() {
        for context in [
            Playback::File { subtitles: false },
            Playback::Video,
            Playback::Mini,
            Playback::Live,
            Playback::MiniLive,
        ] {
            for (query, key_name) in [("play", "play"), ("pause", "pause"), ("暂停", "pause")] {
                let mut panel = Palette::commands(context, false, &[]);
                panel.handle(Event::Paste(query.into()));
                assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Key(key_name)));
            }
        }
    }

    #[test]
    fn precise_time_commands_use_clock_syntax_and_relative_offsets() {
        for playback in [Playback::Video, Playback::Mini] {
            for (command, seconds, relative) in [
                (":14:45", 885., false),
                ("1:02:03.5", 3723.5, false),
                ("：1：02：03.5", 3723.5, false),
                (":seek 8:12", 492., false),
                ("seek 0", 0., false),
                ("+30", 30., true),
                (":-10", -10., true),
                ("seek +1:02", 62., true),
                ("seek -0.25", -0.25, true),
            ] {
                let mut panel = Palette::new(playback, false);
                for ch in command.chars() {
                    panel.handle(key(KeyCode::Char(ch)));
                }
                assert_eq!(panel.results.len(), 1, "{command}");
                assert_eq!(
                    panel.handle(key(KeyCode::Enter)),
                    Some(Action::Seek { seconds, relative }),
                    "{command}"
                );
            }
        }
    }

    #[test]
    fn precise_levels_respect_the_playback_context_and_shared_rate_format() {
        for playback in [Playback::Video, Playback::Mini, Playback::Live, Playback::MiniLive] {
            for (command, level) in [("volume 0", 0), (":volume 35", 35), ("volume 100%", 100)] {
                let mut panel = Palette::new(playback, false);
                panel.handle(Event::Paste(command.into()));
                assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Volume(level)));
            }
        }
        for playback in [Playback::Video, Playback::Mini] {
            for (command, rate) in [(":speed 1.25", 125), ("speed 0.25×", 25), ("speed 4x", 400)] {
                let mut panel = Palette::new(playback, false);
                panel.handle(Event::Paste(command.into()));
                assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Speed(rate)));
            }
        }
    }

    #[test]
    fn invalid_playback_commands_stay_editable_and_never_submit_a_search() {
        for command in [
            "seek",
            "seek NaN",
            "seek --2",
            "1:60",
            "1:60:01",
            "14:45oops",
            "seek 1e99",
            "speed 4.1",
            "speed",
            "speed 0",
            "volume -1",
            "volume 101",
            "volume 1.5",
        ] {
            let mut panel = Palette::new(Playback::Video, false);
            panel.handle(Event::Paste(command.into()));
            assert!(panel.error.is_some() && panel.results.is_empty(), "{command}");
            assert_eq!(panel.handle(key(KeyCode::Enter)), None);
            let mut search = Palette::search(Playback::Video, command);
            assert_eq!(search.handle(key(KeyCode::Enter)), Some(Action::Search(command.into())));
        }
        for playback in [Playback::Live, Playback::MiniLive] {
            for command in ["seek 30", "14:45", "+2", "speed 1.2"] {
                assert!(playback_command(playback, command).is_err());
            }
        }
        let mut panel = Palette::new(Playback::Video, false);
        panel.handle(Event::Paste("1:60".into()));
        panel.handle(key(KeyCode::Backspace));
        assert!(panel.error.is_none());
        assert_eq!(
            panel.handle(key(KeyCode::Enter)),
            Some(Action::Seek { seconds: 66., relative: false })
        );
        let share = "2026：视频 https://www.bilibili.com/video/BV1xx411c7mD?t=12";
        panel.handle(ctrl('u'));
        panel.handle(Event::Paste(share.into()));
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search(share.into())));
    }

    #[test]
    fn a_click_executes_the_precise_time_shown_in_the_preview() {
        let mut panel = Palette::new(Playback::Mini, false);
        panel.handle(Event::Paste("seek -1:02.5".into()));
        let mut buffer = Buffer::empty(Rect::new(0, 0, 72, 9));
        panel.draw(buffer.area, &mut buffer, colors());
        let y = panel.bounds.y + 2;
        let row: String = (panel.bounds.x..panel.bounds.right())
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        assert!(row.contains("01:02.5"));
        let click = mouse(MouseEventKind::Down(MouseButton::Left), panel.bounds.x + 2, y);
        assert_eq!(panel.handle(click), Some(Action::Seek { seconds: -62.5, relative: true }));
    }

    #[test]
    fn full_search_preserves_the_field_including_explicit_clear() {
        let mut panel = Palette::search(Playback::Idle, "上一页的词");
        panel.handle(key(KeyCode::Delete));
        assert_eq!(panel.handle(ctrl('f')), Some(Action::FullSearch(String::new())));
        panel.handle(Event::Paste(" 新词 ".into()));
        panel.set_hints(hints(&[], &["另一条"], &[]));
        panel.handle(key(KeyCode::Down));
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 20));
        panel.draw(buf.area, &mut buf, colors());
        let column = panel
            .footer
            .iter()
            .find(|(_, key, _)| *key == KeyCode::Char('f'))
            .map(|(range, _, _)| range.start)
            .unwrap_or_default();
        let click = mouse(MouseEventKind::Down(MouseButton::Left), column, panel.bounds.bottom() - 1);
        assert_eq!(panel.handle(click), Some(Action::FullSearch(" 新词 ".into())));
        for mode in [
            Playback::Idle,
            Playback::Video,
            Playback::Live,
            Playback::Mini,
            Playback::MiniLive,
        ] {
            let can_locate = commands(mode, &[])
                .iter()
                .any(|row| row.3 == Action::Navigate("locate"));
            assert_eq!(can_locate, mode == Playback::Video);
        }
    }

    #[test]
    fn empty_search_waits_for_an_explicit_selection() {
        let mut panel = Palette::search(Playback::Idle, " ");
        assert_eq!(panel.hint_term(), Some(""));
        panel.set_hints(hints(&["  猫 ", "猫"], &["未输入"], &["猫", "星空", "  "]));
        assert_eq!(panel.results.len(), 2);
        assert_eq!(panel.results[0].0, "历史");
        assert_eq!(panel.results[1].0, "热搜");
        assert_eq!(panel.handle(key(KeyCode::Enter)), None);
        panel.handle(ctrl('p'));
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("星空".into())));
        panel.handle(ctrl('n'));
        panel.handle(key(KeyCode::Tab));
        assert_eq!(panel.hint_term(), Some("猫"));
        assert_eq!(panel.results.len(), 1);
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("猫".into())));
    }

    #[test]
    fn suggestions_preserve_query_then_follow_the_selected_text_after_a_refresh() {
        let mut panel = Palette::search(Playback::Video, "Rust");
        panel.set_hints(hints(&["RUST", "Rust 视频"], &["rust 视频", "Rust 编程"], &["热搜"]));
        assert_eq!(panel.results.len(), 3);
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("Rust".into())));
        panel.handle(key(KeyCode::Down));
        panel.handle(ctrl('n'));
        panel.set_hints(hints(&[], &["Rust 编程", "其他"], &[]));
        assert_eq!(panel.selected, 1);
        assert_eq!(panel.results[1].0, "联想");
        panel.handle(key(KeyCode::Tab));
        assert_eq!(panel.hint_term(), Some("Rust 编程"));
        panel.handle(Event::Paste("入门".into()));
        assert_eq!(panel.hint_term(), Some("Rust 编程入门"));
        assert_eq!(panel.handle(ctrl('f')), Some(Action::FullSearch("Rust 编程入门".into())));
    }

    #[test]
    fn search_tabs_keep_the_text_and_the_selected_history_while_switching() {
        let tabs = ["综合", "视频", "番剧", "影视", "直播", "用户", "专栏"].map(String::from);
        let mut panel = Palette::search(Playback::Idle, "rust").with_categories(&tabs, 5);
        panel.set_hints(hints(&["rust 教程"], &[], &[]));
        panel.handle(key(KeyCode::Down));
        panel.handle(Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL)));
        assert_eq!(
            panel.search_request("rust", true),
            serde_json::json!({"fullSearch":"rust","tab":6})
        );
        panel.handle(Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL)));
        assert_eq!(
            panel.search_request("rust", false),
            serde_json::json!({"search":"rust","tab":0})
        );
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("rust 教程".into())));
        assert_eq!(panel.hint_term(), Some("rust"));
        assert_eq!(
            panel.search_request("BV1knSMzvEic", false),
            serde_json::json!({"search":"BV1knSMzvEic"})
        );
        assert_eq!(
            Palette::new(Playback::Idle, false).search_request("rust", false),
            serde_json::json!({"search":"rust"})
        );
    }

    #[test]
    fn mouse_and_keyboard_only_delete_the_visible_history_entry() {
        let tabs = ["综合", "用户"].map(String::from);
        let mut panel = Palette::search(Playback::Idle, "").with_categories(&tabs, 0);
        panel.set_hints(hints(&["猫", "雪"], &[], &["电影"]));
        let mut buf = Buffer::empty(Rect::new(0, 0, 58, 15));
        panel.draw(buf.area, &mut buf, colors());
        let delete = || Event::Key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
        assert_eq!(panel.handle(delete()), None);
        let bounds = panel.bounds;
        let click =
            |row| mouse(MouseEventKind::Down(MouseButton::Left), bounds.right() - 3, bounds.y + row);
        assert_eq!(panel.handle(click(2)), None);
        assert_eq!(panel.handle(click(4)), Some(Action::RemoveHistory("雪".into())));
        panel.handle(key(KeyCode::Down));
        assert_eq!(panel.handle(delete()), Some(Action::RemoveHistory("猫".into())));
        panel.set_hints(hints(&["猫", "雪"], &[], &["电影", "文字"]));
        assert_eq!(panel.history_entry(), Some("猫"));
        panel.handle(key(KeyCode::Up));
        assert_eq!(panel.handle(delete()), None);
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("文字".into())));
    }

    #[test]
    fn search_mouse_targets_follow_the_tab_bar_when_the_window_changes() {
        let tabs = ["综合", "视频", "番剧", "影视", "直播", "用户", "专栏"].map(String::from);
        let mut panel = Palette::search(Playback::Idle, "").with_categories(&tabs, 0);
        panel.set_hints(hints(&["甲", "乙"], &[], &[]));
        for (w, h) in [(72, 24), (31, 16), (22, 5), (28, 4), (72, 15)] {
            let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
            panel.draw(buf.area, &mut buf, colors());
            let area = panel.bounds;
            let click =
                |col, row| mouse(MouseEventKind::Down(MouseButton::Left), area.x + col, area.y + row);
            if h > 4 {
                assert_eq!(panel.handle(click(8, 2)), None);
                assert_eq!(panel.search_request("", false)["tab"], 1);
                panel.handle(Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL)));
            }
            let start = panel.first_result();
            assert_eq!(panel.handle(click(2, start)), Some(Action::Search("甲".into())));
        }
    }

    #[test]
    fn quick_search_mouse_targets_match_visible_rows_and_empty_prompt() {
        let mut panel = Palette::search(Playback::Idle, "");
        let mut buffer = Buffer::empty(Rect::new(0, 0, 34, 8));
        let click = |bounds: Rect, index: u16| {
            mouse(MouseEventKind::Down(MouseButton::Left), bounds.x + 3, bounds.y + 2 + index)
        };
        panel.draw(buffer.area, &mut buffer, colors());
        assert_eq!(panel.handle(click(panel.bounds, 0)), Some(Action::FullSearch(String::new())));
        panel.set_hints(hints(&["音乐"], &[], &["東京タワー 👩‍💻"]));
        panel.draw(buffer.area, &mut buffer, colors());
        assert_eq!(
            panel.handle(click(panel.bounds, 1)),
            Some(Action::Search("東京タワー 👩‍💻".into()))
        );
        let url = "https://www.bilibili.com/video/BV1xx411c7mD?t=42";
        panel.handle(Event::Paste(url.to_owned()));
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search(url.to_owned())));
    }

    #[test]
    fn quick_search_and_corner_actions_are_dispatched_to_the_host() {
        let mut panel = Palette::new(Playback::Idle, false);
        assert_eq!(panel.hint_term(), None);
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search(String::new())));
        for mode in [Playback::Mini, Playback::MiniLive] {
            let mut panel = Palette::commands(mode, true, &[]);
            assert!(panel.results.iter().any(|r| r.2.contains("Ctrl+P")));
            panel.handle(Event::Paste("corner".into()));
            assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Navigate("miniCorner")));
        }
    }

    #[test]
    fn command_and_help_palettes_accept_direct_typing_and_chinese_mini_synonyms() {
        let mut panel = Palette::commands(Playback::Idle, false, &[]);
        panel.handle(ctrl('n'));
        assert_eq!(panel.selected, 1);
        panel.handle(ctrl('p'));
        assert_eq!(panel.selected, 0);
        panel.handle(key(KeyCode::Char('j')));
        assert_eq!(panel.line.text, "j");
        assert_eq!(panel.selected, 0);
        assert_eq!(panel.handle(key(KeyCode::Esc)), Some(Action::Dismiss));

        for (query, expected) in [(":quit", Action::Quit), (":home", Action::Navigate("home"))] {
            let mut panel = Palette::commands(Playback::Idle, false, &[]);
            for ch in query.chars() {
                panel.handle(key(KeyCode::Char(ch)));
            }
            assert_eq!(panel.handle(key(KeyCode::Enter)), Some(expected), "{query}");
        }

        let help = Palette::commands(Playback::Idle, true, &[]);
        assert!(help.results.iter().any(|r| r.3 == Action::Quit && r.2 == "q / Ctrl+C"));

        for mode in [Playback::Mini, Playback::MiniLive] {
            for synonym in ["迷你", "小窗", "浮窗", "画中画"] {
                let mut panel = Palette::commands(mode, false, &[]);
                panel.handle(Event::Paste(synonym.into()));
                assert!(panel.results.iter().any(|r| r.3 == Action::Navigate("mini")), "{synonym}");
                assert!(
                    panel.results.iter().any(|r| r.3 == Action::Navigate("miniCorner")),
                    "{synonym}"
                );
            }
            let reading = Palette::commands(mode, false, &[]).with_reading(true);
            assert!(reading.commands.iter().any(|r| r.3 == Action::Key("sort")));
        }
    }

    #[test]
    fn set_looks_up_preferences_without_overriding_settings_or_public_search() {
        for context in [Playback::Idle, Playback::Video, Playback::MiniLive] {
            for (term, expected) in [
                ("set", ""),
                ("set 画质", "画质"),
                ("SET   theme", "theme"),
                ("设置 代理", "代理"),
            ] {
                let mut p = Palette::commands(context, false, &[]);
                p.handle(Event::Paste(term.into()));
                assert_eq!(p.handle(key(KeyCode::Enter)), Some(Action::Settings(expected.into())));
            }
            let mut p = Palette::commands(context, false, &[]);
            p.handle(Event::Paste(format!("set {}", "字".repeat(65))));
            assert!(p.results.is_empty() && p.error.is_some());
        }
        let mut p = Palette::commands(Playback::Idle, false, &[]);
        p.handle(Event::Paste("settings".into()));
        assert_eq!(p.handle(key(KeyCode::Enter)), Some(Action::Navigate("settings")));
        let mut p = Palette::search(Playback::Idle, "");
        p.handle(Event::Paste("set 画质".into()));
        assert_eq!(p.handle(key(KeyCode::Enter)), Some(Action::Search("set 画质".into())));
    }

    #[test]
    fn resize_commands_are_specific_to_a_mini_player() {
        for playback in [Playback::Mini, Playback::MiniLive] {
            for (alias, destination) in [
                ("larger", "miniLarger"),
                ("smaller", "miniSmaller"),
                ("autosize", "miniAuto"),
            ] {
                let mut panel = Palette::commands(playback, false, &[]);
                panel.handle(Event::Paste(alias.into()));
                assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Navigate(destination)));
            }
        }
        for playback in [Playback::Video, Playback::Live, Playback::Idle] {
            assert!(!commands(playback, &[]).iter().any(|row| matches!(
                row.3,
                Action::Navigate("miniLarger" | "miniSmaller" | "miniAuto")
            )));
        }
    }

    #[test]
    fn preview_and_history_offer_only_actions_for_the_current_panel() {
        for (context, keys) in [
            (
                Playback::Preview,
                &[("preview", "toggle"), ("copy", "copy"), ("previous", "left")][..],
            ),
            (
                Playback::HistoryBatch,
                &[("all", "all"), ("delete", "menu"), ("select", "ok")][..],
            ),
        ] {
            let mut palette = Palette::commands(context, false, &[]);
            assert!(
                !palette
                    .commands
                    .iter()
                    .any(|row| matches!(row.3, Action::Search(_) | Action::Navigate("refresh")))
            );
            for &(alias, action) in keys {
                let mut panel = Palette::commands(context, false, &[]);
                panel.handle(Event::Paste(alias.into()));
                assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Key(action)));
            }
            palette.handle(Event::Paste("refresh".into()));
            assert_eq!(palette.handle(key(KeyCode::Enter)), None);
        }
    }

    #[test]
    fn selected_card_commands_retain_the_target_and_membership() {
        let mut card = Card {
            id: "first".into(),
            creator: true,
            preview: true,
            copy: true,
            later: Some(false),
        };
        let menu = Palette::commands(Playback::Idle, false, &[]).with_card(Some(&card));
        for (key, action) in [('i', "preview"), ('u', "author"), ('y', "copy"), ('v', "add")] {
            let expected = Action::Card(action, "first".into());
            assert!(menu.commands.iter().any(|item| item.3 == expected));
            assert_eq!(card.shortcut(key), Some(expected));
        }
        card.id = "second".into();
        card.creator = false;
        card.preview = false;
        assert!(card.shortcut('i').is_none());
        card.later = Some(true);
        assert_eq!(card.shortcut('v'), Some(Action::Card("remove", "second".into())));
        assert!(card.shortcut('u').is_none());
        card.later = None;
        assert!(card.shortcut('v').is_none());
    }

    #[test]
    fn search_highlights_the_initial_query_and_replaces_it_once() {
        let mut panel = Palette::search(Playback::Idle, "原词");
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 8));
        panel.draw(buf.area, &mut buf, colors());
        let region = panel.bounds;
        let selected = Color::from_u32(colors().accent.fill);
        for x in [region.x + 3, region.x + 5] {
            assert_eq!(buf[(x, region.y + 1)].bg, selected);
        }
        panel.handle(key(KeyCode::Char('新')));
        panel.handle(Event::Paste("片🎬".into()));
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("新片🎬".into())));
        let mut panel = Palette::search(Playback::Video, "原词");
        panel.handle(Event::Paste("另一条".into()));
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("另一条".into())));
        assert_eq!(panel.handle(key(KeyCode::Esc)), Some(Action::Dismiss));
    }

    #[test]
    fn search_caret_navigation_preserves_the_initial_query() {
        let mut panel = Palette::search(Playback::Mini, "甲乙");
        panel.handle(key(KeyCode::Left));
        panel.handle(key(KeyCode::Char('中')));
        assert_eq!(panel.line.text, "甲中乙");
        let mut panel = Palette::search(Playback::Mini, "甲乙");
        let mut buf = Buffer::empty(Rect::new(0, 0, 28, 5));
        panel.draw(buf.area, &mut buf, colors());
        let area = panel.bounds;
        panel.handle(mouse(MouseEventKind::Down(MouseButton::Left), area.x + 5, area.y + 1));
        panel.handle(Event::Paste("👩‍💻".into()));
        assert_eq!(panel.line.text, "甲👩‍💻乙");
        let mut panel = Palette::search(Playback::Mini, "甲乙");
        panel.handle(key(KeyCode::Delete));
        assert!(panel.line.text.is_empty());
        assert_eq!(panel.handle(key(KeyCode::Enter)), None);
    }

    #[test]
    fn displayed_aliases_activate_the_corresponding_commands() {
        for mode in [
            Playback::Idle,
            Playback::Video,
            Playback::Live,
            Playback::Mini,
            Playback::MiniLive,
            Playback::Gallery,
        ] {
            for Command(_, alias, hint, action, _) in commands(mode, &[]) {
                if !hint.is_empty() {
                    continue;
                }
                assert!(!alias.is_empty());
                let mut panel = Palette::new(mode, false);
                for ch in format!(":{alias}").chars() {
                    panel.handle(key(KeyCode::Char(ch)));
                }
                assert_eq!(panel.handle(key(KeyCode::Enter)), Some(action), "{alias}");
            }
        }
    }

    #[test]
    fn hover_and_footer_click_act_on_the_same_visible_command() {
        let mut panel = Palette::new(Playback::Idle, false);
        let mut buf = Buffer::empty(Rect::new(0, 0, 90, 24));
        panel.draw(buf.area, &mut buf, colors());
        let region = panel.bounds;
        let row = region.y + 3;
        panel.handle(mouse(MouseEventKind::Moved, region.x + 2, row));
        panel.draw(buf.area, &mut buf, colors());
        assert_eq!(buf[(region.x, row)].symbol(), "▸");
        let click = mouse(MouseEventKind::Down(MouseButton::Left), region.x + 1, region.bottom() - 1);
        assert_eq!(panel.handle(click), Some(Action::Shortcut("secondary-f")));
    }

    #[test]
    fn editing_search_preserves_pasted_graphemes_and_vim_letters() {
        let mut panel = Palette::new(Playback::Idle, true);
        panel.handle(Event::Paste("  中文👩‍💻猫\n".into()));
        panel.handle(key(KeyCode::Left));
        panel.handle(key(KeyCode::Backspace));
        for ch in "jki".chars() {
            panel.handle(key(KeyCode::Char(ch)));
        }
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search("中文jki猫".into())));
    }

    #[test]
    fn pasted_links_keep_their_timestamp_and_bypass_fuzzy_actions() {
        let mut panel = Palette::new(Playback::Video, false);
        let url = "https://www.bilibili.com/video/BV1xx411c7mD?t=240";
        panel.handle(Event::Paste(url.into()));
        assert_eq!(panel.results.len(), 1);
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Search(url.into())));
    }

    #[test]
    fn help_searches_key_names_and_activates_the_same_shortcuts() {
        let mut panel = Palette::new(Playback::Idle, false);
        panel.handle(Event::Paste("help".into()));
        assert_eq!(panel.handle(key(KeyCode::Enter)), None);
        assert!(panel.mode == Mode::Help);
        assert_eq!(panel.results[0].3, Action::Key("left"));
        panel.handle(Event::Paste("Ctrl+D".into()));
        assert_eq!(
            panel.handle(key(KeyCode::Enter)),
            Some(Action::Press(KeyCode::Char('d'), KeyModifiers::CONTROL))
        );
    }

    #[test]
    fn help_uses_the_current_rail_and_hides_inactive_player_shortcuts() {
        let rail = [Primary::Film.label().to_owned(), Primary::Home.label().to_owned()];
        let help = Palette::commands(Playback::Idle, true, &rail);
        assert!(
            help.results
                .iter()
                .any(|row| row.3 == Action::Navigate("start") && row.2 == "2")
        );
        assert!(
            help.results
                .iter()
                .any(|row| row.3 == Action::Navigate("film") && row.2 == "1")
        );
        assert!(help.results.iter().all(|row| row.3 != Action::Navigate("anime")));
        let mini = Palette::commands(Playback::MiniLive, true, &rail);
        assert!(
            !mini
                .results
                .iter()
                .any(|row| matches!(row.3, Action::Shortcut("c" | "shift-q")))
        );
    }

    #[test]
    fn explicit_commands_take_priority_over_fuzzy_playback_matches() {
        for (query, expected) in [
            ("q", Action::Quit),
            ("open BV1xx411c7mD", Action::Search("BV1xx411c7mD".into())),
            ("search  终端  视频", Action::Search("终端  视频".into())),
        ] {
            let mut panel = Palette::new(Playback::Video, false);
            panel.handle(Event::Paste(query.into()));
            assert_eq!(panel.handle(key(KeyCode::Enter)), Some(expected));
        }
    }

    #[test]
    fn playback_commands_only_match_during_playback() {
        for (playing, expected) in [
            (Playback::Video, Action::Shortcut("shift-q")),
            (Playback::Idle, Action::Search("QLTY".into())),
        ] {
            let mut panel = Palette::new(playing, false);
            panel.handle(Event::Paste("QLTY".into()));
            assert_eq!(panel.handle(key(KeyCode::Enter)), Some(expected));
        }
    }

    #[test]
    fn gallery_page_keys_do_not_control_background_media() {
        let rows = commands(Playback::Gallery, &[]);
        assert!(rows.iter().any(|row| row.2 == "[" && row.3 == Action::Key("pageUp")));
        assert!(rows.iter().any(|row| row.2 == "]" && row.3 == Action::Key("pageDown")));
    }

    #[test]
    fn hidden_commands_wait_for_a_visible_selection() {
        let mut panel = Palette::new(Playback::Idle, false);
        panel.handle(Event::Paste("quit".into()));
        for (w, h) in [(0, 0), (1, 1), (11, 6), (70, 3)] {
            let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
            assert!(panel.draw(buf.area, &mut buf, colors()).is_none());
            if w != 0 {
                assert!(buf.content.iter().any(|c| c.symbol() != " "));
            }
            assert_eq!(panel.handle(Event::Paste("ignored".into())), None);
            assert_eq!(panel.handle(key(KeyCode::Enter)), None);
            assert_eq!(panel.handle(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0)), None);
            assert_eq!(panel.handle(key(KeyCode::Esc)), Some(Action::Dismiss));
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 4));
        assert!(panel.draw(buf.area, &mut buf, colors()).is_some());
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Quit));
    }

    #[test]
    fn file_commands_only_offer_available_actions_and_keep_invalid_input() {
        let file = Playback::File { subtitles: false };
        let has_subtitles = |mode| Palette::commands(mode, true, &[]).results.iter().any(|r| r.2 == "c");
        assert!(!has_subtitles(file));
        assert!(has_subtitles(Playback::File { subtitles: true }));
        for query in ["search test", "open BV1knSMzvEic", "unknown", "speed 6", "volume 130"] {
            let mut panel = Palette::commands(file, false, &[]);
            panel.handle(Event::Paste(query.into()));
            assert_eq!(panel.handle(key(KeyCode::Enter)), None);
            assert_eq!(panel.line.text, query);
            assert!(panel.error.is_some());
        }
        let mut panel = Palette::commands(file, false, &[]);
        assert_eq!(panel.handle(key(KeyCode::Char('/'))), None);
        assert_eq!(panel.line.text, "/");
        assert_eq!(panel.hint_term(), None);
        for (query, expected) in [
            ("1:00.5", Action::Seek { seconds: 60.5, relative: false }),
            ("-10", Action::Seek { seconds: -10., relative: true }),
            ("speed 1.25", Action::Speed(125)),
            ("volume 35", Action::Volume(35)),
            ("mute", Action::Press(KeyCode::Char('m'), KeyModifiers::NONE)),
        ] {
            let mut panel = Palette::commands(file, false, &[]);
            panel.handle(Event::Paste(query.into()));
            assert_eq!(panel.handle(key(KeyCode::Enter)), Some(expected));
        }
    }

    #[test]
    fn rejected_seeks_can_be_corrected_without_retyping_the_time() {
        let mut panel = Palette::commands(Playback::File { subtitles: false }, false, &[]);
        panel.handle(Event::Paste("7:11".into()));
        assert!(matches!(panel.handle(key(KeyCode::Enter)), Some(Action::Seek { .. })));
        panel.reject("时间超过了播放时长。");
        assert_eq!(panel.line.text, "7:11");
        assert_eq!(panel.handle(key(KeyCode::Enter)), None);
        panel.handle(key(KeyCode::Home));
        panel.handle(key(KeyCode::Delete));
        panel.handle(key(KeyCode::Char('1')));
        assert!(panel.error.is_none());
        assert_eq!(
            panel.handle(key(KeyCode::Enter)),
            Some(Action::Seek { seconds: 71., relative: false })
        );
    }

    #[test]
    fn short_playback_panels_leave_room_for_captions_and_keep_the_selected_action() {
        for context in [Playback::File { subtitles: true }, Playback::Video, Playback::Live] {
            let mut panel = Palette::commands(context, true, &[]);
            let mut buf = Buffer::empty(Rect::new(0, 0, 93, 28));
            panel.draw(buf.area, &mut buf, colors());
            panel.handle(key(KeyCode::Up));
            let small = Rect::new(0, 0, 55, 16);
            panel.draw(small, &mut buf, colors());
            let area = panel.bounds;
            assert!(area.bottom() + 5 <= small.bottom(), "{area:?}");
            let click = mouse(MouseEventKind::Down(MouseButton::Left), area.x + 1, area.bottom() - 2);
            assert_eq!(panel.handle(click), Some(Action::Quit));
        }
    }

    #[test]
    fn selection_and_scrolled_mouse_target_survive_resize() {
        let mut panel = Palette::commands(Playback::Idle, true, &[]);
        let mut buf = Buffer::empty(Rect::new(0, 0, 120, 40));
        panel.draw(buf.area, &mut buf, colors());
        panel.handle(key(KeyCode::Up));
        panel.draw(Rect::new(4, 2, 30, 6), &mut buf, colors());
        let area = panel.bounds;
        let click = mouse(MouseEventKind::Down(MouseButton::Left), area.x + 1, area.bottom() - 2);
        assert_eq!(panel.handle(click), Some(Action::Quit));
        panel.handle(mouse(MouseEventKind::ScrollUp, area.x + 1, area.y + 2));
        assert_eq!(panel.handle(key(KeyCode::Enter)), Some(Action::Navigate("forward")));
    }

    #[test]
    fn clicking_in_scrolled_wide_text_uses_terminal_columns() {
        let mut panel = Palette::new(Playback::Idle, true);
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 6));
        panel.handle(Event::Paste("一二三四五六七八九".into()));
        panel.draw(buf.area, &mut buf, colors());
        let area = panel.bounds;
        panel.handle(mouse(MouseEventKind::Down(MouseButton::Left), area.x + 5, area.y + 1));
        panel.handle(key(KeyCode::Delete));
        assert_eq!(
            panel.handle(key(KeyCode::Enter)),
            Some(Action::Search("一二三四五七八九".into()))
        );
    }

    #[test]
    fn narrow_palette_header_keeps_context_clear_of_count_and_elides_labels() {
        let render_row = |buf: &Buffer, area: Rect, y: u16| {
            let mut out = String::new();
            let mut x = area.x;
            while x < area.right() {
                let sym = buf[(x, y)].symbol();
                out.push_str(sym);
                x += sym.width().max(1) as u16;
            }
            out
        };
        assert_eq!(find::elide("中文", 0), "");
        let mut help = Palette::commands(Playback::File { subtitles: true }, true, &[]);
        for width in [39, 40, 44, 56] {
            let area = Rect::new(0, 0, width, 10);
            let mut buf = Buffer::empty(area);
            help.draw(area, &mut buf, colors());
            let header = render_row(&buf, help.bounds, help.bounds.y);
            assert!(header.contains("快捷键速查 · 本地视频"), "{width}: {header}");
            assert!(header.ends_with("×  "), "{width}: {header}");
            if width == 56 {
                assert!(header.contains("1 / "), "{width}: {header}");
            }
        }
        let mut search = Palette::search(Playback::Idle, "超长中文搜索标题测试截断省略号效果");
        let area = Rect::new(0, 0, 26, 8);
        let mut buf = Buffer::empty(area);
        search.draw(area, &mut buf, colors());
        let row = render_row(&buf, search.bounds, search.bounds.y + 2);
        assert!(row.contains('…'), "{row}");
    }

    #[test]
    fn line_scroll_stays_stable_while_moving_cursor_inside_visible_window() {
        let mut line = Line::default();
        line.insert("一二三四五六七八九");
        let (shown, cells) = line.visible(12);
        assert_eq!(shown, "五六七八九");
        assert_eq!(cells, 10);
        line.key(KeyCode::Left, false, KeyModifiers::NONE);
        let (shown, cells) = line.visible(12);
        assert_eq!(shown, "五六七八九");
        assert_eq!(cells, 8);
        for _ in 0..5 {
            line.key(KeyCode::Left, false, KeyModifiers::NONE);
        }
        let (shown, cells) = line.visible(12);
        assert_eq!(shown, "四五六七八九");
        assert_eq!(cells, 0);
        line.key(KeyCode::End, false, KeyModifiers::NONE);
        let (shown, cells) = line.visible(12);
        assert_eq!(shown, "五六七八九");
        assert_eq!(cells, 10);
    }

    #[test]
    fn page_navigation_clamps_to_list_ends_instead_of_wrapping() {
        let mut panel = Palette::commands(Playback::Idle, true, &[]);
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 20));
        panel.draw(buf.area, &mut buf, colors());
        let last = panel.results.len() - 1;
        panel.handle(key(KeyCode::PageUp));
        assert_eq!(panel.selected, 0);
        for _ in 0..10 {
            panel.handle(key(KeyCode::PageDown));
        }
        assert_eq!(panel.selected, last);
        panel.handle(ctrl('d'));
        assert_eq!(panel.selected, last);
        for _ in 0..10 {
            panel.handle(ctrl('u'));
        }
        assert_eq!(panel.selected, 0);
    }

    #[test]
    fn command_categories_match_each_playback_mode() {
        let find_category = |rows: &[Command], action: Action, playback: Playback| {
            rows.iter()
                .find(|row| row.3 == action)
                .map(|row| category(row, playback))
        };

        for mode in [
            Playback::Idle,
            Playback::Video,
            Playback::Live,
            Playback::Mini,
            Playback::MiniLive,
            Playback::Gallery,
            Playback::Reading,
        ] {
            let rows = commands(mode, &[]);
            assert_eq!(
                find_category(&rows, Action::Press(KeyCode::Char('d'), KeyModifiers::CONTROL), mode),
                Some("页面"),
                "{mode:?} page down"
            );
            assert_eq!(
                find_category(&rows, Action::Press(KeyCode::Char('u'), KeyModifiers::CONTROL), mode),
                Some("页面"),
                "{mode:?} page up"
            );
            if mode != Playback::Gallery {
                assert_eq!(
                    find_category(&rows, Action::Press(KeyCode::Tab, KeyModifiers::NONE), mode),
                    Some("导航"),
                    "{mode:?} tab"
                );
                assert_eq!(
                    find_category(&rows, Action::Press(KeyCode::BackTab, KeyModifiers::SHIFT), mode),
                    Some("导航"),
                    "{mode:?} backtab"
                );
            }
        }

        let reading = commands(Playback::Reading, &[]);
        assert_eq!(find_category(&reading, Action::Key("sort"), Playback::Reading), Some("页面"));
        assert_eq!(find_category(&reading, Action::Key("menu"), Playback::Reading), Some("页面"));
        assert!(
            reading.iter().all(|row| category(row, Playback::Reading) != "播放"),
            "reading mode should not classify any command as 播放"
        );
        let mut reading_panel = Palette::commands(Playback::Reading, false, &[]);
        reading_panel.handle(Event::Paste("页面".into()));
        assert!(reading_panel.results.iter().any(|row| row.3 == Action::Key("sort")));
        assert!(
            reading_panel
                .results
                .iter()
                .any(|row| row.3 == Action::Press(KeyCode::Char('d'), KeyModifiers::CONTROL))
        );

        for mode in [Playback::Mini, Playback::MiniLive] {
            let mini_reading = Palette::commands(mode, false, &[]).with_reading(true);
            assert_eq!(find_category(&mini_reading.commands, Action::Key("sort"), mode), Some("页面"));
            assert_eq!(
                find_category(&mini_reading.commands, Action::Navigate("mini"), mode),
                Some("播放")
            );
        }

        let file_mode = Playback::File { subtitles: true };
        let file_rows = commands(file_mode, &[]);
        for row in &file_rows {
            let expected = match row.3 {
                Action::Press(..) => Some("播放"),
                Action::Key("palette" | "help") | Action::Quit => Some("应用"),
                _ => None,
            };
            assert_eq!(Some(category(row, file_mode)), expected, "{}", row.0);
        }

        let video = commands(Playback::Video, &[]);
        assert_eq!(find_category(&video, STORYBOARD, Playback::Video), Some("播放"));
        assert_eq!(find_category(&video, Action::Key("menu"), Playback::Video), Some("播放"));
        assert_eq!(find_category(&video, Action::Key("forward"), Playback::Video), Some("播放"));
        assert_eq!(find_category(&video, Action::Key("rewind"), Playback::Video), Some("播放"));
        assert_eq!(
            find_category(&video, Action::Navigate("locate"), Playback::Video),
            Some("搜索")
        );
        assert_eq!(
            find_category(&video, Action::Navigate("screenshot"), Playback::Video),
            Some("播放")
        );
        assert_eq!(
            video
                .iter()
                .find(|row| row.1 == "like")
                .map(|row| category(row, Playback::Video)),
            Some("互动")
        );

        let live = commands(Playback::Live, &[]);
        assert_eq!(find_category(&live, Action::Key("toggle"), Playback::Live), Some("播放"));
        assert_eq!(find_category(&live, Action::Key("menu"), Playback::Live), Some("播放"));
        assert_eq!(find_category(&live, Action::Key("forward"), Playback::Live), Some("导航"));
        assert_eq!(find_category(&live, Action::Key("rewind"), Playback::Live), Some("导航"));

        let gallery = commands(Playback::Gallery, &[]);
        for key_name in ["pageUp", "pageDown", "+", "-", "r", "ok"] {
            assert_eq!(
                find_category(&gallery, Action::Key(key_name), Playback::Gallery),
                Some("图片")
            );
        }

        let preview = commands(Playback::Preview, &[]);
        assert_eq!(
            find_category(&preview, Action::Key("toggle"), Playback::Preview),
            Some("速览")
        );
        assert_eq!(
            find_category(&preview, Action::Navigate("back"), Playback::Preview),
            Some("导航")
        );

        let history = commands(Playback::HistoryBatch, &[]);
        assert_eq!(
            find_category(&history, Action::Key("menu"), Playback::HistoryBatch),
            Some("历史")
        );
        assert_eq!(
            find_category(&history, Action::Navigate("back"), Playback::HistoryBatch),
            Some("导航")
        );

        let card = Card {
            id: "1".into(),
            copy: true,
            creator: true,
            preview: true,
            later: Some(false),
        };
        let idle = Palette::commands(Playback::Idle, false, &[])
            .with_card(Some(&card))
            .with_find(true, true);
        assert_eq!(
            find_category(&idle.commands, Action::Key("menu"), Playback::Idle),
            Some("页面")
        );
        assert_eq!(
            find_category(&idle.commands, Action::Card("copy", "1".into()), Playback::Idle),
            Some("卡片")
        );
        assert_eq!(
            find_category(&idle.commands, Action::Find(String::new()), Playback::Idle),
            Some("搜索")
        );
        assert_eq!(
            find_category(&idle.commands, Action::RepeatFind(false), Playback::Idle),
            Some("搜索")
        );
        assert_eq!(
            find_category(&idle.commands, Action::Navigate("jump"), Playback::Idle),
            Some("导航")
        );
        assert!(idle.commands.iter().all(|row| category(row, Playback::Idle) != "播放"));
    }
}
