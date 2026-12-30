use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap};
use tiny_skia::Pixmap;

pub(super) struct Fonts {
    system: FontSystem,
    cache: SwashCache,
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
        Self { system, cache: SwashCache::new() }
    }
}

impl Fonts {
    pub fn shared() -> MutexGuard<'static, Self> {
        static FONTS: LazyLock<Mutex<Fonts>> = LazyLock::new(Mutex::default);
        FONTS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn shape(&mut self, text: &str, style: &Text<'_>) -> Buffer {
        let line = (style.size * 1.28).ceil();
        let mut buffer = Buffer::new(&mut self.system, Metrics::new(style.size, line));
        let family = style.family.map_or(Family::SansSerif, Family::Name);
        let attrs = Attrs::new().family(family).weight(Weight(style.weight));
        let wrap = if style.caption.is_some() {
            Wrap::WordOrGlyph
        } else {
            Wrap::None
        };
        buffer.set_wrap(wrap);
        buffer.set_size(Some(style.width), Some(line * style.lines as f32));
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.system, false);
        buffer
    }

    pub fn raster(&mut self, buffer: &Buffer, style: &Text<'_>) -> Option<Pixmap> {
        let stroke = style.stroke.ceil().clamp(0., 5.) as usize;
        let pad = stroke + 1;
        let (w, h) = buffer
            .layout_runs()
            .take(style.lines)
            .fold((0_f32, 0_f32), |(w, _), run| {
                (w.max(run.line_w), run.line_top + run.line_height)
            });
        let w =
            w.min(style.width).ceil() as usize + 2 * (pad + usize::from(style.caption.is_some()) * 4);
        let h = h.ceil() as usize + 2 * pad;
        if w * h > 512 * 1024 {
            return None;
        }
        if self.cache.image_cache.len() > 2048 {
            self.cache.image_cache.clear();
        }
        let mut image = Pixmap::new(w as u32, h as u32)?;
        let [_, r, g, b] = style.color.to_be_bytes();
        let ink = Color::rgb(r, g, b);
        let mut mask = vec![0u8; w * h];
        for run in buffer.layout_runs().take(style.lines) {
            let x = if style.caption.is_some() {
                ((w as f32 - run.line_w) / 2.).round()
            } else {
                pad as f32
            };
            for glyph in run.glyphs {
                let glyph = glyph.physical((x, run.line_y + pad as f32), 1.);
                self.cache
                    .with_pixels(&mut self.system, glyph.cache_key, ink, |dx, dy, color| {
                        let x = (glyph.x + dx) as usize;
                        let y = (glyph.y + dy) as usize;
                        if x < w && y < h {
                            let i = y * w + x;
                            if color.a() > mask[i] {
                                mask[i] = color.a();
                                image.data_mut()[i * 4..i * 4 + 4].copy_from_slice(&color.as_rgba());
                            }
                        }
                    });
            }
        }

        let dark = u32::from(r) * 30 + u32::from(g) * 59 + u32::from(b) * 11 < 8200;
        let background = u32::from(style.caption.unwrap_or_default().min(100)) * 255 / 100;
        if stroke > 0 {
            dilate(&mut mask, w, h, stroke);
        } else {
            mask.fill(0);
        }
        for (pixel, edge) in image.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(mask) {
            let alpha = u32::from(pixel[3]);
            let halo = u32::from(edge) * (255 - alpha) / 255;
            let base = background * (255 - alpha - halo) / 255;
            for channel in &mut pixel[..3] {
                let color = (u32::from(*channel) * alpha + 127) / 255;
                *channel = (color + if dark { halo } else { 0 }) as u8;
            }
            pixel[3] = (alpha + halo + base) as u8;
        }
        Some(image)
    }
}

fn dilate(mask: &mut [u8], width: usize, height: usize, radius: usize) {
    let mut row = vec![0_u8; width * height];
    for (src, dst) in mask.chunks_exact(width).zip(row.chunks_exact_mut(width)) {
        for (i, dst) in dst.iter_mut().enumerate() {
            let range = i.saturating_sub(radius)..(i + radius + 1).min(width);
            *dst = src[range].iter().copied().max().unwrap_or_default();
        }
    }
    for (i, dst) in mask.chunks_exact_mut(width).enumerate() {
        for y in i.saturating_sub(radius)..(i + radius + 1).min(height) {
            let other = &row[y * width..(y + 1) * width];
            for (a, &b) in dst.iter_mut().zip(other) {
                *a = (*a).max(b);
            }
        }
    }
}
