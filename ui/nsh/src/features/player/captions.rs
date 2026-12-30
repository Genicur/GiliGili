//! Keep a named selection across qualities and related episodes. Resolved
//! indices and text are local to a part and are never written to history.
use app_core::subtitles::SubtitleFormat;
use media_core::subtitles::{Languages, Mode as CaptionMode};
use nsh_client::captions::{
    Captions, Catalog, Choice, MAX_LOCAL_SUBTITLE_BYTES, Selected, Selection, Track, Transcript,
    parse_local_subtitle,
};
use nsh_client::preferences::{CAPTION_SCALES, CaptionPosition};
use nsh_core::picker::{FilePickRequest, PickedStatus};

use super::*;

const OFFSETS: [i32; 15] = [
    -5000, -3000, -2000, -1500, -1000, -500, -250, 0, 250, 500, 1000, 1500, 2000, 3000, 5000,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Tracks,
    Settings,
    Primary,
    Second,
    Import,
    Export,
    Format(usize),
    Delay,
    Position,
    Size,
}

impl Panel {
    pub(super) fn parent(self, _tv: bool) -> Option<Self> {
        match self {
            Self::Tracks => None,
            Self::Position | Self::Size => Some(Self::Settings),
            Self::Format(_) => Some(Self::Export),
            _ => Some(Self::Tracks),
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Tracks => "字幕",
            Self::Settings => "字幕设置",
            Self::Primary => "选择字幕",
            Self::Second => "下方字幕",
            Self::Import => "载入本地字幕",
            Self::Export => "导出在线字幕",
            Self::Format(_) => "导出格式",
            Self::Delay => "字幕时间校正",
            Self::Position => "字幕位置",
            Self::Size => "字幕大小",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct State {
    pub(super) choice: Stored<Selection>,
    previous: Stored<Option<Selection>>,
    pub(super) active: Signal<Option<Selected>>,
    pub(super) content: Signal<Option<Captions>>,
    pub(super) delay: Signal<i32>,
    pub(super) position: Signal<CaptionPosition>,
    pub(super) scales: Stored<CaptionScales>,
    presentation: Signal<Presentation>,
    actions: Stored<Vec<Action>>,
    catalog: Signal<Option<Result<Arc<Catalog>, ()>>>,
    local: Stored<Vec<(Track, Arc<Transcript>)>>,
    local_count: Signal<usize>,
    lookup: Task,
    load: Task,
    import: Task,
    export: Task,
    save: Task,
    pending: Signal<Option<Option<Languages>>>,
    pub(super) menu_change: Signal<()>,
}

impl State {
    pub(super) fn new(
        choice: Selection,
        delay: i32,
        position: CaptionPosition,
        scales: CaptionScales,
        presentation: Signal<Presentation>,
    ) -> Self {
        Self {
            choice: stored(choice),
            previous: stored(None),
            active: signal(None),
            content: signal_with(None, SignalEquals::Never),
            delay: signal(delay),
            position: signal(position),
            scales: stored(scales),
            presentation,
            actions: stored(Vec::new()),
            catalog: signal_with(None, SignalEquals::Never),
            local: stored(Vec::new()),
            local_count: signal(0),
            lookup: Task::new(),
            load: Task::new(),
            import: Task::new(),
            export: Task::new(),
            save: Task::new(),
            pending: signal(None),
            menu_change: signal_with((), SignalEquals::Never),
        }
    }

    pub(super) fn scale(self) -> u16 {
        self.scales
            .get()
            .current(self.presentation.get_untracked().is_fullscreen())
    }

    pub(super) fn reset(self) {
        self.lookup.cancel();
        self.load.cancel();
        self.import.cancel();
        self.export.cancel();
        self.catalog.set(None);
        self.local.replace(Vec::new());
        self.local_count.set(0);
        self.active.set(None);
        self.content.set(None);
    }

    pub(super) fn ready(self) -> Option<Arc<Catalog>> {
        self.catalog.get_untracked()?.ok()
    }

    fn all_tracks(self) -> Vec<Track> {
        let mut tracks = self
            .ready()
            .map(|catalog| catalog.tracks().to_vec())
            .unwrap_or_default();
        self.local
            .with(|local| tracks.extend(local.iter().map(|(track, _)| track.clone())));
        tracks
    }

    pub(super) fn local_transcript(self, index: usize) -> Option<Arc<Transcript>> {
        let remote_len = self.ready().map_or(0, |catalog| catalog.tracks().len());
        let local_index = index.checked_sub(remote_len)?;
        self.local
            .with(|local| local.get(local_index).map(|(_, doc)| doc.clone()))
    }

    fn has_local(self) -> bool {
        self.local.with(|local| !local.is_empty())
    }

    fn options(self, panel: Panel, ctx: crate::policy::UiContext) -> Vec<(String, Action)> {
        let tv = ctx.is_tv();
        let tracks = self.all_tracks();
        let failed = matches!(self.catalog.get_untracked(), Some(Err(())));
        let active = self.active.get_untracked();
        let mut choices = vec![];
        match panel {
            Panel::Tracks => {
                if !tracks.is_empty() {
                    for (mode, label) in CaptionMode::ALL {
                        if mode != CaptionMode::Dual || tracks.len() > 1 || !tv {
                            choices.push((label.to_owned(), Action::Mode(mode)));
                        }
                    }
                    if let Some(s) = active
                        && let Some(upper) = tracks.get(s.primary)
                    {
                        let role = if s.secondary.is_some() {
                            "上方"
                        } else {
                            "语言"
                        };
                        choices.push((
                            format!("{role}  ·  {}", upper.title()),
                            Action::Open(Panel::Primary),
                        ));
                        if let Some(lower) = s.secondary.and_then(|i| tracks.get(i)) {
                            choices.push(("交换上下字幕".into(), Action::Swap));
                            choices.push((
                                format!("下方  ·  {}", lower.title()),
                                Action::Open(Panel::Second),
                            ));
                        }
                        let offset = offset_label(self.delay.get_untracked());
                        choices
                            .push((format!("时间校正  ·  {offset}"), Action::Open(Panel::Delay)));
                        if !upper.local
                            && !s
                                .secondary
                                .and_then(|i| tracks.get(i))
                                .is_some_and(|t| t.local)
                        {
                            choices.push((
                                (if s.secondary.is_some() {
                                    "记住语言和顺序"
                                } else {
                                    "记住字幕语言"
                                })
                                .into(),
                                Action::Remember,
                            ));
                        }
                    }
                } else if failed {
                    choices.push(("重新读取字幕目录".into(), Action::Retry));
                }
                if !tracks.is_empty() && self.presentation.get_untracked() != Presentation::Theater
                {
                    choices.push(("字幕文本与搜索".into(), Action::Reader));
                }
                if !tv {
                    choices.push((
                        "载入本地字幕".into(),
                        if active.is_some() {
                            Action::Open(Panel::Import)
                        } else {
                            Action::LoadLocal(false)
                        },
                    ));
                    if !crate::terminal()
                        && !cfg!(target_arch = "wasm32")
                        && self
                            .ready()
                            .is_some_and(|c| c.online() && !c.tracks().is_empty())
                    {
                        choices.push(("导出在线字幕".into(), Action::Open(Panel::Export)));
                    }
                }
                if !tracks.is_empty() || !tv {
                    choices.push((
                        Panel::Settings.title().into(),
                        Action::Open(Panel::Settings),
                    ));
                }
            }
            Panel::Settings => {
                choices.push(("跟随默认设置".into(), Action::Default));
                choices.push((
                    format!("字幕位置  ·  {}", self.position.get_untracked().label()),
                    Action::Open(Panel::Position),
                ));
                choices.push((
                    format!("字幕大小  ·  {}%", self.scale()),
                    Action::Open(Panel::Size),
                ));
                if self.has_local() {
                    choices.push(("清除本地字幕".into(), Action::ClearLocal));
                }
            }
            Panel::Import => {
                choices.push(("载入到上方".into(), Action::LoadLocal(false)));
                choices.push(("载入到下方".into(), Action::LoadLocal(true)));
            }
            Panel::Export => {
                if let Some(catalog) = self.ready() {
                    choices.extend(
                        catalog
                            .tracks()
                            .iter()
                            .enumerate()
                            .map(|(i, t)| (t.title(), Action::Open(Panel::Format(i)))),
                    );
                }
            }
            Panel::Format(i) => {
                for (label, format) in SubtitleFormat::ALL {
                    choices.push((label.into(), Action::Export(i, format)));
                }
            }
            Panel::Primary | Panel::Second => {
                choices.extend(
                    tracks
                        .iter()
                        .enumerate()
                        .map(|(i, t)| (t.title(), Action::Pick(panel == Panel::Second, i))),
                );
            }
            Panel::Delay => {
                choices.extend(
                    OFFSETS
                        .into_iter()
                        .map(|ms| (offset_label(ms), Action::Delay(ms))),
                );
            }
            Panel::Position => choices.extend(
                self.position
                    .get_untracked()
                    .choices()
                    .map(|p| (p.label().into(), Action::Position(p))),
            ),
            Panel::Size => {
                choices.extend(CAPTION_SCALES.map(|s| (format!("{s}%"), Action::Size(s))))
            }
        }
        choices
    }

    pub(super) fn remember_row(self, index: usize) -> bool {
        self.actions
            .with(|a| a.get(index) == Some(&Action::Remember))
    }

    pub(super) fn swap_index(self) -> Option<usize> {
        self.actions
            .with(|a| a.iter().position(|action| *action == Action::Swap))
    }

    pub(super) fn entry(self, index: usize) -> (bool, bool) {
        self.actions.with(|actions| {
            let divider = index > 0 && matches!(actions.get(index), Some(Action::LoadLocal(_)));
            let link = matches!(actions.get(index), Some(Action::Reader | Action::Open(_)));
            (divider, link)
        })
    }

    pub(super) fn trigger(self, panel: Panel) -> Option<usize> {
        self.actions
            .with(|a| a.iter().position(|v| *v == Action::Open(panel)))
    }

    pub(super) fn phone_action(
        self,
        index: usize,
    ) -> Option<(&'static str, &'static str, &'static str)> {
        self.actions.with(|actions| match actions.get(index)? {
            Action::LoadLocal(_) | Action::Open(Panel::Import) => {
                Some(("caption-import", FOLDER, "载入本地字幕"))
            }
            Action::Open(Panel::Export) => Some((
                "caption-export",
                ui_nsh_widgets::icons::DOWNLOAD,
                "导出在线字幕",
            )),
            Action::Reader => Some(("caption-reader", LIST, "字幕列表")),
            Action::Open(Panel::Settings) => Some(("caption-settings", SETTINGS, "字幕设置")),
            _ => None,
        })
    }

    pub(super) fn labels(self, panel: Panel, ctx: crate::policy::UiContext) -> Vec<String> {
        let (labels, actions) = self.options(panel, ctx).into_iter().unzip();
        self.actions.replace(actions);
        labels
    }

    pub(super) fn current(self, panel: Panel) -> Option<usize> {
        let action = match panel {
            Panel::Settings if self.choice.get().primary == Choice::Default => Action::Default,
            Panel::Settings | Panel::Import | Panel::Format(_) | Panel::Export => return None,
            Panel::Delay => Action::Delay(self.delay.get_untracked()),
            Panel::Primary => Action::Pick(false, self.active.get_untracked()?.primary),
            Panel::Second => Action::Pick(true, self.active.get_untracked()?.secondary?),
            Panel::Position => Action::Position(self.position.get_untracked()),
            Panel::Size => Action::Size(self.scale()),
            Panel::Tracks => {
                let active = self.active.get_untracked();
                Action::Mode(CaptionMode::current(
                    active.is_some(),
                    active.is_some_and(|s| s.secondary.is_some()),
                ))
            }
        };
        self.actions.with(|a| a.iter().position(|v| *v == action))
    }
}

fn offset_label(ms: i32) -> String {
    if ms == 0 {
        return "同步".into();
    }
    let direction = if ms > 0 { "延后" } else { "提前" };
    format!("{direction} {} 秒", f64::from(ms.unsigned_abs()) / 1000.)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Default,
    Mode(CaptionMode),
    Pick(bool, usize),
    Swap,
    Remember,
    Export(usize, SubtitleFormat),
    Delay(i32),
    Reader,
    Open(Panel),
    Position(CaptionPosition),
    Size(u16),
    LoadLocal(bool),
    ClearLocal,
    Retry,
}

impl Player {
    pub(super) fn read_tracks(self) {
        let state = self.captions;
        let detail = self.detail.get();
        let clip = self.active_clip();
        state.catalog.set(None);
        self.shell.load(
            state.lookup,
            Priority::Background,
            move |app| Catalog::open(app, &detail, clip).map(Arc::new),
            move |result| {
                state.catalog.set(Some(result.map_err(|_| ())));
                self.sync_captions(state.choice.get());
                self.refresh_caption_menu(None);
            },
        );
    }

    pub(super) fn toggle_captions(self) {
        let state = self.captions;
        let tracks = state.all_tracks();
        if tracks.is_empty() {
            self.subtitle_menu();
            return;
        }
        if state.active.get_untracked().is_some() {
            state.previous.replace(Some(state.choice.get()));
            self.sync_captions(Selection {
                primary: Choice::Off,
                secondary: None,
            });
            self.message("字幕已关闭");
        } else {
            let prefs = self.shell.preferences.get_untracked();
            let mut choice = state.previous.get().unwrap_or_default();
            if choice
                .resolve(
                    &tracks,
                    prefs.subtitle_policy,
                    self.silent_untracked(),
                    prefs.subtitle_languages.as_ref(),
                )
                .is_none()
                && let Some(selected) = Selected::resolve(
                    &tracks.iter().map(Track::language).collect::<Vec<_>>(),
                    prefs.subtitle_languages.as_ref(),
                    media_core::playback::SubtitlePolicy::PreferManual,
                    true,
                )
            {
                choice = Selection::named(&tracks, selected);
            }
            self.sync_captions(choice);
        }
    }

    pub(super) fn subtitle_menu(self) {
        if !self.shell.tv {
            self.show_menu(Menu::Caption(Panel::Tracks));
            return;
        }
        match self.captions.catalog.get_untracked() {
            None => self.message("正在读取字幕目录"),
            Some(Ok(catalog)) if catalog.tracks().is_empty() => {
                self.message(if let Some(local) = self.detail.get().local() {
                    local.missing_subtitles_message()
                } else {
                    "本视频暂无可用字幕"
                })
            }
            _ => self.show_menu(Menu::Caption(Panel::Tracks)),
        }
    }

    pub(in crate::features) fn captions_available(self) -> bool {
        if self.captions.local_count.get() > 0 {
            return true;
        }
        self.captions
            .catalog
            .with(|cat| matches!(cat, Some(Ok(c)) if !c.tracks().is_empty()))
    }

    pub(in crate::features) fn captions_loading(self) -> bool {
        self.captions.catalog.with(Option::is_none)
    }

    pub(in crate::features) fn open_subtitle_menu(self) {
        self.subtitle_menu();
    }

    pub(in crate::features) fn show_transcript(self) {
        if let Some(open) = self.open_subtitles.get()
            && open()
        {
            self.ensure_sidebar_transcript();
            return;
        }
        let state = self.captions;
        if let Some(doc) = state
            .content
            .with_untracked(|c| c.as_ref().map(|c| c.primary.clone()))
        {
            self.open_reader(doc);
        } else if let Some(doc) = state.local_transcript(0) {
            self.open_reader(doc);
        } else if let Some(catalog) = state.ready().filter(|c| !c.tracks().is_empty()) {
            self.shell.load(
                self.reader.load,
                Priority::Interactive,
                move |app| catalog.fetch(app, 0),
                move |result| match result {
                    Ok(doc) => self.open_reader(doc),
                    Err(_) => self.message("字幕未加载，请重试或更换轨道"),
                },
            );
        }
    }

    fn load_local_subtitle(self, lower: bool) {
        let state = self.captions;
        let client = self.shell.client.get();
        state.import.start(async move {
            let request = FilePickRequest::default()
                .max_size(MAX_LOCAL_SUBTITLE_BYTES as u64)
                .filter(FileFilter::new(
                    "字幕文件",
                    ["vtt", "srt", "ass", "ssa", "json", "bcc", "subtitle"],
                ));
            let Some(file) = crate::kit::files::pick(request).await.into_iter().next() else {
                return;
            };
            if file.status != PickedStatus::Read {
                self.message("请选择 4 MiB 以内的可读字幕文件");
                return;
            }
            let name = file.name.clone();
            let result = client
                .read_local(move |app| parse_local_subtitle(app, &name, file.data.bytes()))
                .await;
            match result {
                Ok((track, doc)) => {
                    let local_index = state.local.with(|local| {
                        if let Some(index) =
                            local.iter().position(|(existing, _)| existing == &track)
                        {
                            local[index].1 = doc;
                            return index;
                        }
                        local.push((track.clone(), doc));
                        state.local_count.set(local.len());
                        local.len() - 1
                    });
                    let tracks = state.all_tracks();
                    let index = state.ready().map_or(0, |c| c.tracks().len()) + local_index;
                    let selected = state.active.get_untracked().map_or(
                        Selected {
                            primary: index,
                            secondary: None,
                        },
                        |s| s.pick(lower, index),
                    );
                    self.sync_captions(Selection::named(&tracks, selected));
                    self.message(format!("已载入本地字幕：{}", track.label));
                }
                Err(error) => self.message(describe(&error)),
            }
        });
    }

    fn clear_local_subtitles(self) {
        let state = self.captions;
        if !state.has_local() {
            return;
        }
        state.local.replace(Vec::new());
        state.local_count.set(0);
        let mut choice = state.choice.get();
        if matches!(&choice.primary, Choice::Named(track) if track.local) {
            choice.primary = Choice::Default;
        }
        if choice.secondary.as_ref().is_some_and(|track| track.local) {
            choice.secondary = None;
        }
        state.active.set(None);
        state.content.set(None);
        self.sync_captions(choice);
        self.message("已清除本地字幕");
    }

    fn refresh_caption_menu(self, focus: Option<usize>) {
        if self.active_menu_untracked() == Some(Menu::Caption(Panel::Tracks)) {
            self.show_menu_at(Menu::Caption(Panel::Tracks), focus);
            self.captions.menu_change.set(());
        }
    }

    pub(super) fn remembered(self) -> bool {
        self.captions.pending.with(|pending| match pending {
            Some(languages) => languages.is_some(),
            None => self
                .shell
                .preferences
                .with(|p| p.subtitle_languages.is_some()),
        })
    }

    fn save_languages(self, value: Option<Languages>) {
        let state = self.captions;
        let saving = state.pending.with_untracked(Option::is_some);
        state.pending.set(Some(value));
        if saving {
            return;
        }
        self.levels.flush_volume();
        let client = self.shell.client.get();
        state.save.start(async move {
            while let Some(value) = state.pending.get_untracked() {
                let expected = client.preferences();
                if expected.subtitle_languages == value {
                    break;
                }
                let mut next = expected.clone();
                next.subtitle_languages = value.clone();
                let saved = client.update_preferences(expected, next).await;
                self.shell.preferences.set(client.preferences());
                if let Err(error) = saved {
                    self.message(describe(&error));
                }
                if state.pending.get_untracked() == Some(value) {
                    break;
                }
            }
            state.pending.set(None);
        });
    }

    fn export_caption(self, index: usize, format: SubtitleFormat) {
        let Some(catalog) = self.captions.ready() else {
            return;
        };
        let Some(track) = catalog.tracks().get(index) else {
            return;
        };
        let filename = ui_model::export::subtitle_filename(
            Some(&self.playback_title()),
            self.detail.get().video.bvid.as_str(),
            &track.label,
            track.automatic,
            format.extension(),
        );
        let client = self.shell.client.get();
        self.captions.export.start(async move {
            let result = client
                .read(Priority::Interactive, move |app| {
                    catalog.export(app, index, format)
                })
                .await;
            match result {
                Err(error) => self.message(describe(&error)),
                Ok(text) => match host::call_unbounded(
                    host::EXPORT_SUBTITLE,
                    json!({"filename":filename,"text":text}),
                )
                .await
                {
                    Ok(serde_json::Value::Bool(true)) => self.message("字幕已导出"),
                    Ok(serde_json::Value::Bool(false)) => {}
                    _ => self.message("字幕导出失败"),
                },
            }
        });
    }

    pub(super) fn choose_caption(self, index: usize) {
        let state = self.captions;
        let Some(action) = state.actions.with(|a| a.get(index).copied()) else {
            return;
        };
        if !matches!(
            action,
            Action::Open(_)
                | Action::Mode(_)
                | Action::Pick(..)
                | Action::Swap
                | Action::Remember
                | Action::Delay(_)
        ) {
            self.set_surface(PlayerSurface::None);
        }
        let tracks = state.all_tracks();
        let active = state.active.get_untracked();
        let languages = || tracks.iter().map(Track::language).collect::<Vec<_>>();
        let choice = match action {
            Action::Retry => {
                self.read_tracks();
                self.message("正在重新读取字幕目录");
                return;
            }
            Action::LoadLocal(lower) => return self.load_local_subtitle(lower),
            Action::Export(i, format) => return self.export_caption(i, format),
            Action::ClearLocal => return self.clear_local_subtitles(),
            Action::Default => Selection::default(),
            Action::Mode(mode) => {
                if mode == CaptionMode::Dual && tracks.len() < 2 {
                    self.message("双语需要两条字幕，可载入本地字幕");
                    return;
                }
                let prefs = self.shell.preferences.get_untracked();
                match Selected::with_mode(
                    mode,
                    &languages(),
                    prefs.subtitle_languages.as_ref(),
                    active,
                ) {
                    Some(selected) => Selection::named(&tracks, selected),
                    None => Selection {
                        primary: Choice::Off,
                        secondary: None,
                    },
                }
            }
            Action::Pick(lower, i) => {
                let Some(s) = active.filter(|_| i < tracks.len()) else {
                    return;
                };
                self.show_menu(Menu::Caption(Panel::Tracks));
                Selection::named(&tracks, s.pick(lower, i))
            }
            Action::Swap => {
                let Some(s) = active else { return };
                let Some(second) = s.secondary else { return };
                Selection::named(&tracks, s.pick(false, second))
            }
            Action::Remember => {
                let saved = if self.remembered() {
                    None
                } else {
                    active.and_then(|s| s.languages(&languages()))
                };
                self.save_languages(saved);
                return;
            }
            Action::Open(panel) => {
                self.show_menu(Menu::Caption(panel));
                return;
            }
            Action::Position(position) => {
                state.position.set(position);
                return;
            }
            Action::Size(scale) => {
                state
                    .scales
                    .with(|scales| scales.set(self.is_fullscreen_untracked(), scale));
                self.draw_layers(self.position());
                return;
            }
            Action::Delay(ms) => {
                state.delay.set(ms);
                self.draw_layers(self.position());
                self.show_menu(Menu::Caption(Panel::Tracks));
                return;
            }
            Action::Reader => return self.show_transcript(),
        };
        self.apply_caption_choice(choice, true);
    }

    pub(super) fn mute_changed(self) {
        if self.captions.choice.with(|c| c.primary == Choice::Default) {
            self.sync_captions(self.captions.choice.get());
        }
    }

    fn sync_captions(self, choice: Selection) {
        self.apply_caption_choice(choice, false)
    }

    fn apply_caption_choice(self, choice: Selection, manual: bool) {
        let state = self.captions;
        let tracks = state.all_tracks();
        if tracks.is_empty() && state.ready().is_none() {
            return;
        }
        let prefs = self.shell.preferences.get_untracked();
        let selected = choice.resolve(
            &tracks,
            prefs.subtitle_policy,
            self.silent_untracked(),
            prefs.subtitle_languages.as_ref(),
        );
        state.load.cancel();
        let Some(selected) = selected else {
            state.choice.replace(choice);
            state.active.set(None);
            state.content.set(None);
            self.draw_layers(self.position());
            self.refresh_caption_menu(None);
            return;
        };
        let remember = manual && matches!(choice.primary, Choice::Named(_));
        let finish = move |actual: Selected, primary, secondary| {
            if state
                .active
                .get_untracked()
                .is_some_and(|s| s.primary != actual.primary)
            {
                self.close_reader();
            }
            state.choice.replace(choice);
            state.active.set(Some(actual));
            state.content.set(Some(Captions { primary, secondary }));
            self.draw_layers(self.position());
            if remember
                && actual == selected
                && self.remembered()
                && let Some(languages) =
                    actual.languages(&tracks.iter().map(Track::language).collect::<Vec<_>>())
            {
                self.save_languages(Some(languages));
            }
            self.refresh_caption_menu(Some(self.item.get_untracked()));
        };
        let primary_local = state.local_transcript(selected.primary);
        let secondary_local = selected.secondary.and_then(|i| state.local_transcript(i));
        let catalog = state.ready();
        if let Some(ref primary) = primary_local
            && (selected.secondary.is_none() || secondary_local.is_some())
        {
            finish(selected, primary.clone(), secondary_local);
            return;
        }
        let Some(catalog) = catalog else {
            return;
        };
        self.shell.load(
            state.load,
            Priority::Interactive,
            move |app| {
                let primary = match primary_local {
                    Some(doc) => doc,
                    None => catalog.fetch(app, selected.primary)?,
                };
                let secondary = match (selected.secondary, secondary_local) {
                    (Some(_), Some(doc)) => Ok(Some(doc)),
                    (Some(i), None) => catalog.fetch(app, i).map(Some),
                    (None, _) => Ok(None),
                };
                Ok((primary, secondary))
            },
            move |result| {
                let Ok((primary, secondary)) = result else {
                    self.message("字幕未加载，请重试或更换轨道");
                    return;
                };
                let mut actual = selected;
                let secondary = secondary.unwrap_or_else(|_| {
                    actual.secondary = None;
                    self.message("下方字幕不可用，保留上方字幕");
                    None
                });
                finish(actual, primary, secondary);
            },
        );
    }
}
