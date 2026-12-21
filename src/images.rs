use image::imageops::FilterType;
use image::ImageFormat;
use std::io::Cursor;

pub const MAX_WIDTH: u32 = 800;
pub const CONTRAST: f32 = 1.12;

/// Convert image bytes to black-and-white JPEG:
/// resize to at most 800px wide, grayscale, raise contrast slightly.
pub fn to_bw_jpeg(bytes: &[u8]) -> Result<Vec<u8>, image::ImageError> {
    let img = image::load_from_memory(bytes)?;
    let img = if img.width() > MAX_WIDTH {
        let h = ((img.height() as u64 * MAX_WIDTH as u64) / img.width() as u64).max(1) as u32;
        img.resize_exact(MAX_WIDTH, h, FilterType::Lanczos3)
    } else {
        img
    };
    let mut gray = img.to_luma8();
    for px in gray.pixels_mut() {
        let v = (px.0[0] as f32 - 128.0) * CONTRAST + 128.0;
        px.0[0] = v.clamp(0.0, 255.0) as u8;
    }
    let mut out = Vec::new();
    gray.write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizes_and_grayscales() {
        let img = image::RgbImage::from_fn(1600, 800, |x, _| {
            image::Rgb([(x % 256) as u8, 40, 200])
        });
        let mut src = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut src), ImageFormat::Png)
            .unwrap();

        let out = to_bw_jpeg(&src).unwrap();
        let decoded = image::load_from_memory_with_format(&out, ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8();
        assert_eq!(decoded.width(), MAX_WIDTH);
        assert_eq!(decoded.height(), 400);
        for p in decoded.pixels() {
            assert!(p[0].abs_diff(p[1]) <= 3 && p[1].abs_diff(p[2]) <= 3);
        }
    }
}
