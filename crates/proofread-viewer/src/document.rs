//! The pages of two PDF files, compared as they look.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::RgbaImage;
use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::{Change, MAX_PICTURE_BYTES, Part, Picture, PicturePair, Row, ViewerAnswer, size_words};

/// After this the pages drawn so far are what is compared.
const DRAW_FOR: Duration = Duration::from_secs(10);

/// One page cannot be stopped while it is drawn. It is left behind after this.
const WAIT_FOR: Duration = Duration::from_secs(20);

/// A file may nest what is on a page as deep as it likes.
const STACK: usize = 16 * 1024 * 1024;

const MOST_PAGES: usize = 500;
const MOST_SHOWN: usize = 8;

/// Pixels for each point of a page: to tell two apart, and to be looked at.
const TO_COMPARE: f32 = 1.;
const TO_SHOW: f32 = 1.5;

/// Pixels on the longer side of a page, whatever size the file gives it.
const MOST_ACROSS: f32 = 3000.;

/// Whether a file of this name is shown page by page.
pub fn is_document(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .is_some_and(|(stem, extension)| !stem.is_empty() && extension.eq_ignore_ascii_case("pdf"))
}

/// Works until it is done or `stopped`: not for the thread that draws. A side
/// that is not there is `None`. The error is a sentence.
pub fn compare_documents(
    original: Option<Vec<u8>>,
    modified: Option<Vec<u8>>,
    stopped: &Arc<AtomicBool>,
) -> Result<ViewerAnswer, String> {
    for side in [&original, &modified].into_iter().flatten() {
        if side.len() > MAX_PICTURE_BYTES {
            return Err(format!(
                "It is {}; PDF files up to {} are shown.",
                size_words(side.len() as u64),
                size_words(MAX_PICTURE_BYTES as u64)
            ));
        }
    }
    let stopped = Arc::clone(stopped);
    let (answer, answered) = mpsc::channel();
    thread::Builder::new()
        .name("proofread-pdf".to_owned())
        .stack_size(STACK)
        .spawn(move || answer.send(compare(original, modified, &stopped, DRAW_FOR)))
        .map_err(|error| format!("The pages cannot be drawn: {error}."))?;
    match answered.recv_timeout(WAIT_FOR) {
        Ok(answer) => answer,
        Err(mpsc::RecvTimeoutError::Timeout) => Err("Its pages take too long to draw.".to_owned()),
        // What the library cannot bear ends its thread, and no more than that.
        Err(mpsc::RecvTimeoutError::Disconnected) => Err("Its pages cannot be drawn.".to_owned()),
    }
}

struct Side<'a> {
    pdf: Option<&'a Pdf>,
    cache: RenderCache<'a>,
    /// What each page drawn so far looks like.
    looks: Vec<u64>,
}

impl<'a> Side<'a> {
    fn new(pdf: Option<&'a Pdf>) -> Self {
        Self {
            pdf,
            cache: RenderCache::new(),
            looks: Vec::new(),
        }
    }

    fn pages(&self) -> usize {
        self.pdf.map_or(0, |pdf| pdf.pages().len())
    }

    fn draw(&self, page: usize, scale: f32) -> Option<(RgbaImage, f32, f32)> {
        let page = self.pdf?.pages().get(page)?;
        let (width, height) = page.render_dimensions();
        let longest = width.max(height);
        if !longest.is_finite() || width < 1. || height < 1. {
            return None;
        }
        let scale = scale.min(MOST_ACROSS / longest);
        // No less than a pixel across, however narrow the page.
        let across = |length: f32| scale.max(1.01 / length);
        let pixels = render(
            page,
            &self.cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: across(width),
                y_scale: across(height),
                bg_color: WHITE,
            },
        );
        let (across, down) = (u32::from(pixels.width()), u32::from(pixels.height()));
        // On white, so that no pixel is see-through.
        let image = RgbaImage::from_raw(across, down, pixels.data_as_u8_slice().to_vec())?;
        Some((image, width, height))
    }

    fn look_at_next(&mut self) {
        let mut look = DefaultHasher::new();
        if let Some((image, ..)) = self.draw(self.looks.len(), TO_COMPARE) {
            (image.dimensions(), image.as_raw()).hash(&mut look);
        }
        self.looks.push(look.finish());
    }

    fn picture(&self, page: Option<usize>) -> Option<Result<Picture, String>> {
        page.map(|page| {
            self.draw(page, TO_SHOW)
                .map(|(image, width, height)| Picture::of_page(image, width, height))
                .ok_or_else(|| "The page has no size to be shown at.".to_owned())
        })
    }
}

fn open(bytes: Option<Vec<u8>>) -> Result<Option<Pdf>, String> {
    bytes
        .map(|bytes| {
            Pdf::new(bytes).map_err(|error| match error {
                LoadPdfError::Decryption(_) => "It is locked with a password.".to_owned(),
                LoadPdfError::Invalid => "It cannot be read as a PDF.".to_owned(),
            })
        })
        .transpose()
}

fn compare(
    original: Option<Vec<u8>>,
    modified: Option<Vec<u8>>,
    stopped: &AtomicBool,
    draw_for: Duration,
) -> Result<ViewerAnswer, String> {
    let ends = Instant::now() + draw_for;
    let is_over = || Instant::now() >= ends || stopped.load(Ordering::Relaxed);
    let (original, modified) = (open(original)?, open(modified)?);
    let (mut old, mut new) = (Side::new(original.as_ref()), Side::new(modified.as_ref()));
    let pages = old.pages().max(new.pages());
    let most = pages.min(MOST_PAGES);
    let mut looked = 0;
    // Page by page on both sides, so that what there is time for is the same
    // stretch of both.
    while looked < most && (looked == 0 || !is_over()) {
        for side in [&mut old, &mut new] {
            if looked < side.pages() {
                side.look_at_next();
            }
        }
        looked += 1;
    }

    let mut pairs = pairs(&old.looks, &new.looks);
    let is_cut_short = looked < pages;
    if is_cut_short {
        // Where the drawing ended says nothing of what is after it.
        while original.is_some()
            && modified.is_some()
            && pairs
                .last()
                .is_some_and(|(old, new)| old.is_none() != new.is_none())
        {
            pairs.pop();
        }
    }
    let differing: Vec<_> = pairs
        .iter()
        .copied()
        .filter(|pair| !matches!(pair, (Some(a), Some(b)) if old.looks[*a] == new.looks[*b]))
        .collect();

    let mut parts = Vec::new();
    for (before, after) in differing.iter().copied().take(MOST_SHOWN) {
        if !parts.is_empty() && is_over() {
            break;
        }
        let title = match (before, after) {
            (Some(before), Some(after)) if before != after => {
                format!("Page {}, before {}", after + 1, before + 1)
            }
            (_, Some(after)) => format!("Page {}", after + 1),
            (Some(before), None) => format!("Page {} before", before + 1),
            (None, None) => continue,
        };
        parts.push(Part::Pictures {
            title: Some(title),
            pair: Arc::new(PicturePair::of(old.picture(before), new.picture(after))),
        });
    }
    let mut rest = Vec::new();
    if differing.len() > parts.len() {
        rest.push(format!(
            "and {}",
            count(differing.len() - parts.len(), "more page")
        ));
    }
    if is_cut_short {
        rest.push(match looked {
            1 => "Only the first page was compared".to_owned(),
            looked => format!("Only the first {looked} pages were compared"),
        });
    }
    if !rest.is_empty() {
        let rows = rest.into_iter().map(|text| Row {
            text,
            change: Change::Same,
            note: None,
        });
        parts.push(Part::Rows {
            title: None,
            rows: rows.collect(),
        });
    }
    let summary = match (&original, &modified) {
        (None, _) => format!("Added, {}", count(new.pages(), "page")),
        (_, None) => format!("Removed, {}", count(old.pages(), "page")),
        _ => summary(&differing, new.pages()),
    };
    Ok(ViewerAnswer { summary, parts })
}

type PagePair = (Option<usize>, Option<usize>);

/// Every page of both, in order. A page put in does not set those after it
/// against the wrong ones.
fn pairs(old: &[u64], new: &[u64]) -> Vec<PagePair> {
    let mut pairs = Vec::new();
    for step in capture_diff_slices(Algorithm::Myers, old, new) {
        let (removed, added) = (step.old_range(), step.new_range());
        let both = removed.len().min(added.len());
        debug_assert!(both == 0 || matches!(step, DiffOp::Equal { .. } | DiffOp::Replace { .. }));
        pairs.extend((0..both).map(|at| (Some(removed.start + at), Some(added.start + at))));
        pairs.extend(removed.skip(both).map(|at| (Some(at), None)));
        pairs.extend(added.skip(both).map(|at| (None, Some(at))));
    }
    pairs
}

fn summary(differing: &[PagePair], pages: usize) -> String {
    let of = |kind: fn(&PagePair) -> bool| differing.iter().filter(|pair| kind(pair)).count();
    let changed = of(|pair| matches!(pair, (Some(_), Some(_))));
    let added = of(|pair| matches!(pair, (None, _)));
    let removed = of(|pair| matches!(pair, (_, None)));
    let mut said = Vec::new();
    if changed > 0 {
        said.push(format!("{changed} of {} changed", count(pages, "page")));
    }
    if added > 0 {
        said.push(format!("{} added", count(added, "page")));
    }
    if removed > 0 {
        said.push(format!("{} removed", count(removed, "page")));
    }
    if said.is_empty() {
        return "No page looks different".to_owned();
    }
    said.join(", ")
}

fn count(many: usize, one: &str) -> String {
    let plural = if many == 1 { "" } else { "s" };
    format!("{many} {one}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page for each text, 200 points wide and 100 high.
    fn pdf(pages: &[&str]) -> Vec<u8> {
        let kids: Vec<_> = (0..pages.len())
            .map(|at| format!("{} 0 R", 4 + at * 2))
            .collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                pages.len()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        for (at, text) in pages.iter().enumerate() {
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents {} 0 R \
                 /Resources << /Font << /F 3 0 R >> >> >>",
                5 + at * 2
            ));
            let drawn = format!("BT /F 24 Tf 20 40 Td ({text}) Tj ET");
            objects.push(format!(
                "<< /Length {} >>\nstream\n{drawn}\nendstream",
                drawn.len()
            ));
        }
        let mut file = "%PDF-1.4\n".to_owned();
        let mut starts = Vec::new();
        for (at, object) in objects.iter().enumerate() {
            starts.push(file.len());
            file += &format!("{} 0 obj\n{object}\nendobj\n", at + 1);
        }
        let table = file.len();
        file += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for start in starts {
            file += &format!("{start:010} 00000 n \n");
        }
        file += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
            objects.len() + 1
        );
        file.into_bytes()
    }

    fn compared(original: Option<&[&str]>, modified: Option<&[&str]>) -> (String, Vec<String>) {
        let answer = compare_documents(original.map(pdf), modified.map(pdf), &Arc::default())
            .expect("an answer");
        let parts = answer.parts.iter().flat_map(|part| match part {
            Part::Pictures { title, pair } => {
                let sides = [pair.original(), pair.modified()];
                let drawn = sides.map(|side| side.picture().map_or("-".to_owned(), Picture::facts));
                vec![format!(
                    "{}: {}",
                    title.as_ref().expect("a title"),
                    drawn.join(", ")
                )]
            }
            Part::Rows { rows, .. } => rows.iter().map(|row| row.text.clone()).collect(),
            other => panic!("pages: {other:?}"),
        });
        let parts = parts.collect();
        (answer.summary, parts)
    }

    const SIZE: &str = "200 × 100 pt";

    #[test]
    fn the_pages_that_look_different_are_shown() {
        let (summary, parts) =
            compared(Some(&["one", "two", "three"]), Some(&["one", "2", "three"]));
        assert_eq!(summary, "1 of 3 pages changed");
        assert_eq!(parts, [format!("Page 2: {SIZE}, {SIZE}")]);
        let (summary, parts) = compared(Some(&["one"]), Some(&["one"]));
        assert_eq!(
            (summary.as_str(), parts.len()),
            ("No page looks different", 0)
        );
    }

    #[test]
    fn a_page_put_in_does_not_change_those_after_it() {
        let (summary, parts) = compared(Some(&["a", "b", "c"]), Some(&["new", "a", "b", "d"]));
        assert_eq!(summary, "1 of 4 pages changed, 1 page added");
        assert_eq!(
            parts,
            [
                format!("Page 1: -, {SIZE}"),
                format!("Page 4, before 3: {SIZE}, {SIZE}")
            ]
        );
    }

    #[test]
    fn a_new_document_shows_its_first_pages() {
        let (summary, parts) = compared(None, Some(&["page"; 10]));
        assert_eq!(summary, "Added, 10 pages");
        assert_eq!(parts.len(), MOST_SHOWN + 1);
        assert_eq!(parts[MOST_SHOWN], "and 2 more pages");
        assert_eq!(compared(Some(&["a"]), None).0, "Removed, 1 page");
    }

    #[test]
    fn what_there_was_no_time_for_is_said_and_not_guessed_at() {
        let (old, new) = (pdf(&["a", "b", "c"]), pdf(&["z", "b"]));
        let answer = compare(
            Some(old),
            Some(new),
            &AtomicBool::new(false),
            Duration::ZERO,
        )
        .expect("an answer");
        assert_eq!(answer.summary, "1 of 2 pages changed");
        assert!(matches!(&answer.parts[1], Part::Rows { rows, .. }
            if rows[0].text == "Only the first page was compared"));
    }

    #[test]
    fn what_is_no_pdf_says_so() {
        let refused = compare_documents(Some(b"%PDF-1.4 no".to_vec()), None, &Arc::default());
        assert_eq!(refused.unwrap_err(), "It cannot be read as a PDF.");
        assert!(is_document("docs/Manual.PDF"));
        assert!(!is_document("docs/.pdf"));
        assert!(!is_document("pdf"));
    }

    #[test]
    fn a_page_of_any_size_is_drawn_within_bounds() {
        let text = String::from_utf8(pdf(&["a"])).expect("text");
        for (size, drawn) in [("900000 900000", true), ("200 1", true), ("0 0", false)] {
            // The same length, so that the table of objects still holds.
            let sized = text.replace(
                "/MediaBox [0 0 200 100]",
                &format!("/MediaBox [0 0 {size}]"),
            );
            let answer = compare_documents(None, Some(sized.into_bytes()), &Arc::default())
                .expect("an answer");
            let Part::Pictures { pair, .. } = &answer.parts[0] else {
                panic!("a page");
            };
            assert!(
                pair.modified().picture().is_some() || !drawn,
                "{size}: {pair:?}"
            );
        }
    }
}
