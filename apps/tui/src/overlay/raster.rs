use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

use cosmic_text::{
    Attrs, Buffer, CacheKey, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
};
use tiny_skia::Pixmap;

const SWASH_MAX_ENTRIES: usize = 4096;
const SWASH_KEEP_ENTRIES: usize = 3072;
const SCRATCH_SHRINK_THRESHOLD: usize = 128 * 1024;
const OWN_BORDER_RGB: [u8; 3] = [0x49, 0xd6, 0x87];

pub(super) struct RasterImage {
    pub pixmap: Pixmap,
    pub spans: Box<[(u16, u16)]>,
}

pub(super) struct Fonts {
    system: FontSystem,
    cache: SwashCache,
    buffer: Buffer,
    mask: Vec<u8>,
    edge: Vec<u8>,
    swash_order: VecDeque<CacheKey>,
}

pub(super) struct Text<'a> {
    pub size: f32,
    pub weight: u16,
    pub family: Option<&'a str>,
    pub color: u32,
    pub stroke: f32,
    pub lines: usize,
    pub width: f32,
    pub caption: Option<u16>,
    pub own: bool,
    pub shadow: bool,
}

impl Default for Fonts {
    fn default() -> Self {
        let mut system = FontSystem::new();
        for family in [
            "Noto Sans CJK SC",
            "Source Han Sans SC",
            "PingFang SC",
            "Microsoft YaHei",
        ] {
            if system
                .db()
                .faces()
                .any(|face| face.families.iter().any(|(name, _)| name == family))
            {
                system.db_mut().set_sans_serif_family(family);
                break;
            }
        }
        let buffer = Buffer::new_empty(Metrics::new(16.0, 21.0));
        Self {
            system,
            cache: SwashCache::new(),
            buffer,
            mask: Vec::new(),
            edge: Vec::new(),
            swash_order: VecDeque::with_capacity(SWASH_MAX_ENTRIES),
        }
    }
}

static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();

impl Fonts {
    pub fn shared() -> MutexGuard<'static, Self> {
        FONTS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn clear_caches() {
        if let Some(fonts) = FONTS.get() {
            fonts.lock().unwrap_or_else(PoisonError::into_inner).clear_ephemeral();
        }
    }

    fn clear_ephemeral(&mut self) {
        self.cache.image_cache.clear();
        self.cache.image_cache.shrink_to_fit();
        self.swash_order.clear();
        self.swash_order.shrink_to_fit();
        self.buffer = Buffer::new_empty(Metrics::new(16.0, 21.0));
        self.mask = Vec::new();
        self.edge = Vec::new();
    }

    fn has_family(&self, candidate: &str) -> bool {
        self.system.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(candidate))
        })
    }

    fn resolve_family<'a>(&self, family: Option<&'a str>) -> Family<'a> {
        let Some(raw) = family.map(str::trim).filter(|name| !name.is_empty()) else {
            return Family::SansSerif;
        };
        if self.has_family(raw) {
            return Family::Name(raw);
        }
        let fallbacks: &[&'static str] = match raw.to_ascii_lowercase().as_str() {
            "simsun" | "nsimsun" | "宋体" => &[
                "Noto Serif CJK SC",
                "Source Han Serif SC",
                "Songti SC",
                "STSong",
                "AR PL UMing CN",
            ],
            "fangsong" | "仿宋" => &["STFangsong", "Noto Serif CJK SC", "Songti SC"],
            "kaiti" | "楷体" => &["Kaiti SC", "STKaiti", "AR PL UKai CN", "Noto Serif CJK SC"],
            "simhei" | "黑体" | "microsoft yahei" | "microsoft yahei ui" | "微软雅黑" => &[
                "Noto Sans CJK SC",
                "Source Han Sans SC",
                "PingFang SC",
                "Heiti SC",
                "WenQuanYi Micro Hei",
            ],
            "monospace" | "courier" | "courier new" | "consolas" => {
                &["JetBrains Mono", "DejaVu Sans Mono", "Menlo", "Courier New"]
            }
            _ => &[],
        };
        for &candidate in fallbacks {
            if self.has_family(candidate) {
                return Family::Name(candidate);
            }
        }
        Family::SansSerif
    }

    fn prepare_buffer(&mut self, text: &str, style: &Text<'_>) {
        let line = (style.size * 1.28).ceil();
        let family = self.resolve_family(style.family);
        let attrs = Attrs::new().family(family).weight(Weight(style.weight));
        let wrap = if style.caption.is_some() {
            Wrap::WordOrGlyph
        } else {
            Wrap::None
        };
        self.buffer.set_metrics(Metrics::new(style.size, line));
        self.buffer.set_wrap(wrap);
        self.buffer.set_size(Some(style.width), Some(line * style.lines as f32));
        self.buffer.set_text(text, &attrs, Shaping::Advanced, None);
        self.buffer.shape_until_scroll(&mut self.system, false);
    }

    pub fn shape_width(&mut self, text: &str, style: &Text<'_>) -> Option<f32> {
        self.prepare_buffer(text, style);
        self.buffer.layout_runs().next().map(|run| run.line_w)
    }

    pub fn raster_text(&mut self, text: &str, style: &Text<'_>) -> Option<RasterImage> {
        self.prepare_buffer(text, style);
        self.raster_shaped(style)
    }

    pub fn raster_shaped(&mut self, style: &Text<'_>) -> Option<RasterImage> {
        let radius = style.stroke.clamp(0., 5.);
        let stroke_px = radius.ceil() as usize;
        let is_caption = style.caption.is_some();
        let shadow_dy = usize::from(style.shadow && radius > 0.);
        let inset_x = if is_caption {
            (stroke_px + 4).max(8)
        } else {
            stroke_px + 2 + usize::from(style.own) * 4
        };
        let inset_y = if is_caption {
            (stroke_px + 2).max(4)
        } else {
            stroke_px + 2 + usize::from(style.own) * 2
        };
        let (w, h) = self
            .buffer
            .layout_runs()
            .take(style.lines)
            .fold((0_f32, 0_f32), |(w, _), run| {
                (w.max(run.line_w), run.line_top + run.line_height)
            });
        let w = w.min(style.width).ceil() as usize + 2 * inset_x;
        let h = h.ceil() as usize + 2 * inset_y + shadow_dy;
        let pixels = w.saturating_mul(h);
        if pixels == 0 || pixels > 512 * 1024 {
            return None;
        }
        if self.cache.image_cache.len() > SWASH_MAX_ENTRIES {
            while self.cache.image_cache.len() > SWASH_KEEP_ENTRIES {
                let Some(oldest) = self.swash_order.pop_front() else {
                    self.cache.image_cache.clear();
                    break;
                };
                self.cache.image_cache.remove(&oldest);
            }
        }
        let mut image = Pixmap::new(w as u32, h as u32)?;
        let [_, r, g, b] = style.color.to_be_bytes();
        let ink = Color::rgb(r, g, b);
        self.mask.clear();
        self.mask.resize(pixels, 0);
        for run in self.buffer.layout_runs().take(style.lines) {
            let x = if is_caption {
                ((w as f32 - run.line_w) / 2.).round()
            } else {
                inset_x as f32
            };
            for glyph in run.glyphs {
                let glyph = glyph.physical((x, run.line_y + inset_y as f32), 1.);
                if !self.cache.image_cache.contains_key(&glyph.cache_key) {
                    self.swash_order.push_back(glyph.cache_key);
                }
                self.cache
                    .with_pixels(&mut self.system, glyph.cache_key, ink, |dx, dy, color| {
                        let gx = glyph.x + dx;
                        let gy = glyph.y + dy;
                        if gx >= 0 && gy >= 0 && (gx as usize) < w && (gy as usize) < h {
                            let i = gy as usize * w + gx as usize;
                            let src_a = u32::from(color.a());
                            if src_a == 0 {
                                return;
                            }
                            let prev = u32::from(self.mask[i]);
                            let rgba = color.as_rgba();
                            let dst = &mut image.data_mut()[i * 4..i * 4 + 4];
                            if prev == 0 || src_a == 255 {
                                self.mask[i] = src_a as u8;
                                dst.copy_from_slice(&[rgba[0], rgba[1], rgba[2], src_a as u8]);
                            } else {
                                let next = (src_a + (prev * (255 - src_a) + 127) / 255).min(255);
                                let src_w = src_a * 255;
                                let dst_w = prev * (255 - src_a);
                                let denom = src_w + dst_w;
                                let blend = |s: u8, d: u8| -> u8 {
                                    ((u32::from(s) * src_w + u32::from(d) * dst_w + denom / 2) / denom)
                                        .min(255) as u8
                                };
                                self.mask[i] = next as u8;
                                dst[0] = blend(rgba[0], dst[0]);
                                dst[1] = blend(rgba[1], dst[1]);
                                dst[2] = blend(rgba[2], dst[2]);
                                dst[3] = next as u8;
                            }
                        }
                    });
            }
        }

        let brightness = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
        let halo = brightness < 50_000;
        let stroke_alpha = if halo {
            140_u32
        } else if brightness >= 235_000 {
            209_u32
        } else {
            166_u32
        };

        if radius > 0. {
            circular_outline(&self.mask, &mut self.edge, w, h, radius, shadow_dy, halo);
        } else {
            self.edge.clear();
            self.edge.resize(pixels, 0);
        }

        for (pixel, &edge) in image.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(&self.edge) {
            let alpha = u32::from(pixel[3]);
            let halo_a = (u32::from(edge) * stroke_alpha * (255 - alpha) + 32512) / 65025;
            for channel in &mut pixel[..3] {
                let color = (u32::from(*channel) * alpha + 127) / 255;
                *channel = (color + if halo { halo_a } else { 0 }).min(255) as u8;
            }
            pixel[3] = (alpha + halo_a).min(255) as u8;
        }

        if let Some(bg_pct) = style.caption {
            let bg_alpha = u32::from(bg_pct.min(100)) * 255 / 100;
            if bg_alpha > 0 {
                composite_rounded_bg_under(image.data_mut(), w, h, 4.0, bg_alpha);
            }
        }

        if style.own {
            let border_w = radius.clamp(1.0, 2.0);
            composite_rounded_border_under(image.data_mut(), w, h, 2.5, border_w, OWN_BORDER_RGB);
        }

        if self.mask.capacity() > SCRATCH_SHRINK_THRESHOLD && pixels * 4 < self.mask.capacity() {
            self.mask.shrink_to(SCRATCH_SHRINK_THRESHOLD);
        }
        if self.edge.capacity() > SCRATCH_SHRINK_THRESHOLD && pixels * 4 < self.edge.capacity() {
            self.edge.shrink_to(SCRATCH_SHRINK_THRESHOLD);
        }
        let spans = compute_spans(&image);
        Some(RasterImage { pixmap: image, spans })
    }
}

pub(super) fn compute_spans(pixmap: &Pixmap) -> Box<[(u16, u16)]> {
    let w = pixmap.width() as usize;
    let h = pixmap.height() as usize;
    let mut spans = Vec::with_capacity(h);
    let data = pixmap.data();
    let stride = w * 4;
    for y in 0..h {
        let row = &data[y * stride..(y + 1) * stride];
        let chunks = row.as_chunks::<4>().0;
        let Some(first) = chunks.iter().position(|px| px[3] != 0) else {
            spans.push((0, 0));
            continue;
        };
        let last = chunks.iter().rposition(|px| px[3] != 0).unwrap_or(first);
        spans.push((first as u16, (last + 1) as u16));
    }
    spans.into_boxed_slice()
}

fn spread_row(dst: &mut [u8], src: &[u8], weight: u32) {
    if weight == 0 {
        return;
    }
    if weight >= 255 {
        for (d, &s) in dst.iter_mut().zip(src) {
            *d = (*d).max(s);
        }
        return;
    }
    for (d, &s) in dst.iter_mut().zip(src) {
        let scaled = ((u32::from(s) * weight + 127) / 255) as u8;
        *d = (*d).max(scaled);
    }
}

fn circular_outline(
    src: &[u8],
    out: &mut Vec<u8>,
    width: usize,
    height: usize,
    radius: f32,
    shadow_dy: usize,
    halo: bool,
) {
    let total = width * height;
    out.clear();
    out.resize(total, 0);
    if width == 0 || height == 0 || radius <= 0. {
        return;
    }
    let steps = radius.ceil() as usize;
    for step in 1..=steps {
        let axial = (radius - (step - 1) as f32).clamp(0., 1.);
        let w_axial = (255. * axial).round() as u32;
        if w_axial > 0 {
            if step < width {
                for y in 0..height {
                    let row = y * width;
                    let s_row = &src[row..row + width];
                    let d_row = &mut out[row..row + width];
                    spread_row(&mut d_row[..width - step], &s_row[step..], w_axial);
                    spread_row(&mut d_row[step..], &s_row[..width - step], w_axial);
                }
            }
            if step < height {
                let offset = step * width;
                spread_row(&mut out[..total - offset], &src[offset..], w_axial);
                spread_row(&mut out[offset..], &src[..total - offset], w_axial);
            }
        }
        let diag = (radius * std::f32::consts::FRAC_1_SQRT_2 - (step - 1) as f32).clamp(0., 1.);
        let w_diag = (255. * diag).round() as u32;
        if w_diag > 0 && step < width && step < height {
            for y in 0..height - step {
                let s0 = y * width;
                let s1 = (y + step) * width;
                spread_row(&mut out[s0..s0 + width - step], &src[s1 + step..s1 + width], w_diag);
                spread_row(&mut out[s0 + step..s0 + width], &src[s1..s1 + width - step], w_diag);
                spread_row(&mut out[s1..s1 + width - step], &src[s0 + step..s0 + width], w_diag);
                spread_row(&mut out[s1 + step..s1 + width], &src[s0..s0 + width - step], w_diag);
            }
        }
    }
    if shadow_dy > 0 && !halo && shadow_dy < height {
        let shadow_weight = 115_u32;
        let offset = shadow_dy * width;
        spread_row(&mut out[offset..], &src[..total - offset], shadow_weight);
        if width > 1 {
            for y in shadow_dy..height {
                let d_row = &mut out[y * width..(y + 1) * width];
                let s_row = &src[(y - shadow_dy) * width..(y - shadow_dy + 1) * width];
                spread_row(&mut d_row[1..], &s_row[..width - 1], 72);
            }
        }
    }
}

fn rounded_rect_sdf(px: f32, py: f32, half_w: f32, half_h: f32, r: f32) -> f32 {
    let qx = px.abs() - (half_w - r);
    let qy = py.abs() - (half_h - r);
    let out = (qx.max(0.).powi(2) + qy.max(0.).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.);
    out + inside - r
}

fn composite_rounded_bg_under(data: &mut [u8], width: usize, height: usize, radius: f32, bg_alpha: u32) {
    let half_w = width as f32 * 0.5;
    let half_h = height as f32 * 0.5;
    let r = radius.min(half_w).min(half_h);
    let corner = r.ceil() as usize + 1;
    let pixels = data.as_chunks_mut::<4>().0;
    for y in 0..height {
        let py = y as f32 + 0.5 - half_h;
        let y_in_corner = y < corner || y + corner >= height;
        for x in 0..width {
            let cov = if !y_in_corner || (x >= corner && x + corner < width) {
                255_u32
            } else {
                let px = x as f32 + 0.5 - half_w;
                let dist = rounded_rect_sdf(px, py, half_w, half_h, r);
                ((0.5 - dist).clamp(0., 1.) * 255.).round() as u32
            };
            if cov == 0 {
                continue;
            }
            let pixel = &mut pixels[y * width + x];
            let fg_a = u32::from(pixel[3]);
            let base = (bg_alpha * cov * (255 - fg_a) + 32512) / 65025;
            pixel[3] = (fg_a + base).min(255) as u8;
        }
    }
}

fn composite_rounded_border_under(
    data: &mut [u8],
    width: usize,
    height: usize,
    radius: f32,
    thickness: f32,
    rgb: [u8; 3],
) {
    let half_w = width as f32 * 0.5;
    let half_h = height as f32 * 0.5;
    let r = radius.min(half_w).min(half_h);
    let band = (thickness + r + 2.).ceil() as usize;
    let half_t = thickness * 0.5;
    let pixels = data.as_chunks_mut::<4>().0;
    for y in 0..height {
        let y_near = y < band || y + band >= height;
        let py = y as f32 + 0.5 - half_h;
        for x in 0..width {
            if !y_near && x >= band && x + band < width {
                continue;
            }
            let px = x as f32 + 0.5 - half_w;
            let dist = rounded_rect_sdf(px, py, half_w, half_h, r);
            let ring_dist = (dist + half_t).abs() - half_t;
            let cov = ((0.5 - ring_dist).clamp(0., 1.) * 255.).round() as u32;
            if cov == 0 {
                continue;
            }
            let pixel = &mut pixels[y * width + x];
            let fg_a = u32::from(pixel[3]);
            let add_a = (cov * (255 - fg_a) + 127) / 255;
            if add_a == 0 {
                continue;
            }
            for c in 0..3 {
                let premul = (u32::from(rgb[c]) * add_a + 127) / 255;
                pixel[c] = (u32::from(pixel[c]) + premul).min(255) as u8;
            }
            pixel[3] = (fg_a + add_a).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_style(color: u32) -> Text<'static> {
        Text {
            size: 20.0,
            weight: 600,
            family: None,
            color,
            stroke: 1.5,
            lines: 1,
            width: 320.0,
            caption: None,
            own: false,
            shadow: true,
        }
    }

    #[test]
    fn circular_outline_is_round_and_respects_fractional_radius() {
        let mut out = Vec::new();
        let (w, h) = (9, 9);
        let mut dot = vec![0u8; w * h];
        dot[4 * w + 4] = 255;
        circular_outline(&dot, &mut out, w, h, 2.0, 0, false);
        assert_eq!(out[4 * w + 2], 255);
        assert_eq!(out[2 * w + 4], 255);
        assert!(out[2 * w + 2] < out[4 * w + 2]);
        assert_eq!(out[3 * w + 3], 255);

        let mut frac = Vec::new();
        circular_outline(&dot, &mut frac, w, h, 1.5, 0, false);
        assert!(frac[4 * w + 2] > 100 && frac[4 * w + 2] < 160);
        assert_eq!(frac[4 * w + 3], 255);
    }

    #[test]
    fn red_text_gets_dark_outline_while_black_text_gets_white_halo() {
        let mut fonts = Fonts::default();
        let red = fonts.raster_text("M", &sample_style(0xff0000)).unwrap();
        let black = fonts.raster_text("M", &sample_style(0x000000)).unwrap();
        let red_pixels = red.pixmap.data().as_chunks::<4>().0;
        let black_pixels = black.pixmap.data().as_chunks::<4>().0;
        assert!(red_pixels.iter().any(|p| p[0] > 160 && p[1] == 0 && p[2] == 0));
        assert!(black_pixels.iter().any(|p| p[3] > 160 && p[0] < 30));
        assert!(
            red_pixels
                .iter()
                .zip(black_pixels)
                .any(|(r, b)| { r[3] > 60 && r[..3] == [0; 3] && b[3] > 60 && b[..3] == [b[3]; 3] }),
            "expected contrasting outlines around the same glyph"
        );
    }

    #[test]
    fn own_border_paints_green_frame_and_caption_pill_rounds_corners() {
        let mut fonts = Fonts::default();
        let mut own_style = sample_style(0xffffff);
        own_style.own = true;
        let own = fonts.raster_text("Mine", &own_style).unwrap();
        let width = own.pixmap.width() as usize;
        let height = own.pixmap.height() as usize;
        let pixels = own.pixmap.data().as_chunks::<4>().0;
        let green = |p: &[u8; 4]| p[3] > 80 && p[1] > p[0] && p[1] > p[2];
        let middle = &pixels[height / 2 * width..][..width];
        assert!(green(&middle[0]) && green(&middle[width - 1]));
        assert!(green(&pixels[width / 2]) && green(&pixels[(height - 1) * width + width / 2]));

        let mut cap_style = sample_style(0xffffff);
        cap_style.caption = Some(50);
        let cap = fonts.raster_text("Caption", &cap_style).unwrap();
        let w = cap.pixmap.width() as usize;
        let h = cap.pixmap.height() as usize;
        let data = cap.pixmap.data();
        assert_eq!(data[3], 0, "top-left corner should be transparent outside rounded pill");
        assert!(data[(h / 2 * w + w / 2) * 4 + 3] > 0, "interior should be filled");
    }

    #[test]
    fn clear_ephemeral_drops_glyph_cache_and_allows_reuse() {
        let mut fonts = Fonts::default();
        let style = sample_style(0xffffff);
        let first = fonts.raster_text("弹幕测试2333", &style).unwrap();
        assert!(!fonts.cache.image_cache.is_empty());
        assert!(!fonts.swash_order.is_empty());
        assert_eq!(first.spans.len(), first.pixmap.height() as usize);

        fonts.clear_ephemeral();
        assert!(fonts.cache.image_cache.is_empty());
        assert!(fonts.swash_order.is_empty());
        assert_eq!(fonts.mask.capacity(), 0);
        assert_eq!(fonts.edge.capacity(), 0);

        let second = fonts.raster_text("弹幕测试2333", &style).unwrap();
        assert_eq!(first.pixmap.data(), second.pixmap.data());
        assert_eq!(first.spans, second.spans);
    }
}
