use proofread_extensions::ComparisonToolSelection;

use proofread_ui_reader::detail::{FileNote, FileNotes, PluginIntent, PluginIntents, ToolChoice};

use super::*;

impl Proofread {
    pub(super) fn push_reader_plugin_inputs(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_sides.notes();
        push_reader_plugin_inputs(&self.detail, &self.extensions, remote, cx);
    }
}

pub(super) fn plugin_intents(extensions: &Entity<ExtensionHost>) -> PluginIntents {
    let extensions = extensions.clone();
    std::rc::Rc::new(move |intent: PluginIntent, cx: &mut App| {
        apply_plugin_intent(&extensions, intent, cx)
    })
}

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
/// the host offers now.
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
