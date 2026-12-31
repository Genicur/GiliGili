use super::*;
use media_core::playback::{EnhancementPipeline, EnhancementState, HardwareDecoder, SuperResolution};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLCommandBuffer, MTLResource, MTLTexture};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct MetalSamples {
    bytes: usize,
    times: Vec<f64>,
}

static SAMPLES: OnceLock<Mutex<MetalSamples>> = OnceLock::new();

pub(crate) fn record_gpu(command: &ProtocolObject<dyn MTLCommandBuffer>) {
    if let Some(samples) = SAMPLES.get() {
        let ms = (command.GPUEndTime() - command.GPUStartTime()) * 1000.;
        samples.lock().unwrap().times.push(ms);
    }
}

pub(crate) fn record_textures(textures: &[Retained<ProtocolObject<dyn MTLTexture>>]) {
    if let Some(samples) = SAMPLES.get() {
        samples.lock().unwrap().bytes = textures.iter().map(|t| MTLResource::allocatedSize(&**t)).sum();
    }
}

#[test]
#[ignore = "scripts/bench perf special"]
fn super_resolution() {
    use EnhancementPipeline::*;
    use SuperResolution::{Anime4kM, Anime4kS, ArtCnnC4F16, Fsrcnnx};
    let (mode, pipeline) = match std::env::var("GILIGILI_PERF_SCENARIO").unwrap().as_str() {
        "sr-general" => (ArtCnnC4F16, MetalArtCnn),
        "sr-anime" => (Anime4kM, MetalAnime4kM),
        "sr-general-fast" => (Fsrcnnx, MetalFsrcnnx),
        "sr-anime-fast" => (Anime4kS, MetalAnime4kS),
        _ => panic!("未知超分模式"),
    };
    let samples = SAMPLES.get_or_init(Default::default);
    let backend = MpvBackend::default();
    let mut options = video_options(false);
    options.output.hardware = HardwareDecode::Auto;
    options.output.super_resolution = mode;
    let clip = std::env::var_os("GILIGILI_PERF_VIDEO").unwrap();
    let (player, mut updates) = backend
        .start(Source::File(clip.into()), String::new(), options, "GiliGili test")
        .unwrap();
    player.resize(2560., 1440., 1.);
    let mut start = None;
    let mut frames = 0;
    let mut ready = false;
    let mut drops = (0, 0);
    let mut before = (0, 0);
    let mut elapsed = Duration::ZERO;
    next_matching(&mut updates, |update| {
        if let Some(status) = &update.status
            && (status.position >= 3. || start.is_some())
        {
            assert!(matches!(status.phase, Phase::Playing));
            assert_eq!(status.super_resolution.selected, mode, "超分已降档");
            assert_eq!(status.super_resolution.state, EnhancementState::Submitted);
            assert_eq!(status.super_resolution.pipeline, Some(pipeline));
            let video = status.info.as_ref().unwrap().video.as_ref().unwrap();
            assert_eq!(video.hardware_decoder, Some(HardwareDecoder::Hardware("videotoolbox".into())));
            assert_eq!(video.resolution, Some([1280, 720]));
            assert_eq!(video.codec.as_deref(), Some("h264"));
            assert!(video.source_fps.is_some_and(|fps| (fps - 30.).abs() < 0.1));
            drops = (
                status.stats.decoder_dropped_frames.unwrap(),
                status.stats.output_dropped_frames.unwrap(),
            );
            ready = true;
        }
        if !ready {
            return false;
        }
        if let Some(Frame::Shared(frame, _)) = &update.frame {
            assert_eq!(frame.size(), [2560, 1440]);
            if let Some(at) = start {
                frames += 1;
                elapsed = Instant::now().duration_since(at);
                if elapsed >= Duration::from_millis(5990) {
                    println!("probe-sample-end");
                    return true;
                }
            } else {
                before = drops;
                samples.lock().unwrap().times.clear();
                println!("probe-sample-start");
                start = Some(Instant::now());
            }
        }
        false
    });
    let mut sample = samples.lock().unwrap();
    assert!(sample.bytes > 0 && frames > 0 && sample.times.len().abs_diff(frames) <= 2);
    let times = &mut sample.times;
    assert!(!times.is_empty() && times.iter().all(|x| x.is_finite() && *x > 0.));
    times.sort_by(f64::total_cmp);
    let mid = (times[(times.len() - 1) / 2] + times[times.len() / 2]) / 2.;
    let p95 = times[(times.len() * 95).div_ceil(100) - 1];
    println!(
        "probe {}",
        serde_json::json!({
            "GPU ms":mid,"GPU P95 ms":p95,"Scratch MB":sample.bytes as f64/1e6,
            "Output FPS":frames as f64/elapsed.as_secs_f64(),
            "Decoder drops":drops.0-before.0,"Output drops":drops.1-before.1,
        })
    );
    drop(sample);
    drop(player);
    backend.wait_for_stopped_players();
}
