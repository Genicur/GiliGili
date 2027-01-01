use std::{
    fs::File,
    io::{self, BufWriter},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use mp4_track::{
    Error, Mp4Reader, Mp4Writer, SampleInput, TrackConfig, TrackId, TrackKind, Warning, WriterConfig,
};

const MOVIE_SCALE: u32 = 1_000_000;

struct Input {
    reader: Mp4Reader<File>,
    source: TrackId,
    target: TrackId,
    scale: u32,
    index: u32,
    count: u32,
    dts: u64,
}

impl Input {
    fn open(
        path: &Path,
        kind: TrackKind,
        writer: &mut Mp4Writer<BufWriter<&File>>,
    ) -> Result<Self, Error> {
        let reader = Mp4Reader::open(File::open(path)?)?;
        let [track] = reader.tracks() else {
            return Err(Error::Unsupported("expected a single track"));
        };
        if track.kind != kind
            || reader
                .warnings()
                .iter()
                .any(|w| matches!(w, Warning::TrailingBytes { .. }))
        {
            return Err(Error::Unsupported("unexpected or incomplete track"));
        }
        let samples = reader.samples(track.id)?;
        let count = u32::try_from(samples.len()).map_err(|_| Error::Unsupported("too many samples"))?;
        if count == 0 {
            return Err(Error::Unsupported("empty track"));
        }
        let mut edits = track.edit_list.clone();
        let end = if reader.is_fragmented() && edits.iter().any(|edit| edit.segment_duration == 0) {
            samples.map(|s| i128::from(s.pts) + i128::from(s.duration)).max()
        } else {
            None
        };
        for edit in &mut edits {
            let (duration, scale) = if let (0, Some(end)) = (edit.segment_duration, end) {
                let duration = u64::try_from(end - i128::from(edit.media_time.unwrap_or_default()))
                    .map_err(|_| Error::Unsupported("invalid edit duration"))?;
                (duration, track.timescale)
            } else {
                (edit.segment_duration, reader.movie_timescale())
            };
            edit.segment_duration = u64::try_from(
                (u128::from(duration) * u128::from(MOVIE_SCALE)).div_ceil(u128::from(scale)),
            )
            .map_err(|_| Error::Unsupported("edit duration overflow"))?;
        }
        let target = writer.add_track(TrackConfig {
            kind,
            timescale: track.timescale,
            language: if track.language.bytes().all(|c| c.is_ascii_lowercase()) {
                track.language.clone()
            } else {
                "und".into()
            },
            handler_name: track.handler_name.clone(),
            codec: track.codec.clone(),
            width: track.width,
            height: track.height,
            edit_list: edits,
        })?;
        Ok(Self {
            source: track.id,
            target,
            scale: track.timescale,
            reader,
            count,
            index: 0,
            dts: 0,
        })
    }

    fn before(&self, other: &Self) -> bool {
        u128::from(self.dts) * u128::from(other.scale) < u128::from(other.dts) * u128::from(self.scale)
    }

    fn copy_sample(
        &mut self,
        writer: &mut Mp4Writer<BufWriter<&File>>,
        data: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let sample = self.reader.read_sample_into(self.source, self.index, data)?;
        if sample.dts != self.dts || sample.description_index != 1 || sample.size == 0 {
            return Err(Error::Unsupported("discontinuous track"));
        }
        writer.write_sample(
            self.target,
            &SampleInput {
                data,
                duration: sample.duration,
                cts_offset: i32::try_from(sample.cts_offset)
                    .map_err(|_| Error::Unsupported("composition offset overflow"))?,
                is_sync: sample.is_sync,
            },
        )?;
        self.index += 1;
        self.dts += u64::from(sample.duration);
        Ok(())
    }
}

pub(super) fn merge(
    video: &Path,
    audio: &Path,
    output: &File,
    cancelled: &AtomicBool,
) -> Result<(), Error> {
    let config = WriterConfig {
        movie_timescale: MOVIE_SCALE,
        ..WriterConfig::default()
    };
    let mut writer = Mp4Writer::new(BufWriter::with_capacity(256 * 1024, output), config)?;
    let mut video = Input::open(video, TrackKind::Video, &mut writer)?;
    let mut audio = Input::open(audio, TrackKind::Audio, &mut writer)?;
    let mut data = Vec::new();
    while video.index < video.count || audio.index < audio.count {
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        let input = if video.index == video.count || (audio.index < audio.count && audio.before(&video))
        {
            &mut audio
        } else {
            &mut video
        };
        input.copy_sample(&mut writer, &mut data)?;
    }
    writer.finish()?;
    Ok(())
}
