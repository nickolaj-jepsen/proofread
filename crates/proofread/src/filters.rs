use proofread_extensions::FilterSubject;
use proofread_review::FileId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) unreviewed: bool,
    pub(crate) needs_look: bool,
    pub(crate) findings: usize,
    pub(crate) updated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hidden {
    pub(crate) files: usize,
    pub(crate) unreviewed: usize,
    pub(crate) needs_look: usize,
    pub(crate) with_findings: usize,
    pub(crate) updated: usize,
}

impl Hidden {
    pub(crate) fn of(files: impl IntoIterator<Item = (bool, Facts)>) -> Self {
        let mut hidden = Self::default();
        for (listed, facts) in files {
            if listed {
                continue;
            }
            hidden.files += 1;
            hidden.unreviewed += usize::from(facts.unreviewed);
            hidden.needs_look += usize::from(facts.needs_look);
            hidden.with_findings += usize::from(facts.findings > 0);
            hidden.updated += usize::from(facts.updated);
        }
        hidden
    }

    pub(crate) fn sentence(&self) -> String {
        if self.files == 0 {
            return "Every file is listed.".to_owned();
        }
        let mut parts = Vec::new();
        if self.unreviewed > 0 {
            parts.push(format!("{} not reviewed", self.unreviewed));
        }
        if self.needs_look > 0 {
            parts.push(format!(
                "{} {} another look",
                self.needs_look,
                if self.needs_look == 1 {
                    "needs"
                } else {
                    "need"
                }
            ));
        }
        if self.with_findings > 0 {
            parts.push(format!("{} with findings", self.with_findings));
        }
        if self.updated > 0 {
            parts.push(format!("{} changed in the update", self.updated));
        }
        if parts.is_empty() {
            "Hidden: none of them is unreviewed, needs another look, has findings or changed \
             in the update."
                .to_owned()
        } else {
            format!("Hidden: {}.", parts.join(" · "))
        }
    }
}

pub(crate) fn summary(shown: usize, total: usize, title: &str, provider: &str) -> String {
    format!("Showing {shown} of {total} files · filter: {title} (plugin {provider})")
}

pub(crate) fn option_label(title: &str, provider: &str) -> String {
    format!("{title} · from {provider} (plugin)")
}

pub(crate) fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

pub(crate) fn hidden_unreviewed_phrase(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => {
            " 1 not reviewed file is hidden by the filter; choose Show all to reach it.".to_owned()
        }
        count => format!(
            " {count} not reviewed files are hidden by the filter; choose Show all to reach them."
        ),
    }
}

pub(crate) struct Active {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) provider: String,
    pub(crate) subject: FilterSubject,
    pub(crate) keeps: Option<std::collections::BTreeSet<FileId>>,
}

#[derive(Default)]
pub(crate) struct FilterUi {
    pub(crate) active: Option<Active>,
    pub(crate) note: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNREVIEWED: Facts = Facts {
        unreviewed: true,
        needs_look: false,
        findings: 0,
        updated: false,
    };

    #[test]
    fn only_hidden_files_are_counted_and_each_fact_is_counted_once_per_file() {
        let looks = Facts {
            unreviewed: false,
            needs_look: true,
            findings: 2,
            updated: true,
        };
        let hidden = Hidden::of([
            (true, UNREVIEWED),
            (false, UNREVIEWED),
            (false, UNREVIEWED),
            (false, looks),
            (false, Facts::default()),
        ]);
        assert_eq!(
            hidden,
            Hidden {
                files: 4,
                unreviewed: 2,
                needs_look: 1,
                with_findings: 1,
                updated: 1,
            },
            "two findings on one file are one file with findings"
        );
        assert_eq!(
            hidden.sentence(),
            "Hidden: 2 not reviewed · 1 needs another look · 1 with findings · 1 changed in \
             the update."
        );
    }

    #[test]
    fn nothing_to_report_is_said_in_words_and_not_by_silence() {
        assert_eq!(
            Hidden::of([(true, UNREVIEWED)]).sentence(),
            "Every file is listed."
        );
        assert!(
            Hidden::of([(false, Facts::default())])
                .sentence()
                .contains("none of them is unreviewed")
        );
        let two = Facts {
            needs_look: true,
            ..Facts::default()
        };
        assert!(
            Hidden::of([(false, two), (false, two)])
                .sentence()
                .contains("2 need another look")
        );
    }

    #[test]
    fn the_wording_names_the_filter_and_its_provider() {
        assert_eq!(
            summary(3, 7, "Tests only", "Example review tools"),
            "Showing 3 of 7 files · filter: Tests only (plugin Example review tools)"
        );
        assert_eq!(
            option_label("Tests only", "Example review tools"),
            "Tests only · from Example review tools (plugin)"
        );
        assert_eq!(short("abcdef", 6), "abcdef");
        assert_eq!(short("abcdefg", 6), "abcde…");
        assert_eq!(hidden_unreviewed_phrase(0), "");
        assert!(hidden_unreviewed_phrase(1).starts_with(" 1 not reviewed file is hidden"));
        assert!(hidden_unreviewed_phrase(3).starts_with(" 3 not reviewed files are hidden"));
    }
}
