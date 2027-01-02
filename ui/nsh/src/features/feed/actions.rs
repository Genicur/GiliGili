use super::*;
use crate::theme::icons;
use crate::{
    kit::picker::{Prompt, filter_dialog},
    picker::{Choice, Picker},
};
use app_core::{
    VideoCard,
    feed::preferences::{append_keywords, contains_keyword},
    video::VideoTarget,
};
use nsh_client::{
    catalog::{
        engagement,
        feed::{self as feed_api, FeedbackReceipt, FeedbackTarget},
    },
    playlist::Start,
    preferences::feed::{Change as FeedChange, MAX_INPUT, TextField},
};
use nsh_core::element::{ClipboardWrite, set_clipboard_text};
use std::num::NonZeroU64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Author,
    NotInterested,
    FeedbackReason(usize),
    FilterMenu,
    Hide,
    FilterTitle,
    FilterCategory(usize),
    Queue,
    PlayFromHere,
    Listen,
    Preview,
    CopyLink,
    Retry,
    Later(NonZeroU64),
    RemoveLater(NonZeroU64),
    Favorite(NonZeroU64),
    ToggleFolder(NonZeroU64, usize),
    RetryFolders(NonZeroU64),
    DeleteCloudHistory,
    Login,
    Disabled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Main,
    Reasons(usize),
    Folders(usize),
    Filter(usize),
    TitleKeyword(usize, usize),
}

#[derive(Clone, Copy)]
struct Menu {
    owner: Owner,
    browser: Browser,
    picker: Picker,
    card: Stored<VideoCard>,
    source: Stored<Rc<Card>>,
    request: Task,
    options: Stored<Vec<Action>>,
    reasons: Stored<Vec<(String, FeedbackTarget)>>,
    folders: Stored<Option<(VideoTarget, Vec<engagement::Folder>)>>,
    categories: Stored<Vec<String>>,
    step: Stored<Step>,
    busy: Stored<bool>,
    later: Stored<Option<Action>>,
    keyword_open: Signal<bool>,
    keyword_draft: Signal<String>,
    keyword_error: Signal<Option<&'static str>>,
    keyword_input: ElementRef,
    epoch: u64,
}

impl Browser {
    pub(super) fn options(self, i: usize) {
        if self.shell.family == UiFamily::Phone
            && self.route.with_untracked(discovery::active)
            && self
                .rows
                .with(|r| r.items.get(i).and_then(|c| c.active_live_room()).is_some())
        {
            self.sheet.set(Some(Sheet::Card(i)));
            return;
        }
        if self.history.toggle(self, i) || self.favorites.toggle(self, i) {
            return;
        }
        if self.watch_later_batch.toggle(self, i) {
            return;
        }
        if self.cloud_history.toggle(self, i) {
            return;
        }
        if self
            .route
            .with_untracked(|r| matches!(r, Browse::History(_)))
        {
            self.ask_remove(i);
        } else if self.rows.with(|r| {
            r.items
                .get(i)
                .is_some_and(|c| r.follows.contains_key(&c.target.key()))
        }) {
            self.focus.set(Focus::Card(i));
            self.sheet.set(Some(Sheet::Follow(i)));
        } else if self.rows.with(|r| {
            r.items.get(i).is_some_and(|c| {
                matches!(c.target, Target::Online(_))
                    && !self
                        .dismissed
                        .with_untracked(|map| map.contains_key(&c.target.key()))
            })
        }) {
            self.focus.set(Focus::Card(i));
            self.sheet.set(Some(Sheet::Card(i)));
        }
    }

    pub(super) fn dismiss_recommendation(self, key: String, receipt: Option<FeedbackReceipt>) {
        self.dismissed.update(|map| {
            map.insert(key, receipt);
        });
    }

    pub(super) fn undo_dismiss(self, key: String) {
        let Some(receipt) = self.dismissed.with_untracked(|map| map.get(&key).cloned()) else {
            return;
        };
        let Some(receipt) = receipt else {
            self.dismissed.update(|map| {
                map.remove(&key);
            });
            self.notify("已恢复推荐");
            return;
        };
        let client = self.shell.client.get();
        let owner = self.shell.owner;
        self.undo_request.start(async move {
            let result = client
                .write(move |app| feed_api::undo_feedback(app, &receipt))
                .await;
            if !owner.is_live() {
                return;
            }
            match result {
                Ok(()) => {
                    self.dismissed.update(|map| {
                        map.remove(&key);
                    });
                    self.notify("已撤销反馈");
                }
                Err(error) => self.notify(error.to_string()),
            }
        });
    }

    pub(super) fn copy(self, value: String) {
        let result = set_clipboard_text(value);
        self.shell.owner.run(|| {
            spawn(async move {
                self.notify(match result.await {
                    ClipboardWrite::Written => "已复制",
                    ClipboardWrite::Requested => "已请求复制",
                    ClipboardWrite::Failed => "无法复制",
                });
            });
        });
    }

    pub(super) fn notify(self, message: impl Into<String>) {
        self.banner.set(Some(message.into()));
        self.banner_timeout.start(async move {
            timer(std::time::Duration::from_secs(2)).await;
            self.banner.set(None);
        });
    }
}

pub(super) fn page(b: Browser, index: usize) -> View {
    let item = b.rows.with(|r| r.items.get(index).cloned());
    if let Some(source) = &item
        && source.active_live_room().is_some()
        && b.shell.family == UiFamily::Phone
    {
        return discovery::menu(b, source.clone());
    }
    let Some((source, card)) = item.and_then(|c| Some((c.clone(), c.preview()?))) else {
        return playlist::page(b, Some(index));
    };
    card_menu(b, source, card)
}

pub(super) fn card_menu(b: Browser, source: Rc<Card>, card: VideoCard) -> View {
    let title = card.title.clone();
    let panel = Menu {
        owner: Owner::current(),
        browser: b,
        picker: Picker::for_shell(b.shell),
        card: stored(card),
        source: stored(source),
        options: stored(Vec::new()),
        reasons: stored(Vec::new()),
        folders: stored(None),
        categories: stored(Vec::new()),
        step: stored(Step::Main),
        request: Task::new(),
        busy: stored(false),
        later: stored(None),
        keyword_open: signal(false),
        keyword_draft: signal(String::new()),
        keyword_error: signal(None),
        keyword_input: element_ref(),
        epoch: b.shell.identity_epoch.get_untracked(),
    };
    panel.load(0);
    on_back_press(move || {
        panel.back();
        true
    });
    b.shell.on_key(move |key| {
        b.shell.note_key_event(key);
        if panel.keyword_open.get_untracked() {
            if panel.busy.get() {
                return;
            }
            match key {
                "ok" if b.shell.caps.fullscreen_input => panel.keyword_input.focus(),
                "ok" | "down" => panel.submit_title_filter(&panel.keyword_draft.get_untracked()),
                "back" => panel.back(),
                _ => {}
            }
        } else {
            panel.picker.key(key, || panel.back(), |i| panel.select(i));
        }
    });
    view()
        .absolute()
        .inset_0()
        .test_id("card-actions")
        .child(
            panel
                .picker
                .view(move || panel.back(), move |i| panel.select(i))
                .accessibility_elements_hidden(move || panel.keyword_open.get()),
        )
        .child(dynamic(move || {
            if !panel.keyword_open.get() {
                return None;
            }
            let card_title = title.clone();
            Some(filter_dialog(
                b.shell,
                panel.keyword_draft,
                "card-filter-input",
                Prompt::Save("添加标题屏蔽词", MAX_INPUT, panel.keyword_input),
                move || {
                    panel
                        .keyword_error
                        .get()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("逗号分隔 · {card_title}"))
                },
                move || panel.back(),
                move |value| panel.submit_title_filter(value),
            ))
        }))
}

impl Menu {
    fn set(self, title: impl Into<String>, rows: Vec<(Action, Choice)>, focus: usize) {
        let (actions, entries) = rows.into_iter().unzip();
        self.options.replace(actions);
        self.picker.set_back(!matches!(self.step.get(), Step::Main));
        self.picker.set(title, entries, Some(focus));
    }

    fn in_watch_later(self) -> bool {
        matches!(
            self.browser.sheet.get_untracked(),
            Some(Sheet::MineCard(mine::Rail::Later, _))
        ) || self.browser.route.with_untracked(library::watch_later)
    }

    fn load(self, focus: usize) {
        let shell = self.browser.shell;
        if !shell.caps.secure_storage {
            return self.show(focus);
        }
        let watch_later = self.in_watch_later();
        self.busy.replace(true);
        self.picker.set_back(false);
        self.picker.set(
            "视频操作",
            vec![Choice::new("正在读取账号…", "", false)],
            None,
        );
        shell.load(
            self.request,
            Priority::Interactive,
            engagement::interaction_account,
            move |result| {
                self.later.replace(Some(match result {
                    Ok(uid) if watch_later || self.source.with(|card| {
                        matches!(&card.target, Target::Online(link) if link.id.bvid().is_some_and(|key| self.browser.later.saved(self.browser, self.epoch, &key)))
                    }) => Action::RemoveLater(uid),
                    Ok(uid) => Action::Later(uid),
                    Err(RequestError::SignIn(_)) => Action::Login,
                    Err(_) => Action::Retry,
                }));
                self.busy.replace(false);
                self.show(focus);
            },
        );
    }

    fn show(self, focus: usize) {
        self.step.replace(Step::Main);
        self.folders.replace(None);
        let mut rows = Vec::new();
        let card = self.card.get();
        let watch_later = self.in_watch_later();
        let shell = self.browser.shell;
        let tv = shell.policy_untracked().is_tv();
        let in_mine = matches!(
            self.browser.sheet.get_untracked(),
            Some(Sheet::MineCard(..))
        );
        let in_recommended =
            self.browser.route.with_untracked(Browse::tab) == Some(Home::Recommended);
        let removing_watch_later = self
            .source
            .with(|card| self.browser.is_watch_later_removing_untracked(&card.target));
        let later_entry = self.later.get().map(|action| {
            if removing_watch_later {
                return (
                    Action::Disabled,
                    Choice::disabled("正在移出稍后再看", "").icon(icons::WATCH_LATER),
                );
            }
            let detail = match action {
                Action::Login if crate::terminal() => "v · 请先登录主账号",
                Action::Login => "请先登录主账号",
                Action::Retry => "重试读取账号",
                _ if crate::terminal() => "v",
                _ => "",
            };
            let title = if watch_later || matches!(action, Action::RemoveLater(_)) {
                "移出稍后再看"
            } else {
                "加入稍后再看"
            };
            (
                action,
                Choice::new(title, detail, false).icon(icons::WATCH_LATER),
            )
        });
        let favorite_entry = self.later.get().and_then(|action| match action {
            Action::Later(uid) | Action::RemoveLater(uid) => Some((
                Action::Favorite(uid),
                Choice::new("收藏", "", false)
                    .icon(icons::STAR)
                    .submenu(true),
            )),
            Action::Login => Some((
                Action::Login,
                Choice::new("收藏", "请先登录主账号", false).icon(icons::STAR),
            )),
            Action::Retry => Some((
                Action::Retry,
                Choice::new("收藏", "重试读取账号", false).icon(icons::STAR),
            )),
            _ => None,
        });
        if watch_later && let Some(entry) = later_entry.clone() {
            rows.push(entry);
        }
        if self.browser.route.with_untracked(library::cloud_history)
            && self.source.with(|c| c.history_key.is_some())
        {
            rows.push((
                Action::DeleteCloudHistory,
                Choice::new("删除此条云端历史", "", false).icon(icons::ERASE),
            ));
        }
        if tv && card.owner_id.is_some() {
            rows.push((
                Action::Author,
                Choice::new("进入 UP 主空间", card.owner, false).icon(icons::PROFILE),
            ));
        }
        if crate::terminal()
            && self.browser.can_preview()
            && matches!(self.browser.sheet.get_untracked(), Some(Sheet::Card(_)))
        {
            rows.push((
                Action::Preview,
                Choice::new("视频速览", "i", false).icon(icons::PLAY),
            ));
        }
        if shell.caps.online_audio {
            rows.push((
                Action::Listen,
                Choice::new("听视频", "", false).icon(icons::HEADSET),
            ));
        }
        if !in_mine && (tv || self.browser.phone_collection()) {
            rows.push((
                Action::Queue,
                Choice::new("播放列表", "", false).icon(icons::PLAYLIST),
            ));
        } else if !tv && !in_mine && !in_recommended {
            rows.push((
                Action::PlayFromHere,
                Choice::new("从这里连播", "", false).icon(icons::PLAYLIST),
            ));
        }
        if !watch_later && let Some(entry) = later_entry {
            rows.push(entry);
        }
        if let Some(entry) = favorite_entry {
            rows.push(entry);
        }
        if !tv && in_recommended && !in_mine {
            let has_reasons = feed_api::card_feedback(&self.source.get())
                .app
                .is_some_and(|menu| !menu.reasons.is_empty());
            let detail = if has_reasons {
                "选择减少推荐原因"
            } else {
                "减少此类推荐"
            };
            rows.push((
                Action::NotInterested,
                Choice::new("不感兴趣", detail, false)
                    .icon(icons::DISLIKE)
                    .submenu(has_reasons),
            ));
        }
        if self.browser.route.with_untracked(Browse::filters_creators) {
            rows.push((
                Action::FilterMenu,
                Choice::new("屏蔽与过滤", "仅本机", false)
                    .icon(icons::FUNNEL)
                    .submenu(true),
            ));
        }
        if shell.caps.clipboard && !tv {
            rows.push((
                Action::CopyLink,
                Choice::new("复制链接", if crate::terminal() { "y" } else { "" }, false)
                    .icon(icons::LINK),
            ));
        }
        self.set(card.title, rows, focus);
    }

    fn back(self) {
        if self.keyword_open.get_untracked() {
            if self.busy.get() {
                return;
            }
            self.keyword_open.set(false);
            self.keyword_draft.set(String::new());
            self.keyword_error.set(None);
            dismiss_keyboard();
            if let Step::TitleKeyword(origin, filter_focus) = self.step.get() {
                self.show_filter(origin, filter_focus);
            } else {
                self.show(0);
            }
            return;
        }
        match self.step.get() {
            Step::Main => {
                self.request.cancel();
                self.browser.sheet.set(None);
            }
            Step::Reasons(origin) | Step::Filter(origin) => {
                if !self.busy.get() {
                    self.show(origin);
                }
            }
            Step::Folders(origin) => {
                if self.busy.get() && self.folders.with(|slot| slot.is_some()) {
                    return;
                }
                self.request.cancel();
                self.busy.replace(false);
                self.folders.replace(None);
                self.show(origin);
            }
            Step::TitleKeyword(origin, filter_focus) => {
                if !self.busy.get() {
                    self.show_filter(origin, filter_focus);
                }
            }
        }
    }

    fn select(self, i: usize) {
        if self.busy.get() {
            return;
        }
        let Some(action) = self.options.with(|v| v.get(i).copied()) else {
            return;
        };
        let b = self.browser;
        match action {
            Action::Retry => self.load(i),
            Action::FilterMenu => self.show_filter(i, 0),
            Action::Hide => self.hide(),
            Action::FilterTitle => {
                let origin = match self.step.get() {
                    Step::Filter(origin) => origin,
                    _ => 0,
                };
                self.step.replace(Step::TitleKeyword(origin, i));
                self.keyword_draft.set(String::new());
                self.keyword_error.set(None);
                self.keyword_open.set(true);
            }
            Action::FilterCategory(idx) => self.add_category_filter(idx),
            Action::NotInterested => self.choose_not_interested(i),
            Action::FeedbackReason(idx) => {
                if let Some((_, target)) = self.reasons.with(|list| list.get(idx).cloned()) {
                    self.submit_not_interested(Some(target));
                }
            }
            Action::Login => b.sheet.set(Some(Sheet::Account)),
            Action::Later(uid) => self.later(uid, false),
            Action::RemoveLater(uid) => self.later(uid, true),
            Action::Favorite(uid) => self.open_folders(uid, i),
            Action::RetryFolders(uid) => {
                let origin = match self.step.get() {
                    Step::Folders(origin) => origin,
                    _ => 0,
                };
                self.open_folders(uid, origin);
            }
            Action::ToggleFolder(uid, idx) => self.toggle_folder(uid, idx),
            Action::DeleteCloudHistory => {
                if let Some(key) = self.source.with(|c| c.history_key.clone()) {
                    b.sheet.set(None);
                    b.cloud_history.delete_single(b, key);
                }
            }
            Action::CopyLink => {
                if let Target::Online(link) = self.source.with(|c| c.target.clone()) {
                    b.sheet.set(None);
                    b.copy(link.to_url().into());
                }
            }
            Action::Preview => {
                if let Some(Sheet::Card(index)) = b.sheet.get_untracked()
                    && b.rows.with(|r| {
                        r.items
                            .get(index)
                            .is_some_and(|item| self.source.with(|card| Rc::ptr_eq(item, card)))
                    })
                {
                    b.open_preview(index);
                }
            }
            Action::Listen => {
                let (target, preview) = self.source.with(|c| {
                    (
                        c.target.clone(),
                        detail::AudioPreview {
                            title: c.display_title().into_owned(),
                            cover: nsh_client::catalog::thumbnail(c.cover.as_deref(), 160),
                        },
                    )
                });
                b.sheet.set(None);
                b.detail.listen(target, Some(preview));
            }
            Action::Author => {
                if let Some(uid) = self.card.with(|c| c.owner_id) {
                    b.sheet.set(None);
                    b.open(Target::Creator(uid.into()));
                }
            }
            Action::Queue => {
                let source = self.source.get();
                let index = b
                    .rows
                    .with(|rows| rows.items.iter().position(|item| Rc::ptr_eq(item, &source)));
                if let Some(index) = index {
                    b.offer_queue(Some(index));
                } else {
                    b.sheet.set(None);
                    b.notify("列表已更新，请重新选择");
                }
            }
            Action::PlayFromHere => self.play_from_here(),
            Action::Disabled => {}
        }
    }

    fn play_from_here(self) {
        let b = self.browser;
        let source = self.source.get();
        let index = b
            .rows
            .with(|rows| rows.items.iter().position(|item| Rc::ptr_eq(item, &source)));
        let Some(index) = index else {
            b.sheet.set(None);
            b.notify("列表已更新，请重新选择");
            return;
        };
        let entries = b.playlist_entries(Some(index));
        let remember = b.shell.preferences.with_untracked(|p| p.remember());
        let sync = b.shell.preferences.with_untracked(|p| p.watch_sync);
        let from_watch_later = b.route.with_untracked(library::watch_later);
        self.busy.replace(true);
        b.shell.load(
            self.request,
            Priority::Interactive,
            move |app| entries.start(app, Start::Here, remember, sync),
            move |result| {
                self.busy.replace(false);
                match result {
                    Ok(mut queue) => {
                        queue.watch_later = from_watch_later;
                        b.sheet.set(None);
                        b.detail.start_queue(queue);
                    }
                    Err(err) => self.finish(Err(err)),
                }
            },
        );
    }

    fn open_folders(self, uid: NonZeroU64, origin: usize) {
        let shell = self.browser.shell;
        if shell.identity_epoch.get_untracked() != self.epoch {
            self.finish(Err(RequestError::Unavailable(
                "账号已切换，请重新选择".into(),
            )));
            return;
        }
        let Target::Online(link) = self.source.with(|card| card.target.clone()) else {
            return;
        };
        self.step.replace(Step::Folders(origin));
        self.folders.replace(None);
        self.busy.replace(true);
        self.options.replace(Vec::new());
        self.picker.set_back(true);
        self.picker.set(
            "收藏夹",
            vec![Choice::new("正在加载收藏夹…", "", false)],
            None,
        );
        shell.load(
            self.request,
            Priority::Interactive,
            move |app| engagement::card_folders(app, &link.id, uid),
            move |result| {
                if shell.identity_epoch.get_untracked() != self.epoch {
                    return;
                }
                self.busy.replace(false);
                match result {
                    Ok((target, folders)) => {
                        if folders.is_empty() {
                            self.show(origin);
                            self.browser.notify("当前账号没有收藏夹");
                            return;
                        }
                        let rows: Vec<_> = folders
                            .iter()
                            .enumerate()
                            .map(|(idx, folder)| {
                                let detail = if folder.selected {
                                    "移出"
                                } else if folder.full {
                                    "已满"
                                } else {
                                    "加入"
                                };
                                (
                                    Action::ToggleFolder(uid, idx),
                                    Choice::new(folder.name.clone(), detail, folder.selected)
                                        .icon(icons::FOLDER),
                                )
                            })
                            .collect();
                        self.folders.replace(Some((target, folders)));
                        self.set("收藏夹", rows, 0);
                    }
                    Err(RequestError::SignIn(_)) => {
                        self.browser.sheet.set(Some(Sheet::Account));
                    }
                    Err(_) => {
                        self.set(
                            "收藏夹",
                            vec![(
                                Action::RetryFolders(uid),
                                Choice::new("收藏夹加载失败", "点此重试", false)
                                    .icon(icons::REFRESH),
                            )],
                            0,
                        );
                    }
                }
            },
        );
    }

    fn toggle_folder(self, uid: NonZeroU64, idx: usize) {
        let shell = self.browser.shell;
        if shell.identity_epoch.get_untracked() != self.epoch {
            self.finish(Err(RequestError::Unavailable(
                "账号已切换，请重新选择".into(),
            )));
            return;
        }
        let Some((target, folder)) = self.folders.with(|slot| {
            let (target, list) = slot.as_ref()?;
            Some((target.clone(), list.get(idx)?.clone()))
        }) else {
            return;
        };
        if !folder.selected && folder.full {
            self.browser.notify("该收藏夹已满");
            return;
        }
        self.busy.replace(true);
        let client = shell.client.get();
        self.request.start(async move {
            let result = client
                .write(move |app| {
                    engagement::toggle_card_folder(app, &target, folder.id, folder.selected, uid)
                })
                .await;
            if shell.identity_epoch.get_untracked() != self.epoch {
                return;
            }
            self.finish(result.map(|added| {
                if added {
                    "已加入收藏夹"
                } else {
                    "已移出收藏夹"
                }
            }));
        });
    }

    fn show_filter(self, origin: usize, focus: usize) {
        self.step.replace(Step::Filter(origin));
        let card = self.card.get();
        let mut categories = Vec::new();
        for name in feed_api::card_feedback(&self.source.get()).categories {
            let trimmed = name.trim();
            if !trimmed.is_empty()
                && !categories
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                categories.push(trimmed.to_owned());
            }
        }
        let saved_categories = self
            .browser
            .shell
            .preferences
            .with_untracked(|p| p.feed.filters.categories.clone());
        let mut rows = Vec::new();
        if card.owner_id.is_some() {
            rows.push((
                Action::Hide,
                Choice::new("屏蔽这位 UP 主", card.owner, false).icon(icons::BLOCK),
            ));
        }
        rows.push((
            Action::FilterTitle,
            Choice::new("按标题关键词过滤", "添加本机屏蔽词", false).icon(icons::KEYWORD),
        ));
        for (idx, name) in categories.iter().enumerate() {
            let already = contains_keyword(&saved_categories, name);
            rows.push((
                Action::FilterCategory(idx),
                Choice::new(
                    format!("过滤「{name}」分区"),
                    if already {
                        "已过滤"
                    } else {
                        "本机隐藏该分区"
                    },
                    already,
                )
                .icon(icons::VIEW_GRID),
            ));
        }
        self.categories.replace(categories);
        self.set("屏蔽与过滤", rows, focus);
    }

    fn submit_title_filter(self, raw: &str) {
        if self.busy.get() {
            return;
        }
        let mut added = Vec::new();
        append_keywords(&mut added, raw);
        if added.is_empty() {
            self.keyword_error.set(Some("请输入要过滤的关键词"));
            return;
        }
        let shell = self.browser.shell;
        let prefs = shell.preferences.with_untracked(|p| p.feed.clone());
        added.retain(|word| !contains_keyword(&prefs.filters.titles, word));
        if added.is_empty() {
            self.keyword_error.set(Some("该关键词已在过滤规则中"));
            return;
        }
        let mut merged = prefs.filters.titles.clone();
        merged.extend(added.iter().cloned());
        let value = merged.join(",");
        self.busy.replace(true);
        self.keyword_error.set(None);
        let client = shell.client.get();
        let owner = self.owner;
        self.request.start(async move {
            let result = client
                .edit_feed(prefs, FeedChange::Text(TextField::Titles, value))
                .await;
            if !owner.is_live() {
                return;
            }
            self.busy.replace(false);
            match result {
                Ok(next) => {
                    shell.preferences.set(next);
                    self.keyword_open.set(false);
                    self.keyword_draft.set(String::new());
                    dismiss_keyboard();
                    self.browser.feed_filter_added(added, Vec::new());
                    self.finish(Ok("已添加标题过滤词"));
                }
                Err(message) => self.keyword_error.set(Some(message)),
            }
        });
    }

    fn add_category_filter(self, idx: usize) {
        let Some(category) = self.categories.with(|list| list.get(idx).cloned()) else {
            return;
        };
        let shell = self.browser.shell;
        let prefs = shell.preferences.with_untracked(|p| p.feed.clone());
        if contains_keyword(&prefs.filters.categories, &category) {
            self.finish(Ok("该分区已在过滤规则中"));
            return;
        }
        let mut merged = prefs.filters.categories.clone();
        merged.push(category.clone());
        let value = merged.join(",");
        self.busy.replace(true);
        let client = shell.client.get();
        let owner = self.owner;
        self.request.start(async move {
            let result = client
                .edit_feed(prefs, FeedChange::Text(TextField::Categories, value))
                .await;
            if !owner.is_live() {
                return;
            }
            self.busy.replace(false);
            match result {
                Ok(next) => {
                    shell.preferences.set(next);
                    self.browser
                        .feed_filter_added(Vec::new(), vec![category.clone()]);
                    self.browser.sheet.set(None);
                    self.browser.notify(format!("已过滤「{category}」分区"));
                }
                Err(message) => self.finish(Err(RequestError::Unavailable(message.into()))),
            }
        });
    }

    fn later(self, uid: NonZeroU64, remove: bool) {
        let shell = self.browser.shell;
        if shell.identity_epoch.get_untracked() != self.epoch {
            self.finish(Err(RequestError::Unavailable(
                "账号已切换，请重新选择".into(),
            )));
            return;
        }
        let Target::Online(link) = self.source.with(|card| card.target.clone()) else {
            return;
        };
        self.browser.sheet.set(None);
        self.browser
            .later
            .set(self.browser, link.id, uid, remove, true);
    }
    fn choose_not_interested(self, menu_index: usize) {
        let meta = feed_api::card_feedback(&self.source.get());
        if let Some(app_menu) = meta.app
            && !app_menu.reasons.is_empty()
        {
            let entries: Vec<_> = app_menu
                .reasons
                .iter()
                .cloned()
                .map(|reason| {
                    let label = reason.label.clone();
                    (label, FeedbackTarget::App(app_menu.clone(), reason))
                })
                .collect();
            let rows: Vec<_> = entries
                .iter()
                .enumerate()
                .map(|(idx, (label, _))| {
                    (
                        Action::FeedbackReason(idx),
                        Choice::new(label.clone(), "", false).icon(icons::DISLIKE),
                    )
                })
                .collect();
            self.reasons.replace(entries);
            self.step.replace(Step::Reasons(menu_index));
            self.set("选择不感兴趣的原因", rows, 0);
            return;
        }
        self.submit_not_interested(meta.aid.map(FeedbackTarget::WebDislike));
    }

    fn submit_not_interested(self, target: Option<FeedbackTarget>) {
        let shell = self.browser.shell;
        if shell.identity_epoch.get_untracked() != self.epoch {
            self.finish(Err(RequestError::Unavailable(
                "账号已切换，请重新选择".into(),
            )));
            return;
        }
        let key = self.source.with(|card| card.target.key());
        let Some(target) = target else {
            self.browser.dismiss_recommendation(key, None);
            self.finish(Ok("已减少类似推荐"));
            return;
        };
        let allow_local_fallback = matches!(target, FeedbackTarget::WebDislike(_));
        self.busy.replace(true);
        let client = shell.client.get();
        self.request.start(async move {
            let result = client
                .write(move |app| feed_api::submit_feedback(app, &target))
                .await;
            if shell.identity_epoch.get_untracked() != self.epoch {
                return;
            }
            match result {
                Ok(receipt) => {
                    self.browser.dismiss_recommendation(key, Some(receipt));
                    self.finish(Ok("已减少类似推荐"));
                }
                Err(RequestError::SignIn(_)) if allow_local_fallback => {
                    self.browser.dismiss_recommendation(key, None);
                    self.finish(Ok("已减少类似推荐"));
                }
                Err(error) => self.finish(Err(error)),
            }
        });
    }

    fn hide(self) {
        let b = self.browser;
        let card = self.card.get();
        self.busy.replace(true);
        match card.owner_id {
            Some(uid) => {
                b.shell
                    .set_hidden(self.owner, uid, Some(card.owner), move |result| {
                        let message = if b.shell.family == crate::UiFamily::LargeScreen {
                            "已屏蔽，可在设置的用户黑名单中恢复"
                        } else {
                            "已屏蔽，可在首页推荐与过滤中恢复"
                        };
                        self.finish(result.map(|()| message));
                    });
            }
            _ => self.finish(Err(RequestError::Unavailable("请重新选择".into()))),
        }
    }

    fn finish(self, result: Result<&'static str, RequestError>) {
        let b = self.browser;
        b.sheet.set(None);
        match result {
            Ok(message) => b.notify(message),
            Err(e) => b.notify(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{EventKind, EventPayload, PayloadValue, ROOT_ID, platform::Os};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use serde_json::json;

    const LINK: &str = "https://www.bilibili.com/video/av170001?p=2&t=30.25";

    #[allow(clippy::unwrap_used)]
    #[component]
    fn Cards() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            let mut rows = super::super::tests::sample_page(1);
            rows.next = None;
            rows.items[0].title = "多分集视频的长标题".repeat(20);
            rows.items[0].owner_id = Some(NonZeroU64::MIN);
            rows.items[0].target = Target::Online(catalog::direct(LINK).unwrap());
            b.display(rows.into(), Load::Open);
            crate::host::on_event(crate::host::KEY, move |key| {
                if b.sheet.get_untracked().is_none() {
                    b.key(key.as_str().unwrap());
                }
            });
            view()
                .size_full()
                .child(b.grid(false, false))
                .child(text(move || b.banner.get().unwrap_or_default()))
                .child(dynamic(move || match b.sheet.get()? {
                    Sheet::Card(i) => Some(untracked(|| page(b, i))),
                    _ => None,
                }))
        })
    }

    fn open_cards(
        tv: bool,
        width: u16,
        clipboard: bool,
        confirms: bool,
    ) -> Result<(mobile_client::IsolatedProcessGuard, Headless), String> {
        let dir = crate::fixture_root();
        let root = windowed_root::<Cards>()
            .app_id("io.github.giligili.cards")
            .capabilities_json(r#"{"clipboard":true,"host":["giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs"]}"#);
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.environment.clipboard_write_result = confirms;
        cfg.viewport = Size {
            width: px(1024.),
            height: px(640.),
        };
        cfg.support_dir = Some(dir.runtime());
        cfg.data_dir = Some(dir.state());
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv":tv,"smallest_width_dp":width,"clipboard":clipboard,"secure_storage":false,
                "offline_replay":true,"files":dir.files(),"cache":dir.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|err| err.to_string())?;
        ui.first_render()?;
        ui.wait_for("id:video-card >> nth=0")?;
        ui.long_press("id:video-card >> nth=0")?;
        ui.wait_for("id:card-actions")?;
        Ok((dir, ui))
    }

    fn assert_leading_icon(ui: &Headless, selector: &str) -> Result<(), String> {
        let screen = ui.screen();
        let id = screen.id(selector)?;
        let nodes = screen.layout_nodes();
        let label = nodes
            .iter()
            .find(|node| node.id == id)
            .ok_or("menu label")?;
        assert!(
            nodes.iter().any(|node| node.parent == label.parent
                && node.kind == nsh_core::ViewKind::Canvas
                && !node.hidden
                && node.bounds.size.width.0 > 0.
                && node.bounds.origin.x < label.bounds.origin.x),
            "{selector}"
        );
        Ok(())
    }

    #[test]
    fn copy_link_works_on_phone_and_tablet_without_bvid_or_redundant_items() -> Result<(), String> {
        {
            let (_dir, mut ui) = open_cards(false, 800, true, true)?;
            assert!(!ui.shows("复制 BV 号"));
            assert!(!ui.shows("进入 UP 主空间"));
            assert!(!ui.shows("播放列表"));
            assert!(!ui.shows("从这里连播"));
            ui.set_viewport(Size {
                width: px(390.),
                height: px(780.),
            })?;
            assert_leading_icon(&ui, "text:复制链接")?;
            ui.press("text:复制链接")?;
            assert_eq!(ui.screen().clipboard(), Some(LINK));
            assert!(ui.screen().id("id:card-actions").is_err());
            let answer = |ui: &Headless, written| {
                ui.engine().control().dispatch_event(
                    ROOT_ID,
                    EventKind::ClipboardWrite,
                    EventPayload::Map(vec![("written", PayloadValue::Bool(written))]),
                );
            };
            answer(&ui, true);
            ui.wait_for("text:已复制")?;
            ui.send_host_event("giligili.key", json!("menu"))?;
            ui.wait_for("id:card-actions")?;
            ui.set_viewport(Size {
                width: px(1024.),
                height: px(324.),
            })?;
            for key in ["pageDown", "ok"] {
                ui.send_host_event("giligili.key", json!(key))?;
            }
            assert_eq!(ui.screen().clipboard(), Some(LINK));
            assert!(
                ui.screen()
                    .accessibility_state("id:video-card >> nth=0")?
                    .selected
            );
            answer(&ui, false);
            ui.wait_for("text:无法复制")?;
        }

        {
            let (_dir, tv_ui) = open_cards(true, 800, true, false)?;
            assert!(tv_ui.shows("进入 UP 主空间") && tv_ui.shows("播放列表"));
            assert!(!tv_ui.shows("复制链接") && !tv_ui.shows("复制 BV 号"));
        }

        {
            let (_dir, no_clip) = open_cards(false, 800, false, false)?;
            assert!(!no_clip.shows("复制链接") && !no_clip.shows("复制 BV 号"));
        }

        {
            let (_dir, mut unconfirmed) = open_cards(false, 390, true, false)?;
            assert!(!unconfirmed.shows("复制 BV 号"));
            assert!(!unconfirmed.shows("进入 UP 主空间"));
            unconfirmed.press("text:复制链接")?;
            unconfirmed.wait_for("text:已请求复制")?;
            assert_eq!(unconfirmed.screen().clipboard(), Some(LINK));
        }
        Ok(())
    }

    #[allow(clippy::unwrap_used)]
    #[component]
    fn WatchLaterCards() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            let mut first = super::super::tests::sample_page(1).items.remove(0);
            let mut second = first.clone();
            first.title = "待看视频一".into();
            first.owner_id = Some(NonZeroU64::MIN);
            first.target = Target::Online(catalog::direct(LINK).unwrap());
            second.title = "待看视频二".into();
            second.owner_id = NonZeroU64::new(2);
            second.target =
                Target::Online(catalog::direct("https://www.bilibili.com/video/av170002").unwrap());
            b.display(
                catalog::Page {
                    items: vec![first, second],
                    next: None,
                }
                .into(),
                Load::Open,
            );
            on_host_event("giligili.testWatchLaterRoute", move |value| {
                let route = if value.as_bool().unwrap_or(false) {
                    library::section(1)
                } else {
                    Browse::default()
                };
                b.route.set(route);
            });
            on_host_event("giligili.testRemoved", move |value| {
                let index = value.as_u64().unwrap_or(0) as usize;
                let key = b.rows.with(|r| r.items.get(index).map(|c| c.target.key()));
                if let Some(key) = key {
                    b.watch_later_removed(&key);
                }
            });
            view()
                .size_full()
                .child(b.grid(false, false))
                .child(text(move || {
                    format!("count:{} focus:{:?}", b.count.get(), b.focus.get())
                }))
                .child(text(move || b.banner.get().unwrap_or_default()))
                .child(dynamic(move || match b.sheet.get()? {
                    Sheet::Card(i) => Some(untracked(|| page(b, i))),
                    Sheet::Account => Some(
                        view()
                            .test_id("account-prompt")
                            .child(text("account-sheet"))
                            .on_press(move || b.sheet.set(None)),
                    ),
                    _ => None,
                }))
        })
    }

    fn open_watch_later(
        storage: &mobile_client::IsolatedProcessGuard,
        tv: bool,
        width: u16,
    ) -> Result<(tempfile::TempDir, Headless), String> {
        let private = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = windowed_root::<WatchLaterCards>()
            .app_id("io.github.giligili.watch-later")
            .capabilities_json(r#"{"host":["giligili.secure","giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs","giligili.testWatchLaterRoute","giligili.testRemoved"]}"#);
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(f32::from(width)),
            height: px(640.),
        };
        cfg.support_dir = Some(private.path().join("runtime"));
        cfg.data_dir = Some(private.path().join("state"));
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv": tv,
                "smallest_width_dp": width,
                "clipboard": false,
                "secure_storage": true,
                "offline_replay": true,
                "files": storage.files(),
                "cache": storage.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.secure", |call| call.resolve(json!(true)));
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|err| err.to_string())?;
        ui.first_render()?;
        ui.wait_for("id:video-card >> nth=0")?;
        Ok((private, ui))
    }

    #[test]
    fn watch_later_touch_remove_and_card_menu_work_on_tablet_and_phone() -> Result<(), String> {
        let storage = crate::fixture_root();
        for width in [800u16, 390] {
            let (_dir, mut ui) = open_watch_later(&storage, false, width)?;
            assert!(ui.screen().id("id:watch-later-remove >> nth=0").is_err());
            ui.wait_for("id:watch-later-toggle-0")?;
            ui.wait_until(
                "watch-later-toggle-0 enabled",
                std::time::Duration::from_secs(2),
                |s| {
                    s.accessibility_state("id:watch-later-toggle-0")
                        .is_ok_and(|state| !state.disabled)
                },
            )?;
            ui.press("id:watch-later-toggle-0")?;
            ui.wait_for("id:account-prompt")?;
            ui.press("id:account-prompt")?;
            ui.wait_for_gone("id:account-prompt", std::time::Duration::from_secs(2))?;
            assert!(ui.screen().id("id:card-more >> nth=0").is_err());
            ui.long_press("id:video-card >> nth=0")?;
            ui.wait_for("text:加入稍后再看")?;
            assert!(ui.shows("收藏"));
            assert!(!ui.shows("移出稍后再看"));
            assert!(!ui.shows("从这里连播") && !ui.shows("播放列表"));
            ui.press("text:收藏")?;
            ui.wait_for("id:account-prompt")?;
            ui.press("id:account-prompt")?;
            ui.wait_for_gone("id:account-prompt", std::time::Duration::from_secs(2))?;

            ui.send_host_event("giligili.testWatchLaterRoute", json!(true))?;
            ui.wait_for("id:watch-later-remove >> nth=0")?;
            assert!(ui.screen().id("id:watch-later-toggle-0").is_err());
            let remove_layout = ui
                .screen()
                .layout("id:watch-later-remove >> nth=0")?
                .ok_or("watch-later-remove-0")?;
            assert!(!remove_layout.hidden && !remove_layout.clipped);

            assert!(ui.screen().id("id:card-more >> nth=0").is_err());
            ui.long_press("id:video-card >> nth=0")?;
            ui.wait_for("text:移出稍后再看")?;
            assert!(ui.shows("从这里连播"));
            assert!(ui.shows("收藏"));
            assert!(!ui.shows("播放列表"));
            assert!(!ui.shows("加入稍后再看"));
            ui.back()?;
            ui.wait_for_gone("id:card-actions", std::time::Duration::from_secs(2))?;

            ui.press("id:watch-later-remove >> nth=0")?;
            ui.wait_for("id:account-prompt")?;
            ui.press("id:account-prompt")?;
            ui.wait_for_gone("id:account-prompt", std::time::Duration::from_secs(2))?;

            ui.send_host_event("giligili.testRemoved", json!(0))?;
            ui.wait_for("text:count:1 focus:Card(0)")?;
            assert!(!ui.shows("待看视频一"));
            assert!(ui.shows("待看视频二"));

            ui.send_host_event("giligili.testRemoved", json!(0))?;
            ui.wait_for("text:count:0 focus:Filter(1)")?;
        }

        let (_dir, mut tv_ui) = open_watch_later(&storage, true, 1280)?;
        assert!(tv_ui.screen().id("id:watch-later-toggle-0").is_err());
        tv_ui.send_host_event("giligili.testWatchLaterRoute", json!(true))?;
        assert!(tv_ui.screen().id("id:watch-later-remove >> nth=0").is_err());
        tv_ui.long_press("id:video-card >> nth=0")?;
        tv_ui.wait_for("text:移出稍后再看")?;
        assert!(tv_ui.shows("播放列表"));
        assert!(tv_ui.shows("进入 UP 主空间"));
        Ok(())
    }

    #[test]
    fn recommendation_dislike_offers_app_reasons_and_inline_undo_on_phone_and_tablet()
    -> Result<(), String> {
        use app_core::feed::{AppFeedback, FeedbackKind, FeedbackReason};

        let storage = crate::fixture_root();
        let first_link = catalog::direct(LINK).ok_or("first link")?;
        let first_key = Target::Online(first_link).key();
        let aid = NonZeroU64::new(170001).ok_or("aid")?;
        let second_reason = NonZeroU64::new(2).ok_or("reason id")?;
        feed_api::remember_feedback(
            first_key,
            feed_api::CardFeedback {
                app: Some(AppFeedback {
                    goto: "av".into(),
                    id: aid,
                    reasons: vec![
                        FeedbackReason {
                            label: "不感兴趣".into(),
                            kind: FeedbackKind::Dislike,
                            id: NonZeroU64::MIN,
                            extend: None,
                        },
                        FeedbackReason {
                            label: "UP 主不感兴趣".into(),
                            kind: FeedbackKind::Dislike,
                            id: second_reason,
                            extend: None,
                        },
                    ],
                }),
                aid: Some(aid),
                categories: vec!["音乐".into()],
            },
        );

        for width in [800u16, 390] {
            let (_dir, mut ui) = open_watch_later(&storage, false, width)?;
            assert!(ui.screen().id("id:card-more >> nth=0").is_err());
            ui.long_press("id:video-card >> nth=0")?;
            ui.wait_for("text:不感兴趣")?;
            ui.press("text:不感兴趣")?;
            ui.wait_for("text:选择不感兴趣的原因")?;
            ui.wait_for("text:UP 主不感兴趣")?;
            ui.back()?;
            ui.wait_for("text:屏蔽与过滤")?;
            ui.back()?;
            ui.wait_for_gone("id:card-actions", std::time::Duration::from_secs(2))?;

            assert!(ui.screen().id("id:card-more >> nth=1").is_err());
            ui.long_press("id:video-card >> nth=1")?;
            ui.wait_for("text:不感兴趣")?;
            ui.press("text:不感兴趣")?;
            ui.wait_for("id:feed-dismissed")?;
            assert!(ui.shows("已减少类似推荐 ·"));
            assert!(ui.shows("撤销"));
            assert!(ui.screen().id("id:video-card >> nth=1").is_err());

            ui.press("id:feed-dismissed >> label:撤销")?;
            ui.wait_for("id:video-card >> nth=1")?;
            assert!(ui.screen().id("id:feed-dismissed").is_err());

            ui.send_host_event("giligili.testWatchLaterRoute", json!(true))?;
            assert!(ui.screen().id("id:card-more >> nth=0").is_err());
            ui.long_press("id:video-card >> nth=0")?;
            ui.wait_for("text:移出稍后再看")?;
            assert!(!ui.shows("不感兴趣"));
        }

        let (_dir, mut tv_ui) = open_watch_later(&storage, true, 1280)?;
        tv_ui.long_press("id:video-card >> nth=0")?;
        tv_ui.wait_for("text:播放列表")?;
        assert!(!tv_ui.shows("不感兴趣"));
        Ok(())
    }

    #[allow(clippy::unwrap_used)]
    #[component]
    fn FilterCards() -> impl IntoElement {
        crate::with_shell(|shell| {
            let b = browser(shell);
            let mut first = super::super::tests::sample_page(1).items.remove(0);
            let mut second = first.clone();
            first.title = "钢琴曲一".into();
            first.owner_id = Some(NonZeroU64::MIN);
            first.target =
                Target::Online(catalog::direct("https://www.bilibili.com/video/av170011").unwrap());
            second.title = "科技视频二".into();
            second.owner_id = NonZeroU64::new(2);
            second.target =
                Target::Online(catalog::direct("https://www.bilibili.com/video/av170012").unwrap());
            b.display(
                catalog::Page {
                    items: vec![first, second],
                    next: None,
                }
                .into(),
                Load::Open,
            );
            view()
                .size_full()
                .child(b.grid(false, false))
                .child(text(move || {
                    format!("count:{} focus:{:?}", b.count.get(), b.focus.get())
                }))
                .child(text(move || b.banner.get().unwrap_or_default()))
                .child(dynamic(move || match b.sheet.get()? {
                    Sheet::Card(i) => Some(untracked(|| page(b, i))),
                    _ => None,
                }))
        })
    }

    #[test]
    fn filter_submenu_adds_title_keyword_and_category_and_hides_matching_cards()
    -> Result<(), String> {
        let private = crate::fixture_root();
        let first_link =
            catalog::direct("https://www.bilibili.com/video/av170011").ok_or("first link")?;
        let second_link =
            catalog::direct("https://www.bilibili.com/video/av170012").ok_or("second link")?;
        feed_api::remember_feedback(
            Target::Online(first_link).key(),
            feed_api::CardFeedback {
                app: None,
                aid: None,
                categories: vec!["音乐".into()],
            },
        );
        feed_api::remember_feedback(
            Target::Online(second_link).key(),
            feed_api::CardFeedback {
                app: None,
                aid: None,
                categories: vec!["科技".into()],
            },
        );

        let root = windowed_root::<FilterCards>()
            .app_id("io.github.giligili.card-filter")
            .capabilities_json(r#"{"host":["giligili.secure","giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs"]}"#);
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(390.),
            height: px(640.),
        };
        cfg.support_dir = Some(private.runtime());
        cfg.data_dir = Some(private.state());
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv": false,
                "smallest_width_dp": 390,
                "clipboard": false,
                "secure_storage": true,
                "offline_replay": true,
                "files": private.files(),
                "cache": private.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.secure", |call| call.resolve(json!(true)));
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|err| err.to_string())?;
        ui.first_render()?;
        ui.wait_for("id:video-card >> nth=0")?;

        ui.long_press("id:video-card >> nth=0")?;
        ui.wait_for("text:屏蔽与过滤")?;
        assert_leading_icon(&ui, "text:屏蔽与过滤")?;
        ui.press("text:屏蔽与过滤")?;
        ui.wait_for("text:按标题关键词过滤")?;
        assert_leading_icon(&ui, "text:屏蔽这位 UP 主")?;
        assert_leading_icon(&ui, "text:按标题关键词过滤")?;
        assert!(ui.shows("过滤「音乐」分区"));
        ui.press("text:按标题关键词过滤")?;
        ui.wait_for("id:card-filter-input")?;
        ui.type_text("id:card-filter-input", "钢琴")?;
        ui.submit("id:card-filter-input")?;
        ui.wait_for("text:已添加标题过滤词")?;
        ui.wait_for("text:count:1 focus:Card(0)")?;
        assert!(!ui.shows("钢琴曲一"));
        assert!(ui.shows("科技视频二"));

        ui.long_press("id:video-card >> nth=0")?;
        ui.wait_for("text:屏蔽与过滤")?;
        ui.press("text:屏蔽与过滤")?;
        ui.wait_for("text:过滤「科技」分区")?;
        ui.press("text:过滤「科技」分区")?;
        ui.wait_for("text:已过滤「科技」分区")?;
        ui.wait_for("text:count:0 focus:Filter(0)")?;
        Ok(())
    }

    struct WatchLaterWriteExecutor {
        app: app_core::Application,
        writes: std::sync::Mutex<std::collections::VecDeque<nsh_client::Job>>,
        write_count: std::sync::atomic::AtomicUsize,
    }

    impl WatchLaterWriteExecutor {
        fn new(app: app_core::Application) -> Self {
            Self {
                app,
                writes: std::sync::Mutex::new(std::collections::VecDeque::new()),
                write_count: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn write_count(&self) -> usize {
            self.write_count.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn pending_writes(&self) -> usize {
            self.writes.lock().unwrap_or_else(|e| e.into_inner()).len()
        }

        fn pop_write(&self) -> Option<nsh_client::Job> {
            self.writes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
        }
    }

    impl nsh_client::Executor for WatchLaterWriteExecutor {
        fn submit(
            &self,
            queue: nsh_client::Queue,
            job: nsh_client::Job,
        ) -> Result<(), RequestError> {
            match queue {
                nsh_client::Queue::Write => {
                    self.write_count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    self.writes
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push_back(job);
                }
                _ => job(&self.app),
            }
            Ok(())
        }
    }

    fn seed_test_account(app: &app_core::Application, uid: NonZeroU64) {
        use app_core::accounts::{
            Account, Cookies, Identity, LoginMethod, LoginRequest, Purpose, Session,
        };
        let session = Session::new(
            Account {
                mid: uid,
                name: "测试账号".into(),
                method: LoginMethod::Cookie,
            },
            Cookies::parse("SESSDATA=test-session; bili_jct=test-csrf").unwrap(),
            None,
        );
        let accounts = app.accounts().unwrap();
        accounts.login(LoginRequest::Add, &session).unwrap();
        accounts
            .select_identity(Some(Purpose::Main), Identity::Saved(uid))
            .unwrap();
    }

    fn sample_watch_later_cards(aid1: NonZeroU64, aid2: NonZeroU64) -> Vec<Card> {
        let bvid1 = app_core::links::Bvid::from_aid(aid1).unwrap();
        let bvid2 = app_core::links::Bvid::from_aid(aid2).unwrap();
        let template = super::super::tests::sample_page(1)
            .items
            .into_iter()
            .next()
            .unwrap();
        let mut first = template.clone();
        first.title = "视频一P2".into();
        first.target = Target::Online(app_core::links::VideoLink {
            id: app_core::links::VideoId::Av(aid1),
            part: std::num::NonZeroU32::new(2),
            start: None,
        });
        let mut second = template.clone();
        second.title = "视频一BV".into();
        second.target = Target::Online(app_core::links::VideoLink {
            id: app_core::links::VideoId::Bv(bvid1),
            part: None,
            start: None,
        });
        let mut third = template;
        third.title = "视频二".into();
        third.target = Target::Online(app_core::links::VideoLink {
            id: app_core::links::VideoId::Bv(bvid2),
            part: None,
            start: None,
        });
        vec![first, second, third]
    }

    #[test]
    fn watch_later_concurrent_removal_dedup_retry_back_cancel_and_epoch_isolation()
    -> Result<(), String> {
        #[component]
        fn DedupFixture() -> impl IntoElement {
            crate::with_shell(|shell| {
                let uid = NonZeroU64::new(777).unwrap();
                let aid1 = NonZeroU64::new(101).unwrap();
                let aid2 = NonZeroU64::new(102).unwrap();
                let bvid1 = app_core::links::Bvid::from_aid(aid1).unwrap();
                let app = shell.client.get().app().clone();
                seed_test_account(&app, uid);
                let exec = std::sync::Arc::new(WatchLaterWriteExecutor::new(app.clone()));
                shell
                    .client
                    .replace(shell.client.get().with_executor(exec.clone()));

                let b = browser(shell);
                b.route.set(library::section(1));
                b.display(
                    catalog::Page {
                        items: sample_watch_later_cards(aid1, aid2),
                        next: None,
                    }
                    .into(),
                    Load::Open,
                );

                let auto_callbacks = stored(0usize);
                let stage = signal("init");
                let held_epoch0: Stored<Option<nsh_client::Job>> = stored(None);

                on_host_event("test.step", move |step| match step.as_str().unwrap() {
                    "open_menu" => {
                        b.options(0);
                        stage.set("menu_opened");
                    }
                    "trigger_concurrent" => {
                        b.auto_remove_watch_later(
                            app_core::links::VideoId::Bv(bvid1.clone()),
                            bvid1.clone(),
                            move || {
                                auto_callbacks.with(|count| *count += 1);
                            },
                        );
                        assert_eq!(exec.write_count(), 1);
                        b.remove_watch_later(0);
                        b.remove_watch_later(1);
                        assert_eq!(exec.write_count(), 1);
                        stage.set("concurrent_triggered");
                    }
                    "assert_still_one_write" => {
                        assert_eq!(exec.write_count(), 1);
                        assert_eq!(exec.pending_writes(), 1);
                        assert!(b.is_watch_later_removing_bvid(&bvid1));
                        drop(exec.pop_write().unwrap());
                        stage.set("first_failed");
                    }
                    "verify_unlocked_and_retry_via_menu" => {
                        assert!(!b.is_watch_later_removing_bvid(&bvid1));
                        assert_eq!(b.count.get_untracked(), 3);
                        assert_eq!(auto_callbacks.get(), 0);
                        b.options(0);
                        stage.set("retry_menu_opened");
                    }
                    "back_cancel_after_menu_remove" => {
                        assert_eq!(exec.write_count(), 2);
                        assert_eq!(exec.pending_writes(), 1);
                        b.sheet.set(None);
                        let job = exec.pop_write().unwrap();
                        job(&app);
                        stage.set("menu_remove_completed");
                    }
                    "verify_video_level_cleanup_survived_back" => {
                        assert!(!b.is_watch_later_removing_bvid(&bvid1));
                        assert_eq!(b.count.get_untracked(), 1);
                        assert!(!b.has_watch_later_video(&bvid1));
                        b.display(
                            catalog::Page {
                                items: sample_watch_later_cards(aid1, aid2),
                                next: None,
                            }
                            .into(),
                            Load::Open,
                        );
                        b.auto_remove_watch_later(
                            app_core::links::VideoId::Av(aid1),
                            bvid1.clone(),
                            || {},
                        );
                        assert_eq!(exec.write_count(), 3);
                        held_epoch0.replace(exec.pop_write());
                        shell.identity_epoch.update(|epoch| *epoch += 1);
                        assert!(!b.is_watch_later_removing_bvid(&bvid1));
                        b.remove_watch_later(0);
                        assert_eq!(exec.write_count(), 4);
                        assert!(b.is_watch_later_removing_bvid(&bvid1));
                        let stale_job = held_epoch0.replace(None).unwrap();
                        stale_job(&app);
                        stage.set("stale_epoch_finished");
                    }
                    "verify_epoch_isolation_and_finish_new" => {
                        assert!(b.is_watch_later_removing_bvid(&bvid1));
                        assert_eq!(b.count.get_untracked(), 3);
                        b.remove_watch_later(1);
                        assert_eq!(exec.write_count(), 4);
                        let current_job = exec.pop_write().unwrap();
                        current_job(&app);
                        stage.set("new_epoch_finished");
                    }
                    "verify_new_epoch_cleanup" => {
                        assert!(!b.is_watch_later_removing_bvid(&bvid1));
                        assert_eq!(b.count.get_untracked(), 1);
                        stage.set("all_done");
                    }
                    other => panic!("unexpected step: {other}"),
                });

                view()
                    .size_full()
                    .child(b.grid(false, false))
                    .child(text(move || stage.get()))
                    .child(dynamic(move || match b.sheet.get()? {
                        Sheet::Card(i) => Some(untracked(|| page(b, i))),
                        _ => None,
                    }))
            })
        }

        let private = crate::fixture_root();
        let root = windowed_root::<DedupFixture>()
            .app_id("io.github.giligili.watch-later-dedup")
            .capabilities_json(
                r#"{"host":["giligili.secure","giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs","test.step"]}"#,
            );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(1280.),
            height: px(720.),
        };
        cfg.support_dir = Some(private.runtime());
        cfg.data_dir = Some(private.state());
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv": true,
                "smallest_width_dp": 720,
                "secure_storage": true,
                "offline_replay": true,
                "files": private.files(),
                "cache": private.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.secure", |call| call.resolve(json!(true)));
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|err| err.to_string())?;
        ui.first_render()?;

        ui.send_host_event("test.step", json!("open_menu"))?;
        ui.wait_for("text:移出稍后再看")?;
        ui.send_host_event("test.step", json!("trigger_concurrent"))?;
        ui.wait_for("text:concurrent_triggered")?;
        ui.send_host_event(crate::host::KEY, json!("ok"))?;
        ui.send_host_event("test.step", json!("assert_still_one_write"))?;
        ui.wait_for("text:first_failed")?;
        ui.send_host_event("test.step", json!("verify_unlocked_and_retry_via_menu"))?;
        ui.wait_for("text:移出稍后再看")?;
        ui.send_host_event(crate::host::KEY, json!("ok"))?;
        ui.send_host_event("test.step", json!("back_cancel_after_menu_remove"))?;
        ui.wait_for("text:menu_remove_completed")?;
        ui.send_host_event(
            "test.step",
            json!("verify_video_level_cleanup_survived_back"),
        )?;
        ui.wait_for("text:stale_epoch_finished")?;
        ui.send_host_event("test.step", json!("verify_epoch_isolation_and_finish_new"))?;
        ui.wait_for("text:new_epoch_finished")?;
        ui.send_host_event("test.step", json!("verify_new_epoch_cleanup"))?;
        ui.wait_for("text:all_done")?;
        Ok(())
    }

    #[test]
    fn tv_card_menu_disables_watch_later_while_removing_and_ignores_ok() -> Result<(), String> {
        #[component]
        fn TvDisabledMenuFixture() -> impl IntoElement {
            crate::with_shell(|shell| {
                let uid = NonZeroU64::new(888).unwrap();
                let aid1 = NonZeroU64::new(101).unwrap();
                let aid2 = NonZeroU64::new(102).unwrap();
                let bvid1 = app_core::links::Bvid::from_aid(aid1).unwrap();
                let app = shell.client.get().app().clone();
                seed_test_account(&app, uid);
                let exec = std::sync::Arc::new(WatchLaterWriteExecutor::new(app));
                shell
                    .client
                    .replace(shell.client.get().with_executor(exec.clone()));

                let b = browser(shell);
                b.route.set(library::section(1));
                b.display(
                    catalog::Page {
                        items: sample_watch_later_cards(aid1, aid2),
                        next: None,
                    }
                    .into(),
                    Load::Open,
                );
                let stage = signal("init");
                on_host_event("test.tv_menu", move |step| match step.as_str().unwrap() {
                    "start_remove_and_open_menu" => {
                        b.auto_remove_watch_later(
                            app_core::links::VideoId::Av(aid1),
                            bvid1.clone(),
                            || {},
                        );
                        assert_eq!(exec.write_count(), 1);
                        b.options(0);
                        stage.set("menu_open");
                    }
                    "verify_ok_ignored" => {
                        assert_eq!(exec.write_count(), 1);
                        assert!(matches!(b.sheet.get_untracked(), Some(Sheet::Card(0))));
                        stage.set("ok_ignored");
                    }
                    other => panic!("unexpected step: {other}"),
                });

                view()
                    .size_full()
                    .child(b.grid(false, false))
                    .child(text(move || stage.get()))
                    .child(dynamic(move || match b.sheet.get()? {
                        Sheet::Card(i) => Some(untracked(|| page(b, i))),
                        _ => None,
                    }))
            })
        }

        let private = crate::fixture_root();
        let root = windowed_root::<TvDisabledMenuFixture>()
            .app_id("io.github.giligili.tv-menu-removing")
            .capabilities_json(
                r#"{"host":["giligili.secure","giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs","test.tv_menu"]}"#,
            );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(1280.),
            height: px(720.),
        };
        cfg.support_dir = Some(private.runtime());
        cfg.data_dir = Some(private.state());
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv": true,
                "smallest_width_dp": 720,
                "secure_storage": true,
                "offline_replay": true,
                "files": private.files(),
                "cache": private.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.secure", |call| call.resolve(json!(true)));
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|err| err.to_string())?;
        ui.first_render()?;

        ui.send_host_event("test.tv_menu", json!("start_remove_and_open_menu"))?;
        ui.wait_for("text:正在移出稍后再看")?;
        ui.send_host_event(crate::host::KEY, json!("ok"))?;
        ui.send_host_event("test.tv_menu", json!("verify_ok_ignored"))?;
        ui.wait_for("text:ok_ignored")?;
        Ok(())
    }

    #[test]
    fn later_toggle_dedups_with_browser_watch_later_removal() -> Result<(), String> {
        #[component]
        fn LaterDedupFixture() -> impl IntoElement {
            crate::with_shell(|shell| {
                let uid = NonZeroU64::new(888).unwrap();
                let aid1 = NonZeroU64::new(101).unwrap();
                let aid2 = NonZeroU64::new(102).unwrap();
                let bvid1 = app_core::links::Bvid::from_aid(aid1).unwrap();
                let app = shell.client.get().app().clone();
                seed_test_account(&app, uid);
                let exec = std::sync::Arc::new(WatchLaterWriteExecutor::new(app.clone()));
                shell
                    .client
                    .replace(shell.client.get().with_executor(exec.clone()));

                let b = browser(shell);
                b.route.set(library::section(1));
                b.display(
                    catalog::Page {
                        items: sample_watch_later_cards(aid1, aid2),
                        next: None,
                    }
                    .into(),
                    Load::Open,
                );
                let stage = signal("init");
                on_host_event("test.later_dedup", move |step| {
                    match step.as_str().unwrap() {
                        "toggle_remove_and_collide" => {
                            let epoch = shell.identity_epoch.get_untracked();
                            b.later
                                .set(b, app_core::links::VideoId::Av(aid1), uid, true, false);
                            assert_eq!(exec.write_count(), 1);
                            assert!(b.is_watch_later_removing_bvid(&bvid1));
                            assert!(!b.later.saved(b, epoch, &bvid1));
                            assert_eq!(
                                b.later
                                    .selection(b, &app_core::links::VideoId::Bv(bvid1.clone())),
                                Some(false)
                            );
                            b.auto_remove_watch_later(
                                app_core::links::VideoId::Bv(bvid1.clone()),
                                bvid1.clone(),
                                || {},
                            );
                            b.remove_watch_later(0);
                            b.later.set(
                                b,
                                app_core::links::VideoId::Bv(bvid1.clone()),
                                uid,
                                true,
                                false,
                            );
                            b.later.set(
                                b,
                                app_core::links::VideoId::Bv(bvid1.clone()),
                                uid,
                                false,
                                false,
                            );
                            assert_eq!(exec.write_count(), 1);
                            let job = exec.pop_write().unwrap();
                            job(&app);
                            stage.set("removed");
                        }
                        "verify_cleaned" => {
                            assert!(!b.is_watch_later_removing_bvid(&bvid1));
                            assert_eq!(b.count.get_untracked(), 1);
                            stage.set("done");
                        }
                        other => panic!("unexpected step: {other}"),
                    }
                });

                view().size_full().child(text(move || stage.get()))
            })
        }

        let private = crate::fixture_root();
        let root = windowed_root::<LaterDedupFixture>()
            .app_id("io.github.giligili.later-toggle-dedup")
            .capabilities_json(
                r#"{"host":["giligili.secure","giligili.environment","giligili.getEnvironment","giligili.key","giligili.codecs","test.later_dedup"]}"#,
            );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(1280.),
            height: px(720.),
        };
        cfg.support_dir = Some(private.runtime());
        cfg.data_dir = Some(private.state());
        cfg.host.send(
            "giligili.environment",
            json!({
                "tv": true,
                "smallest_width_dp": 720,
                "secure_storage": true,
                "offline_replay": true,
                "files": private.files(),
                "cache": private.cache()
            }),
        )?;
        cfg.host
            .handle("giligili.secure", |call| call.resolve(json!(true)));
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|err| err.to_string())?;
        ui.first_render()?;

        ui.send_host_event("test.later_dedup", json!("toggle_remove_and_collide"))?;
        ui.wait_for("text:removed")?;
        ui.send_host_event("test.later_dedup", json!("verify_cleaned"))?;
        ui.wait_for("text:done")?;
        Ok(())
    }
}
