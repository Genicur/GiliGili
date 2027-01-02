use super::*;
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JLongArray, JObject, JString},
    sys::{jlong, jstring},
};
use std::{ffi::c_void, path::Path};

pub(super) struct Target {
    vm: JavaVM,
    surface: Option<GlobalRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Runtime {
    pub audio_only: bool,
    pub gpu_vo: bool,
    pub hardware: DecodeMode,
}

impl Runtime {
    fn from_request(request: &Request, has_surface: bool) -> Self {
        let audio_only = request.audio_only || !has_surface;
        let prefers_gpu = !audio_only
            && MobileEnhancementProfile::prefers_gpu_output(
                request.super_resolution.into(),
                request.source_height,
                request.source_fps,
                request.hdr_content,
            );
        let gpu_vo = !audio_only
            && (matches!(
                request.hardware,
                DecodeMode::Software | DecodeMode::Compatible
            ) || prefers_gpu);
        Self {
            audio_only,
            gpu_vo,
            hardware: request.hardware,
        }
    }

    fn video_options(self) -> Option<(&'static str, &'static str)> {
        if self.audio_only {
            return None;
        }
        Some(if self.gpu_vo {
            let hwdec = if self.hardware == DecodeMode::Software {
                "no"
            } else {
                "mediacodec-copy"
            };
            ("gpu-next,gpu", hwdec)
        } else {
            ("mediacodec_embed", "mediacodec")
        })
    }
}

fn validate_state(
    runtime: &Runtime,
    current_vo: Option<&str>,
    hwdec: Option<&str>,
) -> Result<(), String> {
    if runtime.audio_only {
        return Ok(());
    }
    let hwdec = hwdec.unwrap_or("");
    if runtime.gpu_vo {
        if !matches!(current_vo, Some("gpu-next" | "gpu")) {
            return Err("gpu video output unavailable".into());
        }
        if runtime.hardware == DecodeMode::Software {
            if !matches!(hwdec, "" | "no") {
                return Err("software decoder unavailable".into());
            }
        } else if !matches!(hwdec, "mediacodec-copy" | "mediacodec" | "no" | "") {
            return Err("native decoder unavailable".into());
        }
        return Ok(());
    }
    if current_vo != Some("mediacodec_embed") || hwdec != "mediacodec" {
        return Err("native decoder unavailable".into());
    }
    Ok(())
}

pub(super) fn validate(mpv: &Mpv, runtime: &Runtime) -> Result<(), String> {
    let vo = mpv.get_property::<String>("current-vo").ok();
    let hwdec = mpv.get_property::<String>("hwdec-current").ok();
    validate_state(runtime, vo.as_deref(), hwdec.as_deref())
}

pub(super) fn platform() -> MobilePlatform {
    MobilePlatform::AndroidGles
}

pub(super) fn gpu_enabled(runtime: &Runtime) -> bool {
    runtime.gpu_vo
}

pub(super) fn default_decode(runtime: &Runtime) -> MobileDecodePath {
    match runtime.hardware {
        DecodeMode::Software => MobileDecodePath::Software,
        DecodeMode::Compatible => MobileDecodePath::CopyBack,
        DecodeMode::Auto if runtime.gpu_vo => MobileDecodePath::CopyBack,
        DecodeMode::Auto => MobileDecodePath::ZeroCopy,
    }
}

#[cfg(target_os = "android")]
pub(super) fn log_info(message: &str) {
    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(
            prio: std::ffi::c_int,
            tag: *const std::ffi::c_char,
            text: *const std::ffi::c_char,
        ) -> std::ffi::c_int;
    }
    let sanitized = message.replace('\0', " ");
    if let Ok(text) = std::ffi::CString::new(sanitized) {
        unsafe {
            __android_log_write(4, c"gili-mpv".as_ptr(), text.as_ptr());
        }
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn log_info(_: &str) {}

pub(super) fn resize(mpv: &Mpv, runtime: &Runtime, width: u32, height: u32) {
    if runtime.gpu_vo && width > 0 && height > 0 {
        let value = format!("{width}x{height}");
        let _ = mpv.set_property("android-surface-size", value.as_str());
    }
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
#[derive(PartialEq, Eq)]
pub(super) struct ReuseKey {
    buffer: Buffer,
    agent: String,
    ca: Option<String>,
    resume: bool,
}

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
impl ReuseKey {
    pub(super) fn new(request: &Request) -> Option<Self> {
        if request.live
            || request.root.is_some()
            || request.audio_only
            || request.hardware != DecodeMode::Auto
            || request.super_resolution != ShaderPreset::Off
            || request.audio.is_none()
        {
            return None;
        }
        Some(Self {
            buffer: request.output().0.buffer,
            agent: request.agent.clone(),
            ca: request.ca.clone(),
            resume: request.position > 0,
        })
    }
}

#[cfg(target_os = "android")]
pub(super) fn detach(mpv: &Mpv) -> bool {
    if !media_mpv::read_flag(mpv, "vo-configured").unwrap_or(false)
        || mpv.command("stop", &[]).is_err()
    {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        if let Some(Ok(Event::VideoReconfig | Event::EndFile(_))) = mpv.wait_event(0.02)
            && media_mpv::read_flag(mpv, "idle-active").is_ok_and(|idle| idle)
            && media_mpv::read_flag(mpv, "vo-configured").is_ok_and(|active| !active)
        {
            return mpv.set_property("options/wid", -1i64).is_ok()
                && mpv.set_property("options/referrer", "").is_ok();
        }
    }
    false
}

impl Target {
    #[cfg(target_os = "android")]
    pub(super) fn attach(&self, mpv: &Mpv) -> bool {
        while mpv.wait_event(0.).is_some() {}
        self.surface.as_ref().is_some_and(|surface| {
            mpv.set_property("options/wid", surface.as_obj().as_raw() as i64)
                .is_ok()
        })
    }

    pub(super) fn runtime(&self, request: &Request) -> Runtime {
        Runtime::from_request(request, self.surface.is_some())
    }

    pub(super) fn initialize(&self) -> Result<(), String> {
        let vm = &self.vm;
        vm.attach_current_thread_permanently()
            .map_err(|e| e.to_string())?;
        unsafe {
            libmpv2_sys::load_checked(Path::new("libmpv.so"), |lib| {
                let set_vm = lib
                    .get::<unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32>(
                        c"av_jni_set_java_vm".to_bytes_with_nul(),
                    )
                    .map_err(std::io::Error::other)?;
                if set_vm(vm.get_java_vm_pointer().cast(), std::ptr::null_mut()) < 0 {
                    return Err(std::io::Error::other("JNI initialization"));
                }
                Ok(())
            })
        }
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn configure(
        &self,
        init: &libmpv2::MpvInitializer,
        request: &Request,
    ) -> libmpv2::Result<()> {
        init.set_option("ao", "audiotrack")?;
        if !request.live && request.root.is_none() && request.audio.is_some() {
            let options = if request.position > 0 {
                "http_proxy=,multiple_requests=1,initial_request_size=131072,short_seek_size=131072"
            } else {
                "http_proxy=,multiple_requests=1,short_seek_size=131072"
            };
            init.set_option("stream-lavf-o", options)?;
        }
        if let Some(ca) = &request.ca {
            init.set_option("tls-ca-file", ca.as_str())?;
        }
        let runtime = self.runtime(request);
        if let (Some((vo, hwdec)), Some(surface)) = (runtime.video_options(), &self.surface) {
            init.set_option("wid", surface.as_obj().as_raw() as i64)?;
            init.set_option("vo", vo)?;
            if runtime.gpu_vo {
                init.set_option("gpu-context", "android")?;
                for (name, value) in [
                    ("scale", "spline36"),
                    ("dscale", "hermite"),
                    ("cscale", "spline36"),
                    ("dither", "no"),
                    ("correct-downscaling", "yes"),
                    ("linear-downscaling", "no"),
                    ("sigmoid-upscaling", "no"),
                    ("hdr-compute-peak", "no"),
                ] {
                    set_optional(init, name, value)?;
                }
                configure_shader_cache(init, request.shader_dir.as_deref())?;
                if let Some([w, h]) = request.surface_size
                    && w > 0
                    && h > 0
                {
                    let size = format!("{w}x{h}");
                    set_optional(init, "android-surface-size", size.as_str())?;
                }
                init.set_option("hwdec", hwdec)?;
                if hwdec != "no" {
                    init.set_option("hwdec-codecs", "all")?;
                }
                if request.hdr.enabled() {
                    set_optional(init, "target-colorspace-hint", "yes")?;
                }
            } else {
                #[cfg(target_os = "android")]
                {
                    unsafe extern "C" {
                        fn android_get_device_api_level() -> i32;
                    }
                    if unsafe { android_get_device_api_level() } < 31 {
                        init.set_option("vd-lavc-o", "ndk_codec=1")?;
                    }
                }
                init.set_option("hwdec", hwdec)?;
                init.set_option("hwdec-codecs", "all")?;
            }
        } else {
            init.set_option("vid", "no")?;
        }
        Ok(())
    }
}

#[cfg(target_os = "android")]
fn install_panic_log() {
    use std::sync::OnceLock;
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        #[link(name = "log")]
        unsafe extern "C" {
            fn __android_log_write(
                prio: std::ffi::c_int,
                tag: *const std::ffi::c_char,
                text: *const std::ffi::c_char,
            ) -> std::ffi::c_int;
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info
                .location()
                .map_or_else(String::new, ToString::to_string);
            let mode = if cfg!(panic = "abort") {
                "abort"
            } else {
                "unwind"
            };
            let text = std::ffi::CString::new(
                format!("gili-mpv panic mode={mode} at={location}").replace('\0', " "),
            )
            .unwrap_or_default();
            unsafe {
                __android_log_write(6, c"gili-mpv".as_ptr(), text.as_ptr());
            }
            previous(info);
        }));
    });
}

#[cfg(not(target_os = "android"))]
fn install_panic_log() {}

fn clear_jni_exception(env: &JNIEnv) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_giligili_MpvPlayer_open(
    mut env: JNIEnv,
    _: JClass,
    surface: JObject,
    data: JString,
) -> jlong {
    install_panic_log();
    let Ok(vm) = env.get_java_vm() else {
        clear_jni_exception(&env);
        return 0;
    };
    let Ok(data) = env.get_string(&data) else {
        clear_jni_exception(&env);
        return 0;
    };
    let Ok(request) = serde_json::from_str::<Request>(&String::from(data)) else {
        return 0;
    };
    let surface = if surface.is_null() {
        None
    } else {
        match env.new_global_ref(surface) {
            Ok(global) => Some(global),
            Err(_) => {
                clear_jni_exception(&env);
                None
            }
        }
    };
    if request.audio_only != surface.is_none() {
        return 0;
    }
    open(Target { vm, surface }, request)
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_giligili_MpvPlayer_audioLevel(
    _: JNIEnv,
    _: JClass,
    id: jlong,
    enabled: jni::sys::jboolean,
) -> f32 {
    audio_level(id, enabled != 0).unwrap_or(-1.)
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_giligili_MpvPlayer_control(
    _: JNIEnv,
    _: JClass,
    id: jlong,
    op: i32,
    value: jlong,
) {
    control(id, op, value)
}

#[derive(Default)]
pub(super) struct MetadataCache {
    revision: Option<u64>,
    info: Option<Arc<media_core::playback::PlaybackInfo>>,
    enhancement: Enhancement,
}

impl MetadataCache {
    pub(super) fn update(&mut self, status: &Status) -> bool {
        if self.revision == Some(status.seek_revision)
            && self.info == status.info
            && self.enhancement == status.super_resolution
        {
            return false;
        }
        self.revision = Some(status.seek_revision);
        self.info.clone_from(&status.info);
        self.enhancement = status.super_resolution;
        true
    }
}

fn hot_state(snapshot: &Snapshot<'_>) -> [jlong; 12] {
    let phase = match snapshot.phase {
        "playing" => 1,
        "paused" => 2,
        "ended" => 3,
        "failed" => 4,
        _ => 5,
    };
    let [width, height] = snapshot
        .size
        .map(|size| size.map(jlong::from))
        .unwrap_or([-1, -1]);
    let optional = |value: Option<u64>| value.map_or(-1, |n| n as jlong);
    [
        phase,
        snapshot.position as jlong,
        snapshot.duration as jlong,
        optional(snapshot.buffer_ms),
        optional(snapshot.buffer_end),
        snapshot.revision as jlong,
        width,
        height,
        snapshot.dropped_frames as jlong,
        jlong::from(snapshot.frame) | (jlong::from(snapshot.seekable) << 1),
        optional(snapshot.video_bitrate),
        optional(snapshot.audio_bitrate),
    ]
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_giligili_MpvPlayer_poll(
    env: JNIEnv,
    _: JClass,
    id: jlong,
    state: JLongArray,
) -> jstring {
    let Some(update) = poll(id) else {
        return std::ptr::null_mut();
    };
    let snapshot = snapshot(&update.status, update.frame);
    if env
        .set_long_array_region(&state, 0, &hot_state(&snapshot))
        .is_err()
    {
        clear_jni_exception(&env);
        return std::ptr::null_mut();
    }
    if !update.metadata_changed {
        return std::ptr::null_mut();
    }
    let Ok(data) = serde_json::to_string(&snapshot.metadata) else {
        return std::ptr::null_mut();
    };
    match env.new_string(data) {
        Ok(value) => value.into_raw(),
        Err(_) => {
            clear_jni_exception(&env);
            std::ptr::null_mut()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hot_poll_keeps_dynamic_values_out_of_metadata() {
        let mut cache = MetadataCache::default();
        let mut status = Status::default();
        assert!(cache.update(&status));
        assert_eq!(
            hot_state(&snapshot(&status, false)),
            [5, 0, 0, -1, -1, 0, -1, -1, 0, 0, -1, -1]
        );
        status.position = 2.25;
        status.duration = 7.;
        status.display_size = Some([640, 360]);
        status.phase = Phase::Playing;
        status.seekable = true;
        status.stats.buffer_seconds = Some(0.5);
        status.stats.buffer_end_seconds = Some(2.75);
        status.stats.video_bitrate = Some(4000);
        status.stats.audio_bitrate = Some(512);
        status.stats.decoder_dropped_frames = Some(1);
        status.stats.output_dropped_frames = Some(2);
        assert!(!cache.update(&status));
        assert_eq!(
            hot_state(&snapshot(&status, true)),
            [1, 2250, 7000, 500, 2750, 0, 640, 360, 3, 3, 4000, 512]
        );
        status.seek_revision = 1;
        assert!(cache.update(&status));
        assert_eq!(hot_state(&snapshot(&status, false))[5], 1);
        status.info = Some(Arc::default());
        assert!(cache.update(&status));
        status.info = Some(Arc::default());
        assert!(!cache.update(&status));
        status.info = None;
        assert!(cache.update(&status));
    }

    #[test]
    fn metadata_tracks_hdr_and_codec_changes_at_the_same_revision() -> Result<(), serde_json::Error>
    {
        let mut cache = MetadataCache::default();
        let mut status = Status {
            info: Some(Arc::new(media_core::playback::PlaybackInfo {
                video: Some(media_core::playback::VideoStreamInfo {
                    codec: Some("hevc".into()),
                    source_fps: Some(24.0),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert!(cache.update(&status));
        if let Some(info) = status.info.as_mut()
            && let Some(video) = Arc::make_mut(info).video.as_mut()
        {
            video.color.dynamic_range = Some(DynamicRange::Hdr10);
        }
        assert!(cache.update(&status));
        let value = snapshot(&status, true);
        let metadata = serde_json::to_value(&value.metadata)?;
        assert_eq!(metadata["range"], "pq");
        assert_eq!(metadata["videoCodec"], "hevc");
        assert_eq!(metadata["sourceFps"], 24.);
        assert!(metadata.get("position").is_none());
        let full = serde_json::to_value(value)?;
        assert_eq!(full.as_object().map(serde_json::Map::len), Some(22));
        assert_eq!(full["range"], "pq");
        assert_eq!(full["frame"], true);
        Ok(())
    }

    #[test]
    fn android_validation_matches_zero_copy_gpu_and_software_modes() {
        let zero_copy = Runtime {
            audio_only: false,
            gpu_vo: false,
            hardware: DecodeMode::Auto,
        };
        assert!(validate_state(&zero_copy, Some("mediacodec_embed"), Some("mediacodec")).is_ok());
        assert!(validate_state(&zero_copy, Some("gpu-next"), Some("mediacodec")).is_err());
        assert!(validate_state(&zero_copy, Some("mediacodec_embed"), Some("no")).is_err());

        let software = Runtime {
            audio_only: false,
            gpu_vo: true,
            hardware: DecodeMode::Software,
        };
        assert!(validate_state(&software, Some("gpu-next"), Some("no")).is_ok());
        assert!(validate_state(&software, Some("gpu"), Some("")).is_ok());
        assert!(validate_state(&software, Some("gpu-next"), Some("mediacodec")).is_err());
        assert!(validate_state(&software, Some("mediacodec_embed"), Some("no")).is_err());

        let hw_sr = Runtime {
            audio_only: false,
            gpu_vo: true,
            hardware: DecodeMode::Auto,
        };
        assert!(validate_state(&hw_sr, Some("gpu-next"), Some("mediacodec-copy")).is_ok());
        assert!(validate_state(&hw_sr, Some("gpu"), Some("mediacodec")).is_ok());
        assert!(validate_state(&hw_sr, Some("gpu-next"), Some("no")).is_ok());
        assert!(validate_state(&hw_sr, Some("mediacodec_embed"), Some("mediacodec")).is_err());

        let audio = Runtime {
            audio_only: true,
            gpu_vo: false,
            hardware: DecodeMode::Auto,
        };
        assert!(validate_state(&audio, None, None).is_ok());

        assert!(!MobileEnhancementProfile::prefers_gpu_output(
            SuperResolution::ArtCnnC4F16,
            Some(2160),
            Some(30.),
            false
        ));
        assert!(!MobileEnhancementProfile::prefers_gpu_output(
            SuperResolution::ArtCnnC4F16,
            Some(1080),
            Some(30.),
            true
        ));
        assert!(MobileEnhancementProfile::prefers_gpu_output(
            SuperResolution::ArtCnnC4F16,
            Some(1080),
            Some(60.),
            false
        ));
    }

    fn request(
        hardware: &str,
        super_resolution: &str,
        audio_only: bool,
    ) -> Result<Request, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "primary": "https://example.invalid/video",
            "audioOnly": audio_only,
            "live": false,
            "agent": "GiliGili",
            "referer": "",
            "position": 0,
            "paused": true,
            "rate": 100,
            "volume": 60,
            "hardware": hardware,
            "superResolution": super_resolution,
        }))
    }

    #[test]
    fn compatible_decode_uses_gpu_copyback_for_video_and_skips_gpu_for_audio_only()
    -> Result<(), serde_json::Error> {
        let plain = Runtime::from_request(&request("compatible", "off", false)?, true);
        assert!(!plain.audio_only);
        assert!(plain.gpu_vo);
        assert!(gpu_enabled(&plain));
        assert_eq!(plain.hardware, DecodeMode::Compatible);
        assert_eq!(
            plain.video_options(),
            Some(("gpu-next,gpu", "mediacodec-copy"))
        );
        assert_eq!(default_decode(&plain), MobileDecodePath::CopyBack);
        assert!(validate_state(&plain, Some("gpu-next"), Some("mediacodec-copy")).is_ok());
        assert!(validate_state(&plain, Some("gpu"), Some("no")).is_ok());
        assert!(validate_state(&plain, Some("gpu-next"), Some("vaapi")).is_err());
        assert!(validate_state(&plain, Some("mediacodec_embed"), Some("mediacodec")).is_err());

        let auto_copy = Runtime::from_request(&request("auto_copy", "off", false)?, true);
        assert_eq!(auto_copy, plain);

        let mut sr_4k_req = request("compatible", "art_cnn_c4f16", false)?;
        sr_4k_req.source_height = Some(2160);
        let sr_4k = Runtime::from_request(&sr_4k_req, true);
        assert!(sr_4k.gpu_vo);
        assert_eq!(
            sr_4k.video_options(),
            Some(("gpu-next,gpu", "mediacodec-copy"))
        );
        assert_eq!(default_decode(&sr_4k), MobileDecodePath::CopyBack);

        let mut sr_1080_req = request("compatible", "art_cnn_c4f16", false)?;
        sr_1080_req.source_height = Some(1080);
        sr_1080_req.source_fps = Some(30.);
        let sr_1080 = Runtime::from_request(&sr_1080_req, true);
        assert!(sr_1080.gpu_vo);
        assert_eq!(
            sr_1080.video_options(),
            Some(("gpu-next,gpu", "mediacodec-copy"))
        );
        assert_eq!(default_decode(&sr_1080), MobileDecodePath::CopyBack);

        let mut sr_hdr_req = request("compatible", "art_cnn_c4f16", false)?;
        sr_hdr_req.source_height = Some(1080);
        sr_hdr_req.hdr_content = true;
        let sr_hdr = Runtime::from_request(&sr_hdr_req, true);
        assert!(sr_hdr.gpu_vo);
        assert_eq!(
            sr_hdr.video_options(),
            Some(("gpu-next,gpu", "mediacodec-copy"))
        );
        assert_eq!(default_decode(&sr_hdr), MobileDecodePath::CopyBack);

        let audio = Runtime::from_request(&request("compatible", "art_cnn_c4f16", true)?, false);
        assert!(audio.audio_only);
        assert!(!audio.gpu_vo);
        assert!(!gpu_enabled(&audio));
        assert_eq!(audio.video_options(), None);
        assert_eq!(default_decode(&audio), MobileDecodePath::CopyBack);
        assert!(validate_state(&audio, None, None).is_ok());

        let audio_with_surface = Runtime::from_request(&request("compatible", "off", true)?, true);
        assert!(audio_with_surface.audio_only);
        assert!(!audio_with_surface.gpu_vo);
        assert!(!gpu_enabled(&audio_with_surface));
        assert_eq!(audio_with_surface.video_options(), None);

        let no_surface = Runtime::from_request(&request("compatible", "off", false)?, false);
        assert!(no_surface.audio_only);
        assert!(!no_surface.gpu_vo);
        assert_eq!(no_surface.video_options(), None);

        let auto_plain = Runtime::from_request(&request("auto", "off", false)?, true);
        assert!(!auto_plain.gpu_vo);
        assert_eq!(
            auto_plain.video_options(),
            Some(("mediacodec_embed", "mediacodec"))
        );
        assert_eq!(default_decode(&auto_plain), MobileDecodePath::ZeroCopy);

        let auto_sr = Runtime::from_request(&request("auto", "anime4k_s", false)?, true);
        assert!(auto_sr.gpu_vo);
        assert_eq!(
            auto_sr.video_options(),
            Some(("gpu-next,gpu", "mediacodec-copy"))
        );
        assert_eq!(default_decode(&auto_sr), MobileDecodePath::CopyBack);

        let software = Runtime::from_request(&request("software", "off", false)?, true);
        assert!(software.gpu_vo);
        assert_eq!(software.video_options(), Some(("gpu-next,gpu", "no")));
        assert_eq!(default_decode(&software), MobileDecodePath::Software);
        Ok(())
    }
}
