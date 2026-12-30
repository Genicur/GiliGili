use crate::{
    catalog::{
        Target,
        preview::{Info, inspect, load},
    },
    preferences::HistoryMode,
    snapshots,
};
use app_core::{RequestError, accounts::Identity, links::VideoLink};
use std::{num::NonZeroU64, time::Duration};

#[test]
fn inspection_is_available_without_a_video_only_stream() {
    let (_guard, client) = super::client();
    let app = client.app();
    let target = Target::Online(VideoLink::parse("av7").unwrap());
    let info = inspect(app, &target).unwrap();
    assert_eq!(info.cid().get(), 7);
    assert_eq!(info.part_title, "清晨与海");
    assert_eq!(info.duration, Some(Duration::from_secs(724)));
    let stats = info.stats.as_ref().unwrap();
    assert_eq!(stats.views, Some(236789));
    assert_eq!(stats.danmaku, Some(73));
    assert_eq!(stats.likes, Some(2531));
    assert_eq!(stats.replies, Some(128));
    assert_eq!(stats.favorites, Some(1802));
    assert!(
        info.avatar
            .as_deref()
            .is_some_and(|url| url.starts_with("https://i0.hdslb.com/"))
    );
    assert!(load(app, &info).is_err());
    assert!(inspect(app, &Target::Live(NonZeroU64::MIN)).is_err());
}

#[test]
fn a_changed_account_or_privacy_policy_invalidates_inspection() {
    let (_guard, client) = super::client();
    let app = client.app();
    let target = Target::Online(VideoLink::parse("av7").unwrap());
    let info = inspect(app, &target).unwrap();
    let stale = |info: &Info| {
        assert!(
            matches!(load(app, info), Err(RequestError::Unavailable(reason)) if reason.contains("重新打开速览"))
        );
    };
    let other = info
        .clone()
        .with_viewer_identity(Identity::Saved(NonZeroU64::MIN));
    stale(&other);
    let original = client.preferences();
    let mut disabled = original.clone();
    disabled.history_mode = HistoryMode::Disabled;
    futures_executor::block_on(client.update_preferences(original.clone(), disabled.clone()))
        .unwrap();
    stale(&info);
    let anonymous = inspect(app, &target).unwrap();
    assert!(anonymous.is_anonymous());
    futures_executor::block_on(client.update_preferences(disabled, original)).unwrap();
    stale(&anonymous);
    stale(&info);
    let current = inspect(app, &target).unwrap();
    snapshots::invalidate();
    stale(&current);
}
