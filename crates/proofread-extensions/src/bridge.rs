use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::action::ActionFamily;
use crate::analyzer::{AnalysisEnd, AnalysisSubject, Analyzer, AnalyzerFamily, PendingAsk};
use crate::filter::FilterFamily;
use crate::group::{GroupContext, GroupRequest, GroupState, GroupingState};
use crate::handoff::{
    HandoffAsk, HandoffDocument, HandoffFamily, HandoffFormat, HandoffState, ListsCommits,
};

use gpui_kit::{App, Global};

pub const HOST_MODULE: &str = "proofread";

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(crate) struct BridgeState {
    names: std::collections::BTreeMap<String, String>,
    loading: Option<(String, u64)>,
    group_owner: Option<(String, u64)>,
    groups: GroupState,
    handoff: HandoffFamily,
    analyzers: AnalyzerFamily,
    filters: FilterFamily,
    actions: ActionFamily,
    viewers: crate::viewer::ViewerFamily,
}

impl BridgeState {
    pub(crate) fn begin_load(&mut self, plugin: &str) -> u64 {
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        self.loading = Some((plugin.to_owned(), session));
        session
    }

    pub(crate) fn name_plugin(&mut self, plugin: &str, name: &str) {
        self.names.insert(plugin.to_owned(), name.to_owned());
    }

    pub(crate) fn plugin_name(&self, plugin: &str) -> String {
        self.names
            .get(plugin)
            .cloned()
            .unwrap_or_else(|| plugin.to_owned())
    }

    pub(crate) fn finish_load(&mut self, plugin: &str) {
        if self
            .loading
            .as_ref()
            .is_some_and(|(loading, _)| loading == plugin)
        {
            self.loading = None;
        }
    }

    pub(crate) fn fail_load(&mut self, plugin: &str) {
        self.release(plugin);
        self.loading = None;
    }

    pub(crate) fn unload(&mut self, plugin: &str) {
        self.release(plugin);
    }

    fn release(&mut self, plugin: &str) {
        if self
            .group_owner
            .as_ref()
            .is_some_and(|(owner, _)| owner == plugin)
        {
            self.groups.clear();
            self.group_owner = None;
        }
        self.handoff.unload(plugin);
        self.analyzers.unload(plugin);
        self.filters.unload(plugin);
        self.actions.unload(plugin);
        self.viewers.unload(plugin);
    }

    pub(crate) fn register_group_provider(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::group::GROUPING_HOST_FUNCTION
            ));
        };
        if let Some((owner, _)) = self.group_owner.as_ref()
            && *owner != plugin
        {
            return Err(format!(
                "review groups are already provided by `{owner}`; turn that plugin off before \
                 loading `{plugin}`"
            ));
        }
        let session = self.groups.register_provider(id, title, session)?;
        self.group_owner = Some((plugin, session));
        Ok(session)
    }

    pub(crate) fn register_handoff_format(
        &mut self,
        id: &str,
        title: &str,
        media_type: &str,
        commits: ListsCommits,
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::handoff::HANDOFF_HOST_FUNCTION
            ));
        };
        self.handoff
            .register(&plugin, session, id, title, media_type, commits)
    }

    pub(crate) fn handoff_formats(&self) -> Vec<HandoffFormat> {
        self.handoff.formats()
    }

    pub(crate) fn handoff_format(&self, id: &str) -> Option<&HandoffFormat> {
        self.handoff.format(id)
    }

    pub(crate) fn handoff_session(&self, id: &str) -> u64 {
        self.handoff.session_of(id)
    }

    pub(crate) fn handoff_ask(&self) -> Option<&HandoffAsk> {
        self.handoff.current()
    }

    pub(crate) fn handoff_settled(&self) -> bool {
        self.handoff.is_settled()
    }

    pub(crate) fn ask_handoff(
        &mut self,
        format: &str,
        request: proofread_review::HandoffRequest,
    ) -> Result<bool, String> {
        self.handoff.ask(format, request)
    }

    pub(crate) fn forget_handoff(&mut self) -> bool {
        self.handoff.forget()
    }

    pub(crate) fn store_handoff(
        &mut self,
        token: u64,
        generation: u64,
        document: HandoffDocument,
    ) -> bool {
        self.handoff.store(token, generation, document)
    }

    pub(crate) fn fail_handoff(&mut self, token: u64, generation: u64, message: String) -> bool {
        self.handoff.fail(token, generation, message)
    }

    pub(crate) fn handoff_state(&self) -> HandoffState {
        self.handoff.state()
    }

    pub(crate) fn register_finding_action(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::action::ACTION_HOST_FUNCTION
            ));
        };
        self.actions.register(&plugin, session, id, title)
    }

    pub(crate) fn actions(&self) -> &ActionFamily {
        &self.actions
    }

    pub(crate) fn actions_mut(&mut self) -> &mut ActionFamily {
        &mut self.actions
    }

    pub(crate) fn register_file_filter(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::filter::FILTER_HOST_FUNCTION
            ));
        };
        self.filters.register(&plugin, session, id, title)
    }

    pub(crate) fn filters(&self) -> &FilterFamily {
        &self.filters
    }

    pub(crate) fn filters_mut(&mut self) -> &mut FilterFamily {
        &mut self.filters
    }

    pub(crate) fn register_file_viewer(
        &mut self,
        id: &str,
        title: &str,
        options: &crate::viewer::ViewerOptions,
    ) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::viewer::VIEWER_HOST_FUNCTION
            ));
        };
        self.viewers.register(&plugin, session, id, title, options)
    }

    pub(crate) fn viewers(&self) -> &crate::viewer::ViewerFamily {
        &self.viewers
    }

    pub(crate) fn viewers_mut(&mut self) -> &mut crate::viewer::ViewerFamily {
        &mut self.viewers
    }

    pub(crate) fn register_analyzer(&mut self, id: &str, title: &str) -> Result<u64, String> {
        let Some((plugin, session)) = self.loading.clone() else {
            return Err(format!(
                "{} is only available while a plugin is loading",
                crate::analyzer::ANALYZER_HOST_FUNCTION
            ));
        };
        self.analyzers.register(&plugin, session, id, title)
    }

    pub(crate) fn analyzers(&self) -> Vec<Analyzer> {
        self.analyzers.analyzers()
    }

    pub(crate) fn analyzer(&self, id: &str) -> Option<&Analyzer> {
        self.analyzers.analyzer(id)
    }

    pub(crate) fn analyzer_session(&self, id: &str) -> u64 {
        self.analyzers.session_of(id)
    }

    pub(crate) fn start_analysis(
        &mut self,
        analyzer: &str,
        subject: &AnalysisSubject,
    ) -> Result<u64, String> {
        self.analyzers.start(analyzer, subject)
    }

    pub(crate) fn pending_analysis(&self, analyzer: &str, token: u64) -> Option<PendingAsk> {
        self.analyzers.pending_for(analyzer, token)
    }

    pub(crate) fn pending_analyses(&self) -> Vec<(u64, String)> {
        self.analyzers.pending()
    }

    pub(crate) fn answer_analysis(
        &mut self,
        token: u64,
        generation: u64,
        answer: Result<gpui_shell::ComponentDataValue, String>,
    ) -> bool {
        self.analyzers.answer(token, generation, answer)
    }

    pub(crate) fn expire_analysis(&mut self, generation: u64, message: &str) -> bool {
        self.analyzers.expire(generation, message)
    }

    pub(crate) fn take_analysis_ends(&mut self) -> Vec<AnalysisEnd> {
        self.analyzers.take_ends()
    }

    pub(crate) fn has_analysis_ends(&self) -> bool {
        self.analyzers.has_ends()
    }

    pub(crate) fn group_session(&self) -> u64 {
        self.group_owner.as_ref().map_or(0, |(_, session)| *session)
    }

    pub(crate) fn group_plugin(&self) -> Option<&str> {
        self.group_owner.as_ref().map(|(plugin, _)| plugin.as_str())
    }

    pub(crate) fn begin_group_review(&mut self, context: GroupContext) -> u64 {
        self.groups.begin_review(context)
    }

    pub(crate) fn group_provider(&self) -> Option<&crate::group::GroupingProviderContribution> {
        self.groups.provider()
    }

    pub(crate) fn suspend_group_review(&mut self) {
        self.groups.suspend_review();
    }

    pub(crate) fn fail_group_review(&mut self, message: String) {
        self.groups.fail_review(message);
    }

    pub(crate) fn group_request(&self) -> Option<&GroupRequest> {
        self.groups.request()
    }

    pub(crate) fn groups_for(
        &self,
        request: &GroupRequest,
    ) -> Option<&proofread_review::ReviewGroups> {
        self.groups.groups_for(request)
    }

    pub(crate) fn store_groups(
        &mut self,
        token: u64,
        generation: u64,
        groups: proofread_review::ReviewGroups,
    ) -> bool {
        if token != self.group_session() {
            return false;
        }
        self.groups.store_groups(generation, groups)
    }

    pub(crate) fn fail_groups(&mut self, message: impl Into<String>) {
        self.groups.fail(message);
    }

    pub(crate) fn grouping_state(&self) -> GroupingState {
        self.groups.state(self.group_owner.is_some())
    }
}

pub(crate) struct ComparisonBridge {
    state: Rc<RefCell<BridgeState>>,
    owner: RefCell<Option<gpui_kit::WeakEntity<crate::ExtensionHost>>>,
}

impl Global for ComparisonBridge {}

impl ComparisonBridge {
    pub(crate) fn install(cx: &mut App) -> Rc<RefCell<BridgeState>> {
        if let Some(bridge) = cx.try_global::<Self>() {
            return bridge.state.clone();
        }
        let state = Rc::new(RefCell::new(BridgeState::default()));
        cx.set_global(Self {
            state: state.clone(),
            owner: RefCell::new(None),
        });
        state
    }

    pub(crate) fn attach_owner(cx: &mut App, owner: gpui_kit::WeakEntity<crate::ExtensionHost>) {
        if let Some(bridge) = cx.try_global::<Self>() {
            *bridge.owner.borrow_mut() = Some(owner);
        }
    }

    /// The publish is deferred to the end of the current effect cycle: a
    /// notification issued during a draw only invalidates the view being drawn,
    /// it does not notify the host's observers, so the answer the frame stored
    /// would not reach the workspace that hosts it.
    pub(crate) fn notify_owner(cx: &mut App) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |_, cx| cx.notify());
            });
        }
    }

    /// Like [`Self::notify_owner`], this is deferred: it starts a task on the
    /// host entity, which cannot happen while a frame is being drawn.
    pub(crate) fn start_fetch(cx: &mut App, job: crate::forge::FetchJob) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |host, cx| host.start_fetch(job, cx));
            });
        }
    }

    pub(crate) fn start_send(cx: &mut App, job: crate::forge::SendJob) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |host, cx| host.start_submission_send(job, cx));
            });
        }
    }

    pub(crate) fn start_act(cx: &mut App, job: crate::forge::SendJob) {
        let owner = cx
            .try_global::<Self>()
            .and_then(|bridge| bridge.owner.borrow().clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |host, cx| host.start_act_send(job, cx));
            });
        }
    }

    pub(crate) fn state(cx: &App) -> Option<Rc<RefCell<BridgeState>>> {
        cx.try_global::<Self>().map(|bridge| bridge.state.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{
        ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, ReviewGroups,
        ReviewSourceId, Snapshot, SnapshotId,
    };
    use proofread_review_id::{ReviewSource, SourceProvenance};

    const GROUPER: &str = "grouper";

    fn comparison() -> Comparison {
        let side = |text: &str| FileSide::present("notes.txt", Content::text(text));
        Comparison::new(
            ComparisonId::new("test/comparison"),
            Snapshot::new(SnapshotId::new("test/original"), "Original"),
            Snapshot::new(SnapshotId::new("test/modified"), "Modified"),
            [ChangedFile::new(
                FileId::new("notes.txt"),
                side("a\n"),
                side("b\n"),
            )],
        )
    }

    fn load_grouper(state: &mut BridgeState, plugin: &str) -> u64 {
        state.begin_load(plugin);
        let token = state
            .register_group_provider("groups", "Groups")
            .expect("a grouping package declares its provider");
        state.finish_load(plugin);
        token
    }

    fn review() -> GroupContext {
        let source = ReviewSource::new(
            ReviewSourceId::new("test/review"),
            "Review",
            SourceProvenance::Sample,
        );
        GroupContext::from_review(&source, [&comparison()]).expect("a small review is described")
    }

    #[test]
    fn unloading_one_plugin_leaves_the_other_plugins_contributions_in_place() {
        const FILTERER: &str = "filterer";
        let load_filterer = |state: &mut BridgeState| {
            state.begin_load(FILTERER);
            let token = state.register_file_filter("tests", "Tests");
            state.finish_load(FILTERER);
            token.expect("a filter is declared")
        };
        let mut state = BridgeState::default();
        let filterer = load_filterer(&mut state);
        state.begin_group_review(review());
        let grouper = load_grouper(&mut state, GROUPER);
        assert_ne!(filterer, grouper, "each load has its own session");

        state.unload(FILTERER);
        assert!(state.filters().filters().is_empty(), "the filter is gone");
        assert_eq!(state.group_plugin(), Some(GROUPER), "the grouping stays");

        load_filterer(&mut state);
        state.unload(GROUPER);
        assert!(state.group_provider().is_none(), "the groups are gone");
        assert_eq!(state.filters().filters().len(), 1, "the filter stays");
    }

    #[test]
    fn a_family_another_plugin_already_provides_is_refused_and_leaves_it_untouched() {
        let mut state = BridgeState::default();
        load_grouper(&mut state, GROUPER);

        state.begin_load("second");
        let refusal = state
            .register_group_provider("other", "Other")
            .expect_err("a second plugin cannot take the groups");
        assert!(
            refusal.contains("already provided by `grouper`"),
            "{refusal}"
        );
        state.fail_load("second");

        assert_eq!(state.group_plugin(), Some(GROUPER));
        assert!(state.group_provider().is_some(), "the first is intact");
    }

    #[test]
    fn groups_from_an_unloaded_provider_are_dropped_even_after_a_reload() {
        let mut state = BridgeState::default();
        state.begin_group_review(review());
        let old_token = load_grouper(&mut state, GROUPER);
        let generation = state.group_request().expect("a request").generation();

        state.unload(GROUPER);
        assert!(
            !state.store_groups(old_token, generation, ReviewGroups::new([])),
            "no provider is waiting"
        );

        let new_token = load_grouper(&mut state, GROUPER);
        assert_eq!(
            state.group_request().map(GroupRequest::generation),
            Some(generation),
            "the same review is offered to the new load under the same generation"
        );
        assert!(
            !state.store_groups(old_token, generation, ReviewGroups::new([])),
            "the old load's token cannot answer the new load's request"
        );
        assert!(state.store_groups(new_token, generation, ReviewGroups::new([])));
    }
}
