//! What this device knows of one finding's publication, from the records.
//!
//! A leaf: `runs`, `findings` and `publications` all read a finding's
//! standing, and none of them owns it.

use proofread_review::FindingId;
use proofread_review_store::{PublishedCopy, SubmissionAttempt};

/// What one finding's standing is, from the records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Each confirmed publication that carries it, oldest first.
    pub(crate) sent: Vec<(SubmissionAttempt, PublishedCopy)>,
    /// Each attempt that may have carried it and is not confirmed.
    pub(crate) uncertain: Vec<SubmissionAttempt>,
}

impl Standing {
    pub(crate) fn of(records: &[SubmissionAttempt], finding: &FindingId) -> Self {
        let mut standing = Self::default();
        for record in records {
            let Some(copy) = record.findings.iter().find(|copy| copy.finding == *finding) else {
                continue;
            };
            if record.is_sent() {
                standing.sent.push((record.clone(), copy.clone()));
            } else if record.is_uncertain() {
                standing.uncertain.push(record.clone());
            }
        }
        standing
    }

    /// Whether the finding went to the forge, as far as is known.
    pub(crate) fn was_sent(&self) -> bool {
        !self.sent.is_empty()
    }

    /// Whether the finding's words are not the words last sent.
    pub(crate) fn edited_since(&self, text: &str) -> bool {
        self.sent.last().is_some_and(|(_, copy)| copy.text != text)
    }

    /// What the reviewer must read before sending it again, when anything.
    pub(crate) fn resend_warning(&self) -> Option<String> {
        let mut words = Vec::new();
        if let Some((record, _)) = self.sent.last() {
            words.push(format!(
                "Already sent to {} on {}. Sending it again posts a second copy; {} is not \
                 asked to deduplicate.",
                record.provider_title,
                proofread_clock::describe_time(record.at()),
                record.provider_title
            ));
        }
        if let Some(record) = self.uncertain.last() {
            words.push(format!(
                "An earlier attempt on {} to send it may have reached {}. Check the pull request \
                 ({}) first, and settle that attempt in the publication history.",
                proofread_clock::describe_time(record.attempted_at),
                record.provider_title,
                record.address
            ));
        }
        (!words.is_empty()).then(|| words.join(" "))
    }
}
