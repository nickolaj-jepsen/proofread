use std::time::{SystemTime, UNIX_EPOCH};

use proofread_forge_protocol::Account;
use proofread_forge_transport::accounts::{AccountRecord, KeptAccount, Secret, Standing};

use super::discussion::{Job, Slot};
use super::*;

/// What came of asking the forge about a token, where that is not something
/// known of the kept one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountNote {
    /// The entered token is not kept, and one kept before it is as it was.
    NotSaved(String),
    /// The kept token could not be checked.
    NotChecked(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCheck {
    Entered,
    Kept,
}

/// A provider's account as it is now. It never holds the token.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForgeAccount {
    pub is_kept: bool,
    /// `None` for a token that is not checked yet.
    pub record: Option<AccountRecord>,
    pub checking: Option<AccountCheck>,
    pub note: Option<AccountNote>,
}

#[derive(Default)]
pub(super) struct AccountState {
    /// The one check that runs. Starting another, or changing the account, ends
    /// it, so a late answer finds no check to belong to.
    pub(super) job: Option<Job>,
    entered: Option<Secret>,
    note: Option<(String, AccountNote)>,
    /// The provider whose account was last found to work, until the window
    /// takes it.
    connected: Option<String>,
    /// The generation at which an account last changed: what was asked before
    /// it says nothing about the token kept now.
    changed_at: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl ForgeState {
    pub(crate) fn account(&self, provider: &str) -> ForgeAccount {
        let is_kept = self.account_connected(provider);
        let checking = self
            .account
            .job
            .as_ref()
            .filter(|job| job.request.provider == provider)
            .map(|_| match self.account.entered {
                Some(_) => AccountCheck::Entered,
                None => AccountCheck::Kept,
            });
        ForgeAccount {
            is_kept,
            record: self
                .accounts
                .as_ref()
                .filter(|_| is_kept)
                .and_then(|accounts| accounts.record(provider)),
            checking,
            note: self
                .account
                .note
                .as_ref()
                .filter(|(noted, _)| noted == provider)
                .map(|(_, note)| note.clone()),
        }
    }

    /// The token files no loaded provider uses: theirs is not loaded, or takes
    /// its requests at another address.
    pub(crate) fn unused_accounts(&self) -> Vec<KeptAccount> {
        let Some(accounts) = &self.accounts else {
            return Vec::new();
        };
        accounts
            .kept()
            .into_iter()
            .filter(|kept| {
                kept.origin.is_none() || kept.origin != self.account_origin(&kept.provider)
            })
            .collect()
    }

    /// Asks the forge whose token this is: the one entered, which is kept only
    /// once the forge is known not to refuse it, or the one that is kept.
    pub(crate) fn check_account(
        &mut self,
        provider: &str,
        entered: Option<Secret>,
    ) -> Result<(), String> {
        self.end_account_check();
        let Some(declared) = self.provider(provider) else {
            return Err("That provider is not loaded.".to_owned());
        };
        if !declared.supports(ForgeCapability::Account) {
            if let Some(token) = entered {
                self.keep_account(provider, &token)?;
                self.account.connected = Some(provider.to_owned());
            }
            return Ok(());
        }
        if entered.is_some() && self.account_origin(provider).is_none() {
            return Err(format!(
                "{} names no https:// API address, so there is nowhere to send a token.",
                declared.title
            ));
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.account.entered = entered;
        self.account.job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider: provider.to_owned(),
                title,
                operation: ForgeOperation::Account,
            },
            Vec::new(),
        ));
        Ok(())
    }

    /// Ends the check, and drops a token that was entered and not kept yet.
    pub(crate) fn end_account_check(&mut self) -> bool {
        let ended = self.account.job.take().is_some() | self.account.note.take().is_some();
        self.account.entered = None;
        ended
    }

    pub(super) fn end_account_check_of(&mut self, plugin: &str) {
        if self
            .account
            .job
            .as_ref()
            .is_some_and(|job| job.request.plugin == plugin)
        {
            self.end_account_check();
        }
    }

    pub(crate) fn take_connected_account(&mut self) -> Option<String> {
        self.account.connected.take()
    }

    pub(super) fn entered_token(&self, generation: u64) -> Option<Secret> {
        (self.slot_of(generation) == Some(Slot::Account))
            .then(|| self.account.entered.clone())
            .flatten()
    }

    fn keep_account(&mut self, provider: &str, token: &Secret) -> Result<(), String> {
        let Some(declared) = self.provider(provider) else {
            return Err("That provider is not loaded.".to_owned());
        };
        let Some(base) = self.api_base(provider) else {
            return Err(format!(
                "{} declared no API address, so there is nowhere to send an account's token.",
                declared.title
            ));
        };
        let Some(accounts) = &self.accounts else {
            return Err("Accounts are unavailable.".to_owned());
        };
        accounts.keep(provider, &base, token)?;
        self.account_changed();
        Ok(())
    }

    fn account_changed(&mut self) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.account.changed_at = self.generation;
    }

    /// Keeps a token without asking the forge about it.
    pub(crate) fn connect_account(&mut self, provider: &str, token: &str) -> Result<(), String> {
        let token = Secret::access_token(token)?;
        self.end_account_check();
        self.keep_account(provider, &token)
    }

    pub(crate) fn disconnect_account(&mut self, provider: &str) -> Result<(), String> {
        self.end_account_check();
        let Some(accounts) = &self.accounts else {
            return Ok(());
        };
        accounts.forget(provider)?;
        self.account_changed();
        Ok(())
    }

    fn record_account(&self, provider: &str, login: Option<String>, standing: Standing) {
        let Some(accounts) = &self.accounts else {
            return;
        };
        let login = login.or_else(|| accounts.record(provider).and_then(|known| known.login));
        // A record that cannot be written leaves the token unchecked on the
        // page, which is the truth.
        let _ = accounts.set_record(
            provider,
            &AccountRecord {
                login,
                standing,
                checked_at: now(),
            },
        );
    }

    /// What an ordinary request showed of the kept token. `generation` is that
    /// request's.
    pub(super) fn learn_refused(&self, provider: &str, generation: u64) {
        if generation > self.account.changed_at && self.account_connected(provider) {
            self.record_account(provider, None, Standing::Refused);
        }
    }

    pub(super) fn learn_from(&self, provider: &str, generation: u64, failure: &ForgeFailure) {
        if failure.kind() == ForgeFailureKind::AccountLimited
            && generation > self.account.changed_at
            && self.account_connected(provider)
        {
            let why = Standing::Limited(failure.message().to_owned());
            self.record_account(provider, None, why);
        }
    }

    pub(crate) fn store_account(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        account: &Account,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Account) {
            return false;
        }
        self.account.job = None;
        if let Some(entered) = self.account.entered.take()
            && let Err(problem) = self.keep_account(provider, &entered)
        {
            self.account.note = Some((provider.to_owned(), AccountNote::NotSaved(problem)));
            return true;
        }
        let login = Some(account.login().to_owned());
        self.record_account(provider, login, Standing::Accepted);
        self.account.connected = Some(provider.to_owned());
        true
    }

    pub(super) fn fail_account(&mut self, failure: &ForgeFailure) {
        let Some(job) = self.account.job.take() else {
            return;
        };
        let provider = job.request.provider;
        let entered = self.account.entered.take();
        let why = failure.message().to_owned();
        let refused = failure.kind() == ForgeFailureKind::AccountRejected;
        if refused && entered.is_some() {
            self.account.note = Some((provider, AccountNote::NotSaved(why)));
            return;
        }
        if let Some(entered) = entered
            && let Err(problem) = self.keep_account(&provider, &entered)
        {
            self.account.note = Some((provider, AccountNote::NotSaved(problem)));
            return;
        }
        match failure.kind() {
            ForgeFailureKind::AccountRejected => {
                self.record_account(&provider, None, Standing::Refused);
            }
            ForgeFailureKind::AccountLimited => {
                self.record_account(&provider, None, Standing::Limited(why));
            }
            _ => self.account.note = Some((provider, AccountNote::NotChecked(why))),
        }
    }

    /// Asks again for each thing that failed for want of an account. What was
    /// read without one, and what failed for another reason, stays as it is.
    pub(crate) fn retry_for_account(&mut self, provider: &str) -> bool {
        let opened = self.opened_url().is_some_and(|(of, _)| of == provider);
        if opened
            && self
                .failure
                .as_ref()
                .is_some_and(|failure| failure.kind().is_about_the_account())
        {
            return self.retry_open();
        }
        let mut asked = false;
        if opened {
            if matches!(&self.threads, Some(ForgeThreads::Failed(failure)) if failure.kind().is_about_the_account())
            {
                asked |= self.request_threads();
            }
            if matches!(&self.commits, Some(ForgeCommits::Failed(failure)) if failure.kind().is_about_the_account())
            {
                asked |= self.request_commits();
            }
            if matches!(&self.revision_check, Some(RevisionCheck::Failed(failure)) if failure.kind().is_about_the_account())
            {
                asked |= self.request_revision_check();
            }
        }
        let waiting = self.waiting.as_ref().and_then(|read| {
            let failed =
                matches!(&read.state, ForgeWaiting::Failed(failure) if failure.kind().is_about_the_account());
            (failed && read.provider == provider).then(|| read.repository.clone())
        });
        if let Some(repository) = waiting {
            asked |= self.request_waiting(provider, &repository);
        }
        let pull = self.branch_pull.as_ref().and_then(|read| {
            let failed = matches!(&read.state, ForgeBranchPull::Failed(failure) if failure.kind().is_about_the_account());
            (failed && read.provider == provider)
                .then(|| (read.repository.clone(), read.branch.clone()))
        });
        if let Some((repository, branch)) = pull {
            asked |= self.request_branch_pull(provider, &repository, &branch);
        }
        asked
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use proofread_forge_protocol::{Operation, Request, Value, translate_account};

    use super::*;

    const PLUGIN: &str = "dev.proofread.github";
    const BASE: &str = "https://api.github.com";

    struct Forge {
        state: ForgeState,
        session: u64,
        directory: PathBuf,
    }

    impl Drop for Forge {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn forge(line: u32, operations: Vec<ForgeCapability>) -> Forge {
        let directory =
            std::env::temp_dir().join(format!("proofread-account-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let mut state = ForgeState::default();
        state.configure(
            AccountStore::in_data_home(Some(&directory)),
            BTreeMap::new(),
        );
        state.begin_load(PLUGIN);
        let session = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(operations),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some(BASE.to_owned()),
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load(PLUGIN);
        Forge {
            state,
            session,
            directory,
        }
    }

    const ALL: [ForgeCapability; 4] = [
        ForgeCapability::Open,
        ForgeCapability::Threads,
        ForgeCapability::List,
        ForgeCapability::Account,
    ];

    fn secret(token: &str) -> Secret {
        Secret::access_token(token).unwrap()
    }

    fn account(login: &str) -> Account {
        let value = Value::Object(
            [
                (
                    "schema",
                    Value::String(proofread_forge_protocol::ACCOUNT_SCHEMA.to_owned()),
                ),
                ("request", Value::Number(1.)),
                ("provider", Value::String("github".to_owned())),
                ("login", Value::String(login.to_owned())),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
        );
        let request = Request {
            generation: 1,
            provider: "github",
            operation: Operation::Account,
        };
        translate_account(&value, &request).unwrap()
    }

    fn response(status: u16) -> ProviderResponse {
        ProviderResponse {
            id: "user".to_owned(),
            status,
            authenticated: true,
            body_use: BodyUse::Text,
            body: Some(b"{}".to_vec()),
            link: None,
        }
    }

    impl Forge {
        fn running(&self) -> u64 {
            let requests = self.state.side_requests("github", self.session);
            requests
                .iter()
                .find(|request| request.operation == ForgeOperation::Account)
                .expect("a check runs")
                .generation()
        }

        fn fetch(&mut self) -> (u64, FetchJob) {
            let generation = self.running();
            let request =
                ProviderRequest::new("user", "/user", None, BodyUse::Text, "test").unwrap();
            let job = self
                .state
                .begin_side_fetch(self.session, generation, "github", vec![request])
                .expect("the check asks the forge");
            (generation, job)
        }

        fn accept(&mut self, generation: u64, login: &str) -> bool {
            self.state
                .store_account(self.session, generation, "github", &account(login))
        }

        fn now(&self) -> ForgeAccount {
            self.state.account("github")
        }

        fn kept_token(&self) -> Option<String> {
            let file = self.directory.join("accounts/github.token");
            let text = std::fs::read_to_string(file).ok()?;
            text.lines().nth(1).map(str::to_owned)
        }
    }

    fn failure(kind: ForgeFailureKind) -> ForgeFailure {
        ForgeFailure::new(kind, "Because.")
    }

    #[test]
    fn an_entered_token_is_kept_only_when_the_forge_takes_it() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge
            .state
            .check_account("github", Some(secret("ghp_new")))
            .unwrap();
        assert_eq!(forge.now().checking, Some(AccountCheck::Entered));
        let (generation, job) = forge.fetch();
        assert!(job.entered.is_some(), "the entered token is what is sent");
        assert!(!format!("{:?}", job.entered).contains("ghp_"));
        assert_eq!(
            forge.kept_token(),
            None,
            "nothing is kept while it is asked"
        );

        assert!(forge.accept(generation, "ada"));
        assert_eq!(forge.kept_token().as_deref(), Some("ghp_new"));
        let now = forge.now();
        assert_eq!(now.checking, None);
        let record = now.record.expect("it was checked");
        assert_eq!(record.login.as_deref(), Some("ada"));
        assert_eq!(record.standing, Standing::Accepted);
        assert_eq!(
            forge.state.take_connected_account().as_deref(),
            Some("github")
        );
        assert_eq!(forge.state.take_connected_account(), None);
    }

    #[test]
    fn a_refused_token_is_not_kept_and_the_one_before_it_stays() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_old").unwrap();
        forge
            .state
            .check_account("github", Some(secret("ghp_bad")))
            .unwrap();
        let (generation, _) = forge.fetch();
        assert!(
            forge
                .state
                .finish_fetch(generation, Ok(vec![response(401)]))
        );
        let now = forge.now();
        assert!(
            matches!(&now.note, Some(AccountNote::NotSaved(why)) if why.contains("HTTP 401")),
            "{now:?}"
        );
        assert_eq!(now.record, None, "the refusal was not about the kept token");
        assert_eq!(forge.kept_token().as_deref(), Some("ghp_old"));
        assert_eq!(forge.state.take_connected_account(), None);
    }

    #[test]
    fn a_token_that_could_not_be_checked_is_kept_and_not_called_checked() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge
            .state
            .check_account("github", Some(secret("ghp_new")))
            .unwrap();
        let (generation, _) = forge.fetch();
        forge.state.finish_fetch(
            generation,
            Err(exchange::Unreachable("the request timed out".to_owned())),
        );
        let now = forge.now();
        assert_eq!(forge.kept_token().as_deref(), Some("ghp_new"));
        assert!(now.is_kept && now.record.is_none(), "{now:?}");
        assert!(matches!(now.note, Some(AccountNote::NotChecked(_))));
        assert_eq!(forge.state.take_connected_account(), None);
    }

    #[test]
    fn a_provider_that_checks_nothing_keeps_the_token_unchecked() {
        let mut forge = forge(line!(), vec![ForgeCapability::Open]);
        forge
            .state
            .check_account("github", Some(secret("ghp_new")))
            .unwrap();
        let now = forge.now();
        assert!(now.is_kept && now.record.is_none() && now.checking.is_none());
        assert_eq!(
            forge.state.take_connected_account().as_deref(),
            Some("github"),
            "nothing more can be known of it"
        );
    }

    #[test]
    fn a_limited_token_is_kept_with_the_reason_and_a_check_can_clear_it() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge
            .state
            .check_account("github", Some(secret("ghp_new")))
            .unwrap();
        let generation = forge.running();
        forge
            .state
            .fail_side(generation, failure(ForgeFailureKind::AccountLimited));
        assert_eq!(forge.kept_token().as_deref(), Some("ghp_new"));
        assert_eq!(
            forge.now().record.expect("known").standing,
            Standing::Limited("Because.".to_owned())
        );
        forge.state.check_account("github", None).unwrap();
        assert_eq!(forge.now().checking, Some(AccountCheck::Kept));
        let (generation, job) = forge.fetch();
        assert!(job.entered.is_none());
        assert!(forge.accept(generation, "ada"));
        assert_eq!(
            forge.now().record.expect("known").standing,
            Standing::Accepted
        );
    }

    #[test]
    fn a_late_answer_changes_nothing_after_a_newer_token_a_disconnect_or_a_cancel() {
        let mut forge = forge(line!(), ALL.to_vec());
        for end in ["newer", "disconnect", "cancel", "unload"] {
            let _ = forge.state.disconnect_account("github");
            forge
                .state
                .check_account("github", Some(secret("ghp_slow")))
                .unwrap();
            let (slow, _) = forge.fetch();
            match end {
                "newer" => forge
                    .state
                    .check_account("github", Some(secret("ghp_newer")))
                    .unwrap(),
                "disconnect" => forge.state.disconnect_account("github").unwrap(),
                "cancel" => assert!(forge.state.end_account_check()),
                _ => forge.state.unload(PLUGIN),
            }
            let answers = forge.state.finish_fetch(slow, Ok(vec![response(200)]));
            assert!(!answers, "{end}");
            assert!(!forge.accept(slow, "ada"), "{end}");
            assert_eq!(forge.kept_token(), None, "{end}");
            assert_eq!(forge.state.take_connected_account(), None, "{end}");
        }
    }

    #[test]
    fn a_401_of_an_ordinary_request_is_remembered_of_the_token_it_was_sent_with() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_old").unwrap();
        forge.state.check_account("github", None).unwrap();
        let generation = forge.running();
        assert!(forge.accept(generation, "ada"));

        assert!(
            forge
                .state
                .request_waiting("github", "https://github.com/octo/proofread")
        );
        let read = |forge: &Forge| {
            forge
                .state
                .side_requests("github", forge.session)
                .first()
                .expect("a read waits")
                .generation()
        };
        let early = read(&forge);
        let request = || {
            vec![ProviderRequest::new("waiting", "/search", None, BodyUse::Text, "test").unwrap()]
        };
        forge
            .state
            .begin_side_fetch(forge.session, early, "github", request())
            .unwrap();
        forge.state.connect_account("github", "ghp_new").unwrap();
        forge.state.finish_fetch(early, Ok(vec![response(401)]));
        assert_eq!(forge.now().record, None, "it was about the old token");

        forge
            .state
            .request_waiting("github", "https://github.com/octo/proofread");
        let late = read(&forge);
        forge
            .state
            .begin_side_fetch(forge.session, late, "github", request())
            .unwrap();
        forge.state.finish_fetch(late, Ok(vec![response(401)]));
        assert_eq!(
            forge.now().record.expect("learned").standing,
            Standing::Refused
        );
    }

    #[test]
    fn only_what_failed_for_want_of_an_account_is_asked_again() {
        let mut forge = forge(line!(), ALL.to_vec());
        let repository = "https://github.com/octo/proofread";
        let waiting = |forge: &Forge| forge.state.waiting().expect("a list").state().clone();
        for (kind, again) in [
            (ForgeFailureKind::AccountRequired, true),
            (ForgeFailureKind::AccountRejected, true),
            (ForgeFailureKind::AccountLimited, true),
            (ForgeFailureKind::Unreachable, false),
        ] {
            forge.state.request_waiting("github", repository);
            let generation = forge.state.side_requests("github", forge.session)[0].generation();
            forge.state.fail_side(generation, failure(kind));
            assert_eq!(forge.state.retry_for_account("github"), again, "{kind:?}");
            assert_eq!(waiting(&forge) == ForgeWaiting::Loading, again, "{kind:?}");
        }

        let url = "https://github.com/octo/proofread/pull/12";
        forge.state.request_open(url).unwrap();
        forge
            .state
            .fail_with(ForgeFailureKind::Unreachable, "Offline.");
        assert!(!forge.state.retry_for_account("github"));
        assert!(!forge.state.retry_for_account("other"));
        forge
            .state
            .fail_with(ForgeFailureKind::AccountRequired, "Connect.");
        assert!(forge.state.retry_for_account("github"));
        assert!(forge.state.failure().is_none(), "it is being opened again");
    }

    #[test]
    fn a_token_of_another_address_or_provider_is_listed_as_not_in_use() {
        let mut forge = forge(line!(), ALL.to_vec());
        let accounts = AccountStore::in_data_home(Some(&forge.directory));
        forge.state.connect_account("github", "ghp_one").unwrap();
        accounts
            .connect("gitlab", "https://gitlab.com", "glpat_two")
            .unwrap();
        let unused = |forge: &Forge| -> Vec<String> {
            let unused = forge.state.unused_accounts();
            unused.into_iter().map(|kept| kept.provider).collect()
        };
        assert_eq!(unused(&forge), ["gitlab"]);
        accounts
            .connect("github", "https://github.example", "ghp_three")
            .unwrap();
        assert_eq!(unused(&forge), ["github", "gitlab"]);
        forge.state.disconnect_account("gitlab").unwrap();
        assert_eq!(unused(&forge), ["github"]);
    }
}
