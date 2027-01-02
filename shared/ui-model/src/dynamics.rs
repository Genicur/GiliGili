use std::{
    borrow::Cow,
    collections::{HashMap, hash_map::Entry},
    ops::Range,
    sync::LazyLock,
};

use app_core::{
    dynamics::{FollowedAuthor, MediaKind, Person, Post, Segment, Topic},
    live_browse::LiveRoomCard,
};
use regex::Regex;
use url::Url;

use crate::content_links;

pub mod preview;

pub fn card_body(post: &Post) -> Cow<'_, [Segment]> {
    let body = post.body.as_slice();
    let Some(video) = post
        .media
        .as_ref()
        .filter(|m| matches!(m.kind, MediaKind::Video { .. }))
    else {
        return Cow::Borrowed(body);
    };
    let label = video.label.trim();
    if post.full_text_in_opus || label.is_empty() || label.contains('\n') {
        return Cow::Borrowed(body);
    }
    for (index, segment) in body.iter().enumerate() {
        let Segment::Text(text) = segment else { continue };
        if !text.contains('\n') || (body.len() == 1 && text.trim() == label) {
            continue;
        }
        let last = index + 1 == body.len();
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            let whole_line = (start > 0 || index == 0) && (line.ends_with('\n') || last);
            if !whole_line || line.trim() != label {
                continue;
            }
            if !plain_actions(label, post.topic.as_ref()).is_empty() {
                return Cow::Borrowed(body);
            }
            let mut rest = text.clone();
            rest.replace_range(start..offset, "");
            if last {
                rest.truncate(rest.trim_end().len());
            }
            let mut segments = Vec::with_capacity(body.len());
            segments.extend_from_slice(&body[..index]);
            if !rest.is_empty() {
                segments.push(Segment::Text(rest));
            }
            segments.extend_from_slice(&body[index + 1..]);
            return Cow::Owned(segments);
        }
    }
    Cow::Borrowed(body)
}

pub fn merge_followed(authors: &mut Vec<FollowedAuthor>, rooms: &[LiveRoomCard]) {
    let mut positions = HashMap::with_capacity(authors.len());
    for index in 0..authors.len() {
        let next = positions.len();
        match positions.entry(authors[index].person.id) {
            Entry::Vacant(entry) => {
                entry.insert(next);
                authors.swap(next, index);
            }
            Entry::Occupied(entry) => {
                let first = *entry.get();
                if authors[first].person.avatar.is_none() {
                    authors[first].person.avatar = authors[index].person.avatar.take();
                }
            }
        }
    }
    authors.truncate(positions.len());
    for room in rooms.iter().filter(|room| room.live) {
        let Some(id) = room.streamer_id else { continue };
        if let Some(&index) = positions.get(&id) {
            let author = &mut authors[index];
            author.room.get_or_insert(room.room);
            if author.person.avatar.is_none() {
                author.person.avatar.clone_from(&room.streamer_avatar);
            }
        } else if let Some(name) = &room.streamer {
            positions.insert(id, authors.len());
            authors.push(FollowedAuthor {
                person: Person {
                    id,
                    name: name.clone(),
                    avatar: room.streamer_avatar.clone(),
                },
                has_update: false,
                room: Some(room.room),
            });
        }
    }
    authors.sort_by_key(|author| match (author.room, author.has_update) {
        (Some(_), _) => 0,
        (None, true) => 1,
        (None, false) => 2,
    });
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlainAction {
    Topic(Topic),
    Search(String),
    Link(Url),
}

#[expect(
    clippy::expect_used,
    reason = "the topic pattern is a fixed regular expression"
)]
static TOPICS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"#(?:[^\s#，。、；,;]*[\p{L}\p{N}][^\s#，。、；,;]*#|[\p{L}\p{N}_·]+(?:\.[\p{L}\p{N}_·]+)*)",
    )
    .expect("dynamic topic")
});

pub fn topic_ranges(text: &str) -> impl Iterator<Item = Range<usize>> {
    plain_actions(text, None)
        .into_iter()
        .filter_map(move |(range, action)| {
            (matches!(action, PlainAction::Search(_)) && text[range.clone()].ends_with('#'))
                .then_some(range)
        })
}

pub fn plain_actions(plain: &str, topic: Option<&Topic>) -> Vec<(Range<usize>, PlainAction)> {
    let topics = |range: Range<usize>| {
        let start = range.start;
        TOPICS.find_iter(&plain[range]).filter_map(move |tag| {
            let range = start + tag.start()..start + tag.end();
            if plain[..range.start].ends_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '/') {
                return None;
            }
            let name = tag.as_str().trim_matches('#');
            let action = topic.filter(|topic| topic.name == name).map_or_else(
                || PlainAction::Search(name.into()),
                |topic| PlainAction::Topic(topic.clone()),
            );
            Some((range, action))
        })
    };
    let mut actions = Vec::new();
    let mut start = 0;
    for (range, url) in content_links::in_prose(plain) {
        actions.extend(topics(start..range.start));
        start = range.end;
        actions.push((range, PlainAction::Link(url)));
    }
    actions.extend(topics(start..plain.len()));
    actions
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::*;

    #[test]
    fn topic_tags_allow_internal_periods_and_symbols_in_closed_tags() {
        let text =
            "更新 #鸣潮4.0版本#、#鸣潮4.0版本. 和 #句末。还有 #崩坏：星穹铁道# #C++# #未闭合，#闭合#";
        let tags: Vec<_> = plain_actions(text, None)
            .into_iter()
            .map(|(range, action)| (&text[range], action))
            .collect();
        assert_eq!(
            tags,
            [
                ("#鸣潮4.0版本#", PlainAction::Search("鸣潮4.0版本".into())),
                ("#鸣潮4.0版本", PlainAction::Search("鸣潮4.0版本".into())),
                ("#句末", PlainAction::Search("句末".into())),
                ("#崩坏：星穹铁道#", PlainAction::Search("崩坏：星穹铁道".into())),
                ("#C++#", PlainAction::Search("C++".into())),
                ("#未闭合", PlainAction::Search("未闭合".into())),
                ("#闭合#", PlainAction::Search("闭合".into())),
            ]
        );
    }

    #[test]
    fn matching_post_topic_resolves_to_topic_action_while_urls_keep_fragments() {
        let topic = Topic {
            id: NonZeroU64::new(7).unwrap(),
            name: "问卷".into(),
        };
        let address = "https://example.com/survey?a=1&b=2#survey";
        let text = format!("#问卷# #其他# 链接见{address}");
        let actions: Vec<_> = plain_actions(&text, Some(&topic))
            .into_iter()
            .map(|(range, action)| (&text[range], action))
            .collect();
        assert_eq!(
            actions,
            [
                ("#问卷#", PlainAction::Topic(topic)),
                ("#其他#", PlainAction::Search("其他".into())),
                (address, PlainAction::Link(Url::parse(address).unwrap())),
            ]
        );
    }
}
