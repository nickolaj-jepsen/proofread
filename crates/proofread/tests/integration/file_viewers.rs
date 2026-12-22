use crate::support;
use crate::support::plugins::{self, Environment};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Role, TestAppContext, Window};
use proofread_comparison::base64;
use tempfile::TempDir;

const EXAMPLE: &str = "dev.proofread.fixture.file-viewer";

/// A picture of `size` by `size` pixels, whose first `red` rows are red.
fn picture(size: usize, red: usize) -> Vec<u8> {
    let row = (size * 3).next_multiple_of(4);
    let length = 54 + row * size;
    let mut bytes = b"BM".to_vec();
    bytes.extend((length as u32).to_le_bytes());
    bytes.extend([0; 4]);
    bytes.extend(54_u32.to_le_bytes());
    bytes.extend(40_u32.to_le_bytes());
    bytes.extend((size as i32).to_le_bytes());
    // Negative: the first row is the top one.
    bytes.extend((-(size as i32)).to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(24_u16.to_le_bytes());
    bytes.extend([0; 24]);
    for at in 0..size {
        let mut line = if at < red { [0, 0, 255] } else { [255, 0, 0] }.repeat(size);
        line.resize(row, 0);
        bytes.extend(line);
    }
    assert_eq!(bytes.len(), length);
    bytes
}

fn lock(packages: &[(&str, &str)]) -> Vec<u8> {
    let package = |(name, version): &(&str, &str)| {
        format!("[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\n")
    };
    packages
        .iter()
        .map(package)
        .collect::<String>()
        .into_bytes()
}

type Files = Vec<(&'static str, Vec<u8>)>;

fn commit(repository: &git2::Repository, branch: &str, files: &Files) {
    let folder = repository.workdir().expect("a working folder");
    let mut index = repository.index().expect("an index");
    index.clear().expect("an empty index");
    for (path, bytes) in files {
        std::fs::write(folder.join(path), bytes).expect("a file");
        index.add_path(std::path::Path::new(path)).expect("staged");
    }
    index.write().expect("the index is written");
    let tree = index.write_tree().expect("a tree");
    let tree = repository.find_tree(tree).expect("the tree");
    let time = git2::Time::new(1_709_543_520, 0);
    let signature = git2::Signature::new("Ada", "ada@example.com", &time).expect("a signature");
    let main = repository.find_branch("main", git2::BranchType::Local);
    let parent = main.ok().and_then(|main| main.get().peel_to_commit().ok());
    let parents: Vec<&git2::Commit> = parent.iter().collect();
    let reference = format!("refs/heads/{branch}");
    let by = &signature;
    repository
        .commit(Some(&reference), by, by, branch, &tree, &parents)
        .expect("a commit");
}

/// A review of `topic` into `main`.
struct Reading {
    cx: TestAppContext,
    handle: AnyWindowHandle,
    _repository: TempDir,
    _environment: Environment,
}

impl Reading {
    fn of(cx: &mut TestAppContext, before: &Files, after: &Files) -> Self {
        let environment = Environment::new("http://127.0.0.1:9".to_owned());
        Self::with(cx, environment, None, before, after)
    }

    fn with(
        cx: &mut TestAppContext,
        environment: Environment,
        approve: Option<&str>,
        before: &Files,
        after: &Files,
    ) -> Self {
        cx.executor().allow_parking();
        let repository = TempDir::new().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let git = git2::Repository::init_opts(repository.path(), &options).expect("a repository");
        commit(&git, "main", before);
        commit(&git, "topic", after);
        git.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("the working tree");
        let (handle, _) = plugins::open(cx, &environment);
        let size = gpui_kit::size(gpui_kit::px(1300.), gpui_kit::px(1400.));
        cx.simulate_window_resize(handle, size);
        if let Some(id) = approve {
            plugins::approve_plugin(cx, handle, id);
        }
        let path = repository.path().to_string_lossy().into_owned();
        let mut reading = Self {
            cx: cx.clone(),
            handle,
            _repository: repository,
            _environment: environment,
        };
        reading.act(|window, cx| support::run_command(window, cx, "switch repository"));
        reading.act(|window, cx| {
            support::click_picker_input(window, cx);
            window.input(&path, cx);
            window.click("proofread-repository-open", cx);
        });
        reading.until("the repository", support::can_compare);
        reading.act(support::start_comparison);
        for id in [
            "proofread-branch-target/refs/heads/main",
            "proofread-branch-feature/refs/heads/topic",
        ] {
            reading.until(id, |window| window.try_find(id).is_some());
            reading.act(|window, cx| window.click(id, cx));
        }
        reading.until("the review", |window| {
            window.try_find("proofread-branch-title").is_some()
        });
        reading
    }

    fn act<T>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        let done = self
            .cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .expect("act in the window");
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
        done
    }

    fn until(&mut self, what: &str, done: impl Fn(&Window) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            if self.act(|window, _| done(window)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let groups = self.act(|window, _| plugins::labels_of(window, Role::Group));
        panic!("{what} did not come within 30 s; it shows {groups:#?}");
    }

    fn click(&mut self, id: &str) {
        self.act(|window, cx| window.click(id.to_owned(), cx));
    }

    fn shows(&mut self, id: &str) -> bool {
        self.act(|window, _| plugins::visible(window, id))
    }

    fn card(&mut self, path: &str, wanted: &str) {
        let id = format!("proofread-file-view/{path}");
        self.until(wanted, |window| {
            plugins::label_of(window, &id).as_deref() == Some(wanted)
        });
        assert!(self.shows(&id), "{path} has its card on screen");
    }

    fn rows(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = window.find_all_by_role(Role::ListItem).into_iter();
            rows.filter(|row| {
                let mut path = row.path().iter().map(ToString::to_string);
                path.any(|id| id.starts_with("proofread-viewer-row"))
            })
            .filter_map(|row| row.label().map(str::to_owned))
            .collect()
        })
    }

    /// The lines of compared text on the cards.
    fn lines(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = window.find_all_by_role(Role::ListItem).into_iter();
            rows.filter(|row| {
                let mut path = row.path().iter().map(ToString::to_string);
                path.any(|id| id.starts_with("proofread-viewer-line"))
            })
            .filter_map(|row| row.label().map(str::to_owned))
            .collect()
        })
    }

    fn read_single(&mut self) {
        self.act(support::read_single_file);
    }
}

#[gpui_kit::test]
fn a_changed_picture_is_shown_and_compared_in_place(cx: &mut TestAppContext) {
    let before = vec![("logo.bmp", picture(20, 0))];
    let after = vec![("logo.bmp", picture(20, 5))];
    let mut reading = Reading::of(cx, &before, &after);
    for is_single in [false, true] {
        if is_single {
            reading.read_single();
        }
        reading.card("logo.bmp", "Picture: 25.0% of the pixels differ");
        reading.click("proofread-picture-side-by-side");
        let captions = reading.act(|window, _| plugins::labels_of(window, Role::Image));
        assert_eq!(
            captions,
            [
                "Before · BMP · 20 × 20 · 1.3 KB",
                "After · BMP · 20 × 20 · 1.3 KB"
            ]
        );
        for (mode, words) in [
            ("swipe", "Swipe"),
            ("overlay", "Overlay"),
            ("difference", "Difference"),
        ] {
            reading.click(&format!("proofread-picture-{mode}"));
            let shown = reading.act(|window, _| plugins::labels_of(window, Role::Image));
            assert_eq!(shown, [format!("{words}: 25.0% of the pixels differ")]);
            let sliders = reading.act(|window, _| window.find_all_by_role(Role::Slider).len());
            assert_eq!(sliders, usize::from(mode != "difference"), "{mode}");
        }
        reading.click("proofread-file-view-fold/logo.bmp");
        assert!(!reading.shows("proofread-picture-swipe"), "it is folded");
        reading.click("proofread-file-view-fold/logo.bmp");
        assert!(reading.shows("proofread-picture-swipe"), "it is open again");
    }
}

#[gpui_kit::test]
fn a_picture_on_screen_below_the_file_being_read_is_shown(cx: &mut TestAppContext) {
    let files = |text: &str, red| {
        vec![
            ("a.txt", text.as_bytes().to_vec()),
            ("logo.bmp", picture(20, red)),
        ]
    };
    let mut reading = Reading::of(cx, &files("a\n", 0), &files("b\n", 5));
    reading.card("logo.bmp", "Picture: 25.0% of the pixels differ");
}

#[gpui_kit::test]
fn a_picture_too_large_to_load_with_the_review_is_read_for_its_view(cx: &mut TestAppContext) {
    let large = picture(500, 0);
    assert!(large.len() > 512 * 1024, "no side of a comparison holds it");
    let before = vec![("a.bmp", large)];
    let after = vec![("a.bmp", picture(500, 500)), ("b.bmp", b"BM no".to_vec())];
    let mut reading = Reading::of(cx, &before, &after);
    reading.card("a.bmp", "Picture: Every pixel differs");
    reading.click("proofread-picture-difference");
    let added = "proofread-file-view/b.bmp";
    reading.until("the new file's card", |window| {
        plugins::label_of(window, added).as_deref() == Some("Picture: Added")
    });
}

#[gpui_kit::test]
fn a_drawing_is_shown_over_its_text(cx: &mut TestAppContext) {
    let drawing = |colour: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\n\
             <rect width=\"10\" height=\"10\" fill=\"{colour}\"/>\n</svg>\n"
        )
        .into_bytes()
    };
    let before = vec![("icon.svg", drawing("red"))];
    let after = vec![("icon.svg", drawing("blue"))];
    let mut reading = Reading::of(cx, &before, &after);
    reading.card("icon.svg", "Picture: Every pixel differs");
    let heights = |reading: &mut Reading| {
        reading.act(|window, _| {
            let pictures = window.find_all_by_role(Role::Image).into_iter();
            pictures
                .map(|picture| f32::from(picture.bounds().size.height))
                .collect::<Vec<f32>>()
        })
    };
    let beside = heights(&mut reading);
    assert!(
        beside.len() == 2 && beside.iter().all(|height| (10.0..50.0).contains(height)),
        "a small drawing and its caption take little room: {beside:?}"
    );
    reading.click("proofread-picture-overlay");
    let stacked = heights(&mut reading);
    assert!(
        stacked.len() == 1 && (9.0..12.0).contains(&stacked[0]),
        "{stacked:?}"
    );
    let change = reading.act(|window, _| support::change_indicator(window));
    assert!(change.is_some(), "the text is still there to be read");
}

#[gpui_kit::test]
fn a_lockfile_says_its_packages_while_its_text_is_put_away(cx: &mut TestAppContext) {
    let before = vec![(
        "Cargo.lock",
        lock(&[("anyhow", "1.0.0"), ("gone", "0.1.0"), ("syn", "1.0.0")]),
    )];
    let after = vec![(
        "Cargo.lock",
        lock(&[("anyhow", "1.0.1"), ("new", "0.1.0"), ("syn", "2.0.0")]),
    )];
    let mut reading = Reading::of(cx, &before, &after);
    reading.card(
        "Cargo.lock",
        "Packages: 2 upgraded, 1 added, 1 removed, 1 breaking",
    );
    let is_closed = reading.act(|window, _| plugins::visible_label(window, "Expand Cargo.lock"));
    assert!(is_closed, "the text is put away");
    assert_eq!(
        reading.rows(),
        [
            "Changed: Package syn, Before 1.0.0, After 2.0.0 · breaking version",
            "Changed: Package anyhow, Before 1.0.0, After 1.0.1",
            "Removed: Package gone, Before 0.1.0",
            "Added: Package new, After 0.1.0",
        ]
    );
}

fn notebook(cells: &[(&str, &str)], drawn: &[u8]) -> Vec<u8> {
    let cells = cells.iter().map(|(source, said)| {
        format!(
            r#"{{"cell_type": "code", "execution_count": {}, "metadata": {{}},
            "source": "{source}", "outputs": [{{"output_type": "stream", "text": "{said}"}}]}}"#,
            drawn.len() + source.len()
        )
    });
    let plot = format!(
        r#"{{"cell_type": "code", "source": "plot()", "outputs": [{{"output_type": "display_data",
        "data": {{"image/png": "{}", "text/plain": "<Figure>"}}}}]}}"#,
        base64::encode(drawn)
    );
    let cells: Vec<_> = cells.chain([plot]).collect();
    format!(r#"{{"cells": [{}], "nbformat": 4}}"#, cells.join(",\n")).into_bytes()
}

#[gpui_kit::test]
fn a_notebook_shows_its_changed_cells_and_what_they_drew(cx: &mut TestAppContext) {
    let long: String = (0..60).map(|at| format!("{at}\\n")).collect();
    let before = vec![(
        "study.ipynb",
        notebook(
            &[("n = 1\\nprint(n)", "1"), ("loop()", "")],
            &picture(20, 0),
        ),
    )];
    let after = vec![(
        "study.ipynb",
        notebook(
            &[("n = 2\\nprint(n)", "2"), ("loop()", &long)],
            &picture(20, 5),
        ),
    )];
    let mut reading = Reading::of(cx, &before, &after);
    let tall = gpui_kit::size(gpui_kit::px(1300.), gpui_kit::px(3000.));
    reading.cx.simulate_window_resize(reading.handle, tall);
    reading.card(
        "study.ipynb",
        "Notebook: 1 cell changed, 2 with other output",
    );
    let lines = reading.lines();
    assert_eq!(
        lines[..5],
        [
            "Removed: n = 1",
            "Added: n = 2",
            "print(n)",
            "Removed: 1",
            "Added: 2"
        ]
    );
    assert_eq!(lines.len(), 5 + 40, "a long output is not drawn whole");
    reading.act(|window, cx| {
        let all = window.find_all_by_label("Show all 60");
        assert_eq!(all.len(), 1);
        window.click("proofread-viewer-all/2", cx);
    });
    assert_eq!(reading.lines().len(), 5 + 60);
    reading.click("proofread-viewer-all/2");
    let drawn = reading.act(|window, _| plugins::labels_of(window, Role::Image));
    assert_eq!(drawn.len(), 2, "the old plot and the new one: {drawn:?}");
}

/// A page `height` points high with nothing on it.
fn blank_pdf(heights: &[usize]) -> Vec<u8> {
    let kids: Vec<_> = (0..heights.len())
        .map(|at| format!("{} 0 R", at + 3))
        .collect();
    let mut file =
        b"%PDF-1.4\n%\xff\xfe\n1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n".to_vec();
    file.extend(
        format!(
            "2 0 obj\n<</Type/Pages/Kids[{}]/Count {}>>\nendobj\n",
            kids.join(" "),
            heights.len()
        )
        .bytes(),
    );
    for (at, height) in heights.iter().enumerate() {
        let page = format!(
            "{} 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 {height}]>>\nendobj\n",
            at + 3
        );
        file.extend(page.bytes());
    }
    file.extend(b"trailer\n<</Root 1 0 R>>\n%%EOF\n");
    file
}

#[gpui_kit::test]
fn a_pdf_shows_the_pages_that_look_different(cx: &mut TestAppContext) {
    let before = vec![
        ("guide.pdf", blank_pdf(&[100, 200])),
        ("no.pdf", b"\xffa".to_vec()),
    ];
    let after = vec![
        ("guide.pdf", blank_pdf(&[100, 150])),
        ("no.pdf", b"\xffb".to_vec()),
    ];
    let mut reading = Reading::of(cx, &before, &after);
    for is_single in [false, true] {
        if is_single {
            reading.read_single();
        }
        reading.card("guide.pdf", "PDF: 1 of 2 pages changed");
        let pages = reading.act(|window, _| plugins::labels_of(window, Role::Image));
        assert_eq!(pages, ["Before · 200 × 200 pt", "After · 200 × 150 pt"]);
        if !is_single {
            reading.card("no.pdf", "PDF: It cannot be read as a PDF.");
        }
    }
}

fn settings(count: usize, icon: &[u8]) -> Vec<u8> {
    let keys: String = (0..count)
        .map(|key| format!("\"k{key}\": {key}, "))
        .collect();
    let icon = base64::encode(icon);
    format!("{{ {keys}\"font\": {{ \"size\": {count} }}, \"icon\": \"{icon}\" }}").into_bytes()
}

#[gpui_kit::test]
fn an_installed_viewer_answers_with_keys_a_table_and_pictures(cx: &mut TestAppContext) {
    let before = vec![("app.settings.json", settings(1, &picture(10, 0)))];
    let after = vec![("app.settings.json", settings(30, &picture(10, 5)))];
    let environment =
        Environment::new("http://127.0.0.1:9".to_owned()).with_manual(&["file-viewer-plugin"]);
    let mut reading = Reading::with(cx, environment, Some(EXAMPLE), &before, &after);
    reading.card("app.settings.json", "Settings: 32 keys");
    let rows = reading.rows();
    assert_eq!(rows[0], "k0 0");
    assert_eq!(rows[1], "font");
    assert_eq!(rows[2], "Changed: size 1 \u{2192} 30");
    assert_eq!(rows[3], "Added: k1 1");
    assert_eq!(
        &rows[20..],
        [
            "Added: Change added, Keys 29",
            "Changed: Change changed, Keys 1",
            "app.settings.json · example",
        ],
        "only the first twenty keys are drawn"
    );
    reading.click("proofread-viewer-all/0");
    assert_eq!(reading.rows().len(), 32 + 3);
    reading.click("proofread-viewer-all/0");
    assert_eq!(reading.rows().len(), 20 + 3);
    let pictures = reading.act(|window, _| plugins::labels_of(window, Role::Image));
    assert_eq!(pictures.len(), 2, "{pictures:?}");
}

#[gpui_kit::test]
fn a_viewer_that_fails_says_so_and_an_installed_one_goes_before_a_bundled_one(
    cx: &mut TestAppContext,
) {
    let before = vec![("Cargo.lock", lock(&[("a", "1.0.0")]))];
    let after = vec![("Cargo.lock", lock(&[("a", "1.0.1")]))];
    let environment = Environment::new("http://127.0.0.1:9".to_owned())
        .with_manual(&["file-viewer-plugin"])
        .with_manual_changed("file-viewer-plugin", "*.settings.json\"]", "Cargo.lock\"]");
    let viewer = environment
        .directory
        .path()
        .join("plugins/file-viewer-plugin/viewer.js");
    std::fs::write(
        viewer,
        "export default () => { throw new Error('no idea') };",
    )
    .expect("another viewer");
    let mut reading = Reading::with(cx, environment, Some(EXAMPLE), &before, &after);
    reading.card("Cargo.lock", "Settings: The viewer failed: no idea.");
}
