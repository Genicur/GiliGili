use std::{
    convert::Infallible,
    ffi::c_void,
    ptr::{self, NonNull},
    sync::Arc,
    time::{Duration, Instant},
};

use image::{RgbaImage, imageops};
use libmpv2::Mpv;
use libmpv2_sys as sys;
use media_core::playback::{DisplayTiming, FramePacer, Phase, Picture, Status, VideoCommand, fit_video};
use media_mpv::{Changes, Render, VideoOutput, diagnostics::Measurements, wake::Wake};

use super::{Frame, Surface};
use crate::overlay::Overlay;

const ALIGN: usize = 64;

#[derive(Default)]
struct Cadence {
    pacer: FramePacer,
    last: Option<Instant>,
}

impl Cadence {
    fn accept(&mut self, now: Instant, interval: Duration, forced: bool) -> bool {
        if self.last.is_none() {
            self.pacer.set_display(Some(DisplayTiming { interval, sample: now }));
        }
        let slot = self.pacer.deadline(now);
        if self.last.is_some_and(|last| slot <= last) {
            return forced;
        }
        self.last = Some(slot);
        true
    }
}

pub(super) struct Renderer<'a> {
    mpv: &'a Mpv,
    context: NonNull<sys::mpv_render_context>,
    surface: Arc<Surface>,
    overlay: Overlay,
    viewport: [u32; 2],
    limit: [u32; 2],
    picture: Picture,
    redraw: bool,
    cadence: Cadence,
    interval: Duration,
    audio_only: bool,
    buffer: Vec<u8>,
}

fn param(type_: sys::mpv_render_param_type, data: *mut c_void) -> sys::mpv_render_param {
    sys::mpv_render_param { type_, data }
}

fn end() -> sys::mpv_render_param {
    param(sys::mpv_render_param_type_MPV_RENDER_PARAM_INVALID, ptr::null_mut())
}

unsafe extern "C" fn notify(context: *mut c_void) {
    unsafe { &*context.cast::<Wake>() }.request_render();
}

fn check(code: i32) -> Result<(), String> {
    if code < 0 {
        return Err(format!("无法绘制视频（{}）", sys::mpv_error_str(code)));
    }
    Ok(())
}

fn orient([width, height]: [u32; 2], rotation: i64) -> [u32; 2] {
    if rotation.rem_euclid(180) == 90 {
        [height, width]
    } else {
        [width, height]
    }
}

fn viewport(size: [u32; 2], limit: [u32; 2]) -> [u32; 2] {
    let size = size.map(|axis| axis.max(1));
    if size[0] > limit[0] || size[1] > limit[1] {
        fit_video(size, limit)
    } else {
        size
    }
}

impl<'a> Renderer<'a> {
    pub(super) fn new(
        mpv: &'a Mpv,
        wake: Arc<Wake>,
        surface: Arc<Surface>,
        audio_only: bool,
    ) -> Result<Self, String> {
        let mut raw = ptr::null_mut();
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                c"sw".as_ptr().cast_mut().cast(),
            ),
            end(),
        ];
        check(unsafe {
            sys::mpv_render_context_create(&mut raw, mpv.ctx.as_ptr(), params.as_mut_ptr())
        })?;
        let context = NonNull::new(raw).ok_or("无法创建软件渲染器")?;
        let wake = surface.wake.get_or_init(|| wake);
        unsafe {
            sys::mpv_render_context_set_update_callback(context.as_ptr(), Some(notify), wake.context());
        }
        let (limit, fps) = crate::graphics::video_limits(surface.kitty);
        Ok(Self {
            mpv,
            context,
            surface,
            overlay: Overlay::default(),
            viewport: limit,
            limit,
            picture: Picture::default(),
            redraw: false,
            cadence: Cadence::default(),
            interval: Duration::from_nanos(1_000_000_000 / fps),
            audio_only,
            buffer: Vec::new(),
        })
    }

    fn update(&mut self) {
        let pending = self.surface.take();
        if let Some(size) = pending.size {
            let new = viewport(size, self.limit);
            self.redraw |= self.viewport != new;
            self.viewport = new;
        }
        if let Some(picture) = pending.picture {
            self.redraw |= self.picture != picture;
            self.picture = picture;
        }
        if let Some((id, timeline)) = pending.timeline {
            if self.overlay.set_timeline_for(id, &timeline).is_err() {
                let _ = self.overlay.set_timeline_for(id, "");
            }
            self.redraw = true;
        }
        if let Some((danmaku, subtitles)) = pending.layers {
            self.overlay.set_enabled(danmaku, subtitles);
            self.redraw = true;
        }
        if let Some(bottom) = pending.caption_bottom {
            self.redraw |= self.mpv.set_property("sub-pos", bottom).is_ok();
        }
        if let Some((layout, subjects)) = pending.layout {
            self.overlay.set_layout(layout, subjects);
            self.redraw = true;
        }
    }

    fn has_frame(&self) -> bool {
        let flags = unsafe { sys::mpv_render_context_update(self.context.as_ptr()) };
        flags & u64::from(sys::mpv_render_update_flag_MPV_RENDER_UPDATE_FRAME) != 0
    }

    fn skip(&self) -> Result<(), String> {
        let mut skip = 1_i32;
        let mut block = 0_i32;
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SKIP_RENDERING,
                ptr::from_mut(&mut skip).cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                ptr::from_mut(&mut block).cast(),
            ),
            end(),
        ];
        check(unsafe { sys::mpv_render_context_render(self.context.as_ptr(), params.as_mut_ptr()) })
    }

    fn frame(&mut self, display: Option<[u32; 2]>, rotation: i64) -> Result<Frame, String> {
        let angle = (rotation + i64::from(self.picture.rotation())).rem_euclid(360);
        let stage = self.viewport.map(|v| v as f32);
        let (w, h) = self
            .picture
            .fit
            .layout(stage, display.map(|size| orient(size, angle)), 1.);
        let size = orient([w.round() as u32, h.round() as u32], angle).map(|s| s.clamp(1, 2048));
        let oriented = orient(size, angle);
        let content = crate::overlay::VideoRect::fitted(self.viewport, oriented);
        self.overlay.set_picture(oriented, angle, self.picture.mirrored());
        let [width, height] = size.map(|v| v as usize);
        let mut stride = (width * 4).next_multiple_of(ALIGN);
        self.buffer.resize(stride * height + ALIGN - 1, 0);
        let offset = self.buffer.as_ptr().align_offset(ALIGN);
        let source = &mut self.buffer[offset..];
        let mut dimensions = size.map(|v| v as i32);
        let mut block = 0_i32;
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
                dimensions.as_mut_ptr().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
                c"rgb0".as_ptr().cast_mut().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE,
                ptr::from_mut(&mut stride).cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
                source.as_mut_ptr().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                ptr::from_mut(&mut block).cast(),
            ),
            end(),
        ];
        check(unsafe { sys::mpv_render_context_render(self.context.as_ptr(), params.as_mut_ptr()) })?;

        let [sw, sh] = orient(self.viewport, angle);
        let [cols, rows] = [sw as usize, sh as usize];
        let mut bytes = vec![0; cols * rows * 4];
        let src = (height.saturating_sub(rows) / 2) * stride + (width.saturating_sub(cols) / 2) * 4;
        let dst = ((rows.saturating_sub(height) / 2) * cols + cols.saturating_sub(width) / 2) * 4;
        let len = cols.min(width) * 4;
        for row in 0..height.min(rows) {
            let from = src + row * stride;
            let to = dst + row * cols * 4;
            bytes[to..to + len].copy_from_slice(&source[from..from + len]);
        }
        for alpha in bytes.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
        let image = RgbaImage::from_raw(sw, sh, bytes).ok_or("画面尺寸无效")?;
        let mut image = match angle {
            90 => imageops::rotate90(&image),
            180 => imageops::rotate180(&image),
            270 => imageops::rotate270(&image),
            _ => image,
        };
        if self.picture.mirrored() {
            imageops::flip_horizontal_in_place(&mut image);
        }
        Ok(Frame {
            width: image.width(),
            height: image.height(),
            content,
            rgba: image.into_raw(),
            caption: None,
            blocks: None,
        })
    }
}

impl VideoOutput for Renderer<'_> {
    type Frame = Frame;
    type Capture = Infallible;

    fn command(&mut self, command: VideoCommand, _: &Phase, _: &mut Measurements) -> Changes {
        match command {
            VideoCommand::Resize(size) => self.viewport = viewport(size, self.limit),
            VideoCommand::SetMirror(mirror) => self.picture.set_mirrored(mirror),
            _ => return Changes::default(),
        }
        Changes { redraw: true, ..Default::default() }
    }

    fn capture(&self, request: Infallible) {
        match request {}
    }

    fn reset(&mut self) {
        self.cadence = Cadence::default();
    }

    fn set_audio_only(&mut self, audio: bool, _: &Status) {
        self.audio_only = audio;
        self.redraw = !audio;
        if audio {
            self.buffer = Vec::new();
        }
    }

    fn redraw(&mut self) {
        self.redraw = true;
    }

    fn advance(&mut self) -> Result<bool, String> {
        let ready = self.has_frame();
        if ready {
            self.skip()?;
        }
        Ok(ready)
    }

    fn render(&mut self, pass: &mut Render<Frame>) -> Result<Option<Frame>, String> {
        if self.audio_only {
            return Ok(None);
        }
        self.update();
        if !pass.visible || !pass.can_render || (!pass.due && !self.redraw) {
            return Ok(None);
        }
        let changed = self.has_frame();
        let forced = self.redraw || pass.redraw;
        if !changed && !forced {
            return Ok(None);
        }
        if pass.ready && !pass.paused && changed && !self.cadence.accept(pass.now, self.interval, forced)
        {
            self.skip()?;
            return Ok(None);
        }
        self.redraw = false;
        let started = Instant::now();
        let mut frame = self.frame(pass.display_size, pass.rotation)?;
        pass.measurements.render_call(started.elapsed());
        let seconds = if pass.paused || !pass.ready {
            None
        } else {
            pass.status.danmaku_clock.position(pass.now).map(|(seconds, _)| seconds)
        }
        .or_else(|| self.mpv.get_property::<f64>("time-pos").ok())
        .unwrap_or(pass.status.position);
        let now = (seconds * 1000.) as u64;
        if self.surface.kitty {
            frame.caption = self.overlay.draw(&mut frame.rgba, frame.width, frame.height, now);
        } else {
            frame.blocks = self.overlay.blocks(now);
        }
        Ok(Some(frame))
    }

    fn can_fallback(&self) -> bool {
        false
    }

    fn fallback(&mut self) -> Result<(), String> {
        Err("软件渲染器不可用".into())
    }
}

impl Drop for Renderer<'_> {
    fn drop(&mut self) {
        unsafe {
            sys::mpv_render_context_set_update_callback(self.context.as_ptr(), None, ptr::null_mut());
            sys::mpv_render_context_free(self.context.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slight_clock_drift_never_halves_the_video_rate() {
        let start = Instant::now();
        let period = Duration::from_nanos(1_000_000_000 / 30);
        for rate in [29.97, 30., 30.01, 30.03, 50., 59.94, 60.] {
            let mut cadence = Cadence::default();
            let mut windows = [0; 150];
            let frames = (rate * 300.) as u32;
            for n in 0..frames {
                let offset = Duration::from_secs_f64(f64::from(n) / rate);
                if cadence.accept(start + offset, period, false) {
                    windows[(offset.as_secs() / 2) as usize] += 1;
                }
            }
            for count in windows {
                assert!(
                    (58..=61).contains(&count),
                    "{rate} fps produced {count} frames in two seconds"
                );
            }
        }
    }
}
