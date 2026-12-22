use proofread_ui_reader::detail::{FileNote, FileNotes};

use super::*;

impl Proofread {
    pub(super) fn push_reader_plugin_inputs(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_sides.notes();
        push_reader_plugin_inputs(&self.detail, &self.extensions, remote, cx);
    }
}

/// Push what `extensions` offers and knows into `detail`; the window does it
/// once it has both, whenever the host changes, and before it draws the
/// region, so a frame drawn before the host's observers run still shows what
/// the host offers now.
pub(super) fn push_reader_plugin_inputs(
    detail: &Entity<ReviewDetail>,
    extensions: &Entity<ExtensionHost>,
    remote: FileNotes,
    cx: &mut App,
) {
    let mut notes = file_notes(extensions.read(cx));
    notes.extend(remote);
    detail.update(cx, |detail, cx| detail.set_file_notes(notes, cx));
}

fn file_notes(host: &ExtensionHost) -> FileNotes {
    let mut notes = FileNotes::default();
    for (comparison, file) in host.forge_files_in_reading() {
        notes.insert((comparison, file), FileNote::BeingRead);
    }
    for (comparison, file, problem) in host.forge_file_problems() {
        notes.insert((comparison, file), FileNote::Problem(problem));
    }
    notes
}
