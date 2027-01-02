use super::Target;
use crate::{history, rich, snapshots};
use app_core::{
    Application, RequestError, SupporterAccess, VideoDetail, VideoPart,
    accounts::{Identity, PlaybackAccount, Purpose},
    links::{Bvid, VideoLink},
};
use media_core::source::MediaCandidate;
use std::{num::NonZeroU64, time::Duration};

pub struct Preview {
    pub video: Vec<String>,
    pub referer: String,
}

#[derive(Clone)]
pub struct Info {
    pub title: String,
    pub description: String,
    pub owner: String,
    pub bvid: Bvid,
    pub part_title: String,
    pub duration: Option<Duration>,
    pub avatar: Option<String>,
    pub stats: Option<app_core::video::VideoStats>,
    cid: NonZeroU64,
    viewer: Viewer,
}

impl Info {
    #[cfg(feature = "test-fixtures")]
    pub fn cid(&self) -> NonZeroU64 {
        self.cid
    }

    #[cfg(feature = "test-fixtures")]
    pub fn is_anonymous(&self) -> bool {
        self.viewer.recording.is_none()
    }

    #[cfg(feature = "test-fixtures")]
    pub fn with_viewer_identity(mut self, identity: Identity) -> Self {
        self.viewer.identity = identity;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Viewer {
    recording: Option<history::Recording>,
    identity: Identity,
    epoch: u64,
    revision: u64,
}

impl Viewer {
    fn capture(app: &Application) -> Result<(Self, PlaybackAccount), RequestError> {
        let recording = history::recording(true);
        let epoch = snapshots::epoch();
        let revision = app.snapshots().revision();
        let account = if recording.is_some() {
            app.playback_account()?
        } else {
            PlaybackAccount::from_session(None, None)
        };
        let viewer = Self {
            recording,
            identity: account.uid.map_or(Identity::Guest, Identity::Saved),
            epoch,
            revision,
        };
        viewer.check_policy(app)?;
        Ok((viewer, account))
    }

    fn check_policy(self, app: &Application) -> Result<(), RequestError> {
        if self.recording != history::recording(true)
            || self.epoch != snapshots::epoch()
            || self.revision != app.snapshots().revision()
        {
            return Err(changed());
        }
        Ok(())
    }

    fn verify(self, app: &Application) -> Result<(), RequestError> {
        if self.recording.is_some() {
            app.verify_reader(Purpose::Playback, self.identity)?;
        }
        self.check_policy(app)
    }
}

fn changed() -> RequestError {
    RequestError::Unavailable("账号或浏览状态已变更，请重新打开速览。".into())
}

fn unavailable() -> RequestError {
    RequestError::Unavailable("该视频暂不支持速览。".into())
}

fn part<'a>(detail: &'a VideoDetail, link: &VideoLink) -> Result<&'a VideoPart, RequestError> {
    if detail.warning.is_some() {
        return Err(unavailable());
    }
    preload_part(detail, link)
}

pub(super) fn preload_part<'a>(
    detail: &'a VideoDetail,
    link: &VideoLink,
) -> Result<&'a VideoPart, RequestError> {
    if !detail.matches_id(&link.id)
        || detail.interactive
        || detail.redirected_episode.is_some()
        || detail.supporter != SupporterAccess::Unspecified
    {
        return Err(unavailable());
    }
    detail.part(link.part).map_err(RequestError::Unavailable)
}

fn video_urls(candidates: Vec<MediaCandidate>) -> Result<Vec<String>, RequestError> {
    let mut urls = Vec::with_capacity(4);
    for MediaCandidate { url, audio } in candidates {
        if audio.is_none()
            && url.len() <= 16384
            && !url.contains(char::is_control)
            && app_core::https_url(&url).is_some()
            && !urls.contains(&url)
        {
            urls.push(url);
            if urls.len() == 4 {
                break;
            }
        }
    }
    if urls.is_empty() {
        return Err(unavailable());
    }
    Ok(urls)
}

pub fn inspect(app: &Application, target: &Target) -> Result<Info, RequestError> {
    let Target::Online(link) = target else {
        return Err(unavailable());
    };
    let (viewer, account) = Viewer::capture(app)?;
    let detail = app.catalog().detail_for_playback(
        &link.id,
        account.cookie.as_ref(),
        account.authenticated,
    )?;
    viewer.verify(app)?;
    info(detail, link, viewer)
}

fn info(detail: VideoDetail, link: &VideoLink, viewer: Viewer) -> Result<Info, RequestError> {
    let part = part(&detail, link)?;
    Ok(Info {
        viewer,
        cid: part.cid,
        part_title: part.title.clone(),
        duration: part.duration,
        title: detail.title,
        description: detail.description,
        owner: detail.owner,
        bvid: detail.bvid,
        avatar: detail
            .owner_avatar
            .as_deref()
            .and_then(|url| rich::thumbnail(url, 96)),
        stats: detail.stats,
    })
}

pub fn load(app: &Application, info: &Info) -> Result<Preview, RequestError> {
    let (viewer, account) = Viewer::capture(app)?;
    if viewer != info.viewer {
        return Err(changed());
    }
    let media = app.silent_video_preview(&info.bvid, info.cid, &account)?;
    viewer.verify(app)?;
    Ok(Preview {
        video: video_urls(media.candidates)?,
        referer: media.referer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use media_core::source::AudioCandidates;
    use std::num::NonZeroU32;

    #[test]
    fn preview_uses_only_the_requested_playable_part() {
        let mut detail = app_core::download::Episode {
            bvid: app_core::links::Bvid::parse("BV1B7411m7LV").unwrap(),
            aid: None,
            cid: NonZeroU64::MIN,
            part: NonZeroU32::MIN,
            episode_id: None,
            video_title: "Video".into(),
            title: "First".into(),
            cover: None,
            duration_ms: 120000,
            group: None,
        }
        .local_detail();
        let mut link = detail.share_link(None, None);
        assert_eq!(part(&detail, &link).unwrap().title, "First");
        link.part = NonZeroU32::new(2);
        assert!(part(&detail, &link).is_err());
        detail.parts.push(VideoPart {
            display_aspect: None,
            number: NonZeroU32::new(2).unwrap(),
            cid: NonZeroU64::new(9).unwrap(),
            title: "Second".into(),
            duration: None,
        });
        assert_eq!(part(&detail, &link).unwrap().cid.get(), 9);
        detail.warning = Some("内容提示".into());
        assert!(part(&detail, &link).is_err());
        assert_eq!(preload_part(&detail, &link).unwrap().cid.get(), 9);
        detail.warning = None;
        detail.supporter = SupporterAccess::Preview;
        assert!(preload_part(&detail, &link).is_err());
        assert!(part(&detail, &link).is_err());
        detail.supporter = SupporterAccess::Unspecified;
        detail.redirected_episode = Some(NonZeroU64::MIN);
        assert!(part(&detail, &link).is_err());
        detail.redirected_episode = None;
        detail.playback = Err("unavailable");
        assert!(part(&detail, &link).is_err());
    }

    #[test]
    fn preview_candidates_are_silent_distinct_and_bounded() {
        let candidate = |url: &str| MediaCandidate {
            url: url.into(),
            audio: None,
        };
        let audio = MediaCandidate {
            url: "https://cdn.example/video".into(),
            audio: Some(
                AudioCandidates {
                    primary: "https://cdn.example/audio".into(),
                    backups: vec![],
                }
                .into(),
            ),
        };
        assert!(
            video_urls(vec![
                audio,
                candidate("http://cdn.example/"),
                candidate("file:///video")
            ])
            .is_err()
        );
        let urls: Vec<_> = (0..6).map(|i| format!("https://cdn.example/{i}")).collect();
        let mut candidates = vec![candidate(&urls[0])];
        candidates.extend(urls.iter().map(|url| candidate(url)));
        assert_eq!(video_urls(candidates).unwrap(), urls[..4]);
    }
}
