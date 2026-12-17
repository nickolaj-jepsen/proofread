use proofread_review::FindingId;
use proofread_review_store::{PublishedCopy, SubmissionAttempt};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Each confirmed publication that carries it, oldest first.
    pub(crate) sent: Vec<(SubmissionAttempt, PublishedCopy)>,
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

    pub(crate) fn was_sent(&self) -> bool {
        !self.sent.is_empty()
    }

    pub(crate) fn edited_since(&self, text: &str) -> bool {
        self.sent.last().is_some_and(|(_, copy)| copy.text != text)
    }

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
