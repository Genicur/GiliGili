use super::*;
use app_core::links::{Bvid, VideoId};
use nsh_client::catalog::engagement;
use std::num::NonZeroU64;

#[derive(Clone)]
enum Membership {
    Loading,
    Guest,
    Failed,
    Ready(NonZeroU64, Rc<HashSet<Bvid>>),
}

#[derive(Clone, Copy)]
pub(super) struct Later {
    request: Task,
    refresh: Stored<bool>,
    membership: Signal<Option<(u64, Membership)>>,
    pending: Signal<HashMap<(u64, Bvid), bool>>,
}

impl Later {
    pub(super) fn new() -> Self {
        Self {
            request: Task::new(),
            refresh: stored(false),
            membership: signal_with(None, SignalEquals::Never),
            pending: signal(HashMap::new()),
        }
    }

    pub(super) fn invalidate(self) {
        self.request.cancel();
        self.refresh.replace(true);
        self.membership.set(None);
    }

    pub(super) fn removed(self, epoch: u64, bvid: &Bvid) {
        let current = self.membership.get_untracked();
        if let Some((loaded, Membership::Ready(uid, mut ids))) = current
            && loaded == epoch
        {
            Rc::make_mut(&mut ids).remove(bvid);
            self.membership
                .set(Some((epoch, Membership::Ready(uid, ids))));
        } else {
            self.invalidate();
        }
    }

    fn load(self, b: Browser) {
        let shell = b.shell;
        let epoch = shell.identity_epoch.get();
        if self
            .membership
            .with(|state| matches!(state, Some((e, _)) if *e == epoch))
        {
            return;
        }
        self.membership.set(Some((epoch, Membership::Loading)));
        let client = shell.client.get();
        let refresh = self.refresh.replace(false);
        self.request.start(async move {
            if !refresh && shell.family == UiFamily::Phone {
                timer(std::time::Duration::from_millis(450)).await;
            }
            let page = client
                .read(Priority::Background, move |app| {
                    nsh_client::library::watch_later_index(app, refresh)
                })
                .await;
            if shell.identity_epoch.get_untracked() != epoch {
                return;
            }
            let result = match page {
                Ok((uid, ids)) => Membership::Ready(uid, Rc::new(ids)),
                Err(error) if error.needs_sign_in() => Membership::Guest,
                Err(error) => {
                    log::warn!("watch later: {}", error.diagnostic());
                    Membership::Failed
                }
            };
            self.membership.set(Some((epoch, result)));
        });
    }

    fn toggle(self, b: Browser, id: VideoId, key: Bvid) {
        let shell = b.shell;
        let epoch = shell.identity_epoch.get_untracked();
        let Some((loaded, state)) = self.membership.get_untracked() else {
            return;
        };
        if loaded != epoch {
            return;
        }
        let (uid, remove) = match state {
            Membership::Loading => return,
            Membership::Guest => return b.sheet.set(Some(Sheet::Account)),
            Membership::Failed => {
                b.notify("正在重新读取稍后再看");
                return self.invalidate();
            }
            Membership::Ready(uid, saved) => (uid, saved.contains(&key)),
        };
        self.set(b, id, uid, remove, false);
    }

    pub(super) fn set(self, b: Browser, id: VideoId, uid: NonZeroU64, remove: bool, notify: bool) {
        let shell = b.shell;
        let epoch = shell.identity_epoch.get_untracked();
        if remove {
            if let Some(key) = id.bvid()
                && self
                    .pending
                    .with_untracked(|keys| keys.contains_key(&(epoch, key.into_owned())))
            {
                return;
            }
            let started = b.spawn_watch_later_remove(id, Some(uid), move |result| match result {
                Ok(()) => {
                    if notify {
                        b.notify("已移出稍后再看");
                    }
                }
                Err(error) if error.needs_sign_in() => b.sheet.set(Some(Sheet::Account)),
                Err(error) => b.notify(describe(&error)),
            });
            if !started && notify {
                b.notify("正在移出稍后再看");
            }
            return;
        }
        if b.is_watch_later_removing_video(&id) {
            if notify {
                b.notify("正在移出稍后再看");
            }
            return;
        }
        let Some(key) = id.bvid().map(|key| key.into_owned()) else {
            return b.notify("无法识别视频");
        };
        let operation = (epoch, key.clone());
        if self
            .pending
            .with_untracked(|keys| keys.contains_key(&operation))
        {
            return;
        }
        self.pending.update(|keys| {
            keys.insert(operation.clone(), true);
        });
        let client = shell.client.get();
        shell.owner.run(|| {
            spawn(async move {
                let result = client
                    .write(move |app| engagement::add_watch_later(app, &id, uid))
                    .await;
                self.pending.update(|keys| {
                    keys.remove(&operation);
                });
                if shell.identity_epoch.get_untracked() != epoch {
                    return;
                }
                match result {
                    Ok(()) => {
                        let current = self.membership.get_untracked();
                        b.watch_later_changed();
                        if let Some((loaded, Membership::Ready(actor, mut ids))) = current
                            && loaded == epoch
                            && actor == uid
                        {
                            Rc::make_mut(&mut ids).insert(key);
                            self.membership
                                .set(Some((epoch, Membership::Ready(uid, ids))));
                        }
                        if notify {
                            b.notify("已加入稍后再看");
                        }
                    }
                    Err(error) if error.needs_sign_in() => b.sheet.set(Some(Sheet::Account)),
                    Err(error) => b.notify(describe(&error)),
                }
            });
        });
    }

    pub(super) fn saved(self, b: Browser, epoch: u64, key: &Bvid) -> bool {
        if b.is_watch_later_removing_bvid_tracked(epoch, key) {
            return false;
        }
        self.pending.with(|items| items.get(&(epoch, key.clone())).copied()).unwrap_or_else(|| {
            self.membership.with(|state| {
                matches!(state, Some((loaded, Membership::Ready(_, ids))) if *loaded == epoch && ids.contains(key))
            })
        })
    }

    pub(super) fn selection(self, b: Browser, video: &VideoId) -> Option<bool> {
        let key = video.bvid()?;
        let epoch = b.shell.identity_epoch.get();
        if b.is_watch_later_removing_bvid_tracked(epoch, key.as_ref()) {
            return Some(false);
        }
        if let Some(saved) = self
            .pending
            .with(|items| items.get(&(epoch, key.as_ref().clone())).copied())
        {
            return Some(saved);
        }
        self.membership.with(|state| match state {
            Some((loaded, state)) if *loaded == epoch => match state {
                Membership::Ready(_, ids) => Some(ids.contains(key.as_ref())),
                Membership::Guest | Membership::Failed => Some(false),
                Membership::Loading => None,
            },
            _ => None,
        })
    }

    pub(super) fn toggle_selected(self, b: Browser, video: &VideoId, saved: bool) {
        if self.selection(b, video) == Some(saved)
            && let Some(key) = video.bvid()
        {
            self.toggle(b, video.clone(), key.into_owned());
        }
    }

    pub(super) fn button(
        self,
        b: Browser,
        active_index: Option<usize>,
        video: &VideoId,
    ) -> Option<View> {
        if !b.shell.caps.secure_storage {
            return None;
        }
        let key = stored(video.bvid()?.into_owned());
        let saved = move || key.with(|id| self.saved(b, b.shell.identity_epoch.get(), id));
        let busy = move || {
            let epoch = b.shell.identity_epoch.get();
            let id = key.get();
            self.membership
                .with(|state| matches!(state, None | Some((_, Membership::Loading))))
                || self
                    .pending
                    .with(|keys| keys.contains_key(&(epoch, id.clone())))
                || b.is_watch_later_removing_bvid_tracked(epoch, &id)
        };
        let Some(index) = active_index else {
            return Some(ui_nsh_widgets::VideoCard::watch_later_button(
                ui_model::design::WATCH_LATER_BG_ALPHA,
                saved,
                busy,
                || {},
            ));
        };
        let video = video.clone();
        effect(move || self.load(b));
        Some(ui_nsh_widgets::VideoCard::watch_later_button(
            ui_model::design::WATCH_LATER_BG_ALPHA,
            saved,
            busy,
            move || {
                b.shell.note_touch_input();
                b.focus.set(Focus::Card(index));
                self.toggle(b, video.clone(), key.get());
            },
        ))
    }
}
