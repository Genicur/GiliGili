mod presentation;
use super::*;
use nsh_client::catalog::preview::Info;
use serde_json::json;
use std::sync::Arc;
impl Browser {
    pub(super) fn can_preview(self) -> bool {
        !self.detail.route.with(|route| route.is_open())
    }

    fn preview_card(self, index: usize) -> Option<Rc<Card>> {
        let card = self.rows.with(|r| r.items.get(index).cloned())?;
        (matches!(card.target, Target::Online(_))
            && !self
                .dismissed
                .with_untracked(|m| m.contains_key(&card.target.key())))
        .then_some(card)
    }

    pub(super) fn open_preview(self, index: usize) {
        if self.shell.terminal_focused.get_untracked()
            && untracked(|| self.can_preview())
            && self.preview_card(index).is_some()
        {
            if self.focus.get_untracked() != Focus::Card(index) {
                self.focus.set(Focus::Card(index));
                self.scroll_to_card(index, 0.4, 0.);
            }
            self.sheet.set(Some(Sheet::Preview(index)));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Cover,
    Loading(i64),
    Preview(i64, u64),
    Unavailable(&'static str),
    Finished,
}

impl Stage {
    fn id(self) -> Option<i64> {
        match self {
            Stage::Loading(id) | Stage::Preview(id, _) => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Panel {
    browser: Browser,
    index: usize,
    card: Stored<Rc<Card>>,
    epoch: u64,
    request: Task,
    stage: Signal<Stage>,
    source: Signal<Value>,
    remember: bool,
    info_request: Task,
    info: Signal<Option<Arc<Info>>>,
}

pub(super) fn page(b: Browser, index: usize) -> View {
    let Some(card) = b.preview_card(index) else {
        b.sheet.set(None);
        return view();
    };
    let panel = Panel {
        browser: b,
        index,
        card: stored(card),
        epoch: b.shell.identity_epoch.get_untracked(),
        request: Task::new(),
        stage: signal(Stage::Cover),
        source: signal(Value::Null),
        remember: b.shell.preferences.with_untracked(|p| p.remember()),
        info_request: Task::new(),
        info: signal_with(None, SignalEquals::Never),
    };
    spawn(async move {
        timer(std::time::Duration::from_millis(160)).await;
        if untracked(|| panel.current()) {
            panel.inspect();
        }
    });
    effect(move || {
        b.preview_playing.set(panel.stage.get().id().is_some());
    });
    cleanup(move || {
        b.preview_playing.set(false);
    });
    effect(move || {
        b.revision.get();
        if !panel.current() {
            if b.sheet.get_untracked() == Some(Sheet::Preview(index)) {
                b.sheet.set(None);
            }
        } else if !panel.active() {
            panel.stop(Stage::Cover);
        }
    });
    on_back_press(move || {
        panel.close();
        true
    });
    b.shell.on_key(move |key| {
        if !untracked(|| panel.current() && panel.active()) {
            return;
        }
        b.shell.note_key_event(key);
        match key {
            "left" | "up" | "pageUp" => panel.step(false),
            "right" | "down" | "pageDown" => panel.step(true),
            "toggle" => panel.toggle(),
            "copy" => panel.copy(),
            "author" => panel.creator(),
            "ok" => panel.play(),
            _ => {}
        }
    });
    panel.render()
}

impl Panel {
    fn current(self) -> bool {
        let b = self.browser;
        b.sheet.get_untracked() == Some(Sheet::Preview(self.index))
            && b.shell.identity_epoch.get() == self.epoch
            && b.shell.preferences.with(|p| p.remember()) == self.remember
            && b.can_preview()
            && b.preview_card(self.index)
                .is_some_and(|card| self.card.with(|original| Rc::ptr_eq(original, &card)))
    }

    fn active(self) -> bool {
        self.browser.shell.terminal_focused.get() && lifecycle() == Lifecycle::Active
    }

    fn creator(self) {
        if let Some(uid) = self.card.with(|c| c.owner_id)
            && untracked(|| self.current())
        {
            self.close();
            self.browser.open(Target::Creator(uid.into()));
        }
    }

    fn close(self) {
        self.stop(Stage::Cover);
        self.browser.sheet.set(None);
    }

    fn play(self) {
        if untracked(|| self.current()) {
            self.close();
            self.browser.show(self.index);
        }
    }

    fn copy(self) {
        if self.browser.shell.caps.clipboard
            && let Target::Online(link) = self.card.with(|c| c.target.clone())
        {
            self.browser.copy(link.to_url().into());
        }
    }

    fn adjacent(self, next: bool) -> Option<usize> {
        let b = self.browser;
        let available = |&i: &usize| b.preview_card(i).is_some();
        if next {
            (self.index + 1..b.count.get_untracked()).find(available)
        } else {
            (0..self.index).rev().find(available)
        }
    }

    fn step(self, next: bool) {
        if let Some(index) = self.adjacent(next) {
            self.stop(Stage::Cover);
            self.browser.open_preview(index);
        }
    }

    fn stop(self, stage: Stage) {
        if self.stage.get_untracked().id().is_some() {
            self.request.cancel();
            self.stage.set(stage);
            self.source.set(Value::Null);
        }
    }

    fn inspect(self) {
        let shell = self.browser.shell;
        let target = self.card.with(|c| c.target.clone());
        shell.load(
            self.info_request,
            Priority::Interactive,
            move |app| catalog::preview::inspect(app, &target),
            move |result| {
                if !untracked(|| self.current()) {
                    return;
                }
                match result {
                    Ok(value) => {
                        let info = Arc::new(value);
                        self.info.set(Some(info.clone()));
                        if let Stage::Loading(id) = self.stage.get_untracked()
                            && untracked(|| self.active())
                        {
                            self.stream(id, info);
                        }
                    }
                    Err(error) => self.stage.set(Stage::Unavailable(error.diagnostic())),
                }
            },
        );
    }

    fn toggle(self) {
        let stage = self.stage.get_untracked();
        if stage.id().is_some() {
            self.stop(Stage::Cover);
            return;
        }
        if !untracked(|| self.current() && self.active()) {
            return;
        }
        let id = self.browser.shell.next_session();
        self.stage.set(Stage::Loading(id));
        if let Some(info) = self.info.get_untracked() {
            self.stream(id, info);
        } else if matches!(stage, Stage::Unavailable(_)) {
            self.inspect();
        }
    }

    fn stream(self, id: i64, info: Arc<Info>) {
        let shell = self.browser.shell;
        shell.load(
            self.request,
            Priority::Playback,
            move |app| catalog::preview::load(app, &info),
            move |result| {
                if !untracked(|| self.current() && self.active())
                    || self.stage.get_untracked().id() != Some(id)
                {
                    return;
                }
                let media = match result {
                    Ok(media) => media,
                    Err(error) => {
                        if !matches!(error, RequestError::Network(_) | RequestError::Retryable(_)) {
                            self.info.set(None);
                        }
                        self.stage.set(Stage::Unavailable(error.diagnostic()));
                        return;
                    }
                };
                self.source.set(json!({
                    "id":id, "video":media.video,"audio":[],"referer":media.referer,
                    "userAgent":shell.client.get().user_agent(), "playing":true, "preview":true,
                    "limitMs":30000,"muted":true,"systemMedia":false,"hardwareDecode":"software"
                }));
            },
        );
    }

    fn status(self, event: &NativeEvent) {
        if event.name.as_ref() != "status" {
            return;
        }
        let Some(id) = self.stage.get_untracked().id() else {
            return;
        };
        let data = &event.data;
        if data["id"] != id {
            return;
        }
        if data["phase"] == "error" {
            self.stop(Stage::Unavailable("视频加载失败"));
        } else if data["phase"] == "ended" {
            self.stop(Stage::Finished);
        } else if data["foreground"] == false {
            self.stop(Stage::Cover);
        } else if data["firstFrame"] == true {
            let seconds = data["positionMs"].as_u64().unwrap_or_default() / 1000;
            self.stage.set(Stage::Preview(id, seconds));
        }
    }
}
