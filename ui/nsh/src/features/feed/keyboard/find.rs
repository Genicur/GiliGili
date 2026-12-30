use super::*;
use serde_json::json;

const EVENT: &str = "giligili.terminalFind";
const LIMIT: usize = 80;

#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Request {
    Query {
        id: u64,
        term: String,
    },
    Select {
        term: String,
        key: String,
        index: usize,
    },
    Repeat {
        previous: bool,
    },
}

fn line(text: &str, limit: usize) -> String {
    text.chars()
        .take(limit)
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

fn matches(cards: &[Rc<Card>], term: &str, visible: impl Fn(&Card) -> bool) -> Vec<usize> {
    let term = term.trim();
    if term.bytes().all(|b| b.is_ascii_digit())
        && let Ok(number) = term.parse::<usize>()
        && let Some(index) = number.checked_sub(1)
        && cards.get(index).is_some_and(|c| visible(c))
    {
        return vec![index];
    }
    let term = term.to_lowercase();
    let words: Vec<_> = term.split_whitespace().collect();
    cards
        .iter()
        .enumerate()
        .filter_map(|(index, card)| {
            if !visible(card) {
                return None;
            }
            if words.is_empty() {
                return Some(index);
            }
            let title = card.display_title().to_lowercase();
            let owner = card.owner.to_lowercase();
            words
                .iter()
                .all(|&word| title.contains(word) || owner.contains(word))
                .then_some(index)
        })
        .collect()
}

fn key(generation: u64, index: usize, card: &Card) -> String {
    format!("{generation}/{index}/{}", card.target.key())
}

fn hits(cards: &[Rc<Card>], indices: &[usize], generation: u64) -> Vec<Value> {
    indices
        .iter()
        .take(LIMIT)
        .map(|&index| {
            let card = &cards[index];
            json!({
                "key": key(generation, index, card),
                "index": index + 1,
                "title": line(&card.display_title(), 96),
                "owner": line(&card.owner, 40)
            })
        })
        .collect()
}

fn selection_rank(
    cards: &[Rc<Card>],
    indices: &[usize],
    generation: u64,
    number: usize,
    expected: &str,
) -> Option<usize> {
    let index = number.checked_sub(1)?;
    let rank = indices.binary_search(&index).ok()?;
    (rank < LIMIT && key(generation, index, cards.get(index)?) == expected).then_some(rank)
}

fn next_rank(indices: &[usize], focus: Focus, previous: bool) -> Option<usize> {
    let last = indices.len().checked_sub(1)?;
    let Focus::Card(current) = focus else {
        return Some(if previous { last } else { 0 });
    };
    if previous {
        Some(
            indices
                .partition_point(|&i| i < current)
                .checked_sub(1)
                .unwrap_or(last),
        )
    } else {
        Some(indices.partition_point(|&i| i <= current) % indices.len())
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    term: String,
    number: usize,
    rank: usize,
    total: usize,
    loaded: usize,
}

impl Selection {
    pub(super) fn notice(&self, number: usize, count: usize) -> Option<String> {
        (self.number == number && self.loaded == count)
            .then(|| format!("第 {number} 项 · 匹配 {}/{}", self.rank, self.total))
    }
}

pub(super) fn listen(b: Browser) -> Signal<Option<Selection>> {
    let last = signal(None::<Selection>);
    let generation = stored(0u64);
    effect(move || {
        b.route.with(|_| ());
        b.shell.identity_epoch.get();
        generation.replace(generation.get().wrapping_add(1));
        last.set(None);
    });
    on_host_event(EVENT, move |payload| {
        let Ok(request) = serde_json::from_value::<Request>(payload.clone()) else {
            return;
        };
        let term = match &request {
            Request::Query { term, .. } | Request::Select { term, .. } => term.clone(),
            Request::Repeat { .. } => {
                let Some(selection) = last.get_untracked() else {
                    return;
                };
                selection.term
            }
        };
        let revision = generation.get();
        let indices = if untracked(|| b.terminal_grid()) {
            b.rows.with(|rows| {
                b.dismissed.with_untracked(|dismissed| {
                    matches(&rows.items, &term, |card| {
                        dismissed.is_empty() || !dismissed.contains_key(&card.target.key())
                    })
                })
            })
        } else {
            Vec::new()
        };
        let rank = match request {
            Request::Query { id, .. } => {
                generation.replace(revision.wrapping_add(1));
                let items = b
                    .rows
                    .with(|rows| hits(&rows.items, &indices, generation.get()));
                host_post(
                    EVENT,
                    json!({"id": id, "total": indices.len(), "hits": items}),
                );
                return;
            }
            Request::Select { key, index, .. } => {
                let rank = b
                    .rows
                    .with(|rows| selection_rank(&rows.items, &indices, revision, index, &key));
                let Some(rank) = rank else {
                    b.notify("列表已变化，请重新查找");
                    return;
                };
                rank
            }
            Request::Repeat { previous } => {
                let Some(rank) = next_rank(&indices, b.focus.get_untracked(), previous) else {
                    b.notify("本页没有匹配项");
                    return;
                };
                rank
            }
        };
        generation.replace(revision.wrapping_add(1));
        let index = indices[rank];
        b.shell.note_key_input();
        b.restore.cancel();
        b.confirm.cancel();
        b.anchor.replace(index);
        b.focus.set(Focus::Card(index));
        b.scroll_to_card(index, 0.5, 0.);
        last.set(Some(Selection {
            term,
            number: index + 1,
            rank: rank + 1,
            total: indices.len(),
            loaded: b.count.get_untracked(),
        }));
    });
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u64, title: &str, owner: &str) -> Rc<Card> {
        let mut item = crate::features::feed::tests::sample_page(id)
            .items
            .remove(0);
        item.title = title.into();
        item.owner = owner.into();
        Rc::new(item)
    }

    #[test]
    fn combines_words_across_title_and_author_and_preserves_original_indices() {
        let items = [
            card(1, "Rust 视频", "Alice"),
            card(2, "rust 直播", "Bob"),
            card(3, "RUST 2026", "Ålice 直播"),
        ];
        let matches = |text: &str| matches(&items, text, |item| item.owner != "Bob");
        assert_eq!(matches(" "), [0, 2]);
        assert_eq!(matches("  åLICE\t  rUsT  直播"), [2]);
        assert!(matches("bob").is_empty());
        assert_eq!(matches("3"), [2]);
        assert_eq!(matches("2026"), [2]);
        assert_eq!(matches("1"), [0]);
        assert_eq!(matches("rust"), [0, 2]);
        assert_eq!(hits(&items, &matches("rust"), 2)[1]["index"], 3);
    }

    #[test]
    fn numeric_selection_outranks_text_and_rejects_stale_or_hidden_cards() {
        let mut items = [card(1, "2", ""), card(2, "second", "")];
        assert_eq!(matches(&items, "2", |_| true), [1]);
        let expected = key(9, 1, &items[1]);
        assert_eq!(selection_rank(&items, &[0, 1], 9, 2, &expected), Some(1));
        assert_eq!(selection_rank(&items, &[0, 1], 9, 0, &expected), None);
        assert_eq!(selection_rank(&items, &[0, 1], 10, 2, &expected), None);
        assert_eq!(selection_rank(&items, &[0], 9, 2, &expected), None);
        items.swap(0, 1);
        assert_eq!(selection_rank(&items, &[0, 1], 9, 2, &expected), None);
    }

    #[test]
    fn repeats_beyond_preview_limit_and_wraps_relative_to_current_focus() {
        let items: Vec<_> = (1..=84).map(|id| card(id, "Test", "UP")).collect();
        let indices = matches(&items, "", |_| true);
        assert_eq!(indices.len(), 84);
        assert_eq!(hits(&items, &indices, 1).len(), 80);
        assert_eq!(next_rank(&indices, Focus::Card(79), false), Some(80));
        assert_eq!(next_rank(&indices, Focus::Card(83), false), Some(0));
        assert_eq!(next_rank(&indices, Focus::Card(0), true), Some(83));
        assert_eq!(next_rank(&[1, 8], Focus::Card(5), true), Some(0));
        assert_eq!(next_rank(&[1, 8], Focus::Card(5), false), Some(1));
        assert_eq!(next_rank(&[], Focus::Card(0), false), None);
    }

    #[test]
    fn notice_tracks_the_focused_item_and_loaded_list() {
        let selection = Selection {
            term: "rust".into(),
            number: 7,
            rank: 2,
            total: 3,
            loaded: 12,
        };
        assert!(selection.notice(7, 12).is_some());
        assert!(selection.notice(6, 12).is_none());
        assert!(selection.notice(7, 24).is_none());
    }

    #[test]
    fn labels_keep_unicode_but_not_terminal_controls_or_line_breaks() {
        assert_eq!(line("界🎬abc", 3), "界🎬a");
        assert_eq!(
            line("A\nB\rC\tD\u{1b}E\u{2028}F\u{202e}G", 32),
            "A B C D E F G"
        );
    }
}
