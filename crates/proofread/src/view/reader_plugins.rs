//! The reader's plugin work, which the window carries: what the extension host
//! knows is pushed into the detail region as plain data, and what the region
//! asks about the comparison on screen is applied to the host here.
//!
//! The region never holds the host. It names the comparison and file it shows,
//! and the tool the reviewer chose; the host keeps the plugin lifecycle, the
//! comparison request and its result.

use proofread_extensions::ComparisonToolSelection;

use proofread_ui_reader::detail::{FileNote, FileNotes, PluginIntent, PluginIntents, ToolChoice};

use super::*;

impl Proofread {
    /// Tell the detail region what the host now offers and knows: the
    /// comparison tools with the one selected, and the files whose content is
    /// being read or could not be read.
    pub(super) fn push_reader_plugin_inputs(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_sides.notes();
        push_reader_plugin_inputs(&self.detail, &self.extensions, remote, cx);
    }
}

/// What applies the detail region's plugin intents to `extensions`, at once.
pub(super) fn plugin_intents(extensions: &Entity<ExtensionHost>) -> PluginIntents {
    let extensions = extensions.clone();
    std::rc::Rc::new(move |intent: PluginIntent, cx: &mut App| {
        apply_plugin_intent(&extensions, intent, cx)
    })
}

/// Apply what the detail region asked about the comparison it shows.
fn apply_plugin_intent(extensions: &Entity<ExtensionHost>, intent: PluginIntent, cx: &mut App) {
    match intent {
        PluginIntent::ToolSelected(contribution) => {
            let selection = match contribution {
                Some(contribution) => ComparisonToolSelection::Plugin { contribution },
                None => ComparisonToolSelection::Text,
            };
            extensions.update(cx, |host, cx| host.select_comparison_tool(selection, cx));
        }
        PluginIntent::ComparisonObserved { comparison, file } => {
            extensions.update(cx, |host, cx| {
                host.observe_comparison(&comparison, file.as_ref(), cx)
            });
        }
        PluginIntent::ComparisonCleared => {
            extensions.update(cx, |host, cx| host.clear_comparison(cx));
        }
    }
}

/// Push what `extensions` offers and knows into `detail`; the window does it
/// once it has both, whenever the host changes, and before it draws the
/// region, so a frame drawn before the host's observers run still shows what
/// the host offers now. `remote` is what the window knows of a remote
/// review's sides being read.
pub(super) fn push_reader_plugin_inputs(
    detail: &Entity<ReviewDetail>,
    extensions: &Entity<ExtensionHost>,
    remote: FileNotes,
    cx: &mut App,
) {
    let (tools, selected, notes) = {
        let host = extensions.read(cx);
        let tools = host
            .comparison_tools()
            .iter()
            .map(|tool| ToolChoice {
                id: tool.id().to_owned(),
                title: tool.title().to_owned(),
            })
            .collect();
        let selected = host
            .comparison_selection()
            .contribution()
            .map(str::to_owned);
        let mut notes = file_notes(host);
        notes.extend(remote);
        (tools, selected, notes)
    };
    detail.update(cx, |detail, cx| {
        detail.set_tool_choices(tools, selected, cx);
        detail.set_file_notes(notes, cx);
    });
}

/// What the host knows of files whose content is not shown yet. A file that
/// could not be read says why, even while another read of it is under way.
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
