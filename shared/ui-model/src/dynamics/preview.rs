pub const LINE_HEIGHT: f32 = 22.;
pub const PHOTO_GAP: f32 = 14.;
pub const PHOTO_HEIGHT: f32 = 252.;
pub const REPOST_PHOTO_HEIGHT: f32 = 120.;
pub const QUOTE_PHOTO_MIN: f32 = 96.;
const QUOTE_PHOTO_MAX: f32 = 160.;
const QUOTE_LINES: usize = 8;

pub fn is_long<'a>(parts: impl Iterator<Item = &'a str>) -> bool {
    let mut breaks = 0;
    parts.flat_map(str::chars).enumerate().any(|(index, ch)| {
        breaks += usize::from(ch == '\n');
        breaks > 4 || index >= 230
    })
}

pub fn quote_height(long: bool, expand_height: f32) -> f32 {
    if long {
        QUOTE_LINES as f32 * LINE_HEIGHT + expand_height
    } else {
        QUOTE_PHOTO_MAX
    }
}

pub fn quote_lines(available: f32) -> usize {
    ((available / LINE_HEIGHT).floor() as usize).clamp(3, QUOTE_LINES)
}

pub fn quote_photo_side(width: f32, height: f32) -> f32 {
    (width * 0.4)
        .clamp(QUOTE_PHOTO_MIN, QUOTE_PHOTO_MAX)
        .min(width)
        .min(height)
}
