use std::{
    cell::OnceCell,
    collections::HashMap,
    num::NonZeroU64,
    ops::{Deref, Range},
    rc::Rc,
    sync::{Arc, LazyLock},
};

use app_core::{
    comments::{EmoteSize, Picture},
    dynamics::{
        FeedItem, Media, MediaKind, Post, ReservationControl, ReservationUpdate, Segment, Stats, Topic,
        segment_text,
    },
};
use gpui_kit::SharedString;
use regex::Regex;
use url::Url;

use ui_core::dynamics::PlainAction;
pub use ui_core::dynamics::topic_ranges;

pub(super) enum FeedRow {
    Post(PostSnapshot),
    Folded(String),
}

impl From<FeedItem> for FeedRow {
    fn from(item: FeedItem) -> Self {
        match item {
            FeedItem::Post(post) => Self::Post(PostSnapshot::from(*post)),
            FeedItem::Folded(label) => Self::Folded(label),
        }
    }
}

pub(super) struct PostSnapshot {
    post: Rc<Post>,
    prepared: OnceCell<Box<PreparedCard>>,
}

impl From<Post> for PostSnapshot {
    fn from(post: Post) -> Self {
        Self { post: Rc::new(post), prepared: OnceCell::new() }
    }
}

impl Deref for PostSnapshot {
    type Target = Post;

    fn deref(&self) -> &Post {
        &self.post
    }
}

impl PostSnapshot {
    pub(super) fn handle(&self) -> Rc<Post> {
        self.post.clone()
    }

    fn prepared(&self) -> &PreparedCard {
        self.prepared.get_or_init(Box::default)
    }

    pub(super) fn prepare(&mut self) -> bool {
        if self.prepared.get().is_some() {
            return false;
        }
        self.prepared = OnceCell::from(Box::default());
        true
    }

    pub(super) fn discard_prepared(&mut self) {
        self.prepared.take();
    }

    pub(super) fn content(&self) -> CardContent<'_> {
        CardContent { post: self, prepared: &self.prepared().main }
    }

    pub(super) fn quoted_content(&self) -> Option<CardContent<'_>> {
        self.original
            .as_deref()
            .map(|post| CardContent { post, prepared: &self.prepared().quoted })
    }

    pub(super) fn list_images(&self) -> impl Iterator<Item = &ui_kit::ui::ListImages> {
        self.prepared
            .get()
            .into_iter()
            .flat_map(|card| [&card.main, &card.quoted])
            .filter_map(|content| content.images.get())
    }

    pub(super) fn stats_mut(&mut self) -> &mut Stats {
        &mut Rc::make_mut(&mut self.post).stats
    }

    pub(super) fn set_pinned(&mut self, pinned: bool) {
        if self.pinned != pinned {
            Rc::make_mut(&mut self.post).pinned = pinned;
        }
    }

    pub(super) fn set_private(&mut self, private: bool) {
        if self.private != private {
            Rc::make_mut(&mut self.post).private = private;
        }
    }

    pub(super) fn update_reservation(&mut self, id: NonZeroU64, update: &ReservationUpdate) {
        let matches = |post: &Post| {
            post.reservation.as_ref().is_some_and(|reservation| {
                reservation.id == id && matches!(reservation.control, ReservationControl::Toggle(_))
            })
        };
        if !std::iter::successors(Some(&**self), |post| post.original.as_deref()).any(matches) {
            return;
        }
        let mut row = Some(Rc::make_mut(&mut self.post));
        while let Some(post) = row {
            if let Some(reservation) = &mut post.reservation
                && reservation.id == id
                && let ReservationControl::Toggle(toggle) = &mut reservation.control
            {
                toggle.status = update.status;
                if let Some(total) = update.total {
                    reservation.total = Some(total);
                }
                if let Some(text) = &update.participation {
                    reservation.participation = Some(text.clone());
                }
            }
            row = post.original.as_deref_mut();
        }
    }
}

#[derive(Default)]
struct PreparedCard {
    main: PreparedContent,
    quoted: PreparedContent,
}

#[derive(Default)]
struct PreparedContent {
    body: OnceCell<Rc<BodyPlan>>,
    pictures: OnceCell<Arc<[Picture]>>,
    images: OnceCell<ui_kit::ui::ListImages>,
}

pub(super) struct CardContent<'a> {
    pub(super) post: &'a Post,
    prepared: &'a PreparedContent,
}

pub(super) struct CardText<'a> {
    pub(super) title: &'a str,
    pub(super) body: Option<&'a Rc<BodyPlan>>,
    pub(super) video_title: Option<&'a Rc<BodyPlan>>,
}

impl CardContent<'_> {
    pub(super) fn text(&self, media: Option<&Media>) -> CardText<'_> {
        let mut title = self.post.title.as_str();
        let mut body = (!self.post.body.is_empty()).then(|| self.body());
        let mut video_title = None;
        if let Some(media) = media.filter(|media| matches!(media.kind, MediaKind::Video { .. })) {
            let label = media.label.trim();
            if title.trim() == label {
                title = "";
            }
            video_title = body
                .take_if(|plan| {
                    !self.post.full_text_in_opus
                        && plan.text.trim() == label
                        && plan
                            .spans
                            .iter()
                            .all(|span| matches!(span.kind, SpanKind::Emoji { .. }))
                })
                .filter(|plan| !plan.spans.is_empty());
        }
        CardText { title, body, video_title }
    }

    pub(super) fn fits_quote_photo(&self) -> bool {
        !self.post.pictures.is_empty()
            && !self.post.body.is_empty()
            && self.post.media.is_none()
            && self.post.vote.is_none()
            && !self.body().has_large_emote()
    }

    pub(super) fn body(&self) -> &Rc<BodyPlan> {
        self.prepared.body.get_or_init(|| {
            let body = ui_core::dynamics::card_body(self.post);
            Rc::new(BodyPlan::new(&body, self.post.topic.as_ref()))
        })
    }

    pub(super) fn images(&self) -> &ui_kit::ui::ListImages {
        self.prepared.images.get_or_init(Default::default)
    }

    pub(super) fn pictures(&self) -> &Arc<[Picture]> {
        self.prepared.pictures.get_or_init(|| self.post.pictures.clone().into())
    }
}

pub(super) struct BodyPlan {
    pub(super) text: SharedString,
    pub(super) spans: Vec<Span>,
    pub(super) long: bool,
}

pub(super) struct Span {
    pub(super) range: Range<usize>,
    pub(super) kind: SpanKind,
}

pub(super) enum SpanKind {
    Accent(Option<TextAction>),
    Emoji {
        token: String,
        url: Option<String>,
        size: EmoteSize,
    },
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) enum TextAction {
    User(NonZeroU64),
    Topic(Topic),
    Search(String),
    Link(Url),
}

impl From<PlainAction> for TextAction {
    fn from(action: PlainAction) -> Self {
        match action {
            PlainAction::Topic(topic) => Self::Topic(topic),
            PlainAction::Search(query) => Self::Search(query),
            PlainAction::Link(url) => Self::Link(url),
        }
    }
}

#[expect(
    clippy::expect_used,
    reason = "the emote pattern is a fixed regular expression"
)]
static EMOTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\[\]\r\n]+\]").expect("emote token"));

pub fn has_emote_token(text: &str) -> bool {
    EMOTES.is_match(text)
}

impl BodyPlan {
    pub(super) fn has_large_emote(&self) -> bool {
        self.spans.iter().any(|span| {
            matches!(span.kind, SpanKind::Emoji { size: EmoteSize::Large, url: Some(_), .. })
        })
    }

    pub(super) fn upload(title: &str, emotes: Option<&HashMap<String, String>>) -> Self {
        let mut text = String::with_capacity(title.len());
        let mut spans = Vec::new();
        let mut end = 0;
        for range in topic_ranges(title) {
            text.push_str(&title[end..range.start]);
            if range.start > 0 {
                text.push('\u{200b}');
            }
            let start = text.len();
            for ch in title[range.clone()].chars() {
                if text.len() > start {
                    text.push('\u{2060}');
                }
                text.push(ch);
            }
            spans.push(Span {
                range: start..text.len(),
                kind: SpanKind::Accent(None),
            });
            end = range.end;
        }
        text.push_str(&title[end..]);
        if let Some(emotes) = emotes {
            for token in EMOTES.find_iter(&text) {
                if let Some(url) = emotes.get(token.as_str()) {
                    spans.push(Span {
                        range: token.range(),
                        kind: SpanKind::Emoji {
                            token: token.as_str().into(),
                            url: Some(url.clone()),
                            size: EmoteSize::Small,
                        },
                    });
                }
            }
            spans.sort_by_key(|span| span.range.start);
        }
        Self { text: text.into(), spans, long: false }
    }

    pub(super) fn new(segments: &[Segment], topic: Option<&Topic>) -> Self {
        let mut text = String::new();
        let mut spans = Vec::new();
        for segment in segments {
            let start = text.len();
            if matches!(segment, Segment::Lottery { .. }) {
                text.push_str("🎁 ");
            }
            text.push_str(&segment_text(segment));
            let kind = match segment {
                Segment::Text(plain) => {
                    spans.extend(ui_core::dynamics::plain_actions(plain, topic).into_iter().map(
                        |(range, action)| Span {
                            range: start + range.start..start + range.end,
                            kind: SpanKind::Accent(Some(action.into())),
                        },
                    ));
                    continue;
                }
                Segment::Mention(person) => SpanKind::Accent(Some(TextAction::User(person.id))),
                Segment::Topic(topic) => SpanKind::Accent(Some(TextAction::Topic(topic.clone()))),
                Segment::Link { url, .. } => SpanKind::Accent(Some(TextAction::Link(url.clone()))),
                Segment::Lottery { url, .. } => SpanKind::Accent(url.clone().map(TextAction::Link)),
                Segment::Emoji { token, url, size } => SpanKind::Emoji {
                    token: token.clone(),
                    url: url.clone(),
                    size: *size,
                },
            };
            spans.push(Span { range: start..text.len(), kind });
        }
        Self {
            text: text.into(),
            spans,
            long: ui_core::dynamics::preview::is_long(segments.iter().map(Segment::text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::dynamics::{DynamicId, Reservation, ReservationToggle};

    fn post(text: &str) -> Post {
        Post {
            id: DynamicId(NonZeroU64::MIN),
            author: None,
            published: String::new(),
            published_action: None,
            title: String::new(),
            body: vec![Segment::Text(text.into())],
            caption: None,
            commercial: false,
            pictures: Vec::new(),
            topic: None,
            original: None,
            media: None,
            stats: Stats::default(),
            pinned: false,
            private: false,
            vote: None,
            vote_title: None,
            reservation: None,
            comment_subject: None,
            folded: None,
            folded_ids: Vec::new(),
            full_text_in_opus: false,
            comments_closed: false,
            comments_selected: false,
        }
    }

    fn video(label: &str) -> Media {
        Media {
            label: label.into(),
            owner: None,
            target: None,
            cover: Some("cover".into()),
            kind: MediaKind::Video { duration: None, views: None, danmaku: None },
        }
    }

    #[test]
    fn matching_video_caption_keeps_the_emote_in_the_title_only() {
        let mut item = post("我们的下一代手机自动化测试系统");
        item.body.push(Segment::Emoji {
            token: "[doge]".into(),
            url: Some("doge".into()),
            size: EmoteSize::Small,
        });
        let snapshot = PostSnapshot::from(item);
        let card = snapshot.content();
        let text = card.text(Some(&video("我们的下一代手机自动化测试系统[doge]")));
        assert!(text.title.is_empty() && text.body.is_none());
        assert!(matches!(
            text.video_title.unwrap().spans[0].kind,
            SpanKind::Emoji { ref token, url: Some(_), .. } if token == "[doge]"
        ));
        assert!(card.text(None).body.is_some());
    }

    #[test]
    fn video_heading_between_topics_and_commentary_is_shown_once() {
        let label = "《寰宇人类注疏：群星交错》——砂";
        let mut item = post("#鸣潮#");
        item.body
            .push(Segment::Text(format!("\n{label}\n“从血雨中来，归于血雨之中。”\n#新版本#")));
        item.media = Some(video(label));
        let snapshot = PostSnapshot::from(item);
        let card = snapshot.content();
        let text = card.text(snapshot.media.as_ref());
        let body = text.body.unwrap();
        assert_eq!(body.text.as_ref(), "#鸣潮#\n“从血雨中来，归于血雨之中。”\n#新版本#");
        assert_eq!(&body.text[body.spans[1].range.clone()], "#新版本#");
        assert_eq!(snapshot.body.len(), 2);
    }

    #[test]
    fn video_titles_do_not_replace_commentary_or_interactive_text() {
        let mut item = post("另有说明");
        item.title = "标题".into();
        let snapshot = PostSnapshot::from(item);
        let card = snapshot.content();
        let text = card.text(Some(&video("标题")));
        assert!(text.title.is_empty());
        assert_eq!(text.body.unwrap().text.as_ref(), "另有说明");

        let mut preview = post("摘要");
        preview.full_text_in_opus = true;
        for (item, label) in [(preview, "摘要"), (post("#话题#"), "#话题#")] {
            let snapshot = PostSnapshot::from(item);
            let card = snapshot.content();
            let text = card.text(Some(&video(label)));
            assert!(text.body.is_some() && text.video_title.is_none());
        }
    }

    #[test]
    fn content_belongs_to_the_snapshot_and_survives_metadata_updates() {
        let mut original = post("quoted");
        original.reservation = Some(Reservation {
            id: NonZeroU64::MIN,
            title: "预约".into(),
            time: None,
            participation: None,
            total: None,
            control: ReservationControl::Toggle(ReservationToggle {
                status: 0,
                checked_status: 1,
                check_label: "取消预约".into(),
                uncheck_label: "预约".into(),
            }),
        });
        let mut summary = post("summary");
        summary.original = Some(Box::new(original));
        let mut summary = PostSnapshot::from(summary);
        let full = PostSnapshot::from(post("full text"));
        let clicked = summary.handle();
        let plan = summary.content().body().clone();
        let quote = summary.quoted_content().unwrap().body().clone();
        assert_eq!(summary.id, full.id);
        assert_eq!(plan.text.as_ref(), "summary");
        assert_eq!(quote.text.as_ref(), "quoted");
        assert_eq!(full.content().body().text.as_ref(), "full text");

        let update = ReservationUpdate {
            status: 1,
            total: Some(10),
            participation: Some("10 人参与".into()),
        };
        summary.update_reservation(NonZeroU64::new(2).unwrap(), &update);
        assert!(Rc::ptr_eq(&clicked, &summary.handle()));
        summary.update_reservation(NonZeroU64::MIN, &update);
        assert_eq!(
            summary
                .quoted_content()
                .unwrap()
                .post
                .reservation
                .as_ref()
                .unwrap()
                .total,
            Some(10)
        );
        assert_eq!(clicked.original.as_ref().unwrap().reservation.as_ref().unwrap().total, None);
        summary.stats_mut().comments = 5;
        assert_eq!(clicked.stats.comments, 0);
        assert!(Rc::ptr_eq(&plan, summary.content().body()));
        assert!(Rc::ptr_eq(&quote, summary.quoted_content().unwrap().body()));
    }

    #[test]
    fn long_thresholds_use_source_characters_and_line_breaks() {
        for (text, long) in [
            ("字".repeat(230), false),
            ("字".repeat(231), true),
            ("字\n".repeat(4), false),
            ("字\n".repeat(5), true),
        ] {
            assert_eq!(BodyPlan::new(&[Segment::Text(text)], None).long, long);
        }
    }
}
