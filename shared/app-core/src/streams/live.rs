use std::num::NonZeroU64;

use media_core::source::Media;

use super::{CdnEndpoint, Codec, cdn_endpoints, url_host};

pub struct LiveRoom {
    pub info: LiveRoomInfo,
    pub stream: Option<LiveStream>,
}

pub struct LiveRoomInfo {
    pub id: NonZeroU64,
    pub title: String,
    pub anchor: Option<NonZeroU64>,
    pub area: Option<LiveArea>,
    pub area_name: Option<String>,
    pub popularity: Option<u64>,
    pub cover: Option<String>,
}

#[derive(Clone, Copy)]
pub struct LiveArea {
    pub parent_id: NonZeroU64,
    pub id: NonZeroU64,
}

/// Container declared by the live provider, independent of URL suffix or MIME.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveContainer {
    Flv,
    Ts,
    Fmp4,
}

/// Describes one media candidate without retaining another copy of its address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveSourceMetadata {
    pub container: Option<LiveContainer>,
    pub codec: Option<Codec>,
}

pub struct LiveStream {
    pub quality: u32,
    pub qualities: Vec<(u32, String)>,
    media: Media,
    metadata: Vec<LiveSourceMetadata>,
}

impl LiveStream {
    pub fn new(quality: u32, qualities: Vec<(u32, String)>, media: Media) -> Self {
        Self { quality, qualities, media, metadata: Vec::new() }
    }

    /// Attaches metadata in candidate order; mismatched lengths retain legacy behavior.
    pub fn with_metadata(mut self, metadata: Vec<LiveSourceMetadata>) -> Self {
        self.metadata = if metadata.len() == self.media.candidates.len() {
            metadata
        } else {
            Vec::new()
        };
        self
    }

    /// Moves candidates and aligned metadata in the provider's original order.
    pub fn into_parts(self) -> (Media, Vec<LiveSourceMetadata>) {
        (self.media, self.metadata)
    }

    pub fn cdn_hosts(&self) -> Vec<String> {
        self.cdn_probes().into_iter().map(|endpoint| endpoint.host).collect()
    }

    pub fn cdn_probes(&self) -> Vec<CdnEndpoint> {
        cdn_endpoints(
            self.media.candidates.iter().map(|candidate| &candidate.url),
            &self.media.referer,
        )
    }

    pub fn into_media_for_retry(mut self, host: Option<&str>, retry: u8) -> Media {
        if host.is_some() || retry == 0 || self.media.candidates.len() < 2 {
            return self.into_media(host);
        }
        let mut formats = Vec::new();
        for (index, source) in self.metadata.iter().enumerate() {
            if let Some(container) = source.container
                && !formats.iter().any(|&(format, _)| format == container)
            {
                formats.push((container, index));
            }
        }
        let index = formats
            .get(usize::from(retry))
            .map_or(usize::from(retry) % self.media.candidates.len(), |&(_, index)| index);
        self.media.candidates.rotate_left(index);
        self.media
    }

    pub fn into_media(mut self, host: Option<&str>) -> Media {
        if let Some(host) = host {
            self.media
                .candidates
                .sort_by_key(|candidate| url_host(&candidate.url).as_deref() != Some(host));
        }
        self.media
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use media_core::source::MediaCandidate;

    fn media() -> Media {
        Media {
            audio_key: None,
            volume: None,
            referer: "https://live.bilibili.com/42".into(),
            user_agent: None,
            candidates: vec![
                MediaCandidate {
                    url: "https://primary.example/live.m3u8?sign=first".into(),
                    audio: None,
                },
                MediaCandidate {
                    url: "https://mirror.example/live.m3u8?sign=second".into(),
                    audio: None,
                },
            ],
        }
    }

    #[test]
    fn live_metadata_moves_with_the_original_candidate_storage() {
        let media = media();
        let address = media.candidates[0].url.as_ptr();
        let metadata = LiveSourceMetadata {
            container: Some(LiveContainer::Fmp4),
            codec: Some(Codec::Avc),
        };
        let stream = LiveStream::new(10000, Vec::new(), media).with_metadata(vec![metadata; 2]);
        let (media, values) = stream.into_parts();
        assert_eq!(media.candidates[0].url.as_ptr(), address);
        assert_eq!(values, [metadata, metadata]);
    }

    #[test]
    fn adaptive_retry_changes_transport_without_overriding_a_fixed_host() {
        let stream = || {
            let mut sources = media();
            sources.candidates.insert(
                1,
                MediaCandidate {
                    url: "https://other.example/second.flv".into(),
                    audio: None,
                },
            );
            let metadata = [LiveContainer::Flv, LiveContainer::Flv, LiveContainer::Fmp4]
                .map(|container| LiveSourceMetadata { container: Some(container), codec: None });
            LiveStream::new(400, Vec::new(), sources).with_metadata(metadata.to_vec())
        };
        let first = |host: Option<&str>, retry| {
            stream().into_media_for_retry(host, retry).candidates.remove(0).url
        };
        assert!(first(None, 0).contains("primary.example"));
        assert!(first(None, 1).contains("mirror.example"));
        assert!(first(Some("primary.example"), 1).contains("primary.example"));
        assert!(first(Some("other.example"), 2).contains("other.example"));
    }

    #[test]
    fn legacy_media_order_and_host_preference_do_not_depend_on_metadata() {
        let (original, metadata) = LiveStream::new(10000, Vec::new(), media()).into_parts();
        assert!(metadata.is_empty());
        assert!(original.candidates[0].url.contains("primary.example"));
        for metadata in [
            vec![LiveSourceMetadata::default()],
            vec![
                LiveSourceMetadata {
                    container: Some(LiveContainer::Fmp4),
                    codec: Some(Codec::Avc)
                };
                2
            ],
        ] {
            let stream = LiveStream::new(10000, Vec::new(), media()).with_metadata(metadata);
            let media = stream.into_media(Some("mirror.example"));
            assert_eq!(media.candidates[0].url, "https://mirror.example/live.m3u8?sign=second");
            assert_eq!(media.candidates[1].url, "https://primary.example/live.m3u8?sign=first");
        }
    }
}
