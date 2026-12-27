use super::*;
use app_core::messages::{NoticeActor, NoticeSubject};
use nsh_core::platform::Os;
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};

#[test]
fn badge_is_limited_to_the_visible_notification_categories() {
    let counts = UnreadCounts {
        conversations: 4,
        ..Default::default()
    };
    assert_eq!(unread_total(counts), 0);
    assert_eq!(
        unread_total(UnreadCounts {
            reply: 2,
            mention: 5,
            ..counts
        }),
        7
    );
    for value in [
        UnreadCounts { reply: 1, ..counts },
        UnreadCounts {
            mention: 1,
            ..counts
        },
        UnreadCounts { like: 1, ..counts },
        UnreadCounts {
            system: 1,
            ..counts
        },
    ] {
        assert_eq!(unread_total(value), 1);
    }
}

#[component]
fn Replies() -> impl IntoElement {
    let ctx = crate::policy::reactive_context(
        crate::policy::DeviceKind::Handheld,
        signal(false),
        Some(800.),
    );
    let rows = signal_with(
        vec![Notification {
            kind: NoticeKind::Reply,
            actors: vec![NoticeActor {
                name: "测试用户".into(),
                avatar: None,
            }],
            title: String::new(),
            content: "这是一条回复".into(),
            subject: NoticeSubject::Comment,
            quoted_reply: Some("原评论".into()),
            cover: None,
            system_segments: Vec::new(),
            target: None,
            timestamp: "2026-12-24 08:30".into(),
            likes: 0,
            muted: false,
            owner: std::num::NonZeroU64::MIN,
            id: Some(1),
            system_cursor: None,
        }],
        SignalEquals::Never,
    );
    view().size_full().child(
        list(
            move || rows.with(Vec::len),
            move |at| {
                view().child(dynamic(move || {
                    list_item(rows, at).map(|n| {
                        notification_card(ctx, n, signal(messages::Emotes::new()), || false, |_| {})
                    })
                }))
            },
        )
        .flex_1()
        .estimated_item_size(px(100.)),
    )
}

#[test]
fn narrow_list_renders_actor_message_and_quote() -> Result<(), String> {
    let mut cfg = EngineConfig::new(windowed_root::<Replies>());
    cfg.environment.os = Os::Android;
    cfg.viewport = Size {
        width: px(310.),
        height: px(500.),
    };
    let mut ui = Headless::start(cfg).map_err(|e| e.to_string())?;
    ui.first_render()?;
    for s in ["测试用户", "这是一条回复", "原评论", "2026-12-24 08:30"] {
        assert!(ui.shows(s), "{s}");
    }
    Ok(())
}

#[component]
fn DmSystemChat() -> impl IntoElement {
    let draft = signal(String::new());
    let busy = signal(false);
    view()
        .size_full()
        .child(
            workspace::Bubble::<MessageTarget> {
                outgoing: false,
                system: true,
                name: None,
                timestamp: Some("12-27 12:29".into()),
                avatar: None,
                body: vec![RichRun::Plain(
                    "对方主动回复或关注你前，最多发送1条消息".into(),
                )],
                cover: None,
                image: None,
                hint: String::new(),
            }
            .render(|| 360., 14., |_| {}),
        )
        .child(workspace::composer(draft, busy, || {}))
}

#[test]
fn dm_chat_renders_system_notice_centered_without_outgoing_bubble() -> Result<(), String> {
    let mut cfg = EngineConfig::new(windowed_root::<DmSystemChat>());
    cfg.environment.os = Os::Android;
    cfg.viewport = Size {
        width: px(360.),
        height: px(500.),
    };
    let mut ui = Headless::start(cfg).map_err(|e| e.to_string())?;
    ui.first_render()?;
    ui.wait_for("id:chat-system-notice")?;
    assert!(ui.screen().id("id:chat-bubble-outgoing").is_err());
    assert!(ui.screen().id("id:chat-bubble-incoming").is_err());
    assert!(ui.shows("对方主动回复或关注你前，最多发送1条消息"));
    ui.wait_for("id:message-input")?;
    Ok(())
}
