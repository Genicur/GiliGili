use std::{
    io::Cursor,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{NaiveDate, NaiveDateTime};
use image::{DynamicImage, ImageError, ImageFormat, ImageReader, ImageResult, Limits};
use serde::{Deserialize, Serialize};

const MAX_TITLE_CHARS: usize = 24;
const MAX_ID_CHARS: usize = 20;
const MAX_AUTHOR_CHARS: usize = 12;
const MAX_LABEL_CHARS: usize = 24;
const MAX_STEM_CHARS: usize = 64;
const MAX_DECODE_DIMENSION: u32 = 8192;
const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ScreenshotFormat {
    pub const ALL: [Self; 3] = [Self::Png, Self::Jpeg, Self::Webp];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPG",
            Self::Webp => "WebP",
        }
    }

    pub const fn has_quality(self) -> bool {
        matches!(self, Self::Jpeg | Self::Webp)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenshotKind {
    #[default]
    Video,
    Bangumi,
    Live,
}

impl ScreenshotKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Video => "视频",
            Self::Bangumi => "番剧",
            Self::Live => "直播",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct ScreenshotPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<PathBuf>,
    pub format: ScreenshotFormat,
    pub quality: u8,
    pub template: String,
}

impl ScreenshotPrefs {
    pub const QUALITY_RANGE: RangeInclusive<u8> = 60..=100;
    pub const DEFAULT_QUALITY: u8 = 90;
    pub const DEFAULT_TEMPLATE: &'static str = "{title}_{pos}";
    pub const PLACEHOLDERS: [(&'static str, &'static str); 6] = [
        ("{title}", "标题"),
        ("{pos}", "播放进度"),
        ("{time}", "截图时间"),
        ("{author}", "作者"),
        ("{id}", "视频编号"),
        ("{type}", "类型"),
    ];

    pub fn normalize(&mut self) {
        self.quality = self
            .quality
            .clamp(*Self::QUALITY_RANGE.start(), *Self::QUALITY_RANGE.end());
        let trimmed = self.template.trim();
        if trimmed.is_empty() {
            self.template = Self::DEFAULT_TEMPLATE.to_owned();
        } else if trimmed.len() != self.template.len() {
            self.template = trimmed.to_owned();
        }
        if self.directory.as_ref().is_some_and(|path| path.as_os_str().is_empty()) {
            self.directory = None;
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn effective_template(&self) -> &str {
        let trimmed = self.template.trim();
        if trimmed.is_empty() {
            Self::DEFAULT_TEMPLATE
        } else {
            trimmed
        }
    }
}

impl Default for ScreenshotPrefs {
    fn default() -> Self {
        Self {
            directory: None,
            format: ScreenshotFormat::Png,
            quality: Self::DEFAULT_QUALITY,
            template: Self::DEFAULT_TEMPLATE.to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScreenshotContext<'a> {
    pub title: Option<&'a str>,
    pub author: Option<&'a str>,
    pub id: Option<&'a str>,
    pub position: Option<Duration>,
    pub kind: ScreenshotKind,
}

pub fn now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

pub fn format_month_folder(time: NaiveDateTime) -> String {
    time.format("%Y-%m").to_string()
}

pub fn format_timestamp(time: NaiveDateTime) -> String {
    time.format("%Y%m%d-%H%M%S").to_string()
}

fn format_position(position: Duration) -> String {
    let total = position.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}-{minutes:02}-{seconds:02}")
    } else {
        format!("{minutes:02}-{seconds:02}")
    }
}

fn sanitize_segment(raw: &str, max_chars: usize) -> String {
    let mut output = String::new();
    let mut previous_space = false;
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            continue;
        }
        if ch.is_whitespace() {
            if !output.is_empty() && !previous_space {
                output.push(' ');
                previous_space = true;
            }
            continue;
        }
        output.push(ch);
        previous_space = false;
    }
    let trimmed = output.trim_matches(|ch: char| ch.is_whitespace() || ch == '.');
    let truncated: String = trimmed.chars().take(max_chars).collect();
    truncated
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '.')
        .to_owned()
}

enum Part<'a> {
    Literal(&'a str),
    Token(Option<String>),
}

fn is_separator(ch: char) -> bool {
    matches!(ch, '_' | '-' | ' ')
}

fn parse_template<'a>(template: &'a str, context: &ScreenshotContext<'_>, time: &str) -> Vec<Part<'a>> {
    let has_type_token = template.contains("{type}");
    let title = context
        .title
        .map(|value| sanitize_segment(value, MAX_TITLE_CHARS))
        .filter(|value| !value.is_empty());
    let author = context
        .author
        .map(|value| sanitize_segment(value, MAX_AUTHOR_CHARS))
        .filter(|value| !value.is_empty());
    let id = context
        .id
        .map(|value| sanitize_segment(value, MAX_ID_CHARS))
        .filter(|value| !value.is_empty());
    let kind = context.kind.label().to_owned();
    let pos = match context.kind {
        ScreenshotKind::Live => (!has_type_token).then(|| kind.clone()),
        ScreenshotKind::Video | ScreenshotKind::Bangumi => context.position.map(format_position),
    };

    let mut parts = Vec::new();
    let mut cursor = 0;
    while cursor < template.len() {
        let Some(open) = template[cursor..].find('{').map(|offset| cursor + offset) else {
            parts.push(Part::Literal(&template[cursor..]));
            break;
        };
        let Some(close) = template[open + 1..].find('}').map(|offset| open + 1 + offset) else {
            parts.push(Part::Literal(&template[cursor..]));
            break;
        };
        if open > cursor {
            parts.push(Part::Literal(&template[cursor..open]));
        }
        let token = &template[open..=close];
        match token {
            "{time}" => parts.push(Part::Token(Some(time.to_owned()))),
            "{title}" => parts.push(Part::Token(title.clone())),
            "{author}" => parts.push(Part::Token(author.clone())),
            "{type}" => parts.push(Part::Token(Some(kind.clone()))),
            "{id}" => parts.push(Part::Token(id.clone())),
            "{pos}" => parts.push(Part::Token(pos.clone())),
            _ => parts.push(Part::Literal(token)),
        }
        cursor = close + 1;
    }
    parts
}

fn finalize_stem(raw: &str, fallback: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_STEM_CHARS));
    let mut last_sep: Option<char> = None;
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            continue;
        }
        let ch = if ch.is_whitespace() { ' ' } else { ch };
        if is_separator(ch) {
            if cleaned.is_empty() {
                continue;
            }
            if last_sep == Some(ch) || (last_sep == Some('_') && ch == ' ') {
                continue;
            }
            if last_sep == Some(' ') && ch == '_' {
                cleaned.pop();
            }
            cleaned.push(ch);
            last_sep = Some(ch);
        } else {
            cleaned.push(ch);
            last_sep = None;
        }
    }
    let trimmed = cleaned.trim_matches(|ch: char| is_separator(ch) || ch == '.');
    let truncated: String = trimmed.chars().take(MAX_STEM_CHARS).collect();
    let stem = truncated
        .trim_matches(|ch: char| is_separator(ch) || ch == '.')
        .to_owned();
    if stem.is_empty() {
        return fallback.to_owned();
    }
    if is_reserved_windows_name(&stem) {
        format!("_{stem}")
    } else {
        stem
    }
}

fn is_reserved_windows_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name);
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn render_screenshot_stem(
    template: &str,
    context: &ScreenshotContext<'_>,
    time: NaiveDateTime,
) -> String {
    let stamp = format_timestamp(time);
    let template = template.trim();
    let template = if template.is_empty() {
        ScreenshotPrefs::DEFAULT_TEMPLATE
    } else {
        template
    };
    let parts = parse_template(template, context, &stamp);
    let mut output = String::new();
    let mut skip_leading_sep = false;
    for part in parts {
        match part {
            Part::Literal(text) => {
                let text = if skip_leading_sep {
                    skip_leading_sep = false;
                    text.trim_start_matches(is_separator)
                } else {
                    text
                };
                output.push_str(text);
            }
            Part::Token(Some(value)) => {
                skip_leading_sep = false;
                output.push_str(&value);
            }
            Part::Token(None) => {
                let had_trailing = output.chars().last().is_some_and(is_separator);
                if had_trailing {
                    while output.chars().last().is_some_and(is_separator) {
                        output.pop();
                    }
                } else {
                    skip_leading_sep = true;
                }
            }
        }
    }
    finalize_stem(&output, &stamp)
}

fn screenshot_filename(
    prefs: &ScreenshotPrefs,
    context: &ScreenshotContext<'_>,
    time: NaiveDateTime,
) -> String {
    let stem = render_screenshot_stem(prefs.effective_template(), context, time);
    format!("{stem}.{}", prefs.format.extension())
}

fn screenshot_sample() -> (ScreenshotContext<'static>, NaiveDateTime) {
    let sample_time = NaiveDate::from_ymd_opt(2026, 12, 26)
        .and_then(|date| date.and_hms_opt(2, 15, 30))
        .unwrap_or_default();
    let context = ScreenshotContext {
        title: Some("视频标题"),
        author: Some("UP主"),
        id: Some("BV1xx411c7mD"),
        position: Some(Duration::from_secs(83)),
        kind: ScreenshotKind::Video,
    };
    (context, sample_time)
}

pub fn screenshot_preview(prefs: &ScreenshotPrefs) -> String {
    let (context, time) = screenshot_sample();
    screenshot_filename(prefs, &context, time)
}

pub fn screenshot_variables() -> impl Iterator<Item = (&'static str, &'static str, String)> {
    let (context, time) = screenshot_sample();
    ScreenshotPrefs::PLACEHOLDERS
        .into_iter()
        .map(move |(token, label)| (token, label, render_screenshot_stem(token, &context, time)))
}

pub fn cover_filename(title: Option<&str>, id: &str, extension: &str) -> String {
    let subject = title
        .map(|value| sanitize_segment(value, MAX_TITLE_CHARS))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| sanitize_segment(id, MAX_ID_CHARS));
    if subject.is_empty() {
        format!("封面.{extension}")
    } else {
        format!("{subject}_封面.{extension}")
    }
}

pub fn comment_filename(author: &str, id: u64) -> String {
    let author = sanitize_segment(author, MAX_AUTHOR_CHARS);
    if author.is_empty() {
        format!("评论_{id}.png")
    } else {
        format!("{author}_评论.png")
    }
}

pub fn dynamic_filename(author: &str, id: &str) -> String {
    let author = sanitize_segment(author, MAX_AUTHOR_CHARS);
    if author.is_empty() {
        let id = sanitize_segment(id, MAX_ID_CHARS);
        format!("动态_{id}.png")
    } else {
        format!("{author}_动态.png")
    }
}

pub fn super_chat_filename(author: &str, room: u64) -> String {
    let author = sanitize_segment(author, MAX_AUTHOR_CHARS);
    if author.is_empty() {
        format!("直播{room}_醒目留言.png")
    } else {
        format!("{author}_醒目留言.png")
    }
}

pub fn subtitle_filename(
    title: Option<&str>,
    bvid: &str,
    label: &str,
    automatic: bool,
    extension: &str,
) -> String {
    let subject = title
        .map(|value| sanitize_segment(value, MAX_TITLE_CHARS))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| sanitize_segment(bvid, MAX_ID_CHARS));
    let label = sanitize_segment(label, MAX_LABEL_CHARS);
    let suffix = if automatic { "_AI" } else { "" };
    let stem = match (subject.is_empty(), label.is_empty()) {
        (false, false) => format!("{subject}_{label}{suffix}"),
        (false, true) => format!("{subject}{suffix}"),
        (true, false) => format!("{label}{suffix}"),
        (true, true) => format!("字幕{suffix}"),
    };
    format!("{stem}.{extension}")
}

pub fn unique_path_candidate(directory: &Path, stem: &str, extension: &str, index: u32) -> PathBuf {
    if index == 0 {
        directory.join(format!("{stem}.{extension}"))
    } else {
        directory.join(format!("{stem}_{}.{extension}", index + 1))
    }
}

pub fn is_web_image_format(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    )
}

pub fn is_local_image_format(format: ImageFormat) -> bool {
    is_web_image_format(format) || matches!(format, ImageFormat::Bmp | ImageFormat::Tiff)
}

pub fn decode_bounded_image(bytes: &[u8]) -> Result<DynamicImage, String> {
    decode_bounded(bytes, is_web_image_format).map_err(|error| error.to_string())
}

pub fn decode_bounded_local_image(bytes: &[u8]) -> Result<DynamicImage, String> {
    decode_bounded(bytes, is_local_image_format).map_err(|error| error.to_string())
}

fn decode_bounded(bytes: &[u8], allow: fn(ImageFormat) -> bool) -> ImageResult<DynamicImage> {
    let format = image::guess_format(bytes)?;
    if !allow(format) {
        return Err(ImageError::Unsupported(image::error::UnsupportedError::from_format_and_kind(
            format.into(),
            image::error::UnsupportedErrorKind::Format(format.into()),
        )));
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_time() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 26)
            .unwrap()
            .and_hms_opt(2, 15, 30)
            .unwrap()
    }

    #[test]
    fn default_screenshot_name_is_content_first_with_monthly_folder() {
        let prefs = ScreenshotPrefs::default();
        let vod = ScreenshotContext {
            title: Some("这是一个非常非常非常长而且带非法字符: / 的视频标题示例"),
            author: Some("某UP主"),
            id: Some("BV1xx411c7mD"),
            position: Some(Duration::from_secs(95)),
            kind: ScreenshotKind::Video,
        };
        assert_eq!(format_month_folder(sample_time()), "2026-12");
        assert_eq!(
            screenshot_filename(&prefs, &vod, sample_time()),
            "这是一个非常非常非常长而且带非法字符 的视频标题_01-35.png"
        );
        assert_eq!(screenshot_preview(&prefs), "视频标题_01-23.png");
        let custom = ScreenshotPrefs {
            template: "{author}_{time}".into(),
            format: ScreenshotFormat::Webp,
            ..prefs
        };
        assert_eq!(screenshot_preview(&custom), "UP主_20261226-021530.webp");
    }

    #[test]
    fn custom_template_supports_type_token_and_live_suffix_without_duplication() {
        let live = ScreenshotContext {
            title: Some("晚间杂谈"),
            author: Some("某主播"),
            id: Some("直播123456"),
            position: Some(Duration::from_secs(120)),
            kind: ScreenshotKind::Live,
        };
        let bangumi = ScreenshotContext {
            title: Some("葬送的芙莉莲"),
            author: None,
            id: Some("BV1xx411c7mD"),
            position: Some(Duration::from_secs(495)),
            kind: ScreenshotKind::Bangumi,
        };
        assert_eq!(render_screenshot_stem("{title}_{pos}", &live, sample_time()), "晚间杂谈_直播");
        assert_eq!(
            render_screenshot_stem("{type}_{title}_{pos}", &live, sample_time()),
            "直播_晚间杂谈"
        );
        assert_eq!(
            render_screenshot_stem("{author}_{title}", &live, sample_time()),
            "某主播_晚间杂谈"
        );
        assert_eq!(
            render_screenshot_stem("{type}_{title}_{pos}", &bangumi, sample_time()),
            "番剧_葬送的芙莉莲_08-15"
        );
        assert_eq!(
            render_screenshot_stem("../{time}/{id}_{type}", &live, sample_time()),
            "20261226-021530直播123456_直播"
        );
    }

    #[test]
    fn vod_position_formats_compactly_for_short_and_long_videos() {
        assert_eq!(format_position(Duration::from_secs(83)), "01-23");
        assert_eq!(format_position(Duration::from_secs(3725)), "1-02-05");
    }

    #[test]
    fn reserved_windows_names_and_empty_templates_are_guarded() {
        let empty = ScreenshotContext::default();
        assert_eq!(render_screenshot_stem("CON", &empty, sample_time()), "_CON");
        assert_eq!(render_screenshot_stem("   ", &empty, sample_time()), "20261226-021530");
    }

    #[test]
    fn export_helpers_follow_subject_then_qualifier_grammar() {
        assert_eq!(
            cover_filename(Some("黑神话悟空全剧情解析"), "BV1xx411c7mD", "png"),
            "黑神话悟空全剧情解析_封面.png"
        );
        assert_eq!(cover_filename(None, "BV1xx411c7mD", "jpg"), "BV1xx411c7mD_封面.jpg");
        assert_eq!(
            comment_filename("一个很长的评论作者名字超长", 42),
            "一个很长的评论作者名字超_评论.png"
        );
        assert_eq!(dynamic_filename("某UP主", "998"), "某UP主_动态.png");
        assert_eq!(super_chat_filename("观众A", 12345), "观众A_醒目留言.png");
        assert_eq!(
            subtitle_filename(Some("黑神话悟空全剧情解析"), "BV1xx411c7mD", "中文（自动）", true, "srt"),
            "黑神话悟空全剧情解析_中文（自动）_AI.srt"
        );
    }

    #[test]
    fn prefs_normalize_clamps_quality_and_restores_empty_template() {
        let mut prefs = ScreenshotPrefs {
            directory: Some(PathBuf::new()),
            format: ScreenshotFormat::Webp,
            quality: 10,
            template: "   ".into(),
        };
        prefs.normalize();
        assert_eq!(prefs.directory, None);
        assert_eq!(prefs.quality, 60);
        assert_eq!(prefs.template, ScreenshotPrefs::DEFAULT_TEMPLATE);
    }

    fn png_chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut chunk = Vec::with_capacity(12 + payload.len());
        chunk.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(payload);
        let mut crc = 0xffff_ffff_u32;
        for &byte in kind.iter().chain(payload.iter()) {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        chunk.extend_from_slice(&(!crc).to_be_bytes());
        chunk
    }

    fn png_header_only(width: u32, height: u32) -> Vec<u8> {
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10];
        bytes.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        bytes.extend_from_slice(&png_chunk(b"IDAT", &[0]));
        bytes.extend_from_slice(&png_chunk(b"IEND", &[]));
        bytes
    }

    fn gif_header_only(width: u16, height: u16) -> Vec<u8> {
        gif_with_subframe(width, height, 1, 1)
    }

    fn gif_with_subframe(
        canvas_width: u16,
        canvas_height: u16,
        frame_width: u16,
        frame_height: u16,
    ) -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&canvas_width.to_le_bytes());
        bytes.extend_from_slice(&canvas_height.to_le_bytes());
        bytes.extend_from_slice(&[0x80, 0x00, 0x00, 0, 0, 0, 255, 255, 255]);
        bytes.push(0x2c);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&frame_width.to_le_bytes());
        bytes.extend_from_slice(&frame_height.to_le_bytes());
        bytes.extend_from_slice(&[0x00, 0x02, 0x02, 0x4c, 0x01, 0x00, 0x3b]);
        bytes
    }

    fn jpeg_header_only(width: u16, height: u16) -> Vec<u8> {
        let mut encoded = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(1, 1, image::Rgb([10, 20, 30]))
            .write_to(&mut encoded, ImageFormat::Jpeg)
            .unwrap();
        let mut bytes = encoded.into_inner();
        let mut index = 2;
        while index + 9 <= bytes.len() {
            if bytes[index] != 0xff {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            if marker == 0xc0 || marker == 0xc2 {
                bytes[index + 5..index + 7].copy_from_slice(&height.to_be_bytes());
                bytes[index + 7..index + 9].copy_from_slice(&width.to_be_bytes());
                return bytes;
            }
            let len = u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]) as usize;
            index += 2 + len;
        }
        panic!("missing SOF marker in encoded JPEG");
    }

    #[test]
    fn decode_bounded_image_decodes_valid_image_and_rejects_empty_bytes() {
        let source = image::RgbaImage::from_pixel(4, 3, image::Rgba([12, 34, 56, 255]));
        let mut encoded = Cursor::new(Vec::new());
        source.write_to(&mut encoded, ImageFormat::Png).unwrap();

        let decoded = decode_bounded_image(encoded.get_ref()).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (4, 3));
        assert_eq!(*decoded.get_pixel(2, 1), image::Rgba([12, 34, 56, 255]));
        assert!(decode_bounded_image(&[]).is_err());
        assert!(decode_bounded_local_image(&[]).is_err());
    }

    #[test]
    fn decode_bounded_image_rejects_oversized_dimensions_across_formats() {
        let wide_png = {
            let source =
                image::RgbaImage::from_pixel(MAX_DECODE_DIMENSION + 1, 1, image::Rgba([1, 2, 3, 255]));
            let mut bytes = Cursor::new(Vec::new());
            source.write_to(&mut bytes, ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        assert!(image::load_from_memory(&wide_png).is_ok());

        for payload in [
            wide_png,
            png_header_only(MAX_DECODE_DIMENSION + 1, 1),
            png_header_only(1, MAX_DECODE_DIMENSION + 1),
            gif_header_only((MAX_DECODE_DIMENSION + 1) as u16, 1),
            gif_header_only(1, (MAX_DECODE_DIMENSION + 1) as u16),
            jpeg_header_only((MAX_DECODE_DIMENSION + 1) as u16, 1),
            jpeg_header_only(1, (MAX_DECODE_DIMENSION + 1) as u16),
        ] {
            let err = decode_bounded(&payload, is_web_image_format).unwrap_err();
            assert!(
                matches!(
                    err,
                    ImageError::Limits(ref limit)
                        if limit.kind() == image::error::LimitErrorKind::DimensionError
                ),
                "unexpected error: {err:?}"
            );
            assert!(decode_bounded_image(&payload).is_err());
        }
    }

    #[test]
    fn decode_bounded_image_rejects_allocation_over_limit_across_formats() {
        for payload in [
            png_header_only(MAX_DECODE_DIMENSION, MAX_DECODE_DIMENSION),
            png_header_only(4097, 4097),
            gif_header_only(MAX_DECODE_DIMENSION as u16, MAX_DECODE_DIMENSION as u16),
            gif_header_only(4097, 4097),
            jpeg_header_only(MAX_DECODE_DIMENSION as u16, MAX_DECODE_DIMENSION as u16),
            jpeg_header_only(4730, 4730),
            gif_with_subframe(16, 16, u16::MAX, u16::MAX),
        ] {
            let err = decode_bounded(&payload, is_web_image_format).unwrap_err();
            assert!(
                matches!(
                    err,
                    ImageError::Limits(ref limit)
                        if limit.kind() == image::error::LimitErrorKind::InsufficientMemory
                ),
                "unexpected error: {err:?}"
            );
            assert!(decode_bounded_image(&payload).is_err());
        }
    }

    #[test]
    fn decode_bounded_enforces_format_allowlists() {
        let ico_header = [0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x10, 0x10];
        let exr_header = [0x76, 0x2f, 0x31, 0x01, 0x02, 0x00, 0x00, 0x00];
        let bmp_header = [b'B', b'M', 0x36, 0x00, 0x00, 0x00, 0x00, 0x00];
        let tiff_header = [b'I', b'I', 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00];

        assert_eq!(image::guess_format(&ico_header).unwrap(), ImageFormat::Ico);
        assert_eq!(image::guess_format(&exr_header).unwrap(), ImageFormat::OpenExr);
        assert_eq!(image::guess_format(&bmp_header).unwrap(), ImageFormat::Bmp);
        assert_eq!(image::guess_format(&tiff_header).unwrap(), ImageFormat::Tiff);

        for forbidden in [&ico_header[..], &exr_header[..]] {
            assert!(matches!(
                decode_bounded(forbidden, is_web_image_format),
                Err(ImageError::Unsupported(_))
            ));
            assert!(matches!(
                decode_bounded(forbidden, is_local_image_format),
                Err(ImageError::Unsupported(_))
            ));
            assert!(decode_bounded_image(forbidden).is_err());
            assert!(decode_bounded_local_image(forbidden).is_err());
        }

        for local_only in [&bmp_header[..], &tiff_header[..]] {
            assert!(matches!(
                decode_bounded(local_only, is_web_image_format),
                Err(ImageError::Unsupported(_))
            ));
            assert!(decode_bounded_image(local_only).is_err());
        }

        assert!(is_local_image_format(ImageFormat::Bmp));
        assert!(is_local_image_format(ImageFormat::Tiff));
        assert!(!is_local_image_format(ImageFormat::Ico));
        assert!(!is_local_image_format(ImageFormat::OpenExr));
        assert!(!is_web_image_format(ImageFormat::Bmp));
        assert!(!is_web_image_format(ImageFormat::Tiff));
    }
}
