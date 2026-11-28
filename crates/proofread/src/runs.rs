//! What a plugin run did and what is left of it: the words Inspect uses, and
//! the plan Undo run follows. Both are pure: they read the run's record, the
//! draft, the coverage record and the publication standing, and decide; the
//! workspace applies the plan.
//!
//! A run's effects are found by **attribution**, never by the comparison on
//! screen: a finding carries the run that last contributed it, a coverage mark
//! carries the run that made it, and the run's record carries what each
//! finding was before an update or withdrawal. So Inspect and Undo work after
//! a restart, after the review was updated, and when the plugin is gone.
//!
//! Undo reverses only what is still attributable to the run and that the
//! reviewer has not made their own. Anything the reviewer touched since (edited,
//! selected, sent, re-marked, unreviewed) or a later run changed is kept, with
//! the reason. Nothing here, and nothing an undo does, reads or changes a
//! publication record or anything on GitHub.

use std::collections::BTreeMap;

use proofread_review::{
    ChangeIdentity, CoverageSource, Destination, FileId, Finding, FindingId, ReviewCoverage,
    ReviewDraft, RunEffect, RunOutcome, RunRecord,
};

use crate::coverage::describe_time;
use crate::publications::Standing;

/// Everything outside the run's record that its effects are judged against.
pub(crate) struct World<'a> {
    pub(crate) draft: &'a ReviewDraft,
    /// The publication standing of each finding of the draft.
    pub(crate) standings: &'a BTreeMap<FindingId, Standing>,
    pub(crate) coverage: Option<&'a ReviewCoverage>,
    /// The change each file of the comparison on screen shows now.
    pub(crate) changes: &'a dyn Fn(&FileId) -> Option<ChangeIdentity>,
    /// The title of the provider of the review on screen, for the words that
    /// say what an undo does not change.
    pub(crate) provider_title: &'a str,
}

/// What the reviewer has done to a finding since it was contributed, in words
/// that say it as a state and as a reason to keep it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mine {
    pub(crate) edited: bool,
    pub(crate) forge: bool,
    pub(crate) handoff: bool,
    /// One sentence per confirmed publication, without the closing note.
    pub(crate) sent: Vec<String>,
    /// One sentence per attempt that is not confirmed.
    pub(crate) unconfirmed: Vec<String>,
    /// The provider of the review these states are about.
    pub(crate) provider: String,
}

impl Mine {
    pub(crate) fn any(&self) -> bool {
        self.edited
            || self.forge
            || self.handoff
            || !self.sent.is_empty()
            || !self.unconfirmed.is_empty()
    }

    /// The states as phrases, for Inspect.
    fn states(&self, link: bool) -> Vec<String> {
        let mut states = Vec::new();
        if self.edited {
            states.push("edited by you".to_owned());
        }
        if self.forge {
            states.push(format!("selected by you for {}", self.provider));
        }
        if self.handoff {
            states.push("selected by you for a handoff".to_owned());
        }
        for sent in &self.sent {
            states.push(sent.clone());
        }
        let _ = link;
        for attempt in &self.unconfirmed {
            states.push(attempt.clone());
        }
        states
    }

    /// The reasons an undo keeps the finding. Anything sent or not confirmed
    /// says that undoing a run changes nothing on the provider.
    fn reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.edited {
            reasons.push("you edited it".to_owned());
        }
        if self.forge {
            reasons.push(format!("you selected it for {}", self.provider));
        }
        if self.handoff {
            reasons.push("you selected it for a handoff".to_owned());
        }
        for sent in &self.sent {
            reasons.push(format!(
                "{sent}; undoing a run changes nothing on {}",
                self.provider
            ));
        }
        for attempt in &self.unconfirmed {
            reasons.push(format!(
                "{attempt}; undoing a run changes nothing on {}",
                self.provider
            ));
        }
        reasons
    }
}

/// What the reviewer did to `finding`.
pub(crate) fn mine(finding: &Finding, world: &World) -> Mine {
    let mut mine = Mine {
        edited: finding.edited_by_reviewer(),
        forge: world.draft.is_selected(Destination::Forge, finding.id()),
        handoff: world.draft.is_selected(Destination::Handoff, finding.id()),
        provider: world.provider_title.to_owned(),
        ..Mine::default()
    };
    if let Some(standing) = world.standings.get(finding.id()) {
        for (record, _) in &standing.sent {
            mine.sent.push(format!(
                "sent to {} on {} ({})",
                record.provider_title,
                describe_time(record.at()),
                record.link()
            ));
        }
        for record in &standing.uncertain {
            mine.unconfirmed.push(format!(
                "an attempt on {} to send it to {} is not confirmed ({})",
                describe_time(record.attempted_at),
                record.provider_title,
                record.address
            ));
        }
    }
    mine
}

/// How a mark of the run stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MarkNow {
    /// Still the run's own mark, for the change the review shows.
    Standing,
    /// Still the run's own mark, for an earlier change of the file.
    Earlier,
    /// The reviewer made the file theirs.
    Yours,
    /// Proofread's automatic rule marked it.
    Automatic,
    /// Another run of a plugin has it.
    Later(String, u64),
    /// The reviewer unreviewed it.
    Unreviewed,
    /// Nobody's mark covers it.
    Gone,
    /// Coverage could not be read.
    Unknown,
}

pub(crate) fn mark_now(run: &RunRecord, file: &FileId, world: &World) -> MarkNow {
    let Some(record) = world.coverage else {
        return MarkNow::Unknown;
    };
    let own = |source: &CoverageSource| {
        matches!(source, CoverageSource::Plugin { plugin, run: made, .. }
            if *plugin == run.plugin && *made == run.number)
    };
    let marks: Vec<_> = record
        .marks()
        .iter()
        .filter(|mark| mark.file() == file)
        .collect();
    if let Some(mark) = marks.iter().find(|mark| own(mark.source())) {
        return if (world.changes)(file).as_ref() == Some(mark.change()) {
            MarkNow::Standing
        } else {
            MarkNow::Earlier
        };
    }
    if let Some(mark) = marks.first() {
        return match mark.source() {
            CoverageSource::Reviewer => MarkNow::Yours,
            CoverageSource::Automatic => MarkNow::Automatic,
            CoverageSource::Plugin { title, run, .. } => MarkNow::Later(title.clone(), *run),
            _ => MarkNow::Gone,
        };
    }
    if record.holds().iter().any(|hold| hold.file() == file) {
        MarkNow::Unreviewed
    } else {
        MarkNow::Gone
    }
}

impl MarkNow {
    fn state(&self, title: &str) -> String {
        match self {
            Self::Standing => format!("still standing as {title}'s mark"),
            Self::Earlier => "for an earlier change of this file (the review was updated); it \
                              covers nothing now"
                .to_owned(),
            Self::Yours => "replaced by your own mark".to_owned(),
            Self::Automatic => "replaced by Proofread's automatic mark".to_owned(),
            Self::Later(title, run) => format!("replaced by {title}'s run {run}"),
            Self::Unreviewed => "unreviewed by you".to_owned(),
            Self::Gone => "no longer marked".to_owned(),
            Self::Unknown => "coverage could not be read".to_owned(),
        }
    }
}

/// Ends the line about an effect whose thing is already gone, so that it is
/// told as "Nothing to undo" and not as something that was kept.
const NOTHING_TO_UNDO: &str = ", so there is nothing to undo";

/// Whether an undo line says there was nothing to undo, not that something was
/// kept.
pub(crate) fn is_nothing_to_undo(line: &str) -> bool {
    line.ends_with(NOTHING_TO_UNDO)
}

/// An undo line with the word that is true of it.
pub(crate) fn kept_words(line: &str) -> String {
    if is_nothing_to_undo(line) {
        format!("Nothing to undo: {line}")
    } else {
        format!("Kept: {line}")
    }
}

fn clip(text: &str, most: usize) -> String {
    let mut clipped: String = text.chars().take(most).collect();
    if text.chars().count() > most {
        clipped.push('\u{2026}');
    }
    clipped.replace('\n', " ")
}

fn quote(text: &str) -> String {
    format!("\u{201c}{}\u{201d}", clip(text, 300))
}

fn place_of(finding: &Finding) -> String {
    crate::findings::place(finding)
}

/// The finding the record's effect is about, as the draft has it now.
fn finding_of<'a>(world: &'a World, id: &FindingId) -> Option<&'a Finding> {
    world.draft.finding(id)
}

/// Another run that withdrew the finding, from the records.
fn withdrawn_by_later(world: &World, id: &FindingId, after: u64) -> Option<(String, u64)> {
    world.draft.runs().iter().find_map(|other| {
        if other.number <= after {
            return None;
        }
        other
            .effects
            .iter()
            .flatten()
            .any(|effect| matches!(effect, RunEffect::Withdrew { before } if before.id() == id))
            .then(|| (other.title.clone(), other.number))
    })
}

/// What happened to a finding the run added or updated, now.
fn finding_states(run: &RunRecord, id: &FindingId, wrote: &str, world: &World) -> Vec<String> {
    let Some(finding) = finding_of(world, id) else {
        if let Some((title, number)) = withdrawn_by_later(world, id, run.number) {
            return vec![format!("withdrawn by {title}'s run {number}")];
        }
        return vec![if run.undone.is_some() {
            "not in the draft now (removed when the run was undone, or by you)".to_owned()
        } else {
            "removed by you".to_owned()
        }];
    };
    let Some(origin) = finding.origin() else {
        return vec!["no longer attributed to a plugin".to_owned()];
    };
    if origin.plugin() != run.plugin || origin.run() != run.number {
        return vec![format!(
            "changed since by {}'s run {}; it now says {}",
            origin.title(),
            origin.run(),
            quote(finding.text())
        )];
    }
    let mine = mine(finding, world);
    if !mine.any() {
        return vec![format!("still as {} wrote it", run.title)];
    }
    let mut states = mine.states(true);
    if mine.edited {
        states.push(format!(
            "{} wrote {}; now it says {}",
            run.title,
            quote(wrote),
            quote(finding.text())
        ));
    }
    states
}

/// One thing the run did, with its state now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) symbol: &'static str,
    pub(crate) what: String,
    /// What the plugin wrote, when it wrote words.
    pub(crate) wrote: Option<String>,
    /// How it stands now, one state each.
    pub(crate) states: Vec<String>,
}

/// A run's effects as Inspect shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inspection {
    pub(crate) heading: String,
    pub(crate) facts: Vec<String>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) refused: Vec<String>,
    /// Said when the record has no itemized effects.
    pub(crate) details: Option<String>,
    /// What undoing it did, when it was undone.
    pub(crate) undone: Vec<String>,
}

/// The words of a run's outcome.
pub(crate) fn outcome_words(run: &RunRecord) -> String {
    match &run.outcome {
        RunOutcome::Applied => "applied".to_owned(),
        RunOutcome::Failed(why) => format!("failed: {why}"),
        RunOutcome::Discarded(why) => format!("result discarded: {why}"),
        _ => "ended in a way this version does not know".to_owned(),
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

/// The counts of a run, in words.
pub(crate) fn counts(run: &RunRecord) -> String {
    let mut parts = Vec::new();
    let mut part = |count: usize, one: &str, many: &str| {
        if count > 0 {
            parts.push(plural(count, one, many));
        }
    };
    part(run.findings_added, "finding added", "findings added");
    part(run.findings_updated, "finding updated", "findings updated");
    part(
        run.findings_withdrawn,
        "finding withdrawn",
        "findings withdrawn",
    );
    part(run.marks_recorded, "file marked", "files marked");
    part(run.findings_kept, "left as they were", "left as they were");
    part(
        run.findings_left,
        "left as you have them",
        "left as you have them",
    );
    part(
        run.marks_held,
        "file left unreviewed",
        "files left unreviewed",
    );
    part(run.findings_refused, "item refused", "items refused");
    if parts.is_empty() {
        "nothing added".to_owned()
    } else {
        parts.join(", ")
    }
}

/// One row of the runs list, in one line of words.
pub(crate) fn row(run: &RunRecord) -> String {
    let mut text = format!(
        "{} (plugin {}) \u{b7} run {} \u{b7} {} \u{b7} {} \u{b7} {}",
        run.title,
        run.plugin,
        run.number,
        describe_time(run.started),
        outcome_words(run),
        counts(run)
    );
    if let Some(undone) = &run.undone {
        text.push_str(&format!(" \u{b7} undone on {}", describe_time(undone.at)));
    }
    text
}

fn short(revision: &str) -> String {
    revision.chars().take(7).collect()
}

/// Inspect one run: each effect with its state now.
pub(crate) fn inspect(run: &RunRecord, world: &World) -> Inspection {
    let mut facts = vec![
        format!("{} (plugin {})", run.title, run.plugin),
        format!(
            "Started {}, ended {}",
            describe_time(run.started),
            describe_time(run.finished)
        ),
        format!(
            "Ran on revisions {} to {} (comparison {})",
            short(&run.base_revision),
            short(&run.head_revision),
            run.comparison.as_str()
        ),
        format!("Outcome: {}", outcome_words(run)),
        format!("Counts: {}", counts(run)),
    ];
    if run.marks_present > 0 {
        facts.push(format!(
            "{} already covered, so no mark of this run",
            plural(run.marks_present, "file was", "files were")
        ));
    }
    let mut entries = Vec::new();
    let mut details = None;
    match &run.effects {
        None => {
            details = Some(
                "Details of this run were not recorded (it ran before effects were kept, or it \
                 is older than the newest 20 runs). Inspect shows only what is still attributed \
                 to it, and Undo run acts only on that."
                    .to_owned(),
            );
            for finding in world.draft.findings() {
                let Some(origin) = finding.origin() else {
                    continue;
                };
                if origin.plugin() == run.plugin && origin.run() == run.number {
                    let mut states = finding_states(run, finding.id(), finding.text(), world);
                    if states.is_empty() {
                        states.push("present".to_owned());
                    }
                    entries.push(Entry {
                        symbol: "\u{25c6}",
                        what: format!("Finding attributed to this run: {}", place_of(finding)),
                        wrote: Some(clip(finding.text(), 300)),
                        states,
                    });
                }
            }
            for mark in world.coverage.iter().flat_map(|record| record.marks()) {
                if mark.source().run() == Some(run.number)
                    && matches!(mark.source(), CoverageSource::Plugin { plugin, .. } if *plugin == run.plugin)
                {
                    entries.push(Entry {
                        symbol: "\u{2713}",
                        what: format!("Mark attributed to this run: {}", mark.file().as_str()),
                        wrote: None,
                        states: vec![mark_now(run, mark.file(), world).state(&run.title)],
                    });
                }
            }
        }
        Some(effects) => {
            for effect in effects {
                entries.push(entry_of(run, effect, world));
            }
            if run.effects_omitted > 0 {
                details = Some(format!(
                    "{} more effects were not itemized (a record keeps at most 200). Findings \
                     and marks still attributed to this run are found, and undone, by that \
                     attribution.",
                    run.effects_omitted
                ));
            }
        }
    }
    let mut refused = Vec::new();
    if run.marks_refused_off > 0 {
        refused.push(format!(
            "{} not recorded because coverage was off",
            plural(
                run.marks_refused_off,
                "coverage mark was",
                "coverage marks were"
            )
        ));
    }
    if run.marks_held > 0 && run.effects.as_ref().is_none_or(|e| e.is_empty()) {
        refused.push(format!(
            "{} left unreviewed",
            plural(
                run.marks_held,
                "file you unreviewed was",
                "files you unreviewed were"
            )
        ));
    }
    if run.findings_refused > 0 {
        refused.push(format!(
            "{} refused (broke the contract, or the draft was full)",
            plural(run.findings_refused, "item was", "items were")
        ));
    }
    if run.findings_refused > run.notes.len()
        && run.notes.len() >= proofread_extensions::MAX_REFUSAL_NOTES
    {
        refused.push(format!(
            "Only the first {} reasons are kept for a run; the other {} are counted but not listed",
            run.notes.len(),
            run.findings_refused - run.notes.len()
        ));
    }
    refused.extend(run.notes.iter().cloned());
    let undone = run
        .undone
        .as_ref()
        .map(|undone| {
            let mut lines = vec![format!(
                "This run was undone on {}. It cannot be undone again.",
                describe_time(undone.at)
            )];
            lines.extend(undone.done.iter().map(|line| format!("Undone: {line}")));
            lines.extend(undone.kept.iter().map(|line| kept_words(line)));
            lines.extend(
                undone
                    .not_done
                    .iter()
                    .map(|line| format!("Not undone: {line}")),
            );
            lines
        })
        .unwrap_or_default();
    Inspection {
        heading: format!("Run {} of {}", run.number, run.title),
        facts,
        entries,
        refused,
        details,
        undone,
    }
}

fn entry_of(run: &RunRecord, effect: &RunEffect, world: &World) -> Entry {
    match effect {
        RunEffect::Added {
            id, text, place, ..
        } => Entry {
            symbol: "+",
            what: format!("Added a finding: {place}"),
            wrote: Some(text.clone()),
            states: finding_states(run, id, text, world),
        },
        RunEffect::Updated {
            before,
            text,
            place,
        } => {
            let mut states = finding_states(run, before.id(), text, world);
            states.push(format!(
                "before this run it said {} ({})",
                quote(before.text()),
                place_of(before)
            ));
            Entry {
                symbol: "~",
                what: format!("Updated a finding: now {place}"),
                wrote: Some(text.clone()),
                states,
            }
        }
        RunEffect::Withdrew { before } => {
            let key = before.origin().map(|origin| origin.key().to_owned());
            let again = key.and_then(|key| {
                world
                    .draft
                    .contributed_finding(&run.plugin, &key)
                    .and_then(|finding| finding.origin().map(|o| (o.title().to_owned(), o.run())))
            });
            let state = if let Some(finding) = finding_of(world, before.id()) {
                match finding.origin() {
                    Some(origin) if origin.plugin() == run.plugin => format!(
                        "back in the draft, attributed to {}'s run {}",
                        origin.title(),
                        origin.run()
                    ),
                    _ => "a finding with this identity is in the draft".to_owned(),
                }
            } else if let Some((title, number)) = again {
                format!("contributed again by {title}'s run {number}")
            } else if run.undone.is_some() {
                "still withdrawn (the finding was one you had since removed, or it could not be \
                 put back)"
                    .to_owned()
            } else {
                "still withdrawn".to_owned()
            };
            Entry {
                symbol: "\u{2212}",
                what: format!("Withdrew a finding: {}", place_of(before)),
                wrote: Some(clip(before.text(), 300)),
                states: vec![state],
            }
        }
        RunEffect::Disagreed {
            id, text, place, ..
        } => {
            let mut states =
                vec!["kept exactly as you have it; nothing was overwritten".to_owned()];
            match finding_of(world, id) {
                Some(finding) => {
                    let mine = mine(finding, world);
                    states.extend(mine.states(true));
                    states.push(format!("it says {} now", quote(finding.text())));
                }
                None => states.push("it is no longer in the draft".to_owned()),
            }
            Entry {
                symbol: "\u{2260}",
                what: format!(
                    "{} now says something else ({place}) about a finding you had touched",
                    run.title
                ),
                wrote: Some(text.clone()),
                states,
            }
        }
        RunEffect::WithdrawalKept { id, .. } => {
            let mut states = vec!["kept exactly as you have it; nothing was removed".to_owned()];
            match finding_of(world, id) {
                Some(finding) => {
                    states.extend(mine(finding, world).states(true));
                    states.push(format!("it says {}", quote(finding.text())));
                }
                None => states.push("it is no longer in the draft".to_owned()),
            }
            Entry {
                symbol: "\u{2260}",
                what: format!(
                    "{} withdrew a finding you had touched; it was kept",
                    run.title
                ),
                wrote: None,
                states,
            }
        }
        RunEffect::Marked { file, path } => Entry {
            symbol: "\u{25c6}",
            what: format!("Marked {path} reviewed"),
            wrote: None,
            states: vec![mark_now(run, file, world).state(&run.title)],
        },
        RunEffect::LeftUnreviewed { path, .. } => Entry {
            symbol: "\u{2298}",
            what: format!("Did not mark {path}: you had unreviewed it"),
            wrote: None,
            states: vec!["left unreviewed".to_owned()],
        },
        _ => Entry {
            symbol: "?",
            what: "An effect this version does not know".to_owned(),
            wrote: None,
            states: Vec::new(),
        },
    }
}

// ---------------------------------------------------------------------------
// Undo.

/// One step an undo takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Remove a finding the run added.
    RemoveFinding(FindingId),
    /// Put a finding the run updated back as it was.
    RestoreRevised(Box<Finding>),
    /// Put a finding the run withdrew back as it was.
    PutBack(Box<Finding>),
    /// Remove a mark the run made.
    RemoveMark(FileId),
}

/// What undoing a run will do and what it keeps, with the reasons.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Each step, with the line the preview and the outcome say.
    pub(crate) steps: Vec<(Step, String)>,
    /// What is kept, one line each, with the reason.
    pub(crate) kept: Vec<String>,
}

impl Plan {
    pub(crate) fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub(crate) fn mark_files(&self) -> Vec<FileId> {
        self.steps
            .iter()
            .filter_map(|(step, _)| match step {
                Step::RemoveMark(file) => Some(file.clone()),
                _ => None,
            })
            .collect()
    }
}

fn joined(reasons: &[String]) -> String {
    reasons.join("; ")
}

/// Plan the undo of `run`: what is still attributable and untouched goes; the
/// rest stays, with why.
pub(crate) fn plan_undo(run: &RunRecord, world: &World) -> Plan {
    let mut plan = Plan::default();
    let mut handled_findings: Vec<FindingId> = Vec::new();
    let mut handled_marks: Vec<FileId> = Vec::new();
    let attributed = |finding: &Finding| {
        finding
            .origin()
            .is_some_and(|origin| origin.plugin() == run.plugin && origin.run() == run.number)
    };
    let effects: &[RunEffect] = run.effects.as_deref().unwrap_or(&[]);
    for effect in effects {
        match effect {
            RunEffect::Added {
                id, place, text, ..
            } => {
                handled_findings.push(id.clone());
                let label = format!("{}: {}", place, quote(text));
                match finding_of(world, id) {
                    None => plan
                        .kept
                        .push(format!("finding {label}: already gone from the draft")),
                    Some(finding) if !attributed(finding) => {
                        let who = finding
                            .origin()
                            .map(|o| format!("{}'s run {}", o.title(), o.run()))
                            .unwrap_or_else(|| "someone else".to_owned());
                        plan.kept.push(format!(
                            "finding {label}: kept, {who} has changed it since and it is \
                             attributed to that run now"
                        ));
                    }
                    Some(finding) => {
                        let mine = mine(finding, world);
                        if mine.any() {
                            plan.kept.push(format!(
                                "finding {label}: kept, {}",
                                joined(&mine.reasons())
                            ));
                        } else {
                            plan.steps.push((
                                Step::RemoveFinding(id.clone()),
                                format!("remove the finding {label}"),
                            ));
                        }
                    }
                }
            }
            RunEffect::Updated { before, .. } => {
                handled_findings.push(before.id().clone());
                let label = format!("finding {}", place_of(before));
                match finding_of(world, before.id()) {
                    None => plan
                        .kept
                        .push(format!("{label} (updated by this run): already gone")),
                    Some(finding) if !attributed(finding) => plan.kept.push(format!(
                        "{label} (updated by this run): kept, a later run has changed it since"
                    )),
                    Some(finding) => {
                        let mine = mine(finding, world);
                        if mine.any() {
                            plan.kept.push(format!(
                                "{label} (updated by this run): kept as it is now, {}",
                                joined(&mine.reasons())
                            ));
                        } else {
                            plan.steps.push((
                                Step::RestoreRevised(before.clone()),
                                format!(
                                    "put the earlier words and place back on {label}: {}",
                                    quote(before.text())
                                ),
                            ));
                        }
                    }
                }
            }
            RunEffect::Withdrew { before } => {
                handled_findings.push(before.id().clone());
                let label = format!("finding {}: {}", place_of(before), quote(before.text()));
                let key = before.origin().map(|origin| origin.key().to_owned());
                let again = key.as_deref().and_then(|key| {
                    world
                        .draft
                        .contributed_finding(&run.plugin, key)
                        .and_then(|finding| {
                            finding
                                .origin()
                                .map(|o| format!("{}'s run {}", o.title(), o.run()))
                        })
                });
                if finding_of(world, before.id()).is_some() {
                    plan.kept.push(format!(
                        "{label} (withdrawn by this run): already in the draft"
                    ));
                } else if let Some(who) = again {
                    plan.kept.push(format!(
                        "{label} (withdrawn by this run): kept as it is, {who} contributed it \
                         again"
                    ));
                } else if world.draft.findings().len() >= proofread_review::MAX_FINDINGS {
                    plan.kept.push(format!(
                        "{label} (withdrawn by this run): not put back, the draft holds as many \
                         findings as it can"
                    ));
                } else {
                    plan.steps.push((
                        Step::PutBack(before.clone()),
                        format!("put back the finding withdrawn by this run: {label}"),
                    ));
                }
            }
            RunEffect::Marked { file, path } => {
                handled_marks.push(file.clone());
                let label = format!("mark on {path}");
                match mark_now(run, file, world) {
                    MarkNow::Standing | MarkNow::Earlier => plan.steps.push((
                        Step::RemoveMark(file.clone()),
                        format!("remove the {label}"),
                    )),
                    MarkNow::Unreviewed => plan.kept.push(format!(
                        "{label}: already removed by you (you unreviewed the file){NOTHING_TO_UNDO}"
                    )),
                    MarkNow::Gone => plan
                        .kept
                        .push(format!("{label}: already removed{NOTHING_TO_UNDO}")),
                    other => plan
                        .kept
                        .push(format!("{label}: kept, it is {}", other.state(&run.title))),
                }
            }
            _ => {}
        }
    }
    // Whatever is still attributed to the run and was not itemized (a record
    // that kept no details, or past its bound).
    let blind = run.effects.is_none() && run.findings_updated > 0;
    for finding in world.draft.findings() {
        if !attributed(finding) || handled_findings.contains(finding.id()) {
            continue;
        }
        let label = format!("finding {}: {}", place_of(finding), quote(finding.text()));
        if blind {
            plan.kept.push(format!(
                "{label}: kept, this run's details are not recorded and it may have updated it, \
                 so its earlier words cannot be restored"
            ));
            continue;
        }
        let mine = mine(finding, world);
        if mine.any() {
            plan.kept
                .push(format!("{label}: kept, {}", joined(&mine.reasons())));
        } else {
            plan.steps.push((
                Step::RemoveFinding(finding.id().clone()),
                format!("remove the {label}"),
            ));
        }
    }
    if let Some(record) = world.coverage {
        for mark in record.marks() {
            let ours = matches!(mark.source(), CoverageSource::Plugin { plugin, run: made, .. }
                if *plugin == run.plugin && *made == run.number);
            if ours && !handled_marks.contains(mark.file()) {
                plan.steps.push((
                    Step::RemoveMark(mark.file().clone()),
                    format!("remove the mark on {}", mark.file().as_str()),
                ));
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::{
        ChangedFile, Comparison, ComparisonContext, ComparisonId, Content, CoverageMode, FileSide,
        FindingOrigin, FindingTarget, ReviewId, ReviewSourceId, Snapshot, SnapshotId,
    };

    const PLUGIN: &str = "dev.example.lint";

    fn comparison() -> Comparison {
        Comparison::new(
            ComparisonId::new("c"),
            Snapshot::new(SnapshotId::new("a"), "main"),
            Snapshot::new(SnapshotId::new("b"), "topic"),
            ["a.txt", "b.txt", "c.txt"].map(|name| {
                ChangedFile::new(
                    FileId::new(name),
                    FileSide::present(name, Content::text("1\n")),
                    FileSide::present(name, Content::text("2\n")),
                )
            }),
        )
    }

    fn change(name: &str) -> ChangeIdentity {
        let c = comparison();
        ChangeIdentity::of(c.file(&FileId::new(name)).unwrap())
    }

    fn draft() -> ReviewDraft {
        ReviewDraft::new(ReviewSourceId::new("s"), ReviewId::new("r"))
    }

    fn record(number: u64, effects: Option<Vec<RunEffect>>) -> RunRecord {
        RunRecord {
            number,
            plugin: PLUGIN.into(),
            title: "Lint".into(),
            analyzer: "lint".into(),
            started: 1_700_000_000,
            finished: 1_700_000_005,
            comparison: ComparisonId::new("c"),
            base_revision: "aaaaaaaaaa".into(),
            head_revision: "bbbbbbbbbb".into(),
            outcome: RunOutcome::Applied,
            findings_added: 0,
            findings_kept: 0,
            findings_refused: 0,
            marks_recorded: 0,
            marks_present: 0,
            marks_refused_off: 0,
            notes: Vec::new(),
            findings_updated: 0,
            findings_withdrawn: 0,
            findings_left: 0,
            marks_held: 0,
            effects,
            effects_omitted: 0,
            undone: None,
        }
    }

    fn add(draft: &mut ReviewDraft, text: &str, key: &str, run: u64) -> FindingId {
        let c = comparison();
        draft
            .add_contributed(
                text,
                ComparisonContext::new(&c, "a", "b"),
                FindingTarget::Comparison,
                FindingOrigin::new(PLUGIN, "Lint", run, key, 1),
            )
            .unwrap()
    }

    fn added(id: &FindingId, key: &str, text: &str) -> RunEffect {
        RunEffect::Added {
            id: id.clone(),
            key: key.into(),
            text: text.into(),
            place: "the whole comparison".into(),
        }
    }

    fn world<'a>(
        draft: &'a ReviewDraft,
        standings: &'a BTreeMap<FindingId, Standing>,
        coverage: Option<&'a ReviewCoverage>,
        changes: &'a dyn Fn(&FileId) -> Option<ChangeIdentity>,
    ) -> World<'a> {
        World {
            draft,
            standings,
            coverage,
            changes,
            provider_title: "GitHub",
        }
    }

    fn here(file: &FileId) -> Option<ChangeIdentity> {
        Some(change(file.as_str()))
    }

    #[test]
    fn untouched_additions_are_undone_and_each_touch_keeps_a_finding_with_its_reason() {
        let mut draft = draft();
        let plain = add(&mut draft, "plain", "k1", 1);
        let edited = add(&mut draft, "edited", "k2", 1);
        let chosen = add(&mut draft, "chosen", "k3", 1);
        let handed = add(&mut draft, "handed", "k4", 1);
        draft.edit(&edited, "my own words").unwrap();
        draft.select(Destination::Forge, &chosen, true).unwrap();
        draft.select(Destination::Handoff, &handed, true).unwrap();
        let run = record(
            1,
            Some(vec![
                added(&plain, "k1", "plain"),
                added(&edited, "k2", "edited"),
                added(&chosen, "k3", "chosen"),
                added(&handed, "k4", "handed"),
            ]),
        );
        let standings = BTreeMap::new();
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert_eq!(
            plan.steps
                .iter()
                .map(|(s, _)| s.clone())
                .collect::<Vec<_>>(),
            vec![Step::RemoveFinding(plain)]
        );
        assert_eq!(plan.kept.len(), 3);
        assert!(plan.kept[0].contains("you edited it"), "{:?}", plan.kept);
        assert!(plan.kept[1].contains("you selected it for GitHub"));
        assert!(plan.kept[2].contains("you selected it for a handoff"));
    }

    #[test]
    fn a_later_runs_change_or_the_reviewers_removal_keeps_what_was_not_the_runs_to_take() {
        let mut draft = draft();
        let updated_later = add(&mut draft, "now", "k1", 2);
        let removed = add(&mut draft, "gone", "k2", 1);
        draft.remove(&removed);
        let run = record(
            1,
            Some(vec![
                added(&updated_later, "k1", "was"),
                added(&removed, "k2", "gone"),
            ]),
        );
        let standings = BTreeMap::new();
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert!(plan.steps.is_empty());
        assert!(plan.kept[0].contains("run 2"), "{:?}", plan.kept);
        assert!(plan.kept[1].contains("already gone"), "{:?}", plan.kept);
    }

    #[test]
    fn an_update_is_restored_and_a_withdrawal_is_put_back_unless_touched_or_contributed_again() {
        let mut draft = draft();
        let c = comparison();
        let id = add(&mut draft, "first", "u", 1);
        let before = draft.finding(&id).unwrap().clone();
        draft
            .revise_contributed(
                &id,
                "second",
                ComparisonContext::new(&c, "a", "b"),
                FindingTarget::Comparison,
                FindingOrigin::new(PLUGIN, "Lint", 2, "u", 2),
            )
            .unwrap();
        let w = add(&mut draft, "to withdraw", "w", 1);
        let withdrawn = draft.withdraw_contributed(&w).unwrap();
        let run = record(
            2,
            Some(vec![
                RunEffect::Updated {
                    before: Box::new(before.clone()),
                    text: "second".into(),
                    place: "the whole comparison".into(),
                },
                RunEffect::Withdrew {
                    before: Box::new(withdrawn.clone()),
                },
            ]),
        );
        let standings = BTreeMap::new();
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert_eq!(
            plan.steps
                .iter()
                .map(|(s, _)| s.clone())
                .collect::<Vec<_>>(),
            vec![
                Step::RestoreRevised(Box::new(before)),
                Step::PutBack(Box::new(withdrawn.clone()))
            ]
        );
        // Contributed again by a later run: the withdrawn one is not put back.
        add(&mut draft, "again", "w", 3);
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert_eq!(plan.steps.len(), 1);
        assert!(
            plan.kept[0].contains("contributed it again"),
            "{:?}",
            plan.kept
        );
        // The reviewer edited the updated finding: kept as it is now.
        draft.edit(&id, "mine").unwrap();
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert!(plan.steps.is_empty());
        assert!(plan.kept.iter().any(|line| line.contains("you edited it")));
    }

    #[test]
    fn a_sent_finding_is_kept_and_says_undoing_changes_nothing_on_github() {
        use crate::publications::{By, Place, PublishedCopy, State, SubmissionAttempt};
        let mut draft = draft();
        let id = add(&mut draft, "sent words", "k", 1);
        let record_of = |state| -> SubmissionAttempt {
            SubmissionAttempt {
                id: "p1".into(),
                state,
                by: By::Forge,
                note: String::new(),
                attempted_at: 1_709_543_520,
                settled_at: Some(1_709_543_520),
                provider: "github".into(),
                provider_title: "GitHub".into(),
                destination: "octo/proofread#12".into(),
                address: "https://github.com/octo/proofread/pull/12".into(),
                account: None,
                review_id: None,
                url: Some("https://github.com/octo/proofread/pull/12#pullrequestreview-1".into()),
                head: "bbbbbbbbbb".into(),
                base: "aaaaaaaaaa".into(),
                verdict: proofread_review::Verdict::Comment,
                summary: String::new(),
                body: String::new(),
                findings: vec![PublishedCopy {
                    finding: id.as_str().to_owned(),
                    text: "sent words".into(),
                    place: Place::Comparison,
                }],
            }
        };
        let mut standings = BTreeMap::new();
        standings.insert(
            id.clone(),
            Standing::of(&[record_of(State::Confirmed)], &id),
        );
        let run = record(1, Some(vec![added(&id, "k", "sent words")]));
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert!(plan.steps.is_empty());
        assert!(
            plan.kept[0].contains("sent to GitHub on 2024-03-04")
                && plan.kept[0].contains("undoing a run changes nothing on GitHub"),
            "{:?}",
            plan.kept
        );
        for word in ["retract", "unsent", "deleted from GitHub"] {
            assert!(!plan.kept[0].contains(word), "{word}");
        }
        standings.insert(
            id.clone(),
            Standing::of(&[record_of(State::NotConfirmed)], &id),
        );
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert!(plan.kept[0].contains("not confirmed"), "{:?}", plan.kept);
        assert!(plan.kept[0].contains("changes nothing on GitHub"));
    }

    fn marked(coverage: &mut ReviewCoverage, file: &str, source: CoverageSource) {
        coverage
            .mark(
                CoverageMode::Manual,
                FileId::new(file),
                change(file),
                source,
                5,
            )
            .unwrap();
    }

    #[test]
    fn a_mark_goes_only_while_it_still_stands_as_the_runs_own() {
        let mut coverage = ReviewCoverage::new(ReviewSourceId::new("s"), ReviewId::new("r"));
        let lint = |run| CoverageSource::plugin(PLUGIN, "Lint", run);
        marked(&mut coverage, "a.txt", lint(1));
        marked(&mut coverage, "b.txt", lint(1));
        marked(&mut coverage, "c.txt", lint(1));
        // The reviewer takes b over, and unreviews c.
        marked(&mut coverage, "b.txt", CoverageSource::Reviewer);
        coverage
            .unmark_by_reviewer(
                CoverageMode::Manual,
                &FileId::new("c.txt"),
                &change("c.txt"),
                9,
            )
            .unwrap();
        let run = record(
            1,
            Some(
                ["a.txt", "b.txt", "c.txt"]
                    .map(|name| RunEffect::Marked {
                        file: FileId::new(name),
                        path: name.into(),
                    })
                    .to_vec(),
            ),
        );
        let draft = draft();
        let standings = BTreeMap::new();
        let plan = plan_undo(&run, &world(&draft, &standings, Some(&coverage), &here));
        assert_eq!(plan.mark_files(), vec![FileId::new("a.txt")]);
        assert!(
            plan.kept[0].contains("replaced by your own mark"),
            "{:?}",
            plan.kept
        );
        assert!(
            plan.kept[1].contains("already removed by you") && is_nothing_to_undo(&plan.kept[1]),
            "{:?}",
            plan.kept
        );
        assert!(!is_nothing_to_undo(&plan.kept[0]));
        assert!(kept_words(&plan.kept[1]).starts_with("Nothing to undo: "));
        assert!(kept_words(&plan.kept[0]).starts_with("Kept: "));
        // The review moved to another change of a.txt: still the run's mark,
        // for an earlier change, and still undone.
        let other = |_: &FileId| Some(change("b.txt"));
        let plan = plan_undo(&run, &world(&draft, &standings, Some(&coverage), &other));
        assert_eq!(plan.mark_files(), vec![FileId::new("a.txt")]);
        // Another run's mark is not this run's.
        marked(&mut coverage, "a.txt", lint(1));
        let other_run = record(2, Some(Vec::new()));
        let plan = plan_undo(
            &other_run,
            &world(&draft, &standings, Some(&coverage), &here),
        );
        assert!(plan.is_empty());
    }

    #[test]
    fn a_run_without_recorded_details_is_undone_by_attribution_alone() {
        let mut draft = draft();
        let mine_id = add(&mut draft, "from run 1", "k", 1);
        let _later = add(&mut draft, "from run 2", "k2", 2);
        let own = draft
            .add(
                "reviewer's own",
                ComparisonContext::new(&comparison(), "a", "b"),
                FindingTarget::Comparison,
            )
            .unwrap();
        let run = record(1, None);
        let standings = BTreeMap::new();
        let plan = plan_undo(&run, &world(&draft, &standings, None, &here));
        assert_eq!(
            plan.steps
                .iter()
                .map(|(s, _)| s.clone())
                .collect::<Vec<_>>(),
            vec![Step::RemoveFinding(mine_id)]
        );
        assert!(
            plan.steps
                .iter()
                .all(|(s, _)| *s != Step::RemoveFinding(own.clone()))
        );
        let inspection = inspect(&run, &world(&draft, &standings, None, &here));
        assert!(inspection.details.unwrap().contains("not recorded"));
    }

    #[test]
    fn inspect_words_each_state_of_a_finding_and_shows_both_texts_after_an_edit() {
        let mut draft = draft();
        let id = add(&mut draft, "analyzer words", "k", 1);
        let run = record(1, Some(vec![added(&id, "k", "analyzer words")]));
        let standings = BTreeMap::new();
        let states = |draft: &ReviewDraft| {
            inspect(&run, &world(draft, &standings, None, &here)).entries[0]
                .states
                .join(" | ")
        };
        assert_eq!(states(&draft), "still as Lint wrote it");
        draft.edit(&id, "my words").unwrap();
        let text = states(&draft);
        assert!(text.contains("edited by you"), "{text}");
        assert!(
            text.contains("wrote \u{201c}analyzer words\u{201d}"),
            "{text}"
        );
        assert!(
            text.contains("now it says \u{201c}my words\u{201d}"),
            "{text}"
        );
        draft.remove(&id);
        assert_eq!(states(&draft), "removed by you");
    }
}
