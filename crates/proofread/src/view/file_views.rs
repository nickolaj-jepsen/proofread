//! Pictures, PDF files and plugins' file viewers: what each file near the view is read
//! for, away from the thread that draws.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use proofread_comparison::{ComparisonId, Content, FileId, FileSide};
use proofread_extensions::FileViewer;
use proofread_git::{WholeSide, read_whole_side};
use proofread_ui_reader::answer::{AnswerView, PreparedAnswer};
use proofread_ui_reader::detail::{FileView, FileViews, ShownView};
use proofread_ui_reader::picture::{PictureView, PreparedPictures};
use proofread_viewer::{
    MAX_PICTURE_BYTES, MAX_VIEWER_SIDE_BYTES, PicturePair, ViewerAnswer, compare_documents,
    is_document, is_picture, size_words,
};

use super::*;

type ViewKey = (ComparisonId, FileId);

const READS_AT_ONCE: usize = 2;

/// A picture keeps all its pixels: those looked at longest ago are read again
/// when the reviewer comes back to them.
const VIEWS_KEPT: usize = 32;

#[derive(Clone, Debug, PartialEq)]
enum Viewer {
    Picture,
    Document,
    Plugin(FileViewer),
}

impl Viewer {
    fn title(&self) -> String {
        match self {
            Self::Picture => "Picture".to_owned(),
            Self::Document => "PDF".to_owned(),
            Self::Plugin(viewer) => viewer.title().to_owned(),
        }
    }

    fn most_bytes(&self) -> usize {
        match self {
            Self::Picture | Self::Document => MAX_PICTURE_BYTES,
            Self::Plugin(_) => MAX_VIEWER_SIDE_BYTES,
        }
    }
}

/// Where the bytes of one side come from.
#[derive(Clone, Debug, PartialEq)]
enum Bytes {
    Missing,
    Held(Content),
    Whole(PathBuf, WholeSide),
    /// Why they cannot be had, in a sentence.
    Refused(String),
}

impl Bytes {
    fn read(self, most: usize) -> Option<Result<Vec<u8>, String>> {
        match self {
            Self::Missing => None,
            Self::Held(content) => Some(Ok(content.bytes().to_vec())),
            Self::Whole(repository, side) => Some(
                read_whole_side(repository, &side, most)
                    .map_err(|problem| problem.message().to_owned()),
            ),
            Self::Refused(problem) => Some(Err(problem)),
        }
    }
}

/// What a view is made from. The same thing is not read twice.
#[derive(Clone, Debug, PartialEq)]
struct Request {
    viewer: Viewer,
    path: String,
    original: (String, Bytes),
    modified: (String, Bytes),
    /// Where the comparison is held: what is on disk has no name that changes
    /// with it, but a changed file brings another comparison.
    read_for: Option<usize>,
}

enum Prepared {
    Failed(String),
    Picture(PreparedPictures),
    Answer(PreparedAnswer),
}

impl Prepared {
    fn of(answer: Result<ViewerAnswer, String>) -> Self {
        match answer {
            Ok(answer) => Self::Answer(PreparedAnswer::new(answer)),
            Err(problem) => Self::Failed(problem),
        }
    }
}

impl Request {
    fn prepare(self, stopped: &Arc<AtomicBool>) -> Prepared {
        let most = self.viewer.most_bytes();
        let (original_path, original) = self.original;
        let (modified_path, modified) = self.modified;
        let (original, modified) = (original.read(most), modified.read(most));
        match self.viewer {
            Viewer::Picture => {
                let pair = PicturePair::read(
                    original
                        .as_ref()
                        .map(|side| (original_path.as_str(), as_given(side))),
                    modified
                        .as_ref()
                        .map(|side| (modified_path.as_str(), as_given(side))),
                );
                Prepared::Picture(PreparedPictures::new(&pair))
            }
            Viewer::Document => {
                let answer = original.transpose().and_then(|original| {
                    compare_documents(original, modified.transpose()?, stopped)
                });
                Prepared::of(answer)
            }
            Viewer::Plugin(viewer) => {
                let answer = original.transpose().and_then(|original| {
                    let modified = modified.transpose()?;
                    viewer.compare(
                        &self.path,
                        original.as_deref(),
                        modified.as_deref(),
                        stopped,
                    )
                });
                Prepared::of(answer)
            }
        }
    }
}

fn as_given(side: &Result<Vec<u8>, String>) -> Result<&[u8], String> {
    side.as_deref().map_err(Clone::clone)
}

/// Stops a viewer's work when nothing waits for it any more.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

enum Stage {
    Waiting,
    Reading { _stop: Stop, _task: Task<()> },
    Done(FileView),
}

struct Asked {
    request: Request,
    stage: Stage,
    /// When it was last near the view.
    seen: u64,
}

#[derive(Default)]
pub(super) struct Views {
    asked: HashMap<ViewKey, Asked>,
    clock: u64,
}

impl Views {
    fn shown(&self) -> FileViews {
        let view = |asked: &Asked| ShownView {
            title: asked.request.viewer.title(),
            view: match &asked.stage {
                Stage::Waiting | Stage::Reading { .. } => FileView::Reading,
                Stage::Done(view) => view.clone(),
            },
        };
        let asked = self.asked.iter();
        asked.map(|(key, it)| (key.clone(), view(it))).collect()
    }

    fn reading(&self) -> usize {
        let stages = self.asked.values().map(|asked| &asked.stage);
        stages
            .filter(|stage| matches!(stage, Stage::Reading { .. }))
            .count()
    }

    /// Takes what the files near the view need, nearest first, and gives back
    /// what to start on now.
    fn want(
        &mut self,
        comparison: &ComparisonId,
        near: Vec<(FileId, Option<Request>)>,
    ) -> Vec<(ViewKey, Request)> {
        self.clock += 1;
        self.asked.retain(|(shown, _), _| shown == comparison);
        let mut order = Vec::new();
        for (file, request) in near {
            let key = (comparison.clone(), file);
            let Some(request) = request else {
                self.asked.remove(&key);
                continue;
            };
            match self.asked.get_mut(&key) {
                Some(asked) if asked.request == request => asked.seen = self.clock,
                _ => {
                    let asked = Asked {
                        request,
                        stage: Stage::Waiting,
                        seen: self.clock,
                    };
                    self.asked.insert(key.clone(), asked);
                }
            }
            order.push(key);
        }
        // What was passed over before it was read is not read.
        let clock = self.clock;
        self.asked
            .retain(|_, asked| asked.seen == clock || matches!(asked.stage, Stage::Done(_)));
        let mut seen: Vec<u64> = self.asked.values().map(|asked| asked.seen).collect();
        if seen.len() > VIEWS_KEPT {
            seen.sort_unstable_by(|a, b| b.cmp(a));
            let let_go = seen[VIEWS_KEPT];
            self.asked
                .retain(|_, asked| asked.seen == clock || asked.seen > let_go);
        }
        let room = READS_AT_ONCE.saturating_sub(self.reading());
        order
            .into_iter()
            .filter_map(|key| {
                let asked = self.asked.get(&key)?;
                matches!(asked.stage, Stage::Waiting).then(|| (key, asked.request.clone()))
            })
            .take(room)
            .collect()
    }
}

impl Proofread {
    pub(super) fn sync_file_views(&mut self, cx: &mut Context<Self>) {
        let wanted = {
            let detail = self.detail.read(cx);
            detail.comparison().map(|comparison| {
                let near = detail.files_near_the_view().into_iter();
                let near = near.filter_map(|file| {
                    let request = self.view_request(comparison, comparison.file(&file)?, cx);
                    Some((file, request))
                });
                (comparison.id().clone(), near.collect::<Vec<_>>())
            })
        };
        let start = match wanted {
            Some((comparison, near)) => self.file_views.want(&comparison, near),
            None => {
                self.file_views.asked.clear();
                Vec::new()
            }
        };
        for (key, request) in start {
            self.start_view(key, request, cx);
        }
        let shown = self.file_views.shown();
        self.detail
            .update(cx, |detail, cx| detail.set_file_views(shown, cx));
    }

    /// Nothing for a file no viewer shows, or whose bytes are the same on both
    /// sides, or that is still on its way.
    fn view_request(
        &self,
        comparison: &proofread_comparison::Comparison,
        file: &proofread_comparison::ChangedFile,
        cx: &App,
    ) -> Option<Request> {
        if file.content_is_unchanged() {
            return None;
        }
        let sides = [file.original(), file.modified()];
        let path_of = |side: &FileSide| {
            side.version()
                .map_or(file.path(), |version| version.path())
                .to_owned()
        };
        let viewer = match self.extensions.read(cx).file_viewer(file.path()) {
            Some(viewer) => Viewer::Plugin(viewer),
            None if sides.iter().any(|side| is_picture(&path_of(side))) => Viewer::Picture,
            None if sides.iter().any(|side| is_document(&path_of(side))) => Viewer::Document,
            None => return None,
        };
        let [original, modified] = sides.map(|side| (path_of(side), self.side_bytes(side, cx)));
        let (original, modified) = ((original.0, original.1?), (modified.0, modified.1?));
        let is_on_disk =
            |(_, bytes): &(String, Bytes)| matches!(bytes, Bytes::Whole(_, WholeSide::OnDisk(_)));
        Some(Request {
            viewer,
            path: file.path().to_owned(),
            read_for: (is_on_disk(&original) || is_on_disk(&modified))
                .then(|| comparison.files().as_ptr() as usize),
            original,
            modified,
        })
    }

    /// `None` while the side is still to be read by the review itself.
    fn side_bytes(&self, side: &FileSide, cx: &App) -> Option<Bytes> {
        let Some(version) = side.version() else {
            return Some(Bytes::Missing);
        };
        let content = version.content();
        let Some(unloaded) = content.as_unloaded() else {
            return Some(Bytes::Held(content.clone()));
        };
        if unloaded.later().is_some() {
            return None;
        }
        let size = unloaded
            .size()
            .map_or_else(|| "too large".to_owned(), size_words);
        let local = self.local.read(cx);
        let refused = match self.active {
            Some(ActiveSource::Local) if !local.host().is_remote() => {
                let repository = local.summary()?.path().to_path_buf();
                let side = match version.identity() {
                    Some(object) => WholeSide::Object(object.to_owned()),
                    None => WholeSide::OnDisk(version.path().to_owned()),
                };
                return Some(Bytes::Whole(repository, side));
            }
            Some(ActiveSource::Local) => {
                format!("It is {size}, more than is read from another machine.")
            }
            _ => format!("It is {size}, more than is read from the forge."),
        };
        Some(Bytes::Refused(refused))
    }

    fn start_view(&mut self, key: ViewKey, request: Request, cx: &mut Context<Self>) {
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = Stop(Arc::clone(&stopped));
        let finished = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move { request.prepare(&stopped) })
                .await;
            this.update(cx, |this, cx| {
                let view = match prepared {
                    Prepared::Failed(problem) => FileView::Failed(problem),
                    Prepared::Picture(pictures) => {
                        FileView::Picture(cx.new(|cx| PictureView::new(pictures, cx)))
                    }
                    Prepared::Answer(answer) => {
                        FileView::Answer(cx.new(|cx| AnswerView::new(answer, cx)))
                    }
                };
                if let Some(asked) = this.file_views.asked.get_mut(&finished) {
                    asked.stage = Stage::Done(view);
                }
                this.sync_file_views(cx);
            })
            .ok();
        });
        if let Some(asked) = self.file_views.asked.get_mut(&key) {
            asked.stage = Stage::Reading {
                _stop: stop,
                _task: task,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &str, text: &str) -> Request {
        let side = |bytes| (path.to_owned(), bytes);
        Request {
            viewer: Viewer::Picture,
            path: path.to_owned(),
            original: side(Bytes::Missing),
            modified: side(Bytes::Held(Content::text(text))),
            read_for: None,
        }
    }

    fn done(views: &mut Views) {
        for asked in views.asked.values_mut() {
            asked.stage = Stage::Done(FileView::Failed("read".to_owned()));
        }
    }

    fn paths(started: &[(ViewKey, Request)]) -> Vec<&str> {
        started
            .iter()
            .map(|(_, request)| request.path.as_str())
            .collect()
    }

    fn near(files: &[(&str, &str)]) -> Vec<(FileId, Option<Request>)> {
        files
            .iter()
            .map(|(path, text)| (FileId::new(*path), Some(request(path, text))))
            .collect()
    }

    #[test]
    fn a_file_is_read_once_until_what_it_is_made_from_changes() {
        let shown = ComparisonId::new("c/1");
        let mut views = Views::default();
        let files = [("a", "1"), ("b", "1"), ("c", "1")];
        assert_eq!(
            paths(&views.want(&shown, near(&files))),
            ["a", "b"],
            "two at once, the nearest first"
        );
        done(&mut views);
        assert!(views.want(&shown, near(&files)).is_empty());
        let changed = [("a", "1"), ("b", "2")];
        assert_eq!(paths(&views.want(&shown, near(&changed))), ["b"]);
        let other = ComparisonId::new("c/2");
        assert_eq!(paths(&views.want(&other, near(&[("a", "1")]))), ["a"]);
        assert_eq!(views.asked.len(), 1, "the comparison left is forgotten");
    }

    #[test]
    fn what_was_passed_over_is_not_read_and_old_views_are_let_go() {
        let shown = ComparisonId::new("c/1");
        let mut views = Views::default();
        views.want(&shown, near(&[("a", "1")]));
        assert_eq!(paths(&views.want(&shown, near(&[("b", "1")]))), ["b"]);
        assert_eq!(views.asked.len(), 1, "a was never read");
        for index in 0..VIEWS_KEPT + 5 {
            views.want(&shown, near(&[(&format!("f{index}"), "1")]));
            done(&mut views);
        }
        assert_eq!(views.asked.len(), VIEWS_KEPT);
        assert!(!views.asked.contains_key(&(shown, FileId::new("f0"))));
    }
}
