use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    path::Path,
    time::Duration,
};

use app_core::{
    RequestError,
    accounts::{Account, Buvid, Session, account_cookie},
    comments::Emote,
    dynamics::{FeedPage, Source as DynamicSource},
    favorites::{FavoritePage, FavoriteResource, ResourceId, ResourceKind},
    links::{Bvid, LinkTarget, VideoId, VideoLink},
    live_events::LiveDanmaku,
    live_interaction::{
        LiveInteraction, LiveLike, MedalDisplay, MedalDisplayOption, MedalPage, OutgoingDanmaku,
        PendingTrace, RankEntry, RankPeriod, ReportReason as LiveReportReason, ShieldEdit, ShieldUser,
        Shields, TraceSession,
    },
    messages::{
        AssistantCursor, AssistantPage, ChatSettings, Conversation, ConversationId, EmoteSource,
        History as ChatHistory, HistoryCursor, Inbox, InboxCursor, InboxEntry, InboxMenu, InboxPosition,
        LikeCursor, LikePage, Message, MessageAction, MessageBody, MessageKeywords, MessagePreference,
        MessageTarget, MessagesSession, NoticeActor, NoticeCursor, NoticeKind, NoticePage,
        NoticeSubject, Notification, Outgoing as OutgoingMessage, ReadReceipt,
        ReportReason as MessageReportReason, ServiceNotice, SessionGroup, SystemNoticeSegment,
        UnreadCounts,
    },
    space::{
        SpaceSession, UserLevel,
        account::{
            BalanceRecord, CoinBalance, LoginDevice, LoginRecord, Membership, MembershipTier,
            OwnSpaceSession, PrivacyKey, PrivacySetting, Profile as AccountProfile, ProfileFields,
            ProfileSummary, Sex,
        },
        content::{
            CollectionId, ContentItem, ContentKind, ContentPage, Cursor as SpaceCursor, ItemTarget,
            Live as SpaceLive, Medal as SpaceMedal, Profile as SpaceProfile, SpaceTab,
            Tab as SpaceTabDef, VideoMetadata,
        },
        relations::{
            ConnectionEdit, FollowGroup, FollowState, GroupId, RelationBatchResult, RelationEdit,
            RelationList, RelationPage, RelationUser, Relationship, RelationshipChange,
        },
    },
    streams::LiveArea,
};
use chrono::{DateTime, Utc};
use http::HeaderValue;
use serde_json::{Value, json};

use crate::live::{
    call_bili_json_opts, encode_form_pairs, parse_duration_text, parse_dynamic_feed_for_source,
    parse_u64_field, proxy_image_url, strip_html_tags, unsupported,
};

fn require_cookie_and_csrf(
    session: Option<&Session>,
    buvid: Option<&Buvid>,
) -> Result<(HeaderValue, String), RequestError> {
    let sess = session.ok_or_else(|| RequestError::SignIn(String::from("请先登录 B 站账号。")))?;
    let csrf = sess
        .csrf()
        .map(str::to_owned)
        .ok_or_else(|| RequestError::SignIn(String::from("缺少账号 CSRF 凭据，请重新登录。")))?;
    Ok((sess.cookie_header(buvid), csrf))
}

fn parse_relationship_json(data: &Value) -> Relationship {
    let attribute = data.get("attribute").and_then(Value::as_u64).unwrap_or(0);
    let state = match attribute {
        1 => FollowState::Quiet,
        2 => FollowState::Following,
        6 => FollowState::Mutual,
        128 => FollowState::Blocked,
        _ => FollowState::None,
    };
    let special = data.get("special").and_then(Value::as_u64) == Some(1);
    let followed_at = data.get("mtime").and_then(Value::as_i64).filter(|&t| t > 0);
    let groups = data
        .get("tag")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| v.as_i64().map(GroupId)).collect())
        .unwrap_or_default();
    Relationship { state, special, followed_at, groups }
}

fn format_unix_ts(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

pub(crate) struct LiveSpaceSession {
    pub api_base: String,
    pub media_base: String,
    pub session: Option<Session>,
    pub buvid: Option<Buvid>,
}

impl LiveSpaceSession {
    fn cookie(&self) -> Option<HeaderValue> {
        account_cookie(self.session.as_ref(), self.buvid.as_ref())
    }

    fn space_referer(uid: NonZeroU64) -> String {
        format!("https://space.bilibili.com/{uid}/")
    }

    fn fetch_videos(
        &self,
        uid: NonZeroU64,
        keyword: &str,
        page: u64,
    ) -> Result<ContentPage, RequestError> {
        let pn = page.max(1);
        let uid_str = uid.to_string();
        let pn_str = pn.to_string();
        let query = encode_form_pairs([
            ("mid", uid_str.as_str()),
            ("ps", "30"),
            ("pn", pn_str.as_str()),
            ("order", "pubdate"),
            ("keyword", keyword.trim()),
        ]);
        let path = format!("/x/space/wbi/arc/search?{query}");
        let referer = Self::space_referer(uid);
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            true,
            false,
            Some(&referer),
        )?;
        let list = data.get("list").and_then(|l| l.get("vlist")).and_then(Value::as_array);
        let items: Vec<ContentItem> = list
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        let bvid = v.get("bvid").and_then(Value::as_str).and_then(Bvid::parse)?;
                        let title =
                            strip_html_tags(v.get("title").and_then(Value::as_str).unwrap_or("视频"));
                        let duration = v
                            .get("length")
                            .and_then(Value::as_str)
                            .and_then(parse_duration_text)
                            .map(Duration::from_secs);
                        Some(ContentItem {
                            article_id: None,
                            title,
                            description: v
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            image: v
                                .get("pic")
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            target: ItemTarget::Link(LinkTarget::Video(VideoLink {
                                id: VideoId::Bv(bvid),
                                part: None,
                                start: None,
                            })),
                            video_metadata: Some(VideoMetadata {
                                creator: v.get("author").and_then(Value::as_str).map(str::to_owned),
                                duration,
                                views: v.get("play").and_then(parse_u64_field),
                                published_at: v
                                    .get("created")
                                    .and_then(Value::as_i64)
                                    .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
                            }),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total = data
            .get("page")
            .and_then(|p| p.get("count"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let has_next = pn.saturating_mul(30) < total && !items.is_empty();
        Ok(ContentPage {
            items,
            next: has_next.then(|| SpaceCursor::next(pn, None)),
        })
    }
}

impl SpaceSession for LiveSpaceSession {
    fn relationship(
        &self,
        _owner: NonZeroU64,
        target: NonZeroU64,
    ) -> Result<Relationship, RequestError> {
        if self.session.is_none() {
            return Ok(Relationship::default());
        }
        let cookie = self.cookie();
        let path = format!("/x/relation?fid={target}");
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        )?;
        Ok(parse_relationship_json(&data))
    }

    fn followed_users(
        &self,
        _owner: NonZeroU64,
        targets: &[NonZeroU64],
    ) -> Result<BTreeSet<NonZeroU64>, RequestError> {
        if self.session.is_none() || targets.is_empty() {
            return Ok(BTreeSet::new());
        }
        let cookie = self.cookie();
        let mut out = BTreeSet::new();
        for chunk in targets.chunks(20) {
            let fids = chunk.iter().map(ToString::to_string).collect::<Vec<_>>().join(",");
            let path = format!("/x/relation/relations?fids={fids}");
            if let Ok(data) = call_bili_json_opts(
                &self.api_base,
                "api",
                "GET",
                &path,
                cookie.as_ref(),
                None,
                false,
                false,
                None,
            ) && let Some(map) = data.as_object()
            {
                for (k, v) in map {
                    if let Ok(raw) = k.parse::<u64>()
                        && let Some(uid) = NonZeroU64::new(raw)
                        && parse_relationship_json(v).follows()
                    {
                        out.insert(uid);
                    }
                }
            }
        }
        Ok(out)
    }

    fn followed_by(&self, owner: NonZeroU64, target: NonZeroU64) -> Result<bool, RequestError> {
        let rel = self.relationship(owner, target)?;
        Ok(rel.state == FollowState::Mutual)
    }

    fn relation_list(
        &self,
        target: &RelationList,
        page: NonZeroU64,
    ) -> Result<RelationPage, RequestError> {
        let cookie = self.cookie();
        let (path, key) = match target {
            RelationList::Following { uid, .. } => (
                format!("/x/relation/followings?vmid={uid}&pn={page}&ps=20&order=desc"),
                "list",
            ),
            RelationList::Fans(uid) | RelationList::MutualFans(uid) => {
                (format!("/x/relation/followers?vmid={uid}&pn={page}&ps=20&order=desc"), "list")
            }
            RelationList::Mutual(uid) => {
                (format!("/x/relation/same/followings?vmid={uid}&pn={page}&ps=20"), "list")
            }
            RelationList::Group { group, .. } => {
                (format!("/x/relation/tag?tagid={}&pn={page}&ps=20", group.0), "")
            }
            RelationList::Blacklist => (format!("/x/relation/blacks?pn={page}&ps=20"), "list"),
            RelationList::QuietFollowing(_) => (format!("/x/relation/whispers?pn={page}&ps=20"), "list"),
            RelationList::SearchFollowing { owner, name } => {
                let owner_str = owner.to_string();
                let page_str = page.to_string();
                let query = encode_form_pairs([
                    ("vmid", owner_str.as_str()),
                    ("pn", page_str.as_str()),
                    ("ps", "20"),
                    ("name", name.trim()),
                ]);
                (format!("/x/relation/followings/search?{query}"), "list")
            }
        };
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        )?;
        let arr = if key.is_empty() {
            data.as_array()
        } else {
            data.get(key).and_then(Value::as_array)
        };
        let users: Vec<RelationUser> = arr
            .map(|items| {
                items
                    .iter()
                    .filter_map(|u| {
                        let uid = u.get("mid").and_then(parse_u64_field).and_then(NonZeroU64::new)?;
                        Some(RelationUser {
                            uid,
                            name: u.get("uname").and_then(Value::as_str).unwrap_or("UP主").to_owned(),
                            avatar: u
                                .get("face")
                                .and_then(Value::as_str)
                                .and_then(|s| proxy_image_url(&self.media_base, s)),
                            signature: u
                                .get("sign")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned),
                            relationship: parse_relationship_json(u),
                            live: u
                                .get("live")
                                .and_then(|l| l.get("live_status"))
                                .and_then(Value::as_u64)
                                == Some(1),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total = data.get("total").and_then(Value::as_u64);
        let has_more = total
            .map(|t| page.get().saturating_mul(20) < t)
            .unwrap_or(users.len() >= 20);
        Ok(RelationPage { users, has_more })
    }

    fn relationship_counts(&self, uid: NonZeroU64) -> Result<(u64, u64), RequestError> {
        let cookie = self.cookie();
        let path = format!("/x/relation/stat?vmid={uid}");
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        )?;
        let following = data.get("following").and_then(Value::as_u64).unwrap_or(0);
        let followers = data.get("follower").and_then(Value::as_u64).unwrap_or(0);
        Ok((following, followers))
    }

    fn follow_groups(&self, _owner: NonZeroU64) -> Result<Vec<FollowGroup>, RequestError> {
        if self.session.is_none() {
            return Ok(Vec::new());
        }
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/relation/tags",
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        )?;
        Ok(data
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|g| {
                        Some(FollowGroup {
                            id: GroupId(g.get("tagid")?.as_i64()?),
                            name: g.get("name")?.as_str()?.to_owned(),
                            count: g.get("count").and_then(Value::as_u64).unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn edit_relations(&self, _owner: NonZeroU64, edit: RelationEdit) -> Result<(), RequestError> {
        let (cookie, csrf) = require_cookie_and_csrf(self.session.as_ref(), self.buvid.as_ref())?;
        match edit {
            RelationEdit::Relationship(target, change) => {
                let act = match change {
                    RelationshipChange::Follow => 1,
                    RelationshipChange::Unfollow => 2,
                    RelationshipChange::Block => 5,
                    RelationshipChange::Unblock => 6,
                    RelationshipChange::RemoveFan => 7,
                };
                let body = format!("fid={target}&act={act}&re_src=11&csrf={csrf}");
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    "/x/relation/modify",
                    Some(&cookie),
                    Some(&body),
                    false,
                    false,
                    None,
                )
                .map(|_| ())
            }
            RelationEdit::Special(target, enabled) => {
                let path = if enabled {
                    "/x/relation/tags/addUsers"
                } else {
                    "/x/relation/tags/delUsers"
                };
                let body = format!("fids={target}&tagids=-10&csrf={csrf}");
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    path,
                    Some(&cookie),
                    Some(&body),
                    false,
                    false,
                    None,
                )
                .map(|_| ())
            }
            RelationEdit::CreateGroup(name) => {
                let body = encode_form_pairs([("tag", name.as_str()), ("csrf", csrf.as_str())]);
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    "/x/relation/tag/create",
                    Some(&cookie),
                    Some(&body),
                    false,
                    false,
                    None,
                )
                .map(|_| ())
            }
            RelationEdit::RenameGroup(group, name) => {
                let tagid = group.0.to_string();
                let body = encode_form_pairs([
                    ("tagid", tagid.as_str()),
                    ("name", name.as_str()),
                    ("csrf", csrf.as_str()),
                ]);
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    "/x/relation/tag/update",
                    Some(&cookie),
                    Some(&body),
                    false,
                    false,
                    None,
                )
                .map(|_| ())
            }
            RelationEdit::DeleteGroup(group) => {
                let body = format!("tagid={}&csrf={csrf}", group.0);
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    "/x/relation/tag/del",
                    Some(&cookie),
                    Some(&body),
                    false,
                    false,
                    None,
                )
                .map(|_| ())
            }
            RelationEdit::AssignGroups(target, groups) => {
                let tagids = groups.iter().map(|g| g.0.to_string()).collect::<Vec<_>>().join(",");
                let body = format!("fids={target}&tagids={tagids}&csrf={csrf}");
                call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "POST",
                    "/x/relation/tags/addUsers",
                    Some(&cookie),
                    Some(&body),
                    false,
                    false,
                    None,
                )
                .map(|_| ())
            }
            RelationEdit::SortGroups(_) | RelationEdit::Report { .. } => {
                Err(unsupported("该关系管理操作"))
            }
        }
    }

    fn edit_connections(
        &self,
        owner: NonZeroU64,
        edit: ConnectionEdit,
        targets: BTreeSet<NonZeroU64>,
    ) -> Result<RelationBatchResult, RequestError> {
        let mut completed = Vec::with_capacity(targets.len());
        for target in targets {
            let outcome = self.edit_relations(owner, edit.for_target(target));
            completed.push((target, outcome));
        }
        Ok(RelationBatchResult { completed, paused: None })
    }

    fn dynamic_posts(
        &self,
        uid: NonZeroU64,
        keyword: &str,
        page: u64,
        offset: Option<&str>,
        filter: DynamicSource,
    ) -> Result<FeedPage, RequestError> {
        let cookie = self.cookie();
        let referer = format!("https://space.bilibili.com/{uid}/dynamic");
        let path = if !keyword.trim().is_empty() {
            let uid_str = uid.to_string();
            let page_str = page.max(1).to_string();
            let query = encode_form_pairs([
                ("host_mid", uid_str.as_str()),
                ("keyword", keyword.trim()),
                ("page", page_str.as_str()),
            ]);
            format!("/x/polymer/web-dynamic/v1/feed/space/search?{query}")
        } else {
            let mut p = format!(
                "/x/polymer/web-dynamic/v1/feed/space?host_mid={uid}&timezone_offset=-480&features=itemOpusStyle,listOnlyfans,opusBigCover,onlyfansVote,decorationCard,onlyfansAssetsV2,forwardListHidden,ugcDelete,onlyfansQaCard,commentsNewVersion,avatarAutoTheme,sunflowerStyle,cardsEnhance,eva3CardOpus,eva3CardVideo,eva3CardComment,eva3CardVote,eva3CardUser"
            );
            if let Some(off) = offset.filter(|s| !s.is_empty()) {
                p.push('&');
                p.push_str(&encode_form_pairs([("offset", off)]));
            }
            p
        };
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            true,
            false,
            Some(&referer),
        )?;
        Ok(parse_dynamic_feed_for_source(&self.media_base, &data, offset, filter))
    }

    fn content(
        &self,
        uid: NonZeroU64,
        kind: ContentKind,
        keyword: &str,
        cursor: Option<&SpaceCursor>,
    ) -> Result<ContentPage, RequestError> {
        let page = cursor.map_or(1, |c| c.page.max(1));
        match kind {
            ContentKind::Videos => self.fetch_videos(uid, keyword, page),
            _ => Ok(ContentPage::done(Vec::new())),
        }
    }

    fn collection(
        &self,
        uid: NonZeroU64,
        id: CollectionId,
        cursor: Option<&SpaceCursor>,
    ) -> Result<ContentPage, RequestError> {
        let page = cursor.map_or(1, |c| c.page.max(1));
        let cookie = self.cookie();
        let path = match id {
            CollectionId::Season(sid) => format!(
                "/x/polymer/web-space/seasons_archives_list?mid={uid}&season_id={sid}&page_num={page}&page_size=30"
            ),
            CollectionId::Series(sid) => {
                format!("/x/series/archives?mid={uid}&series_id={sid}&pn={page}&ps=30")
            }
            _ => return Ok(ContentPage::done(Vec::new())),
        };
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            false,
            false,
            Some(&Self::space_referer(uid)),
        )?;
        let items: Vec<ContentItem> = data
            .get("archives")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        let bvid = v.get("bvid").and_then(Value::as_str).and_then(Bvid::parse)?;
                        Some(ContentItem {
                            article_id: None,
                            title: v.get("title")?.as_str()?.to_owned(),
                            description: String::new(),
                            image: v
                                .get("pic")
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            target: ItemTarget::Link(LinkTarget::Video(VideoLink {
                                id: VideoId::Bv(bvid),
                                part: None,
                                start: None,
                            })),
                            video_metadata: Some(VideoMetadata {
                                creator: None,
                                duration: v
                                    .get("duration")
                                    .and_then(Value::as_u64)
                                    .map(Duration::from_secs),
                                views: v.get("stat").and_then(|s| s.get("view")).and_then(Value::as_u64),
                                published_at: v
                                    .get("pubdate")
                                    .and_then(Value::as_i64)
                                    .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
                            }),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total = data
            .get("page")
            .and_then(|p| p.get("total"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let has_next = page.saturating_mul(30) < total && !items.is_empty();
        Ok(ContentPage {
            items,
            next: has_next.then(|| SpaceCursor::next(page, None)),
        })
    }

    fn favorite_season(
        &self,
        _owner: NonZeroU64,
        id: NonZeroU64,
        page: u64,
    ) -> Result<FavoritePage, RequestError> {
        let pn = page.max(1);
        let cookie = self.cookie();
        let path = format!("/x/space/fav/season/list?season_id={id}&pn={pn}&ps=20");
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        )?;
        let items: Vec<FavoriteResource> = data
            .get("medias")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        let aid = m.get("id").and_then(parse_u64_field).and_then(NonZeroU64::new);
                        let bvid = m.get("bvid").and_then(Value::as_str).and_then(Bvid::parse);
                        let target = bvid.map(|b| {
                            LinkTarget::Video(VideoLink { id: VideoId::Bv(b), part: None, start: None })
                        });
                        Some(FavoriteResource {
                            owner_id: m
                                .get("upper")
                                .and_then(|u| u.get("mid"))
                                .and_then(parse_u64_field)
                                .and_then(NonZeroU64::new),
                            id: aid.map(|id| ResourceId { id, kind: ResourceKind::Video }),
                            title: m.get("title")?.as_str()?.to_owned(),
                            subtitle: m
                                .get("upper")
                                .and_then(|u| u.get("name"))
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            cover: m
                                .get("cover")
                                .and_then(Value::as_str)
                                .and_then(|u| proxy_image_url(&self.media_base, u)),
                            target,
                            duration: m.get("duration").and_then(Value::as_u64).map(Duration::from_secs),
                            added_at: m
                                .get("pubtime")
                                .and_then(Value::as_i64)
                                .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)),
                            views: m.get("cnt_info").and_then(|c| c.get("play")).and_then(Value::as_u64),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let has_more = data
            .get("info")
            .and_then(|i| i.get("media_count"))
            .and_then(Value::as_u64)
            .is_some_and(|c| pn.saturating_mul(20) < c);
        Ok(FavoritePage {
            complete: !has_more,
            total: data
                .get("info")
                .and_then(|i| i.get("media_count"))
                .and_then(Value::as_u64),
            items,
            info: None,
            has_more,
        })
    }

    fn profile(&self, uid: NonZeroU64) -> Result<SpaceProfile, RequestError> {
        let cookie = self.cookie();
        let referer = Self::space_referer(uid);
        let path = format!("/x/space/wbi/acc/info?mid={uid}");
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            true,
            false,
            Some(&referer),
        )?;
        let (following, followers) = self.relationship_counts(uid).unwrap_or((0, 0));
        let level = data
            .get("level")
            .and_then(Value::as_u64)
            .and_then(|n| u8::try_from(n).ok())
            .map(|l| {
                let senior = data.get("is_senior_member").and_then(Value::as_u64) == Some(1);
                UserLevel::new(l, senior)
            });
        let live = data.get("live_room").and_then(|lr| {
            let room = lr.get("roomid").and_then(parse_u64_field).and_then(NonZeroU64::new)?;
            Some(SpaceLive {
                room,
                title: lr.get("title").and_then(Value::as_str).unwrap_or("直播间").to_owned(),
                online: lr.get("liveStatus").and_then(Value::as_u64) == Some(1),
            })
        });
        let tabs = vec![
            SpaceTabDef {
                kind: SpaceTab::Home,
                sections: vec![ContentKind::Videos, ContentKind::Dynamics],
                collections: Vec::new(),
            },
            SpaceTabDef {
                kind: SpaceTab::Dynamics,
                sections: vec![ContentKind::Dynamics],
                collections: Vec::new(),
            },
            SpaceTabDef {
                kind: SpaceTab::Uploads,
                sections: vec![ContentKind::Videos],
                collections: Vec::new(),
            },
        ];
        let preview_videos = self
            .fetch_videos(uid, "", 1)
            .ok()
            .into_iter()
            .map(|page| (ContentKind::Videos, page))
            .collect();
        Ok(SpaceProfile {
            uid,
            name: data.get("name").and_then(Value::as_str).unwrap_or("UP主").to_owned(),
            avatar: data
                .get("face")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            banner: data
                .get("top_photo")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            description: data.get("sign").and_then(Value::as_str).unwrap_or("").to_owned(),
            level,
            following: Some(following),
            followers: Some(followers),
            tabs,
            default_tab: Some(SpaceTab::Home),
            previews: preview_videos,
            live,
            reservations: Vec::new(),
            medals_visible: false,
        })
    }

    fn mine_profile(&self) -> Result<SpaceProfile, RequestError> {
        let uid = self
            .session
            .as_ref()
            .map(|s| s.account().mid)
            .ok_or_else(|| RequestError::SignIn(String::from("请先登录 B 站账号。")))?;
        self.profile(uid)
    }

    fn mine_banner(&self) -> Result<Option<String>, RequestError> {
        Ok(self.mine_profile().ok().and_then(|p| p.banner))
    }

    fn mine_dynamic_count(&self) -> Result<u64, RequestError> {
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/web-interface/nav/stat",
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        )?;
        Ok(data.get("dynamic_count").and_then(Value::as_u64).unwrap_or(0))
    }

    fn medals(&self, uid: NonZeroU64) -> Result<Vec<SpaceMedal>, RequestError> {
        let cookie = self.cookie();
        let path = format!("/xlive/web-ucenter/user/MedalWall?target_id={uid}");
        if let Ok(data) = call_bili_json_opts(
            &self.api_base,
            "live",
            "GET",
            &path,
            cookie.as_ref(),
            None,
            false,
            false,
            None,
        ) {
            return Ok(data
                .get("list")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let info = item.get("medal_info")?;
                            Some(SpaceMedal {
                                creator: item
                                    .get("target_name")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned),
                                avatar: item
                                    .get("target_icon")
                                    .and_then(Value::as_str)
                                    .and_then(|u| proxy_image_url(&self.media_base, u)),
                                name: info.get("medal_name")?.as_str()?.to_owned(),
                                level: u32::try_from(info.get("level")?.as_u64()?).ok()?,
                                user: info
                                    .get("target_id")
                                    .and_then(parse_u64_field)
                                    .and_then(NonZeroU64::new),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default());
        }
        Ok(Vec::new())
    }

    fn uid(&self) -> Option<NonZeroU64> {
        self.session.as_ref().map(|s| s.account().mid)
    }
}

pub(crate) struct LiveOwnSpaceSession {
    pub api_base: String,
    pub media_base: String,
    pub session: Session,
    pub buvid: Option<Buvid>,
}

impl LiveOwnSpaceSession {
    fn cookie(&self) -> HeaderValue {
        self.session.cookie_header(self.buvid.as_ref())
    }
}

impl OwnSpaceSession for LiveOwnSpaceSession {
    fn summary(&self) -> Result<ProfileSummary, RequestError> {
        let cookie = self.cookie();
        let nav = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/web-interface/nav",
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        let vip_status = nav.get("vipStatus").and_then(Value::as_u64).unwrap_or(0);
        let vip_type = nav.get("vipType").and_then(Value::as_u64).unwrap_or(0);
        let due_ms = nav.get("vipDueDate").and_then(Value::as_i64).unwrap_or(0);
        let membership = if vip_status == 1 {
            let tier = if vip_type >= 2 {
                MembershipTier::Annual
            } else {
                MembershipTier::Monthly
            };
            Membership::Active {
                tier,
                expires_at: DateTime::<Utc>::from_timestamp_millis(due_ms),
            }
        } else if due_ms > 0 {
            Membership::Expired
        } else {
            Membership::Inactive
        };
        let level = nav
            .get("level_info")
            .and_then(|l| l.get("current_level"))
            .and_then(Value::as_u64)
            .and_then(|n| u8::try_from(n).ok())
            .map(|l| {
                let senior = nav.get("is_senior_member").and_then(Value::as_u64) == Some(1);
                UserLevel::new(l, senior)
            });
        let coin_balance = nav.get("money").and_then(Value::as_f64).and_then(CoinBalance::new);
        let bcoin_balance = nav
            .get("wallet")
            .and_then(|w| w.get("bcoin_balance"))
            .and_then(Value::as_f64)
            .and_then(CoinBalance::new);
        Ok(ProfileSummary {
            membership,
            avatar: nav
                .get("face")
                .and_then(Value::as_str)
                .and_then(|u| proxy_image_url(&self.media_base, u)),
            level,
            coin_balance,
            bcoin_balance,
        })
    }

    fn profile(&self) -> Result<AccountProfile, RequestError> {
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/member/web/account",
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        let sex = match data.get("sex").and_then(Value::as_str) {
            Some("男") => Sex::Male,
            Some("女") => Sex::Female,
            _ => Sex::Private,
        };
        Ok(AccountProfile {
            fields: ProfileFields {
                uname: data
                    .get("uname")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.session.account().name)
                    .to_owned(),
                sign: data.get("sign").and_then(Value::as_str).map(str::to_owned),
                birthday: data.get("birthday").and_then(Value::as_str).map(str::to_owned),
                sex,
            },
            face: None,
        })
    }

    fn save_profile(&self, fields: &ProfileFields) -> Result<(), RequestError> {
        let (cookie, csrf) = require_cookie_and_csrf(Some(&self.session), self.buvid.as_ref())?;
        let sex = match fields.sex {
            Sex::Male => "男",
            Sex::Female => "女",
            Sex::Private => "保密",
        };
        let body = encode_form_pairs([
            ("uname", fields.uname.as_str()),
            ("usersign", fields.sign.as_deref().unwrap_or("")),
            ("sex", sex),
            ("birthday", fields.birthday.as_deref().unwrap_or("")),
            ("csrf", csrf.as_str()),
        ]);
        call_bili_json_opts(
            &self.api_base,
            "api",
            "POST",
            "/x/member/web/update",
            Some(&cookie),
            Some(&body),
            false,
            false,
            None,
        )
        .map(|_| ())
    }

    fn upload_avatar(&self, _path: &Path) -> Result<(), RequestError> {
        Err(unsupported("从本地文件路径上传头像"))
    }

    fn upload_avatar_bytes(&self, _bytes: &[u8]) -> Result<(), RequestError> {
        Err(unsupported("上传头像"))
    }

    fn privacy(&self) -> Result<Vec<PrivacySetting>, RequestError> {
        let cookie = self.cookie();
        let path = format!("/x/space/setting/app?mid={}", self.session.account().mid);
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            &path,
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        let privacy = data.get("privacy").unwrap_or(&data);
        let mut out = Vec::new();
        for key in PrivacyKey::ALL {
            let (field, inverted) = privacy_wire_key(key);
            if let Some(val) = privacy.get(field).and_then(Value::as_u64) {
                let raw_on = val == 1;
                out.push(PrivacySetting {
                    key,
                    enabled: if inverted { !raw_on } else { raw_on },
                });
            }
        }
        Ok(out)
    }

    fn save_privacy(&self, settings: &[PrivacySetting]) -> Result<(), RequestError> {
        let (cookie, csrf) = require_cookie_and_csrf(Some(&self.session), self.buvid.as_ref())?;
        let mut parts = Vec::with_capacity(settings.len() + 1);
        for item in settings {
            let (field, inverted) = privacy_wire_key(item.key);
            let wire_val = if inverted { !item.enabled } else { item.enabled };
            parts.push(format!("{field}={}", u8::from(wire_val)));
        }
        parts.push(format!("csrf={csrf}"));
        let body = parts.join("&");
        call_bili_json_opts(
            &self.api_base,
            "api",
            "POST",
            "/x/space/privacy/batch/modify",
            Some(&cookie),
            Some(&body),
            false,
            false,
            None,
        )
        .map(|_| ())
    }

    fn devices(&self) -> Result<Vec<LoginDevice>, RequestError> {
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "passport",
            "GET",
            "/x/safecenter/user_login_devices",
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        Ok(data
            .get("devices")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|d| LoginDevice {
                        device_name: d.get("device_name").and_then(Value::as_str).map(str::to_owned),
                        is_current_device: d.get("is_current_device").and_then(Value::as_bool),
                        latest_login_at: d
                            .get("latest_login_at")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        source: d.get("source").and_then(Value::as_str).map(str::to_owned),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn login_history(&self) -> Result<Vec<LoginRecord>, RequestError> {
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/member/web/login/log",
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|r| LoginRecord {
                        ip: r.get("ip").and_then(Value::as_str).map(str::to_owned),
                        time_at: r.get("time_at").and_then(Value::as_str).map(str::to_owned),
                        geo: r.get("geo").and_then(Value::as_str).map(str::to_owned),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn coin_history(&self) -> Result<Vec<BalanceRecord>, RequestError> {
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/member/web/coin/log",
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|r| BalanceRecord {
                        time: r.get("time").and_then(Value::as_str).unwrap_or("").to_owned(),
                        delta: r
                            .get("delta")
                            .map(|v| v.to_string().trim_matches('"').to_owned())
                            .unwrap_or_default(),
                        reason: r.get("reason").and_then(Value::as_str).unwrap_or("").to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn experience_history(&self) -> Result<Vec<BalanceRecord>, RequestError> {
        let cookie = self.cookie();
        let data = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/member/web/exp/log",
            Some(&cookie),
            None,
            false,
            false,
            None,
        )?;
        Ok(data
            .get("list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|r| BalanceRecord {
                        time: r.get("time").and_then(Value::as_str).unwrap_or("").to_owned(),
                        delta: r
                            .get("delta")
                            .map(|v| v.to_string().trim_matches('"').to_owned())
                            .unwrap_or_default(),
                        reason: r.get("reason").and_then(Value::as_str).unwrap_or("").to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

pub(crate) struct LiveInteractionSession {
    pub api_base: String,
    pub session: Option<Session>,
    pub buvid: Option<Buvid>,
}

struct UnsupportedTrace;
impl TraceSession for UnsupportedTrace {
    fn prepare(self: Box<Self>) -> Result<PendingTrace, RequestError> {
        Err(unsupported("直播心跳上报"))
    }
}

struct LiveSendRequest {
    path: &'static str,
    referer: String,
    body: String,
    wbi: bool,
}

fn build_live_danmaku_send_request(
    room: NonZeroU64,
    outgoing: OutgoingDanmaku<'_>,
    csrf: &str,
    rnd: u64,
) -> LiveSendRequest {
    let rnd_str = rnd.to_string();
    let room_str = room.to_string();
    let mut fields: Vec<(&str, String)> = vec![
        ("csrf", csrf.to_owned()),
        ("csrf_token", csrf.to_owned()),
        ("bubble", "0".to_owned()),
        ("color", "16777215".to_owned()),
        ("mode", "1".to_owned()),
        ("fontsize", "25".to_owned()),
        ("rnd", rnd_str),
        ("roomid", room_str),
    ];
    match outgoing {
        OutgoingDanmaku::Text { message, reply } => {
            fields.extend([
                ("msg", message.to_owned()),
                ("room_type", "0".to_owned()),
                ("jumpfrom", "0".to_owned()),
                (
                    "reply_mid",
                    reply.map_or_else(|| "0".to_owned(), |reply| reply.uid.to_string()),
                ),
                ("reply_attr", "0".to_owned()),
                (
                    "replay_dmid",
                    reply
                        .and_then(|reply| reply.id.as_deref())
                        .unwrap_or_default()
                        .to_owned(),
                ),
                ("statistics", r#"{"appId":100,"platform":5}"#.to_owned()),
                ("reply_type", "0".to_owned()),
                ("reply_uname", String::new()),
            ]);
        }
        OutgoingDanmaku::Emote(unique) => {
            fields.extend([
                ("msg", unique.to_owned()),
                ("dm_type", "1".to_owned()),
                ("emoticonOptions", "[object Object]".to_owned()),
            ]);
        }
    }
    let body = encode_form_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())));
    LiveSendRequest {
        path: "/msg/send?web_location=444.8",
        referer: format!("https://live.bilibili.com/{room}"),
        body,
        wbi: true,
    }
}

impl LiveInteraction for LiveInteractionSession {
    fn uid(&self) -> Option<NonZeroU64> {
        self.session.as_ref().map(|s| s.account().mid)
    }

    fn emotes(
        &self,
        _room: NonZeroU64,
    ) -> Result<Vec<app_core::live_interaction::LiveEmote>, RequestError> {
        Ok(Vec::new())
    }

    fn send(&self, room: NonZeroU64, outgoing: OutgoingDanmaku<'_>) -> Result<(), RequestError> {
        let (cookie, csrf) = require_cookie_and_csrf(self.session.as_ref(), self.buvid.as_ref())?;
        let rnd = (media_core::time::unix_ms() / 1000.0) as u64;
        let request = build_live_danmaku_send_request(room, outgoing, &csrf, rnd);
        call_bili_json_opts(
            &self.api_base,
            "live",
            "POST",
            request.path,
            Some(&cookie),
            Some(&request.body),
            request.wbi,
            false,
            Some(&request.referer),
        )
        .map(|_| ())
    }

    fn shields(&self, _room: NonZeroU64) -> Result<Shields, RequestError> {
        Ok(Shields { keywords: Vec::new(), users: Vec::new() })
    }

    fn edit_shield(
        &self,
        _room: NonZeroU64,
        _edit: &ShieldEdit,
    ) -> Result<Option<ShieldUser>, RequestError> {
        Err(unsupported("直播间屏蔽规则同步"))
    }

    fn report(
        &self,
        _room: NonZeroU64,
        _message: &LiveDanmaku,
        _reason: LiveReportReason,
    ) -> Result<(), RequestError> {
        Err(unsupported("直播弹幕举报"))
    }

    fn medals(
        &self,
        _room: NonZeroU64,
        _anchor: Option<NonZeroU64>,
        _page: u32,
    ) -> Result<MedalPage, RequestError> {
        Ok(MedalPage { items: Vec::new(), has_more: false })
    }

    fn wear(&self, _room: NonZeroU64, _medal: Option<NonZeroU64>) -> Result<(), RequestError> {
        Err(unsupported("粉丝勋章佩戴切换"))
    }

    fn medal_display(&self, _room: NonZeroU64) -> Result<MedalDisplay, RequestError> {
        Ok(MedalDisplay { hide_profile: None, only_wearing: None })
    }

    fn set_medal_display(
        &self,
        _room: NonZeroU64,
        _option: MedalDisplayOption,
        _value: bool,
    ) -> Result<(), RequestError> {
        Err(unsupported("粉丝勋章显示设置"))
    }

    fn ranking(
        &self,
        _room: NonZeroU64,
        _anchor: NonZeroU64,
        _period: RankPeriod,
    ) -> Result<Vec<RankEntry>, RequestError> {
        Ok(Vec::new())
    }

    fn prepare_like(
        &self,
        room: NonZeroU64,
        anchor: Option<NonZeroU64>,
        count: u32,
    ) -> Result<LiveLike, RequestError> {
        let (cookie, csrf) = require_cookie_and_csrf(self.session.as_ref(), self.buvid.as_ref())?;
        let Some(anchor_id) = anchor else {
            return Err(unsupported("直播间点赞"));
        };
        let uid = self.session.as_ref().map(|s| s.account().mid.get()).unwrap_or(0);
        let body = format!(
            "click_time={count}&room_id={room}&uid={uid}&anchor_id={anchor_id}&csrf={csrf}&csrf_token={csrf}"
        );
        let api_base = self.api_base.clone();
        Ok(Box::new(move || {
            call_bili_json_opts(
                &api_base,
                "live",
                "POST",
                "/xlive/app-ucenter/v1/like_info_v3/like/likeReportV3",
                Some(&cookie),
                Some(&body),
                false,
                false,
                Some("https://live.bilibili.com/"),
            )
            .map(|_| ())
        }))
    }

    fn begin_trace(
        &self,
        _room: NonZeroU64,
        _anchor: NonZeroU64,
        _area: LiveArea,
    ) -> Result<Box<dyn TraceSession>, RequestError> {
        Ok(Box::new(UnsupportedTrace))
    }
}

pub(crate) struct LiveMessagesSession {
    pub api_base: String,
    pub media_base: String,
    pub session: Session,
    pub buvid: Option<Buvid>,
}

impl LiveMessagesSession {
    fn cookie(&self) -> HeaderValue {
        self.session.cookie_header(self.buvid.as_ref())
    }
}

impl MessagesSession for LiveMessagesSession {
    fn emotes(&self, _source: EmoteSource) -> Result<Vec<Emote>, RequestError> {
        Ok(Vec::new())
    }

    fn owner(&self) -> NonZeroU64 {
        self.session.account().mid
    }

    fn account(&self) -> &Account {
        self.session.account()
    }

    fn history(
        &self,
        id: ConversationId,
        _before: Option<&HistoryCursor>,
    ) -> Result<ChatHistory, RequestError> {
        let cookie = self.cookie();
        let session_type = if id.is_direct() { 1 } else { 2 };
        let path = format!(
            "/svr_sync/v1/svr_sync/fetch_session_msgs?talker_id={}&session_type={session_type}&size=30&sender_device_id=1",
            id.uid()
        );
        let data = call_bili_json_opts(
            &self.api_base,
            "vc",
            "GET",
            &path,
            Some(&cookie),
            None,
            false,
            false,
            Some("https://message.bilibili.com/"),
        )?;
        let owner = self.owner();
        let messages: Vec<Message> = data
            .get("messages")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .rev()
                    .map(|m| {
                        let sender =
                            m.get("sender_uid").and_then(parse_u64_field).and_then(NonZeroU64::new);
                        let msg_type = m.get("msg_type").and_then(Value::as_i64).unwrap_or(1) as i32;
                        let msg_status = m.get("msg_status").and_then(Value::as_i64).unwrap_or(0) as i32;
                        let raw_content = m.get("content").and_then(Value::as_str).unwrap_or("");
                        let body =
                            parse_web_message_body(&self.media_base, msg_type, msg_status, raw_content);
                        Message {
                            sender,
                            timestamp: m.get("timestamp").and_then(Value::as_u64).unwrap_or(0),
                            body,
                            conversation: id,
                            owner,
                            key: m.get("msg_key").and_then(parse_u64_field).and_then(NonZeroU64::new),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(ChatHistory {
            messages,
            emotes: BTreeMap::new(),
            next: None,
            receipt: None,
        })
    }

    fn send(&self, id: ConversationId, message: OutgoingMessage) -> Result<(), RequestError> {
        let (cookie, csrf) = require_cookie_and_csrf(Some(&self.session), self.buvid.as_ref())?;
        let text = match message {
            OutgoingMessage::Text(t) => t,
            _ => return Err(unsupported("发送图片或分享卡片私信")),
        };
        let content = json!({ "content": text }).to_string();
        let sender_uid = self.owner().to_string();
        let receiver_id = id.uid().to_string();
        let receiver_type = if id.is_direct() { "1" } else { "2" };
        let ts = ((media_core::time::unix_ms() / 1000.0) as u64).to_string();
        let body = encode_form_pairs([
            ("msg[sender_uid]", sender_uid.as_str()),
            ("msg[receiver_id]", receiver_id.as_str()),
            ("msg[receiver_type]", receiver_type),
            ("msg[msg_type]", "1"),
            ("msg[msg_status]", "0"),
            ("msg[content]", content.as_str()),
            ("msg[timestamp]", ts.as_str()),
            ("msg[new_face_version]", "0"),
            ("msg[dev_id]", "GILIGILI-WEB"),
            ("csrf", csrf.as_str()),
            ("csrf_token", csrf.as_str()),
        ]);
        call_bili_json_opts(
            &self.api_base,
            "vc",
            "POST",
            "/web_im/v1/web_im/send_msg",
            Some(&cookie),
            Some(&body),
            false,
            false,
            Some("https://message.bilibili.com/"),
        )
        .map(|_| ())
    }

    fn recall(&self, _id: ConversationId, _message: &Message) -> Result<(), RequestError> {
        Err(unsupported("撤回私信"))
    }

    fn assistant_messages(
        &self,
        _cursor: Option<&AssistantCursor>,
    ) -> Result<AssistantPage, RequestError> {
        Ok(AssistantPage { messages: Vec::new(), next: None })
    }

    fn unread(&self) -> Result<UnreadCounts, RequestError> {
        let cookie = self.cookie();
        let mut counts = UnreadCounts::default();
        if let Ok(data) = call_bili_json_opts(
            &self.api_base,
            "api",
            "GET",
            "/x/msgfeed/unread",
            Some(&cookie),
            None,
            false,
            false,
            Some("https://message.bilibili.com/"),
        ) {
            counts.reply = data.get("reply").and_then(Value::as_u64).unwrap_or(0);
            counts.mention = data.get("at").and_then(Value::as_u64).unwrap_or(0);
            counts.like = data.get("like").and_then(Value::as_u64).unwrap_or(0);
            counts.system = data.get("sys_msg").and_then(Value::as_u64).unwrap_or(0);
        }
        if let Ok(data) = call_bili_json_opts(
            &self.api_base,
            "vc",
            "GET",
            "/session_svr/v1/session_svr/single_unread?unread_type=0&show_unfollow_list=1",
            Some(&cookie),
            None,
            false,
            false,
            Some("https://message.bilibili.com/"),
        ) {
            let follow = data.get("follow_unread").and_then(Value::as_u64).unwrap_or(0);
            let unfollow = data.get("unfollow_unread").and_then(Value::as_u64).unwrap_or(0);
            counts.conversations = follow.saturating_add(unfollow);
        }
        Ok(counts)
    }

    fn notifications(
        &self,
        kind: NoticeKind,
        cursor: Option<&NoticeCursor>,
    ) -> Result<NoticePage, RequestError> {
        let cookie = self.cookie();
        let owner = self.owner();
        match kind {
            NoticeKind::System => {
                let mut path = String::from("/x/sys-msg/query_notify_list?data_type=1");
                if let Some(c) = cursor {
                    path.push_str(&format!("&cursor={}", c.id));
                }
                let data = call_bili_json_opts(
                    &self.api_base,
                    "vc",
                    "GET",
                    &path,
                    Some(&cookie),
                    None,
                    false,
                    false,
                    Some("https://message.bilibili.com/"),
                )?;
                let items: Vec<Notification> = data
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .map(|row| {
                                let text =
                                    row.get("content").and_then(Value::as_str).unwrap_or("").to_owned();
                                Notification {
                                    kind: NoticeKind::System,
                                    actors: Vec::new(),
                                    title: row
                                        .get("title")
                                        .and_then(Value::as_str)
                                        .unwrap_or("系统通知")
                                        .to_owned(),
                                    content: text.clone(),
                                    subject: NoticeSubject::Unknown,
                                    quoted_reply: None,
                                    comment: None,
                                    cover: None,
                                    system_segments: vec![SystemNoticeSegment::Text(text)],
                                    target: None,
                                    timestamp: row
                                        .get("time_at")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned(),
                                    likes: 0,
                                    muted: false,
                                    owner,
                                    id: row.get("id").and_then(Value::as_u64),
                                    system_cursor: row.get("cursor").and_then(Value::as_u64),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let next = items.last().and_then(|n| n.system_cursor).map(|id| NoticeCursor {
                    kind,
                    owner,
                    id,
                    time: None,
                });
                Ok(NoticePage { items, next })
            }
            NoticeKind::Reply | NoticeKind::Mention | NoticeKind::Like => {
                let (base, time_key) = match kind {
                    NoticeKind::Reply => ("/x/msgfeed/reply", "reply_time"),
                    NoticeKind::Mention => ("/x/msgfeed/at", "at_time"),
                    NoticeKind::Like => ("/x/msgfeed/like", "like_time"),
                    NoticeKind::System => unreachable!(),
                };
                let mut path = format!("{base}?platform=web");
                if let Some(c) = cursor {
                    path.push_str(&format!("&id={}", c.id));
                    if let Some(t) = c.time {
                        path.push_str(&format!("&{time_key}={t}"));
                    }
                }
                let data = call_bili_json_opts(
                    &self.api_base,
                    "api",
                    "GET",
                    &path,
                    Some(&cookie),
                    None,
                    false,
                    false,
                    Some("https://message.bilibili.com/"),
                )?;
                let raw_list = if kind == NoticeKind::Like {
                    data.get("total").and_then(|t| t.get("items")).and_then(Value::as_array)
                } else {
                    data.get("items").and_then(Value::as_array)
                };
                let items: Vec<Notification> = raw_list
                    .map(|arr| {
                        arr.iter()
                            .map(|row| {
                                let actors =
                                    if let Some(users) = row.get("users").and_then(Value::as_array) {
                                        users
                                            .iter()
                                            .map(|u| NoticeActor {
                                                name: u
                                                    .get("nickname")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("用户")
                                                    .to_owned(),
                                                avatar: u
                                                    .get("avatar")
                                                    .and_then(Value::as_str)
                                                    .and_then(|a| proxy_image_url(&self.media_base, a)),
                                            })
                                            .collect()
                                    } else if let Some(u) = row.get("user").filter(|v| v.is_object()) {
                                        vec![NoticeActor {
                                            name: u
                                                .get("nickname")
                                                .and_then(Value::as_str)
                                                .unwrap_or("用户")
                                                .to_owned(),
                                            avatar: u
                                                .get("avatar")
                                                .and_then(Value::as_str)
                                                .and_then(|a| proxy_image_url(&self.media_base, a)),
                                        }]
                                    } else {
                                        Vec::new()
                                    };
                                let item = row.get("item");
                                let title = item
                                    .and_then(|i| i.get("title"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_owned();
                                let content = item
                                    .and_then(|i| i.get("source_content"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_owned();
                                let ts = row.get(time_key).and_then(Value::as_i64).unwrap_or(0);
                                Notification {
                                    kind,
                                    actors,
                                    title,
                                    content,
                                    subject: NoticeSubject::Comment,
                                    quoted_reply: item
                                        .and_then(|i| i.get("target_reply_content"))
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_owned),
                                    comment: None,
                                    cover: item
                                        .and_then(|i| i.get("image"))
                                        .and_then(Value::as_str)
                                        .and_then(|u| proxy_image_url(&self.media_base, u)),
                                    system_segments: Vec::new(),
                                    target: None,
                                    timestamp: format_unix_ts(ts),
                                    likes: row.get("counts").and_then(Value::as_u64).unwrap_or(0),
                                    muted: false,
                                    owner,
                                    id: row.get("id").and_then(Value::as_u64),
                                    system_cursor: None,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let cursor_obj = if kind == NoticeKind::Like {
                    data.get("total").and_then(|t| t.get("cursor"))
                } else {
                    data.get("cursor")
                };
                let is_end = cursor_obj
                    .and_then(|c| c.get("is_end"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let next = (!is_end).then(|| {
                    let id = cursor_obj
                        .and_then(|c| c.get("id"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let time = cursor_obj.and_then(|c| c.get("time")).and_then(Value::as_u64);
                    NoticeCursor { kind, owner, id, time }
                });
                Ok(NoticePage { items, next })
            }
        }
    }

    fn mark_notice_read(&self, _notice: &Notification) -> Result<(), RequestError> {
        Ok(())
    }

    fn delete_notification(&self, _notice: &Notification) -> Result<(), RequestError> {
        Err(unsupported("删除通知消息"))
    }

    fn set_like_muted(&self, _notice: &Notification, _muted: bool) -> Result<(), RequestError> {
        Err(unsupported("点赞免打扰设置"))
    }

    fn like_details(
        &self,
        _notice: &Notification,
        _cursor: Option<&LikeCursor>,
    ) -> Result<LikePage, RequestError> {
        Ok(LikePage { items: Vec::new(), next: None })
    }

    fn chat_settings(&self, _id: ConversationId) -> Result<ChatSettings, RequestError> {
        Ok(ChatSettings {
            push: None,
            muted: false,
            pinned: false,
            blocked: false,
        })
    }

    fn set_muted(&self, _id: ConversationId, _muted: bool) -> Result<(), RequestError> {
        Err(unsupported("会话免打扰设置"))
    }

    fn set_push(&self, _id: ConversationId, _enabled: bool) -> Result<(), RequestError> {
        Err(unsupported("会话推送设置"))
    }

    fn set_blocked(&self, _id: ConversationId, _blocked: bool) -> Result<(), RequestError> {
        Err(unsupported("私信拉黑设置"))
    }

    fn report(
        &self,
        _id: ConversationId,
        _message: Option<&Message>,
        _reason: MessageReportReason,
        _description: &str,
    ) -> Result<(), RequestError> {
        Err(unsupported("举报私信"))
    }

    fn settings(&self) -> Result<Vec<MessagePreference>, RequestError> {
        Ok(Vec::new())
    }

    fn set_setting(&self, _preference: MessagePreference) -> Result<(), RequestError> {
        Err(unsupported("修改消息偏好设置"))
    }

    fn keywords(&self) -> Result<MessageKeywords, RequestError> {
        Ok(MessageKeywords { words: Vec::new(), max_length: 20, max_count: 20 })
    }

    fn add_keyword(&self, _keyword: &str) -> Result<(), RequestError> {
        Err(unsupported("新增消息屏蔽词"))
    }

    fn delete_keyword(&self, _keyword: &str) -> Result<(), RequestError> {
        Err(unsupported("删除消息屏蔽词"))
    }

    fn inbox(&self, group: SessionGroup, cursor: Option<&InboxCursor>) -> Result<Inbox, RequestError> {
        let cookie = self.cookie();
        let end_ts = match cursor.map(|c| &c.position) {
            Some(InboxPosition::Web(ts)) => Some(*ts),
            _ => None,
        };
        let session_type = match group {
            SessionGroup::MAIN => 1,
            SessionGroup::UNFOLLOWED | SessionGroup::STRANGER => 2,
            SessionGroup::GROUP => 3,
            SessionGroup::DUSTBIN => 5,
            other => other.0,
        };
        let mut path = format!(
            "/session_svr/v1/session_svr/get_sessions?build=0&mobi_app=web&session_type={session_type}&group_fold=1&unfollow_fold=0&sort_rule=2&size=20"
        );
        if let Some(end) = end_ts {
            path.push_str(&format!("&end_ts={end}"));
        }
        let data = call_bili_json_opts(
            &self.api_base,
            "vc",
            "GET",
            &path,
            Some(&cookie),
            None,
            true,
            false,
            Some("https://message.bilibili.com/"),
        )?;
        let raw_sessions = data
            .get("session_list")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let missing_uids: Vec<String> = raw_sessions
            .iter()
            .filter(|s| s.get("session_type").and_then(Value::as_u64).unwrap_or(1) == 1)
            .filter(|s| {
                let info = s.get("account_info").filter(|v| v.is_object());
                let has_name = info
                    .and_then(|a| a.get("name"))
                    .and_then(Value::as_str)
                    .is_some_and(|n| !n.trim().is_empty());
                let has_avatar = info
                    .and_then(|a| a.get("pic_url").or_else(|| a.get("face")))
                    .and_then(Value::as_str)
                    .is_some_and(|u| !u.trim().is_empty());
                !(has_name && has_avatar)
            })
            .filter_map(|s| s.get("talker_id").and_then(parse_u64_field))
            .filter(|&uid| uid > 0)
            .map(|uid| uid.to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let user_cards = if missing_uids.is_empty() {
            Value::Null
        } else {
            let cards_path = format!(
                "/x/polymer/pc-electron/v1/user/cards?build=0&mobi_app=web&uids={}",
                missing_uids.join(",")
            );
            call_bili_json_opts(
                &self.api_base,
                "api",
                "GET",
                &cards_path,
                Some(&cookie),
                None,
                false,
                false,
                Some("https://message.bilibili.com/"),
            )
            .unwrap_or(Value::Null)
        };

        Ok(parse_web_inbox_page(
            &self.media_base,
            group,
            self.owner(),
            end_ts,
            &data,
            &user_cards,
        ))
    }

    fn mark_read(&self, _id: ConversationId) -> Result<(), RequestError> {
        Ok(())
    }

    fn mark_history_read(&self, _receipt: ReadReceipt) -> Result<(), RequestError> {
        Ok(())
    }

    fn conversation_unread(&self, _id: ConversationId) -> Result<u64, RequestError> {
        Ok(0)
    }

    fn mark_all_read(&self, _group: SessionGroup) -> Result<(), RequestError> {
        Ok(())
    }

    fn clear_inbox(&self, _group: SessionGroup) -> Result<(), RequestError> {
        Err(unsupported("清空私信列表"))
    }

    fn set_pinned(&self, _id: ConversationId, _pinned: bool) -> Result<(), RequestError> {
        Err(unsupported("置顶私信会话"))
    }

    fn delete_conversation(&self, _id: ConversationId) -> Result<(), RequestError> {
        Err(unsupported("删除私信会话"))
    }
}

fn msg_value_text(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| value.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_web_message_body(media_base: &str, msg_type: i32, msg_status: i32, raw: &str) -> MessageBody {
    if msg_status == 1 || matches!(msg_type, 5 | 8) {
        return MessageBody::Recalled;
    }
    let Ok(content) = serde_json::from_str::<Value>(raw) else {
        let trimmed = raw.trim();
        return if trimmed.is_empty() {
            MessageBody::Unsupported
        } else {
            MessageBody::Text(trimmed.to_owned())
        };
    };
    match msg_type {
        1 | 15 => msg_value_text(&content, &["content"])
            .map(MessageBody::Text)
            .unwrap_or(MessageBody::Unsupported),
        2 | 6 => {
            let url = ["url", "gif_url", "webp_url", "icon_url", "image"]
                .iter()
                .filter_map(|k| content.get(*k).and_then(Value::as_str))
                .find_map(|u| proxy_image_url(media_base, u));
            match url {
                Some(url) => MessageBody::Image {
                    url,
                    width: content
                        .get("width")
                        .and_then(parse_u64_field)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0),
                    height: content
                        .get("height")
                        .and_then(parse_u64_field)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0),
                },
                None => MessageBody::Unsupported,
            }
        }
        10 => {
            let title = msg_value_text(&content, &["title"]).unwrap_or_default();
            let text = msg_value_text(&content, &["text", "content"]).unwrap_or_default();
            let details: Vec<(String, String)> = content
                .get("modules")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    let t = msg_value_text(item, &["title"]).unwrap_or_default();
                    let d = msg_value_text(item, &["detail"]).unwrap_or_default();
                    (!t.is_empty() || !d.is_empty()).then_some((t, d))
                })
                .collect();
            let mut actions = Vec::new();
            let mut unavailable = false;
            for suffix in ["", "_2", "_3"] {
                let config = &content[format!("jump_uri{suffix}_config")];
                let mut links = [
                    &config["web_uri"],
                    &config["all_uri"],
                    &content[format!("jump_uri{suffix}")],
                ]
                .into_iter()
                .filter_map(Value::as_str)
                .filter(|u| !u.trim().is_empty())
                .peekable();
                if links.peek().is_none() {
                    unavailable |=
                        msg_value_text(config, &["android_uri", "iphone_uri", "ipad_uri"]).is_some();
                    continue;
                }
                let Some(target) = links.find_map(MessageTarget::parse) else {
                    unavailable = true;
                    continue;
                };
                let label = msg_value_text(config, &["text"])
                    .or_else(|| msg_value_text(&content, &[&format!("jump_text{suffix}")]))
                    .unwrap_or_else(|| String::from("查看详情"));
                actions.push(MessageAction { label, target });
            }
            if title.is_empty() && text.is_empty() && details.is_empty() && actions.is_empty() {
                MessageBody::Unsupported
            } else {
                MessageBody::Service(ServiceNotice { title, text, details, actions, unavailable })
            }
        }
        4 | 7 | 9 | 11..=14 | 16 => {
            let id = content
                .get("id")
                .or_else(|| content.get("rid"))
                .or_else(|| content.get("sourceID"))
                .and_then(parse_u64_field);
            let target = ["url", "jump_url", "jumpUrl", "uri", "jump_uri"]
                .into_iter()
                .filter_map(|k| content.get(k).and_then(Value::as_str))
                .find_map(MessageTarget::parse)
                .or_else(|| {
                    if msg_type == 11
                        && let Some(bvid) =
                            msg_value_text(&content, &["bvid"]).and_then(|s| Bvid::parse(&s))
                    {
                        return MessageTarget::parse(&format!("https://www.bilibili.com/video/{bvid}"));
                    }
                    let id = NonZeroU64::new(id?)?;
                    let source = content.get("source").and_then(parse_u64_field);
                    let source_str = content.get("source").and_then(Value::as_str);
                    let prefix = match (msg_type, source, source_str) {
                        (11, _, _) | (_, Some(5), _) => "https://www.bilibili.com/video/av",
                        (12, _, _) | (_, Some(6), _) => "https://www.bilibili.com/read/cv",
                        (_, Some(7), _) => "https://www.bilibili.com/bangumi/play/ss",
                        (_, Some(11), _) => "https://t.bilibili.com/",
                        (_, Some(16), _) => "https://www.bilibili.com/bangumi/play/ep",
                        (_, Some(4), _) | (_, _, Some("直播")) => "https://live.bilibili.com/",
                        _ => return None,
                    };
                    MessageTarget::parse(&format!("{prefix}{id}"))
                });
            let title = msg_value_text(&content, &["title", "headline", "name"]).unwrap_or_default();
            let expired = content.get("expired").and_then(Value::as_bool).unwrap_or(false)
                || (msg_type == 11 && content.get("times").and_then(parse_u64_field) == Some(0))
                || title.contains("内容已失效")
                || title.contains("内容已删除");
            let cover = ["thumb", "cover", "pic", "image"]
                .iter()
                .filter_map(|k| content.get(*k).and_then(Value::as_str))
                .find_map(|u| proxy_image_url(media_base, u))
                .or_else(|| {
                    content
                        .get("image_urls")
                        .and_then(Value::as_array)?
                        .first()?
                        .as_str()
                        .and_then(|u| proxy_image_url(media_base, u))
                });
            MessageBody::Card {
                title: if title.is_empty() {
                    String::from(if expired {
                        "内容已失效"
                    } else {
                        "内容卡片"
                    })
                } else {
                    title
                },
                description: msg_value_text(
                    &content,
                    &["desc", "description", "content", "source_desc", "author"],
                )
                .unwrap_or_default(),
                cover,
                target: if expired { None } else { target },
                expired,
            }
        }
        18 => {
            let inner = content.get("content").unwrap_or(&content);
            let parsed_items = if let Some(arr) = inner.as_array() {
                arr.clone()
            } else if let Some(encoded) = inner.as_str() {
                serde_json::from_str::<Vec<Value>>(encoded).unwrap_or_default()
            } else {
                Vec::new()
            };
            let parts: Vec<SystemNoticeSegment> = parsed_items
                .iter()
                .filter_map(|item| {
                    let text = item.get("text").and_then(Value::as_str)?.to_owned();
                    let target = item
                        .get("jump_url")
                        .and_then(Value::as_str)
                        .and_then(MessageTarget::parse);
                    Some(match target {
                        Some(target) => SystemNoticeSegment::Link { label: text, target },
                        None => SystemNoticeSegment::Text(text),
                    })
                })
                .collect();
            if parts.iter().all(|p| p.text().trim().is_empty()) {
                MessageBody::Unsupported
            } else {
                MessageBody::System(parts)
            }
        }
        _ => MessageBody::Unsupported,
    }
}

fn parse_web_inbox_page(
    media_base: &str,
    group: SessionGroup,
    owner: NonZeroU64,
    end_ts: Option<u64>,
    data: &Value,
    user_cards: &Value,
) -> Inbox {
    let raw_sessions = data
        .get("session_list")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let has_more = data
        .get("has_more")
        .and_then(|v| v.as_bool().or_else(|| parse_u64_field(v).map(|n| n != 0)))
        .unwrap_or(false);
    let next = has_more
        .then(|| {
            raw_sessions
                .iter()
                .filter_map(|s| s.get("session_ts").and_then(parse_u64_field))
                .filter(|&ts| ts != 0)
                .min()
        })
        .flatten()
        .filter(|&ts| end_ts.is_none_or(|prev| ts < prev))
        .map(|ts| InboxCursor { group, owner, position: InboxPosition::Web(ts) });

    let entries: Vec<InboxEntry> = raw_sessions
        .iter()
        .filter_map(|s| {
            let talker = s.get("talker_id").and_then(parse_u64_field).and_then(NonZeroU64::new)?;
            let session_type = s.get("session_type").and_then(parse_u64_field).unwrap_or(1);
            let is_group = session_type == 2;
            let id = if is_group {
                ConversationId::Group(talker)
            } else {
                ConversationId::Direct(talker)
            };
            let uid_key = talker.to_string();
            let account_info = s.get("account_info").filter(|v| v.is_object());
            let card = user_cards.get(&uid_key).filter(|v| v.is_object());

            let (raw_name, raw_avatar) = if is_group {
                (
                    s.get("group_name").and_then(Value::as_str),
                    s.get("group_cover").and_then(Value::as_str),
                )
            } else {
                let name = account_info
                    .and_then(|a| a.get("name"))
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| {
                        card.and_then(|c| c.get("name"))
                            .and_then(Value::as_str)
                            .filter(|t| !t.trim().is_empty())
                    });
                let avatar = account_info
                    .and_then(|a| a.get("pic_url").or_else(|| a.get("face")))
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| {
                        card.and_then(|c| c.get("face").or_else(|| c.get("pic_url")))
                            .and_then(Value::as_str)
                            .filter(|t| !t.trim().is_empty())
                    });
                (name, avatar)
            };
            let name = raw_name
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("UID {talker}"));
            let avatar = raw_avatar.and_then(|u| proxy_image_url(media_base, u));

            let preview = s
                .get("last_msg")
                .filter(|v| v.is_object())
                .map(|m| {
                    let msg_type = m.get("msg_type").and_then(Value::as_i64).unwrap_or(1) as i32;
                    let msg_status = m.get("msg_status").and_then(Value::as_i64).unwrap_or(0) as i32;
                    let raw = m.get("content").and_then(Value::as_str).unwrap_or("");
                    parse_web_message_body(media_base, msg_type, msg_status, raw).preview()
                })
                .unwrap_or_default();

            let unread = s
                .get("unread_count")
                .and_then(parse_u64_field)
                .unwrap_or(0)
                .max(s.get("biz_msg_unread_count").and_then(parse_u64_field).unwrap_or(0));

            Some(InboxEntry::Conversation(Conversation {
                id,
                name,
                avatar,
                preview,
                unread,
                pinned: s.get("top_ts").and_then(parse_u64_field).unwrap_or(0) > 0,
                muted: s.get("is_dnd").and_then(parse_u64_field) == Some(1),
                timestamp: s
                    .get("session_ts")
                    .and_then(parse_u64_field)
                    .map(|us| us / 1_000_000)
                    .unwrap_or(0),
            }))
        })
        .collect();

    Inbox { entries, next, menu: InboxMenu::default() }
}

fn privacy_wire_key(key: PrivacyKey) -> (&'static str, bool) {
    match key {
        PrivacyKey::Favorites => ("fav_video", false),
        PrivacyKey::Bangumi => ("bangumi", false),
        PrivacyKey::Comic => ("comic", false),
        PrivacyKey::Coins => ("coins_video", false),
        PrivacyKey::Likes => ("likes_video", false),
        PrivacyKey::Games => ("played_game", false),
        PrivacyKey::DressUp => ("dress_up", false),
        PrivacyKey::Following => ("disable_following", true),
        PrivacyKey::Fans => ("disable_show_fans", true),
        PrivacyKey::Medal => ("close_space_medal", true),
        PrivacyKey::MedalWall => ("only_show_wearing", true),
        PrivacyKey::School => ("disable_show_school", true),
        PrivacyKey::LiveReplay => ("live_playback", false),
        PrivacyKey::ChargeVideo => ("charge_video", false),
        PrivacyKey::LessonVideo => ("lesson_video", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_inbox_hydrates_user_cards_avatars_names_and_image_previews() {
        let data = json!({
            "has_more": 1,
            "session_list": [
                {
                    "talker_id": 630711100,
                    "session_type": 1,
                    "session_ts": 1700000002000000u64,
                    "unread_count": 0,
                    "account_info": null,
                    "last_msg": {
                        "msg_type": 2,
                        "msg_status": 0,
                        "content": "{\"url\":\"http://i0.hdslb.com/bfs/im/a.png\",\"width\":400,\"height\":300}"
                    }
                },
                {
                    "talker_id": 844424930131966u64,
                    "session_type": 1,
                    "session_ts": 1700000001000000u64,
                    "unread_count": 1,
                    "account_info": {
                        "name": "社区中心",
                        "pic_url": "https://i0.hdslb.com/bfs/face/official.png"
                    },
                    "last_msg": {
                        "msg_type": 10,
                        "msg_status": 0,
                        "content": "{\"title\":\"登录操作通知\",\"text\":\"新设备登录\"}"
                    }
                }
            ]
        });
        let user_cards = json!({
            "630711100": {
                "mid": 630711100,
                "name": "小猫咪UP",
                "face": "http://i1.hdslb.com/bfs/face/cat.jpg"
            }
        });

        let inbox = parse_web_inbox_page(
            "/bili-media",
            SessionGroup::MAIN,
            NonZeroU64::new(42).unwrap(),
            None,
            &data,
            &user_cards,
        );
        assert_eq!(inbox.entries.len(), 2);
        assert!(inbox.next.is_some());

        let InboxEntry::Conversation(first) = &inbox.entries[0] else {
            panic!("expected conversation");
        };
        assert_eq!(first.name, "小猫咪UP");
        assert_eq!(first.avatar.as_deref(), Some("/bili-media/i1.hdslb.com/bfs/face/cat.jpg"));
        assert_eq!(first.preview, "[图片]");

        let InboxEntry::Conversation(second) = &inbox.entries[1] else {
            panic!("expected official conversation");
        };
        assert_eq!(second.name, "社区中心");
        assert_eq!(
            second.avatar.as_deref(),
            Some("/bili-media/i0.hdslb.com/bfs/face/official.png")
        );
        assert_eq!(second.preview, "登录操作通知");
    }

    #[test]
    fn build_live_danmaku_send_request_covers_text_reply_emote_and_wbi() {
        let room = NonZeroU64::new(21452505).unwrap();
        let parse_form = |body: &str| -> std::collections::BTreeMap<String, String> {
            url::form_urlencoded::parse(body.as_bytes()).into_owned().collect()
        };

        let plain = build_live_danmaku_send_request(
            room,
            OutgoingDanmaku::Text { message: "你好直播间", reply: None },
            "csrf_abc",
            1700000000,
        );
        assert_eq!(plain.path, "/msg/send?web_location=444.8");
        assert_eq!(plain.referer, "https://live.bilibili.com/21452505");
        assert!(plain.wbi);
        let plain_fields = parse_form(&plain.body);
        assert_eq!(plain_fields.get("csrf").map(String::as_str), Some("csrf_abc"));
        assert_eq!(plain_fields.get("csrf_token").map(String::as_str), Some("csrf_abc"));
        assert_eq!(plain_fields.get("bubble").map(String::as_str), Some("0"));
        assert_eq!(plain_fields.get("color").map(String::as_str), Some("16777215"));
        assert_eq!(plain_fields.get("mode").map(String::as_str), Some("1"));
        assert_eq!(plain_fields.get("fontsize").map(String::as_str), Some("25"));
        assert_eq!(plain_fields.get("roomid").map(String::as_str), Some("21452505"));
        assert_eq!(plain_fields.get("rnd").map(String::as_str), Some("1700000000"));
        assert_eq!(plain_fields.get("msg").map(String::as_str), Some("你好直播间"));
        assert_eq!(plain_fields.get("room_type").map(String::as_str), Some("0"));
        assert_eq!(plain_fields.get("jumpfrom").map(String::as_str), Some("0"));
        assert_eq!(plain_fields.get("reply_mid").map(String::as_str), Some("0"));
        assert_eq!(plain_fields.get("reply_attr").map(String::as_str), Some("0"));
        assert_eq!(plain_fields.get("replay_dmid").map(String::as_str), Some(""));
        assert_eq!(
            plain_fields.get("statistics").map(String::as_str),
            Some(r#"{"appId":100,"platform":5}"#)
        );
        assert_eq!(plain_fields.get("reply_type").map(String::as_str), Some("0"));
        assert_eq!(plain_fields.get("reply_uname").map(String::as_str), Some(""));
        assert!(!plain_fields.contains_key("dm_type"));

        let reply_target = app_core::live_interaction::ReplyTo {
            uid: NonZeroU64::new(987654).unwrap(),
            id: Some(String::from("dm-id-42")),
        };
        let reply = build_live_danmaku_send_request(
            room,
            OutgoingDanmaku::Text {
                message: "回复一下", reply: Some(&reply_target)
            },
            "csrf_abc",
            1700000001,
        );
        assert_eq!(reply.path, "/msg/send?web_location=444.8");
        assert_eq!(reply.referer, "https://live.bilibili.com/21452505");
        assert!(reply.wbi);
        let reply_fields = parse_form(&reply.body);
        assert_eq!(reply_fields.get("msg").map(String::as_str), Some("回复一下"));
        assert_eq!(reply_fields.get("reply_mid").map(String::as_str), Some("987654"));
        assert_eq!(reply_fields.get("reply_attr").map(String::as_str), Some("0"));
        assert_eq!(reply_fields.get("replay_dmid").map(String::as_str), Some("dm-id-42"));

        let reply_no_id =
            app_core::live_interaction::ReplyTo { uid: NonZeroU64::new(123456).unwrap(), id: None };
        let reply_without_dmid = build_live_danmaku_send_request(
            room,
            OutgoingDanmaku::Text {
                message: "无dmid回复", reply: Some(&reply_no_id)
            },
            "csrf_abc",
            1700000003,
        );
        assert_eq!(reply_without_dmid.path, "/msg/send?web_location=444.8");
        assert!(reply_without_dmid.wbi);
        let reply_without_dmid_fields = parse_form(&reply_without_dmid.body);
        assert_eq!(reply_without_dmid_fields.get("reply_mid").map(String::as_str), Some("123456"));
        assert_eq!(reply_without_dmid_fields.get("replay_dmid").map(String::as_str), Some(""));

        let emote = build_live_danmaku_send_request(
            room,
            OutgoingDanmaku::Emote("room_21452505_123"),
            "csrf_abc",
            1700000002,
        );
        assert_eq!(emote.path, "/msg/send?web_location=444.8");
        assert_eq!(emote.referer, "https://live.bilibili.com/21452505");
        assert!(emote.wbi);
        let emote_fields = parse_form(&emote.body);
        assert_eq!(emote_fields.get("bubble").map(String::as_str), Some("0"));
        assert_eq!(emote_fields.get("color").map(String::as_str), Some("16777215"));
        assert_eq!(emote_fields.get("mode").map(String::as_str), Some("1"));
        assert_eq!(emote_fields.get("fontsize").map(String::as_str), Some("25"));
        assert_eq!(emote_fields.get("msg").map(String::as_str), Some("room_21452505_123"));
        assert_eq!(emote_fields.get("dm_type").map(String::as_str), Some("1"));
        assert_eq!(
            emote_fields.get("emoticonOptions").map(String::as_str),
            Some("[object Object]")
        );
        assert!(!emote_fields.contains_key("reply_mid"));
        assert!(!emote_fields.contains_key("room_type"));
    }
}
