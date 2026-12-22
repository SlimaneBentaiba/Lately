use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use std::io::Cursor;

/// Two times the smallest phone display width (360 CSS px).
/// Smaller images would be stretched on screen, so they are rejected.
pub const MIN_WIDTH: u32 = 720;
/// Largest cached hero width. Images larger than this are decoded down to it.
/// Images are never upscaled.
pub const MAX_WIDTH: u32 = 1600;
pub const JPEG_QUALITY: u8 = 88;

/// Decode an image and prepare a natural-color JPEG for display.
/// Returns `Ok(None)` when the image is too small for the hero frame.
pub fn prepare_jpeg(bytes: &[u8]) -> Result<Option<Vec<u8>>, image::ImageError> {
    let img = image::load_from_memory(bytes)?;
    if img.width() < MIN_WIDTH {
        return Ok(None);
    }
    let img = if img.width() > MAX_WIDTH {
        let h = ((img.height() as u64 * MAX_WIDTH as u64) / img.width() as u64).max(1) as u32;
        img.resize_exact(MAX_WIDTH, h, FilterType::Lanczos3)
    } else {
        img
    };
    let rgb = img.to_rgb8();
    let mut out = Vec::new();
    let mut cur = Cursor::new(&mut out);
    let mut enc = JpegEncoder::new_with_quality(&mut cur, JPEG_QUALITY);
    enc.encode_image(&image::DynamicImage::ImageRgb8(rgb))?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(width, height, |x, _| {
            image::Rgb([(x % 256) as u8, 40, 200])
        });
        let mut src = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut src), image::ImageFormat::Png)
            .unwrap();
        src
    }

    #[test]
    fn rejects_small_images() {
        let src = png_of(300, 200);
        assert!(prepare_jpeg(&src).unwrap().is_none());
    }

    #[test]
    fn keeps_natural_color_and_does_not_upscale() {
        let src = png_of(1000, 500);
        let out = prepare_jpeg(&src).unwrap().unwrap();
        let decoded = image::load_from_memory(&out).unwrap().to_rgb8();
        assert_eq!(decoded.width(), 1000);
        assert_eq!(decoded.height(), 500);
        // Natural color: blue channel stays far above red/green.
        let p = decoded.get_pixel(10, 10);
        assert!(p[2] > 150 && p[0] < 80);
    }

    #[test]
    fn resizes_large_images_down() {
        let src = png_of(3200, 1600);
        let out = prepare_jpeg(&src).unwrap().unwrap();
        let decoded = image::load_from_memory(&out).unwrap().to_rgb8();
        assert_eq!(decoded.width(), MAX_WIDTH);
        assert_eq!(decoded.height(), MAX_WIDTH / 2);
    }
}
