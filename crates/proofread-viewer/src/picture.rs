use std::io::Cursor;
use std::sync::{Arc, LazyLock};

use image::{
    DynamicImage, Frame, ImageDecoder as _, ImageFormat, ImageReader, Limits, Rgba, RgbaImage,
};
use resvg::{tiny_skia, usvg};

use crate::{MAX_PICTURE_BYTES, size_words};

/// A side with more pixels than this in a row or a column is not decoded.
const MAX_SIDE: u32 = 16_384;

/// The memory one side may take while it is decoded.
const MAX_DECODED: u64 = 512 * 1024 * 1024;

/// Larger pictures are scaled down to this, on their longer side, to be drawn.
const MAX_DRAWN: u32 = 4096;

/// SVGs are drawn at twice their size, so that they stay sharp.
const SVG_SCALE: f32 = 2.;

const CHANGED: Rgba<u8> = Rgba([0xe5, 0x1c, 0x5b, 0xff]);

/// Whether a file of this name is shown as a picture.
pub fn is_picture(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && [
                "png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "svg", "apng",
            ]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// One decoded side.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pixels: Arc<RgbaImage>,
    width: f32,
    height: f32,
    format: &'static str,
    /// `None` for a page, which is a part of its file.
    bytes: Option<u64>,
    is_first_of_many: bool,
}

impl Picture {
    /// The size the file gives itself, which an SVG may give in parts of a pixel.
    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    /// `PNG · 640 × 480 · 12.0 KB`
    pub fn facts(&self) -> String {
        let first = if self.is_first_of_many {
            " · first frame"
        } else {
            ""
        };
        let (width, height) = (self.width.round(), self.height.round());
        match self.bytes {
            Some(bytes) => format!(
                "{} · {width} × {height} · {}{first}",
                self.format,
                size_words(bytes)
            ),
            None => format!("{width} × {height} pt"),
        }
    }

    /// `width` and `height` are in points.
    pub(crate) fn of_page(pixels: RgbaImage, width: f32, height: f32) -> Self {
        Self {
            pixels: Arc::new(pixels),
            width,
            height,
            format: "Page",
            bytes: None,
            is_first_of_many: false,
        }
    }

    pub fn frame(&self) -> Frame {
        drawn(&self.pixels)
    }

    fn decode(path: &str, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_PICTURE_BYTES {
            return Err(format!(
                "It is {}; pictures up to {} are shown.",
                size_words(bytes.len() as u64),
                size_words(MAX_PICTURE_BYTES as u64)
            ));
        }
        if bytes.starts_with(b"version https://git-lfs.github.com/spec/") {
            return Err("It is kept in Git LFS, and the commit holds only a pointer to it.".into());
        }
        let is_svg = path
            .rsplit_once('.')
            .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("svg"));
        if is_svg {
            Self::decode_svg(bytes)
        } else {
            Self::decode_raster(bytes)
        }
    }

    fn decode_raster(bytes: &[u8]) -> Result<Self, String> {
        let unreadable = |error: image::ImageError| match error {
            image::ImageError::Limits(_) => {
                format!("It has more pixels than can be shown ({MAX_SIDE} × {MAX_SIDE} at most).")
            }
            image::ImageError::Unsupported(_) => "It is not in a known picture format.".to_owned(),
            other => format!("It cannot be read as a picture: {other}."),
        };
        // By what is in the file, as a browser does: many files are misnamed.
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|error| format!("It cannot be read: {error}."))?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(MAX_DECODED);
        reader.limits(limits);
        let format = reader.format();
        let mut decoder = reader.into_decoder().map_err(unreadable)?;
        let orientation = decoder.orientation().map_err(unreadable)?;
        let mut decoded = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
        decoded.apply_orientation(orientation);
        let pixels = decoded.into_rgba8();
        Ok(Self {
            width: pixels.width() as f32,
            height: pixels.height() as f32,
            pixels: Arc::new(pixels),
            format: match format {
                Some(ImageFormat::Png) => "PNG",
                Some(ImageFormat::Jpeg) => "JPEG",
                Some(ImageFormat::Gif) => "GIF",
                Some(ImageFormat::WebP) => "WebP",
                Some(ImageFormat::Bmp) => "BMP",
                Some(ImageFormat::Ico) => "ICO",
                _ => "Picture",
            },
            bytes: Some(bytes.len() as u64),
            is_first_of_many: is_animated(format, bytes),
        })
    }

    fn decode_svg(bytes: &[u8]) -> Result<Self, String> {
        // `usvg` unpacks a gzipped file whole, however large it becomes.
        if bytes.starts_with(&[0x1f, 0x8b]) {
            return Err("It is a compressed SVG, which is not shown.".into());
        }
        let options = usvg::Options {
            fontdb: FONTS.clone(),
            // An SVG may name any file on this computer; none is read for it.
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_string: Box::new(|_, _| None),
                ..usvg::ImageHrefResolver::default()
            },
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_data(bytes, &options)
            .map_err(|error| format!("It cannot be read as an SVG: {error}."))?;
        let (width, height) = (tree.size().width(), tree.size().height());
        let scale = SVG_SCALE.min(MAX_DRAWN as f32 / width.max(height));
        let across = |length: f32| ((length * scale).ceil() as u32).clamp(1, MAX_DRAWN);
        let mut canvas = tiny_skia::Pixmap::new(across(width), across(height))
            .ok_or("It has no size to be shown at.")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut canvas.as_mut(),
        );
        let mut pixels = RgbaImage::new(canvas.width(), canvas.height());
        for (pixel, drawn) in pixels.pixels_mut().zip(canvas.pixels()) {
            let colour = drawn.demultiply();
            *pixel = Rgba([colour.red(), colour.green(), colour.blue(), colour.alpha()]);
        }
        Ok(Self {
            pixels: Arc::new(pixels),
            width,
            height,
            format: "SVG",
            bytes: Some(bytes.len() as u64),
            is_first_of_many: false,
        })
    }

    fn scaled(mut self, scale: f32) -> Self {
        if scale < 1. {
            let across = |length: u32| ((length as f32 * scale).round() as u32).max(1);
            self.pixels = Arc::new(image::imageops::thumbnail(
                &*self.pixels,
                across(self.pixels.width()),
                across(self.pixels.height()),
            ));
        }
        self
    }
}

/// Read once: a computer can have thousands.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

fn is_animated(format: Option<ImageFormat>, bytes: &[u8]) -> bool {
    use image::AnimationDecoder as _;
    let reader = Cursor::new(bytes);
    match format {
        Some(ImageFormat::Gif) => image::codecs::gif::GifDecoder::new(reader)
            .is_ok_and(|gif| gif.into_frames().take(2).filter(Result::is_ok).count() > 1),
        Some(ImageFormat::WebP) => {
            image::codecs::webp::WebPDecoder::new(reader).is_ok_and(|webp| webp.has_animation())
        }
        Some(ImageFormat::Png) => image::codecs::png::PngDecoder::new(reader)
            .is_ok_and(|png| png.is_apng().unwrap_or(false)),
        _ => false,
    }
}

/// The frame GPUI draws: its pixels go blue, green, red.
fn drawn(pixels: &RgbaImage) -> Frame {
    let mut pixels = pixels.clone();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Frame::new(pixels)
}

#[derive(Clone, Debug, PartialEq)]
pub enum PictureSide {
    /// The file is new, or gone.
    Missing,
    Shown(Picture),
    /// Why there is no picture, in a sentence.
    Problem(String),
}

impl PictureSide {
    /// `bytes` is what the side holds, why it could not be read, or `None` for
    /// a side that is not there.
    fn of(path: &str, bytes: Option<Result<&[u8], String>>) -> Self {
        match bytes {
            None => Self::Missing,
            Some(Err(problem)) => Self::Problem(problem),
            Some(Ok(bytes)) => match Picture::decode(path, bytes) {
                Ok(picture) => Self::Shown(picture),
                Err(problem) => Self::Problem(problem),
            },
        }
    }

    pub fn picture(&self) -> Option<&Picture> {
        match self {
            Self::Shown(picture) => Some(picture),
            _ => None,
        }
    }

    fn scaled(self, scale: f32) -> Self {
        match self {
            Self::Shown(picture) => Self::Shown(picture.scaled(scale)),
            other => other,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pixels: Arc<RgbaImage>,
    changed: u64,
    total: u64,
}

impl Difference {
    pub fn is_none(&self) -> bool {
        self.changed == 0
    }

    pub fn words(&self) -> String {
        if self.changed == 0 {
            return "No pixel differs".to_owned();
        }
        let share = self.changed as f64 * 100. / self.total as f64;
        if share < 0.1 {
            "Less than 0.1% of the pixels differ".to_owned()
        } else if self.changed == self.total {
            "Every pixel differs".to_owned()
        } else {
            // Rounding must not say that all of them differ.
            format!("{:.1}% of the pixels differ", share.min(99.9))
        }
    }

    pub fn frame(&self) -> Frame {
        drawn(&self.pixels)
    }

    /// Both lie with their top left corners on each other. What only one of
    /// them covers differs.
    fn between(original: &RgbaImage, modified: &RgbaImage) -> Self {
        let width = original.width().max(modified.width());
        let height = original.height().max(modified.height());
        let mut pixels = RgbaImage::new(width, height);
        let mut changed = 0;
        for (x, y, pixel) in pixels.enumerate_pixels_mut() {
            let before = original.get_pixel_checked(x, y);
            let after = modified.get_pixel_checked(x, y);
            let is_same = match (before, after) {
                // The colour of what cannot be seen is no difference.
                (Some(before), Some(after)) => before == after || (before[3] == 0 && after[3] == 0),
                // A corner that neither covers.
                (None, None) => true,
                _ => false,
            };
            if is_same {
                *pixel = after.map_or(Rgba([0; 4]), |after| faint(*after));
            } else {
                changed += 1;
                *pixel = CHANGED;
            }
        }
        Self {
            pixels: Arc::new(pixels),
            changed,
            total: u64::from(width) * u64::from(height),
        }
    }
}

/// What stays the same is there to find one's way by.
fn faint(Rgba([red, green, blue, alpha]): Rgba<u8>) -> Rgba<u8> {
    let grey =
        ((u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114) / 1000) as u8;
    Rgba([grey, grey, grey, alpha / 4])
}

#[derive(Clone, Debug, PartialEq)]
pub struct PicturePair {
    original: PictureSide,
    modified: PictureSide,
    difference: Option<Difference>,
}

impl PicturePair {
    /// Each side by its path, as a renamed file can change its kind.
    pub fn read(
        original: Option<(&str, Result<&[u8], String>)>,
        modified: Option<(&str, Result<&[u8], String>)>,
    ) -> Self {
        let side = |given: Option<(&str, Result<&[u8], String>)>| {
            let (path, bytes) = given.unzip();
            PictureSide::of(path.unwrap_or_default(), bytes)
        };
        Self::of_sides(side(original), side(modified))
    }

    /// Pictures already drawn, or why one could not be.
    pub(crate) fn of(
        original: Option<Result<Picture, String>>,
        modified: Option<Result<Picture, String>>,
    ) -> Self {
        let side = |given| match given {
            None => PictureSide::Missing,
            Some(Ok(picture)) => PictureSide::Shown(picture),
            Some(Err(problem)) => PictureSide::Problem(problem),
        };
        Self::of_sides(side(original), side(modified))
    }

    fn of_sides(original: PictureSide, modified: PictureSide) -> Self {
        // By the same scale, so that what lies on each other still does.
        let longest = [&original, &modified]
            .into_iter()
            .filter_map(PictureSide::picture)
            .map(|picture| picture.pixels.width().max(picture.pixels.height()))
            .max()
            .unwrap_or(1);
        let scale = MAX_DRAWN as f32 / longest as f32;
        let (original, modified) = (original.scaled(scale), modified.scaled(scale));
        let difference = original
            .picture()
            .zip(modified.picture())
            .map(|(before, after)| Difference::between(&before.pixels, &after.pixels));
        Self {
            original,
            modified,
            difference,
        }
    }

    pub fn original(&self) -> &PictureSide {
        &self.original
    }

    pub fn modified(&self) -> &PictureSide {
        &self.modified
    }

    /// Only of two pictures.
    pub fn difference(&self) -> Option<&Difference> {
        self.difference.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);

    fn png(width: u32, height: u32, colour: impl Fn(u32, u32) -> Rgba<u8>) -> Vec<u8> {
        let mut bytes = Vec::new();
        RgbaImage::from_fn(width, height, colour)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("a small picture is written");
        bytes
    }

    fn pair(path: &str, original: &[u8], modified: &[u8]) -> PicturePair {
        PicturePair::read(Some((path, Ok(original))), Some((path, Ok(modified))))
    }

    fn problem(side: &PictureSide) -> &str {
        match side {
            PictureSide::Problem(problem) => problem,
            other => panic!("not a problem: {other:?}"),
        }
    }

    #[test]
    fn a_picture_is_told_by_its_extension() {
        for path in ["a.png", "docs/Logo.SVG", "x/y.jpeg"] {
            assert!(is_picture(path), "{path}");
        }
        for path in ["png", ".png", "a.png/notes", "a.rs", "Cargo.lock"] {
            assert!(!is_picture(path), "{path}");
        }
    }

    #[test]
    fn the_pixels_that_differ_are_counted_and_marked() {
        let before = png(10, 10, |_, _| RED);
        let after = png(10, 10, |x, y| if x == 0 && y < 5 { BLUE } else { RED });
        let pair = pair("a.png", &before, &after);
        let difference = pair.difference().expect("two pictures");
        assert_eq!(difference.words(), "5.0% of the pixels differ");
        assert_eq!(difference.pixels.get_pixel(0, 0), &CHANGED);
        assert_ne!(difference.pixels.get_pixel(0, 5), &CHANGED);
        assert_eq!(
            pair.modified().picture().map(Picture::facts),
            Some(format!(
                "PNG · 10 × 10 · {}",
                size_words(after.len() as u64)
            ))
        );
    }

    #[test]
    fn what_only_one_side_covers_differs_and_a_corner_neither_covers_does_not() {
        let wide = png(4, 1, |_, _| RED);
        let tall = png(1, 4, |_, _| RED);
        let pair = pair("a.png", &wide, &tall);
        let difference = pair.difference().expect("two pictures");
        assert_eq!((difference.changed, difference.total), (6, 16));
    }

    #[test]
    fn the_same_pixels_in_other_bytes_are_no_difference() {
        let clear =
            |colour: Rgba<u8>| png(3, 3, move |_, _| Rgba([colour[0], colour[1], colour[2], 0]));
        let pair = pair("a.png", &clear(RED), &clear(BLUE));
        let difference = pair.difference().expect("two pictures");
        assert!(difference.is_none(), "nothing of either can be seen");
        assert_eq!(difference.words(), "No pixel differs");
    }

    #[test]
    fn a_side_that_is_missing_or_broken_leaves_the_other_shown() {
        let good = png(2, 2, |_, _| RED);
        let added = PicturePair::read(None, Some(("a.png", Ok(&good))));
        assert_eq!(added.original(), &PictureSide::Missing);
        assert!(added.modified().picture().is_some());
        assert!(added.difference().is_none());

        let broken = pair("a.png", &good[..good.len() / 2], &good);
        assert!(problem(broken.original()).starts_with("It cannot be read as a picture"));
        assert!(broken.modified().picture().is_some());

        let pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:0\nsize 1\n";
        assert!(problem(pair("a.png", pointer, &good).original()).contains("Git LFS"));
    }

    #[test]
    fn a_picture_that_claims_a_huge_size_is_refused_before_it_is_decoded() {
        let mut bytes = png(2, 2, |_, _| RED);
        // The width in the header, and the checksum that has to go with it.
        bytes[16..20].copy_from_slice(&2_000_000_u32.to_be_bytes());
        let sum = crc(&bytes[12..29]);
        bytes[29..33].copy_from_slice(&sum.to_be_bytes());
        let refused = pair("a.png", &bytes, &bytes);
        assert!(
            problem(refused.original()).contains("more pixels"),
            "{:?}",
            refused.original()
        );
    }

    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(u32::MAX, |mut sum, byte| {
            sum ^= u32::from(*byte);
            for _ in 0..8 {
                sum = (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg());
            }
            sum
        })
    }

    #[test]
    fn a_larger_picture_is_scaled_with_the_other_and_keeps_its_size_in_words() {
        let large = png(MAX_DRAWN * 2, 4, |_, _| RED);
        let small = png(MAX_DRAWN, 4, |_, _| RED);
        let pair = pair("a.png", &large, &small);
        let [before, after] = [pair.original(), pair.modified()].map(|side| {
            let picture = side.picture().expect("shown");
            (picture.pixels.width(), picture.width())
        });
        assert_eq!(before, (MAX_DRAWN, (MAX_DRAWN * 2) as f32));
        assert_eq!(after, (MAX_DRAWN / 2, MAX_DRAWN as f32));
    }

    fn svg(inside: &str) -> Vec<u8> {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="20" height="10">{inside}</svg>"#
        )
        .into_bytes()
    }

    #[test]
    fn an_svg_is_drawn_and_compared_as_a_picture() {
        let half = svg(r#"<rect width="10" height="10" fill="red"/>"#);
        let pair = pair("a.svg", &svg(""), &half);
        let difference = pair.difference().expect("two pictures");
        assert_eq!(difference.words(), "50.0% of the pixels differ");
        let picture = pair.modified().picture().expect("shown");
        assert!(picture.facts().starts_with("SVG · 20 × 10 · "));
    }

    #[test]
    fn an_svg_reads_no_file_it_names() {
        let folder = std::env::temp_dir().join(format!("proofread-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let file = folder.join("secret.png");
        std::fs::write(&file, png(20, 10, |_, _| RED)).expect("a picture");
        let naming = svg(&format!(
            r#"<image width="20" height="10" xlink:href="{}"/>"#,
            file.display()
        ));
        let pair = pair("a.svg", &svg(""), &naming);
        std::fs::remove_dir_all(&folder).expect("removed");
        assert!(pair.difference().expect("two pictures").is_none());
    }

    #[test]
    fn a_compressed_svg_is_not_unpacked() {
        let pair = pair("a.svg", &[0x1f, 0x8b, 8, 0], &svg(""));
        assert!(problem(pair.original()).contains("compressed"));
    }
}
