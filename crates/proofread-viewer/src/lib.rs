//! What a changed file can be shown as beside its text.
//!
//! All of it takes bytes nobody has vetted: a picture or a PDF out of a
//! repository, and the answer of a plugin. Everything here is bounded, and runs on whichever
//! thread the caller gives it.

mod answer;
mod document;
mod picture;
mod text;

pub use answer::{Change, Node, Part, Row, TableRow, ViewerAnswer};
pub use document::{compare_documents, is_document};
pub use image::Frame;
pub use picture::{Difference, Picture, PicturePair, PictureSide, is_picture};
pub use text::{TextDiff, TextLine};

/// A picture or a PDF larger than this is not read.
pub const MAX_PICTURE_BYTES: usize = 16 * 1024 * 1024;

/// A side larger than this is not handed to a plugin's viewer.
pub const MAX_VIEWER_SIDE_BYTES: usize = 4 * 1024 * 1024;

/// What a viewer may answer, as JSON.
pub const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// `1.4 MB`, in the units a file manager uses.
pub fn size_words(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KB", "MB", "GB"];
    if bytes < 1000 {
        return if bytes == 1 {
            "1 byte".to_owned()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut size = bytes as f64 / 1000.;
    let mut unit = 0;
    while size >= 999.95 && unit + 1 < UNITS.len() {
        size /= 1000.;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::size_words;

    #[test]
    fn a_size_is_said_in_the_unit_that_fits_it() {
        let said = [1, 999, 1000, 1_440_000, 999_960, 5_000_000_000].map(size_words);
        assert_eq!(
            said,
            [
                "1 byte",
                "999 bytes",
                "1.0 KB",
                "1.4 MB",
                "1.0 MB",
                "5.0 GB"
            ]
        );
    }
}
