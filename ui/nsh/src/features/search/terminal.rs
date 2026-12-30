use super::*;
use futures_util::FutureExt;
use nsh_client::search::hints::{self, Options, Source};

const EVENT: &str = "giligili.terminalHints";
const LIMIT: usize = 6;

fn source(term: &str, options: Option<Options>) -> Option<Source> {
    let options = options?;
    if term.is_empty() {
        options.hot.then_some(Source::Hot)
    } else {
        (options.suggestions && hints::suggestible(term)).then_some(Source::Suggestions)
    }
}

fn history(terms: Vec<String>, term: &str) -> Vec<String> {
    let needle = term.to_lowercase();
    terms
        .into_iter()
        .filter(|item| needle.is_empty() || item.to_lowercase().contains(&needle))
        .take(LIMIT)
        .collect()
}

fn accepts(previous: Option<(u64, bool)>, id: u64, query: bool, remove: bool) -> bool {
    previous
        .is_none_or(|(last, submitted)| id > last || (id == last && !submitted && query && !remove))
}

struct Published {
    owner: u64,
    term: String,
    words: Vec<String>,
}

impl Published {
    fn allows(&self, owner: u64, term: &str, word: &str) -> bool {
        self.owner == owner
            && self.term == term
            && !word.is_empty()
            && self.words.iter().any(|item| item == word)
    }
}

#[derive(Clone, Copy)]
pub(in crate::features) struct Session {
    read: Task,
    published: Stored<Option<Published>>,
}

impl Session {
    pub(in crate::features) fn cancel(self) {
        self.read.cancel();
        self.published.replace(None);
    }
}

pub(in crate::features) fn listen(shell: Shell) -> Session {
    let session = Session {
        read: Task::new(),
        published: stored(None),
    };
    let last_id = stored(None);
    let pending = stored(None);
    let context = computed(move || {
        let (remember, options) = shell.preferences.with(|p| (p.remember(), p.search));
        (
            shell.identity_epoch.get(),
            remember,
            options,
            lifecycle() == Lifecycle::Background,
        )
    });
    effect(move || {
        context.get();
        session.cancel();
    });
    on_host_event(EVENT, move |request| {
        let Some(id) = request.get("id").and_then(Value::as_u64) else {
            return;
        };
        let term = request.get("term").and_then(Value::as_str);
        let remove = request.get("remove");
        if !accepts(last_id.get(), id, term.is_some(), remove.is_some()) {
            return;
        }
        last_id.replace(Some((id, term.is_some())));
        session.read.cancel();
        let published = session.published.replace(None);
        let Some(term) = term else {
            return;
        };
        let expected = context.get_untracked();
        let (owner, remember, options, background) = expected;
        if background {
            return;
        }
        let term = term.trim().to_owned();
        let source = source(&term, options);
        let epoch = nsh_client::snapshots::epoch();
        let client = shell.client.get();
        let mut error = None;
        if let Some(value) = remove {
            let word = value.as_str().filter(|word| {
                published
                    .as_ref()
                    .is_some_and(|rows| rows.allows(owner, &term, word))
            });
            if let (Some(word), Some(recording)) = (word, nsh_client::history::recording(remember))
            {
                let word = word.to_owned();
                let writer = client.clone();
                let write = async move {
                    writer
                        .write(move |app| {
                            recording.check()?;
                            catalog::remove_search(app, &word)
                        })
                        .await
                        .is_ok()
                }
                .shared();
                pending.replace(Some(write.clone()));
                spawn_in(shell.owner, async move {
                    write.await;
                });
            } else {
                error = Some("搜索历史已变化，请重新选择");
            }
        }
        let removing = remove.is_some();
        session.read.start(async move {
            if let Some(write) = pending.get()
                && !write.await
                && removing
                && error.is_none()
            {
                error = Some("记录删除失败，请重试");
            }
            if context.get_untracked() != expected {
                return;
            }
            let history = if remember {
                match client.read_local(catalog::search_history).await {
                    Ok(rows) => history(rows, &term),
                    Err(_) => {
                        error.get_or_insert("无法读取本机搜索历史");
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            if context.get_untracked() != expected {
                return;
            }
            session.published.replace(Some(Published {
                owner,
                term: term.clone(),
                words: history.clone(),
            }));
            let publish = |hot: Vec<String>, suggestions: Vec<String>| {
                let mut payload = serde_json::json!({
                    "id": id,
                    "history": history,
                    "suggestions": suggestions,
                    "hot": hot
                });
                if let Some(message) = error {
                    payload["error"] = Value::String(message.into());
                }
                host_post(EVENT, payload);
            };
            publish(Vec::new(), Vec::new());
            let directory = async {
                let source = source?;
                if source == Source::Hot
                    && let Some(rows) = shell
                        .search_cache
                        .with(|cache| cache.directory[0].as_ref()?.get(owner).cloned())
                {
                    return Some(rows);
                }
                let query = term.clone();
                let rows = client
                    .read(Priority::Interactive, move |app| {
                        hints::load(app, source, &query)
                    })
                    .await
                    .ok()?;
                if source == Source::Hot && context.get_untracked() == expected {
                    shell.search_cache.with(|cache| {
                        cache.directory[0] = Some(Recent::new(owner, epoch, rows.clone()))
                    });
                }
                Some(rows)
            };
            let Some(mut rows) = directory.await else {
                return;
            };
            if context.get_untracked() != expected {
                return;
            }
            if source == Some(Source::Hot) {
                rows.truncate(LIMIT);
                publish(rows, Vec::new());
            } else {
                let suggestions = rows
                    .into_iter()
                    .filter(|item| !item.eq_ignore_ascii_case(&term))
                    .take(LIMIT)
                    .collect();
                publish(Vec::new(), suggestions);
            }
        });
    });
    session
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_debounced_query_can_follow_its_cancel_but_not_replay_a_write() {
        assert!(accepts(None, 1, true, false));
        assert!(accepts(Some((1, true)), 2, false, false));
        assert!(accepts(Some((2, false)), 2, true, false));
        assert!(!accepts(Some((2, false)), 2, true, true));
        assert!(!accepts(Some((2, true)), 2, true, true));
        assert!(!accepts(Some((2, true)), 1, true, false));
        assert!(accepts(Some((2, true)), 3, true, true));
    }

    #[test]
    fn removal_is_scoped_to_the_exact_returned_history() {
        let words: Vec<_> = (0..8).map(|i| format!("终端 {i}")).collect();
        let shown = Published {
            owner: 42,
            term: "端".into(),
            words: history(words, "端"),
        };
        assert!(shown.allows(42, "端", "终端 5"));
        assert!(!shown.allows(42, "端", "终端 6"));
        assert!(!shown.allows(43, "端", "终端 1"));
        assert!(!shown.allows(42, "终端", "终端 1"));
        assert!(!shown.allows(42, "端", "端"));
        assert!(!shown.allows(42, "端", ""));
    }

    #[test]
    fn requests_only_allowed_sources() {
        let mut options = Options {
            recording: false,
            suggestions: true,
            hot: true,
            discovery: true,
            default_word: true,
        };
        assert_eq!(source("", Some(options)), Some(Source::Hot));
        assert_eq!(source("镜头", Some(options)), Some(Source::Suggestions));
        for term in ["BV1knSMzvEic", "https://b23.tv/a", "12", "a", "a@b"] {
            assert_eq!(source(term, Some(options)), None);
        }
        options.suggestions = false;
        options.hot = false;
        for term in ["", "镜头"] {
            assert_eq!(source(term, Some(options)), None);
            assert_eq!(source(term, None), None);
        }
    }

    #[test]
    fn filters_history_before_limiting_in_recency_order() {
        let words: Vec<_> = (0..8).map(|i| format!("Kitty {i}")).collect();
        assert_eq!(history(words.clone(), ""), words[..6]);
        assert_eq!(history(words, "TY 7"), ["Kitty 7"]);
    }
}
