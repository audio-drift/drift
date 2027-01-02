//! The window's background picture: a picture from disk or the cover of the
//! track playing, made small enough to keep Drift's memory low and blurred
//! as the theme or the user asks. Slow work; the window runs it on a thread
//! of its own and shows the result when it is done.

use std::path::Path;

use image::{DynamicImage, ImageReader, Limits, imageops::FilterType};

use crate::Cover;

/// A picture's longest side at most, when it is sharp.
const MAX_SIDE: u32 = 1920;
/// A blurred picture's longest side at most: the blur takes away what more would show.
const MAX_BLURRED_SIDE: u32 = 960;
/// The window width the blur is measured against: Drift's own preferred width.
const WINDOW_WIDTH: f32 = 720.0;
/// Pictures larger than this aren't opened.
const MAX_FILE: u64 = 64 << 20;

/// A picture ready for the window, RGBA (not premultiplied), row by row.
#[derive(Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The longest side of what the glass is made of: it is as smooth as frosted glass, so little is enough.
const FROST_SIDE: u32 = 64;
/// How far that is blurred, in its own pixels: about a tenth of the window.
const FROST_BLUR: f32 = 5.0;
/// How much stronger its colours are than the picture's.
const FROST_COLOUR: f32 = 1.5;

/// The background picture as it shows through frosted glass: small, blurred far more and with stronger colours.
/// RGBA (not premultiplied), 0 to 255.
#[derive(Debug, Clone, PartialEq)]
pub struct Frost {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[f32; 4]>,
}

/// What of a picture shows through frosted glass; `None` for an empty one.
pub fn frost(picture: &Picture) -> Option<Frost> {
    let longest = picture.width.max(picture.height);
    let side = |v: u32| (v * FROST_SIDE / longest.max(FROST_SIDE)).max(1);
    let image = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(picture.width, picture.height, &picture.rgba[..])?;
    if longest == 0 {
        return None;
    }
    let small = image::imageops::thumbnail(&image, side(picture.width), side(picture.height));
    let small = image::imageops::fast_blur(&small, FROST_BLUR);
    let rgba = small.pixels().map(|p| {
        let [r, g, b, a] = p.0.map(f32::from);
        let grey = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let stronger = |v: f32| (grey + (v - grey) * FROST_COLOUR).clamp(0.0, 255.0);
        [stronger(r), stronger(g), stronger(b), a]
    });
    Some(Frost { width: small.width() as usize, height: small.height() as usize, rgba: rgba.collect() })
}

/// The extensions a background picture can have.
pub const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

/// A picture from disk, `blur` pixels of the window blurred.
pub fn load(path: &Path, blur: u32) -> Result<Picture, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE {
        return Err(format!("{} is larger than 64 MB", path.display()));
    }
    let mut reader =
        ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(512 << 20);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?;
    Ok(finish(image, blur))
}

/// The track's cover, `blur` pixels of the window blurred.
pub fn from_cover(cover: &Cover, blur: u32) -> Option<Picture> {
    let image = image::RgbaImage::from_raw(cover.side, cover.side, cover.rgba.clone())?;
    Some(finish(DynamicImage::ImageRgba8(image), blur))
}

fn finish(image: DynamicImage, blur: u32) -> Picture {
    let longest = image.width().max(image.height());
    let max = if blur > 0 { MAX_BLURRED_SIDE } else { MAX_SIDE };
    let image = if longest > max { image.resize(max, max, FilterType::Triangle) } else { image };
    let mut rgba = image.into_rgba8();
    if blur > 0 {
        // As much of the picture as the window's blur covers, the picture filling the window's width.
        let sigma = blur as f32 * rgba.width().max(rgba.height()) as f32 / WINDOW_WIDTH / 2.0;
        if sigma >= 0.5 {
            rgba = image::imageops::fast_blur(&rgba, sigma);
        }
    }
    Picture { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_and_blurs() {
        let mut big = image::RgbaImage::new(2400, 600);
        big.put_pixel(1200, 300, image::Rgba([255, 255, 255, 255]));
        let path = std::env::temp_dir().join(format!("drift-backdrop-{}.png", std::process::id()));
        big.save(&path).unwrap();
        let sharp = load(&path, 0).unwrap();
        assert_eq!((sharp.width, sharp.height), (1920, 480));
        let blurred = load(&path, 24).unwrap();
        assert_eq!((blurred.width, blurred.height), (960, 240));
        assert_eq!(blurred.rgba.len(), 960 * 240 * 4);
        let _ = std::fs::remove_file(&path);
        assert!(load(&path, 0).is_err());

        let cover = Cover { side: 4, rgba: vec![200; 64] };
        let picture = from_cover(&cover, 0).unwrap();
        assert_eq!((picture.width, picture.height, picture.rgba.len()), (4, 4, 64));
        assert!(from_cover(&Cover { side: 4, rgba: vec![0; 3] }, 0).is_none());
    }

    #[test]
    fn frost_is_small_and_smooth() {
        // Red on the left, blue on the right.
        let rgba = (0..200 * 100).flat_map(|i| if i % 200 < 100 { [200, 40, 40, 255] } else { [40, 40, 200, 255] });
        let picture = Picture { width: 200, height: 100, rgba: rgba.collect() };
        let frost = frost(&picture).unwrap();
        assert_eq!((frost.width, frost.height, frost.rgba.len()), (64, 32, 64 * 32));
        let row = &frost.rgba[..64];
        assert!(row[0][0] > row[63][0] + 100.0 && row[63][2] > row[0][2] + 100.0, "{:?} {:?}", row[0], row[63]);
        assert!(row.windows(2).all(|two| (two[0][0] - two[1][0]).abs() < 30.0), "a hard edge");

        // Smaller than that, it stays as it is; with no pixels there is none.
        let tiny = Picture { width: 4, height: 2, rgba: vec![200; 32] };
        assert_eq!(super::frost(&tiny).map(|f| (f.width, f.height)), Some((4, 2)));
        assert_eq!(super::frost(&Picture { width: 0, height: 0, rgba: vec![] }), None);
    }
}
