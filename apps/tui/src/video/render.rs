use std::{
    convert::Infallible,
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use libmpv2::Mpv;
use libmpv2_sys as sys;
use media_core::playback::{DisplayTiming, FramePacer, Phase, Picture, Status, VideoCommand, fit_video};
use media_mpv::{Changes, Render, VideoOutput, diagnostics::Measurements, wake::Wake};

use super::{Frame, FramePixels, PixelPool, Surface};
use crate::overlay::Overlay;

static ACTIVE_RENDERERS: AtomicUsize = AtomicUsize::new(0);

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
    pool: Arc<PixelPool>,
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

fn zero_margins_rgb24(dst: &mut [u8], width: usize, height: usize, cols: usize, rows: usize) -> usize {
    let dst_stride = cols * 3;
    let dst_y0 = (rows - height) / 2;
    let dst_x0 = (cols - width) / 2;
    let left_bytes = dst_x0 * 3;
    let right_start = left_bytes + width * 3;

    if dst_y0 > 0 {
        dst[..dst_y0 * dst_stride].fill(0);
    }
    if dst_y0 + height < rows {
        dst[(dst_y0 + height) * dst_stride..].fill(0);
    }
    if left_bytes > 0 || right_start < dst_stride {
        for row in 0..height {
            let row_start = (dst_y0 + row) * dst_stride;
            if left_bytes > 0 {
                dst[row_start..row_start + left_bytes].fill(0);
            }
            if right_start < dst_stride {
                dst[row_start + right_start..row_start + dst_stride].fill(0);
            }
        }
    }
    dst_y0 * dst_stride + left_bytes
}

fn copy_fitted_rgb24(src: &[u8], width: usize, height: usize, dst: &mut [u8], cols: usize, rows: usize) {
    let src_stride = width * 3;
    let dst_stride = cols * 3;
    let src_y0 = height.saturating_sub(rows) / 2;
    let src_x0 = width.saturating_sub(cols) / 2;
    let dst_y0 = rows.saturating_sub(height) / 2;
    let dst_x0 = cols.saturating_sub(width) / 2;
    let copy_rows = height.min(rows);
    let copy_cols = width.min(cols);
    let copy_bytes = copy_cols * 3;
    let left_bytes = dst_x0 * 3;
    let right_start = left_bytes + copy_bytes;

    if dst_y0 > 0 {
        dst[..dst_y0 * dst_stride].fill(0);
    }
    if dst_y0 + copy_rows < rows {
        dst[(dst_y0 + copy_rows) * dst_stride..].fill(0);
    }
    for row in 0..copy_rows {
        let from = (src_y0 + row) * src_stride + src_x0 * 3;
        let row_start = (dst_y0 + row) * dst_stride;
        if left_bytes > 0 {
            dst[row_start..row_start + left_bytes].fill(0);
        }
        dst[row_start + left_bytes..row_start + right_start]
            .copy_from_slice(&src[from..from + copy_bytes]);
        if right_start < dst_stride {
            dst[row_start + right_start..row_start + dst_stride].fill(0);
        }
    }
}

fn rotate_rgb24(
    mut rgb: FramePixels,
    w: usize,
    h: usize,
    angle: i64,
    pool: &Arc<PixelPool>,
) -> (FramePixels, u32, u32) {
    match angle {
        90 => {
            let mut out = pool.acquire(w * h * 3);
            let out_w = h;
            let src = &rgb[..];
            let dst = &mut out[..];
            for y in 0..h {
                let dst_x = h - 1 - y;
                let s_row = &src[y * w * 3..(y + 1) * w * 3];
                for x in 0..w {
                    let s = x * 3;
                    let d = (x * out_w + dst_x) * 3;
                    dst[d] = s_row[s];
                    dst[d + 1] = s_row[s + 1];
                    dst[d + 2] = s_row[s + 2];
                }
            }
            (out, h as u32, w as u32)
        }
        180 => {
            rgb.as_chunks_mut::<3>().0.reverse();
            (rgb, w as u32, h as u32)
        }
        270 => {
            let mut out = pool.acquire(w * h * 3);
            let out_w = h;
            let src = &rgb[..];
            let dst = &mut out[..];
            for y in 0..h {
                let dst_x = y;
                let s_row = &src[y * w * 3..(y + 1) * w * 3];
                for x in 0..w {
                    let s = x * 3;
                    let d = ((w - 1 - x) * out_w + dst_x) * 3;
                    dst[d] = s_row[s];
                    dst[d + 1] = s_row[s + 1];
                    dst[d + 2] = s_row[s + 2];
                }
            }
            (out, h as u32, w as u32)
        }
        _ => (rgb, w as u32, h as u32),
    }
}

fn mirror_rgb24(rgb: &mut [u8], w: usize) {
    for row in rgb.chunks_exact_mut(w * 3) {
        row.as_chunks_mut::<3>().0.reverse();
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
        ACTIVE_RENDERERS.fetch_add(1, Ordering::AcqRel);
        Ok(Self {
            mpv,
            context,
            surface,
            overlay: Overlay::default(),
            pool: PixelPool::new(),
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

    fn update(&mut self, playing: bool) {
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
            let prev_style = self.overlay.timeline_style();
            let changed = match self.overlay.set_timeline_for(id, &timeline) {
                Ok(changed) => changed,
                Err(_) => self.overlay.set_timeline_for(id, "").unwrap_or(false),
            };
            if changed && (!playing || self.overlay.timeline_style() != prev_style) {
                self.redraw = true;
            }
        }
        if let Some((danmaku, subtitles)) = pending.layers {
            self.redraw |= self.overlay.set_enabled(danmaku, subtitles);
        }
        if let Some(bottom) = pending.caption_bottom {
            self.redraw |= self.mpv.set_property("sub-pos", bottom).is_ok();
        }
        if let Some((layout, subjects)) = pending.layout {
            self.redraw |= self.overlay.set_layout(layout, subjects);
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

    fn render_sw_rgb24(
        context: NonNull<sys::mpv_render_context>,
        size: [u32; 2],
        mut stride: usize,
        target: &mut [u8],
    ) -> Result<(), String> {
        let [w, h] = [size[0] as usize, size[1] as usize];
        let row_bytes = w * 3;
        let required = if h == 0 {
            0
        } else {
            (h - 1).saturating_mul(stride).saturating_add(row_bytes)
        };
        if stride < row_bytes || !stride.is_multiple_of(3) || target.len() < required {
            return Err("无法绘制视频（无效的缓冲区步长）".into());
        }
        let mut dimensions = size.map(|v| v as i32);
        let mut block = 0_i32;
        let mut params = [
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
                dimensions.as_mut_ptr().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
                c"rgb24".as_ptr().cast_mut().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE,
                ptr::from_mut(&mut stride).cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
                target.as_mut_ptr().cast(),
            ),
            param(
                sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                ptr::from_mut(&mut block).cast(),
            ),
            end(),
        ];
        check(unsafe { sys::mpv_render_context_render(context.as_ptr(), params.as_mut_ptr()) })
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
        let [sw, sh] = orient(self.viewport, angle);
        let [cols, rows] = [sw as usize, sh as usize];

        let rgb = if angle == 0 && !self.picture.mirrored() && width <= cols && height <= rows {
            if !self.buffer.is_empty() {
                self.buffer = Vec::new();
            }
            let mut fitted = self.pool.acquire(cols * rows * 3);
            let offset = zero_margins_rgb24(&mut fitted, width, height, cols, rows);
            Self::render_sw_rgb24(self.context, size, cols * 3, &mut fitted[offset..])?;
            fitted
        } else {
            let needed = width * height * 3;
            if self.buffer.len() != needed {
                self.buffer.resize(needed, 0);
            }
            Self::render_sw_rgb24(self.context, size, width * 3, &mut self.buffer)?;
            let mut fitted = self.pool.acquire(cols * rows * 3);
            copy_fitted_rgb24(&self.buffer, width, height, &mut fitted, cols, rows);
            fitted
        };

        let (mut rgb, out_w, out_h) = if angle == 0 {
            (rgb, sw, sh)
        } else {
            rotate_rgb24(rgb, cols, rows, angle, &self.pool)
        };
        if self.picture.mirrored() {
            mirror_rgb24(&mut rgb, out_w as usize);
        }
        Ok(Frame {
            width: out_w,
            height: out_h,
            content,
            rgb,
            caption: None,
            blocks: None,
        })
    }

    fn release_buffers(&mut self) {
        self.buffer = Vec::new();
        self.pool.clear();
        self.overlay.release_stage();
        super::trim_heap();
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
        self.overlay.reset_live_clock();
    }

    fn set_video_decoded(&mut self, decoded: bool, _: &Status) {
        if !decoded {
            self.release_buffers();
        }
    }

    fn set_audio_only(&mut self, audio: bool, _: &Status) {
        self.audio_only = audio;
        self.redraw = !audio;
        if audio {
            self.release_buffers();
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
        self.update(pass.ready && !pass.paused);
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
            frame.caption = self.overlay.draw(&mut frame.rgb, frame.width, frame.height, now);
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
        if ACTIVE_RENDERERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            crate::overlay::clear_font_caches();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{RgbImage, imageops};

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

    #[test]
    fn rgb24_rotate_mirror_and_letterbox_match_imageops() {
        let pool = PixelPool::new();
        let (w, h) = (5usize, 3usize);
        let mut raw = Vec::with_capacity(w * h * 3);
        for i in 0..(w * h) {
            raw.extend_from_slice(&[(i * 11) as u8, (i * 23 + 5) as u8, (i * 37 + 9) as u8]);
        }
        let Some(ref_img) = RgbImage::from_raw(w as u32, h as u32, raw.clone()) else {
            return;
        };
        for angle in [0_i64, 90, 180, 270] {
            let mut buf = pool.acquire(raw.len());
            buf.copy_from_slice(&raw);
            let (mut rotated, ow, oh) = rotate_rgb24(buf, w, h, angle, &pool);
            let mut expected = match angle {
                90 => imageops::rotate90(&ref_img),
                180 => imageops::rotate180(&ref_img),
                270 => imageops::rotate270(&ref_img),
                _ => ref_img.clone(),
            };
            assert_eq!((ow, oh), (expected.width(), expected.height()));
            assert_eq!(&rotated[..], expected.as_raw().as_slice());

            mirror_rgb24(&mut rotated, ow as usize);
            imageops::flip_horizontal_in_place(&mut expected);
            assert_eq!(&rotated[..], expected.as_raw().as_slice());
        }

        let mut dst = vec![0xAA_u8; 7 * 5 * 3];
        copy_fitted_rgb24(&raw, w, h, &mut dst, 7, 5);
        for y in 0..5usize {
            for x in 0..7usize {
                let off = (y * 7 + x) * 3;
                if (1..6).contains(&x) && (1..4).contains(&y) {
                    let s = ((y - 1) * w + (x - 1)) * 3;
                    assert_eq!(&dst[off..off + 3], &raw[s..s + 3]);
                } else {
                    assert_eq!(&dst[off..off + 3], &[0, 0, 0]);
                }
            }
        }
    }

    #[test]
    fn zero_margins_rgb24_clears_only_outer_bands_and_returns_exact_subrect_offset() {
        for (w, h, cols, rows) in [(5, 3, 5, 3), (5, 3, 9, 3), (5, 3, 5, 7), (5, 3, 8, 6)] {
            let mut src = Vec::with_capacity(w * h * 3);
            for i in 0..(w * h) {
                src.extend_from_slice(&[(i * 7 + 1) as u8, (i * 13 + 3) as u8, (i * 29 + 5) as u8]);
            }
            let mut expected = vec![0xCC_u8; cols * rows * 3];
            copy_fitted_rgb24(&src, w, h, &mut expected, cols, rows);

            let mut direct = vec![0xAA_u8; cols * rows * 3];
            let offset = zero_margins_rgb24(&mut direct, w, h, cols, rows);
            let dy = (rows - h) / 2;
            let dx = (cols - w) / 2;
            assert_eq!(offset, (dy * cols + dx) * 3);
            for row in 0..h {
                let d0 = offset + row * cols * 3;
                let s0 = row * w * 3;
                assert!(direct[d0..d0 + w * 3].iter().all(|&b| b == 0xAA));
                direct[d0..d0 + w * 3].copy_from_slice(&src[s0..s0 + w * 3]);
            }
            assert_eq!(direct, expected, "mismatch for {w}x{h} in {cols}x{rows}");
        }
    }
}
