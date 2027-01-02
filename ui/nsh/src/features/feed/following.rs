use super::*;
use crate::kit::controls::{ButtonVariant, button};
use nsh_client::social::{self, Link, Query, Stream};
use ui_nsh_widgets::relations::Author as FollowedAuthor;
pub(super) use ui_nsh_widgets::relations::FollowingAction as Entry;

#[derive(Clone, Copy)]
pub(super) struct Following {
    authors: Signal<Option<Rc<Vec<FollowedAuthor>>>>,
    has_more: Signal<bool>,
    request: Task,
    pending: Stored<bool>,
    updated: Stored<Option<nsh_core::time::Instant>>,
    mine: Task,
}

impl Following {
    pub(super) fn new() -> Self {
        Self {
            authors: signal(None),
            has_more: signal(false),
            request: Task::new(),
            pending: stored(false),
            updated: stored(None),
            mine: Task::new(),
        }
    }

    pub(super) fn clear(self) {
        self.mine.cancel();
        self.cancel();
        self.updated.replace(None);
        self.authors.set(None);
        self.has_more.set(false);
    }

    pub(super) fn apply(self, b: Browser, strip: social::FollowingStrip) {
        let authors: Vec<_> = strip
            .authors
            .into_iter()
            .map(|a| FollowedAuthor {
                id: a.id,
                name: a.name,
                avatar: a
                    .avatar
                    .map(|url| nsh_client::rich::thumbnail(&url, 96).unwrap_or(url)),
                room: a.room,
                has_update: a.has_update,
            })
            .collect();
        if let Focus::Author(entry) = b.focus.get_untracked() {
            let large = b.shell.family == UiFamily::LargeScreen;
            let next = match entry {
                Entry::Posts(uid) | Entry::Live(uid) => {
                    match authors.iter().find(|a| a.id == uid) {
                        None => Entry::All,
                        Some(author) if large && author.room.is_some() => entry,
                        Some(author) => author.primary_action(large),
                    }
                }
                Entry::More if !b.shell.tv && !strip.has_more => Entry::All,
                _ => entry,
            };
            if next != entry {
                b.focus.set(Focus::Author(next));
            }
        }
        self.has_more.set(strip.has_more);
        self.authors.set(Some(Rc::new(authors)));
    }

    pub(super) fn cancel(self) {
        self.request.cancel();
        self.pending.replace(false);
    }

    pub(super) fn load(self, b: Browser, refresh: bool) {
        if !refresh
            && (self.pending.get()
                || self.updated.get().is_some_and(|at| {
                    nsh_core::time::now().saturating_duration_since(at)
                        < app_core::snapshots::FOLLOW_POLICY.fresh_for
                }))
        {
            return;
        }
        self.pending.replace(true);
        let epoch = b.shell.identity_epoch.get_untracked();
        self.request.start(async move {
            let result = self.read(b, refresh, epoch).await;
            self.pending.replace(false);
            if epoch != b.shell.identity_epoch.get_untracked() {
                return;
            }
            match result {
                Ok(strip) => {
                    self.updated.replace(Some(nsh_core::time::now()));
                    self.apply(b, strip);
                }
                Err(e) if e.needs_sign_in() => {
                    self.updated.replace(None);
                    self.has_more.set(false);
                    self.authors.set(None);
                }
                Err(e) => log::warn!("followed authors: {}", e.diagnostic()),
            }
        });
    }

    async fn read(
        self,
        b: Browser,
        refresh: bool,
        epoch: u64,
    ) -> Result<social::FollowingStrip, RequestError> {
        let client = b.shell.client.get();
        let apply = |preview: Option<social::FollowingStrip>| {
            if epoch != b.shell.identity_epoch.get_untracked() {
                return Err(RequestError::Unavailable("主账号已切换".into()));
            }
            if let Some(strip) = preview {
                self.apply(b, strip);
            }
            Ok(())
        };
        let cached = if refresh {
            None
        } else {
            let show = self.authors.with_untracked(Option::is_none);
            let (cached, preview) = client
                .read_local(move |app| {
                    let (authors, stale) = social::Authors::cached(app)?;
                    let preview = authors
                        .as_ref()
                        .filter(|_| show)
                        .map(social::Authors::preview);
                    Ok((authors.filter(|_| !stale), preview))
                })
                .await?;
            apply(preview)?;
            cached
        };
        let authors = if let Some(authors) = cached {
            authors
        } else {
            let show = self.authors.with_untracked(Option::is_none);
            let (authors, preview) = client
                .read(Priority::Background, move |app| {
                    let authors = social::Authors::fetch(app)?;
                    let preview = show.then(|| authors.preview());
                    Ok((authors, preview))
                })
                .await?;
            apply(preview)?;
            authors
        };
        client
            .read(Priority::Background, move |app| {
                authors.with_live(app, refresh)
            })
            .await
    }

    pub(super) fn empty(self) -> bool {
        self.authors
            .with(|a| a.as_ref().is_some_and(|a| a.is_empty()))
    }

    pub(super) fn visible(self, large: bool) -> bool {
        self.authors.with_untracked(|a| {
            a.as_ref()
                .is_some_and(|authors| large || !authors.is_empty())
        })
    }

    pub(super) fn entries(self, b: Browser) -> Vec<Entry> {
        let Some(authors) = self.authors.get_untracked() else {
            return Vec::new();
        };
        let large = b.shell.family == UiFamily::LargeScreen;
        let mut entries = vec![Entry::All];
        for author in authors.iter() {
            entries.push(author.primary_action(large));
            if large && author.room.is_some() {
                entries.push(Entry::Live(author.id));
            }
        }
        if large {
            if b.shell.tv || self.has_more.get_untracked() {
                entries.push(Entry::More);
            }
            if !b.shell.tv {
                entries.push(Entry::Mine);
            }
        }
        entries
    }

    pub(super) fn step(self, b: Browser, current: Entry, right: bool) -> Focus {
        let entries = self.entries(b);
        let Some(i) = entries.iter().position(|&action| action == current) else {
            return Focus::Author(Entry::All);
        };
        let next = if right {
            (i + 1).min(entries.len() - 1)
        } else {
            i.saturating_sub(1)
        };
        Focus::Author(entries[next])
    }

    pub(super) fn open(self, b: Browser, entry: Entry) {
        let Some(authors) = self.authors.get_untracked() else {
            return;
        };
        let phone = b.shell.family == crate::policy::UiFamily::Phone;
        let author = match entry {
            Entry::All if b.shell.tv => return b.go(super::social::tv_start()),
            Entry::All if phone && b.route.with_untracked(super::social::phone_index).is_none() => {
                b.back();
                return;
            }
            Entry::All => return b.go(super::social::start(true, social::Filter::All)),
            Entry::More => return b.go(Browse::Social(Stream::Authors.into())),
            Entry::Mine => return self.own_space(b, nsh_client::creator::Shelf::Posts),
            Entry::Live(uid) => {
                if let Some(room) = authors.iter().find(|a| a.id == uid).and_then(|a| a.room) {
                    b.focus.set(Focus::Author(entry));
                    b.open(Target::Live(room));
                }
                return;
            }
            Entry::Posts(uid) => {
                let Some(author) = authors.iter().find(|a| a.id == uid) else {
                    return;
                };
                author
            }
        };
        if !phone {
            let query = if b.shell.tv {
                Query::followed_videos(author.id, author.name.clone())
            } else {
                Link::Following(author.id).query(author.name.clone())
            };
            return b.go(Browse::Social(query));
        }
        if b.route.with_untracked(
            |r| matches!(r, Browse::Social(q) if q.stream==Stream::Following(author.id)),
        ) {
            b.back();
            return;
        }
        let route = Link::Following(author.id).query(author.name.clone());
        if b.route.with_untracked(super::social::phone_index).is_none() {
            b.reset_grid();
            b.route.set(Browse::Social(route));
            b.fetch(Load::Open);
        } else {
            b.open_grid(Browse::Social(route), None);
        }
    }

    pub(super) fn strip(self, b: Browser, large: bool) -> impl IntoElement {
        let ctx = b.shell.ui_ctx;
        if !large {
            effect(move || {
                let Browse::Social(Query {
                    stream: Stream::Following(uid),
                    ..
                }) = b.route.get()
                else {
                    return;
                };
                if !b.load.with(|load| matches!(load, FeedLoad::Idle)) || b.count.get() == 0 {
                    return;
                }
                if let Some(mut authors) = self.authors.get()
                    && let Some(index) = authors.iter().position(|a| a.id == uid && a.has_update)
                {
                    Rc::make_mut(&mut authors)[index].has_update = false;
                    self.authors.set(Some(authors));
                }
            });
        }
        dynamic(move || {
            let authors = self.authors.get()?;
            if (!large && (authors.is_empty() || !b.route.with(super::social::timeline)))
                || b.load.with(FeedLoad::needs_sign_in)
            {
                return None;
            }
            let selected = b.route.with(|r| match r {
                Browse::Social(Query {
                    stream: Stream::Following(uid),
                    ..
                }) => Some(*uid),
                _ => None,
            });
            Some(ui_nsh_widgets::relations::following_strip(
                ctx,
                large,
                authors.as_slice(),
                self.has_more.get(),
                selected,
                move |i| b.focused(Focus::Author(i)),
                move |i| {
                    b.shell.note_touch_input();
                    self.open(b, i);
                },
            ))
        })
    }
}

pub(super) fn guest(b: Browser) -> View {
    let ctx = b.shell.ui_ctx;
    view()
        .test_id("social-guest")
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(tokens::space::LG))
        .child(
            text(if b.shell.tv {
                "登录后查看关注 UP 主视频投稿"
            } else {
                "登录后查看关注动态"
            })
            .text_size(px(17.))
            .text_color(tokens::INK),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(tokens::space::MD))
                .child(
                    button(
                        ctx,
                        None,
                        "登录",
                        if crate::terminal() {
                            ButtonVariant::Outlined
                        } else {
                            ButtonVariant::Primary
                        },
                        move || b.focused(Focus::Card(0)),
                        || false,
                        || true,
                        move || {
                            b.shell.note_touch_input();
                            b.empty_action();
                        },
                    )
                    .test_id("social-login"),
                )
                .child((!b.shell.tv).then(|| {
                    button(
                        ctx,
                        None,
                        "浏览话题",
                        ButtonVariant::Outlined,
                        move || b.focused(Focus::Topics),
                        || false,
                        || true,
                        move || {
                            b.shell.note_touch_input();
                            b.search_topics("");
                        },
                    )
                    .test_id(if crate::terminal() {
                        "social-guest-topics"
                    } else {
                        "social-topics"
                    })
                })),
        )
}

impl Following {
    fn own_space(self, b: Browser, shelf: nsh_client::creator::Shelf) {
        use app_core::accounts::{Identity, Purpose};
        use nsh_client::creator::{Location, Query, Shelf};
        let epoch = b.shell.identity_epoch.get_untracked();
        let route = b.route.get_untracked();
        b.shell.load_local(
            self.mine,
            |app| {
                nsh_client::account::snapshot(app)
                    .map(|snapshot| snapshot.selected(Purpose::Main))
                    .map_err(|_| RequestError::Retryable("无法读取主账号".into()))
            },
            move |result| {
                if epoch != b.shell.identity_epoch.get_untracked()
                    || b.route.get_untracked() != route
                    || b.covered()
                {
                    return;
                }
                match result {
                    Ok(Identity::Saved(uid)) if shelf == Shelf::Following => {
                        b.go(Browse::Creator(Query::mine(uid, Shelf::Following)))
                    }
                    Ok(Identity::Saved(uid)) => b.open(Target::Creator(Location { uid, shelf })),
                    Ok(Identity::Guest) => b.sheet.set(Some(Sheet::Account)),
                    Err(e) => b.notify(describe(&e)),
                }
            },
        );
    }
}
