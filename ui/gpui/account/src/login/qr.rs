use image::RgbaImage;
use ui_core::qr;

pub(super) const BLUE: u32 = 0x52b2ff;
pub(super) const SIZE: u32 = 204;

pub(super) fn render(link: &str) -> Option<RgbaImage> {
    let code = qr::render(link, qr::Size::Large)?;
    RgbaImage::from_raw(code.side, code.side, code.rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, imageops};

    #[test]
    fn desktop_login_code_survives_camera_scaling_and_rotation() -> Result<(), &'static str> {
        let base = "https://passport.bilibili.com/x/passport-tv-login/h5/qrcode/auth?auth_code=0123456789abcdef0123456789abcdef&mobi_app=android_hd";
        let extra = "&login_session_id=0123456789abcdef0123456789abcdef&spm_id_from=333.1007&gourl=https%3A%2F%2Fwww.bilibili.com";
        for (link, side) in [(base.to_owned(), 220), (format!("{base}{extra}"), 360)] {
            let bitmap = render(&link).ok_or("render")?;
            let gray = image::DynamicImage::ImageRgba8(bitmap).into_luma8();
            let code = imageops::resize(&gray, side, side, imageops::FilterType::Triangle);
            let code = imageops::blur(&imageops::rotate90(&code), 0.7);
            let mut frame = GrayImage::from_pixel(1206, 540, Luma([40]));
            imageops::replace(
                &mut frame,
                &code,
                i64::from((1206 - side) / 2),
                i64::from((540 - side) / 2),
            );
            assert_eq!(qr::decode_luma(1206, 540, &frame).as_ref(), Some(&link));
        }
        Ok(())
    }
}
