use std::time::{SystemTime, UNIX_EPOCH};

use proofread_forge_protocol::Account;
use proofread_forge_transport::accounts::{
    AccountRecord, KeptAccount, Limit, LimitedRequest, Secret, Standing, TokenFile,
};

use super::discussion::{Job, Slot, rejects_the_account};
use super::*;

/// What came of asking the forge about a token, where that is not something
/// known of the kept one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountNote {
    /// The entered token is not kept, and one kept before it is as it was.
    NotSaved(String),
    /// The kept token could not be checked.
    NotChecked(String),
    /// The forge knows the kept token, which does not say whether the limit
    /// that another request met is gone.
    LimitStands,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCheck {
    Entered,
    Kept,
}

/// What was found out about an account since the window last asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountNews {
    /// It works, as far as is known.
    Works(String),
    /// The forge knows the token. A limit that another request met stands until
    /// that request succeeds.
    Known(String),
}

impl AccountNews {
    pub fn provider(&self) -> &str {
        match self {
            Self::Works(provider) | Self::Known(provider) => provider,
        }
    }
}

/// What a request can say about the token it was sent with.
pub(super) struct Evidence {
    pub(super) provider: String,
    pub(super) generation: u64,
    /// `None` when it was sent without an account.
    pub(super) token_file: Option<TokenFile>,
    pub(super) request: Option<LimitedRequest>,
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
    news: Option<AccountNews>,
    /// The provider whose limit a person waits to see gone after a check.
    proving: Option<String>,
    /// The generation at which each provider's account last changed: what was
    /// asked before it says nothing about the token kept now.
    changed_at: BTreeMap<String, u64>,
    /// The generation of the request each standing was last learned from. An
    /// older one that ends later says nothing more.
    learned_at: BTreeMap<String, u64>,
}

/// The part of an address that access is given to: the repository.
fn place(address: &str) -> &str {
    address.split("/pull/").next().unwrap_or(address)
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
                self.account.news = Some(AccountNews::Works(provider.to_owned()));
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
        self.account.proving = None;
        ended
    }

    /// Ends the check of this provider's account, and leaves another's alone.
    pub(crate) fn end_account_check_for(&mut self, provider: &str) -> bool {
        let checked = self.account.job.as_ref();
        if checked.is_some_and(|job| job.request.provider == provider) {
            return self.end_account_check();
        }
        if self.account.proving.as_deref() == Some(provider) {
            self.account.proving = None;
        }
        let noted = self.account.note.as_ref();
        if noted.is_some_and(|(noted, _)| noted == provider) {
            self.account.note = None;
            return true;
        }
        false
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

    pub(crate) fn take_account_news(&mut self) -> Option<AccountNews> {
        self.account.news.take()
    }

    /// Changes whenever the provider's account is kept, replaced or forgotten
    /// here.
    pub(crate) fn account_revision(&self, provider: &str) -> u64 {
        self.account.changed_at.get(provider).copied().unwrap_or(0)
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
        self.account_changed(provider);
        Ok(())
    }

    /// What is prepared names the account it was prepared for, and is sent with
    /// the one there is then: it has to be prepared again.
    fn account_changed(&mut self, provider: &str) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.account
            .changed_at
            .insert(provider.to_owned(), self.generation);
        if self.opened_url().is_some_and(|(of, _)| of == provider) {
            self.drop_unsent_submission();
            if matches!(
                self.write,
                Some(ForgeWrite::Preparing { .. } | ForgeWrite::Confirm(_))
            ) {
                self.cancel_write();
            }
            self.drop_unsent_acts();
        }
    }

    /// Keeps a token without asking the forge about it.
    pub(crate) fn connect_account(&mut self, provider: &str, token: &str) -> Result<(), String> {
        let token = Secret::access_token(token)?;
        self.end_account_check_for(provider);
        self.keep_account(provider, &token)
    }

    pub(crate) fn disconnect_account(&mut self, provider: &str) -> Result<(), String> {
        self.end_account_check_for(provider);
        let Some(accounts) = &self.accounts else {
            return Ok(());
        };
        accounts.forget(provider)?;
        self.account_changed(provider);
        Ok(())
    }

    /// Forgets a token that no loaded provider uses, and nothing that one does.
    pub(crate) fn forget_unused_account(&self, provider: &str) -> Result<(), String> {
        let unused = self.unused_accounts();
        if !unused.iter().any(|kept| kept.provider == provider) {
            return Err("This token is in use now. Disconnect the account instead.".to_owned());
        }
        self.accounts
            .as_ref()
            .map_or(Ok(()), |accounts| accounts.forget(provider))
    }

    /// The token file a request of this provider is sent with now.
    pub(super) fn token_file_of(&self, provider: &str) -> Option<TokenFile> {
        let accounts = self.accounts.as_ref()?;
        self.account_connected(provider)
            .then(|| accounts.token_file(provider))
            .flatten()
    }

    pub(super) fn open_evidence(&self) -> Option<Evidence> {
        let request = self.request.as_ref()?;
        Some(Evidence {
            provider: request.provider.clone(),
            generation: request.generation,
            token_file: self.token_file,
            request: request.operation.limited_request(),
        })
    }

    /// `None` for the check itself, which says what it found on its own.
    pub(super) fn evidence_of(&self, slot: Slot) -> Option<Evidence> {
        if slot == Slot::Account {
            return None;
        }
        let job = self.job(slot)?;
        let mut request = job.request.operation.limited_request();
        // A review is sent by the job that asked last whether it had moved.
        if slot == Slot::Submit
            && matches!(self.submit.state, Some(ForgeSubmission::Sending))
            && let Some(request) = &mut request
        {
            request.operation = "submit".to_owned();
        }
        Some(Evidence {
            provider: job.request.provider.clone(),
            generation: job.request.generation,
            token_file: job.token_file,
            request,
        })
    }

    /// Records what was found out about the token file a request was sent with.
    fn record_account(
        &self,
        provider: &str,
        of: Option<TokenFile>,
        login: Option<String>,
        standing: Standing,
    ) {
        let (Some(accounts), Some(of)) = (&self.accounts, of) else {
            return;
        };
        let login = login.or_else(|| accounts.record(provider).and_then(|known| known.login));
        // A record that cannot be written leaves the token unchecked on the
        // page, which is the truth.
        let _ = accounts.set_record(
            provider,
            of,
            &AccountRecord {
                login,
                standing,
                checked_at: now(),
            },
        );
    }

    fn standing(&self, provider: &str) -> Option<Standing> {
        let record = self.accounts.as_ref()?.record(provider)?;
        Some(record.standing)
    }

    /// Writes what an ordinary request showed of the kept token, where that is
    /// news: not for a request from before the last change or lesson.
    fn learn(&mut self, evidence: &Evidence, standing: Standing) {
        let provider = &evidence.provider;
        let learned_at = self.account.learned_at.get(provider).copied().unwrap_or(0);
        if evidence.token_file.is_none()
            || evidence.generation < learned_at.max(self.account_revision(provider))
        {
            return;
        }
        // A person who just checked is told that it was met again.
        let waits = |(of, note): &mut (String, AccountNote)| {
            of == provider && *note == AccountNote::LimitStands
        };
        let is_awaited = self.account.note.take_if(waits).is_some();
        if !is_awaited && self.standing(provider).as_ref() == Some(&standing) {
            return;
        }
        self.record_account(provider, evidence.token_file, None, standing);
        self.account
            .learned_at
            .insert(provider.clone(), evidence.generation);
    }

    /// What the forge answered one round of requests.
    pub(super) fn learn_from_answers(
        &mut self,
        evidence: &Evidence,
        responses: &[ProviderResponse],
    ) {
        if is_refused(responses) {
            self.learn(evidence, Standing::Refused);
        } else if is_taken(responses) {
            self.learn_known(evidence);
        }
    }

    /// The forge took the token: it does not refuse it any more.
    fn learn_known(&mut self, evidence: &Evidence) {
        if self.standing(&evidence.provider) == Some(Standing::Refused) {
            self.learn(evidence, Standing::Accepted);
        }
    }

    /// The whole request succeeded, so a limit that it met before is gone.
    pub(super) fn learn_done(&mut self, evidence: &Evidence) {
        let Some(Standing::Limited(Limit { met: Some(met), .. })) =
            self.standing(&evidence.provider)
        else {
            return;
        };
        let is_gone = evidence.request.as_ref().is_some_and(|done| {
            done.operation == met.operation && place(&done.address) == place(&met.address)
        });
        if !is_gone {
            return;
        }
        self.learn(evidence, Standing::Accepted);
        if self.standing(&evidence.provider) == Some(Standing::Accepted)
            && self.account.proving.as_ref() == Some(&evidence.provider)
        {
            self.account.proving = None;
            self.account.news = Some(AccountNews::Works(evidence.provider.clone()));
        }
    }

    /// A read whose answer the provider understood. Nothing is learned from one
    /// the forge answered without the account.
    pub(super) fn learn_answered(&mut self, slot: Slot) {
        if self.job(slot).is_some_and(|job| is_taken(&job.responses))
            && let Some(evidence) = self.evidence_of(slot)
        {
            self.learn_done(&evidence);
        }
    }

    /// A write the forge answered with success. It is always sent with the
    /// account.
    pub(super) fn learn_taken(&mut self, slot: Slot) {
        if let Some(evidence) = self.evidence_of(slot) {
            self.learn_known(&evidence);
        }
    }

    pub(super) fn learn_written(&mut self, slot: Slot) {
        self.learn_taken(slot);
        if let Some(evidence) = self.evidence_of(slot) {
            self.learn_done(&evidence);
        }
    }

    /// A write the forge did not make. `why` is what is said of it.
    pub(super) fn learn_from_write(
        &mut self,
        slot: Slot,
        response: &exchange::WriteResponse,
        why: &str,
    ) {
        let Some(evidence) = self.evidence_of(slot) else {
            return;
        };
        if !rejects_the_account(response) {
            return;
        }
        let standing = if response.status == 401 {
            Standing::Refused
        } else {
            Standing::Limited(Limit {
                why: why.to_owned(),
                met: evidence.request.clone(),
            })
        };
        self.learn(&evidence, standing);
    }

    pub(super) fn learn_from(&mut self, evidence: &Evidence, failure: &ForgeFailure) {
        if failure.kind() == ForgeFailureKind::AccountLimited {
            let limit = Limit {
                why: failure.message().to_owned(),
                met: evidence.request.clone(),
            };
            self.learn(evidence, Standing::Limited(limit));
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
        let asked_with = self.account.job.take().and_then(|job| job.token_file);
        if let Some(entered) = self.account.entered.take() {
            if let Err(problem) = self.keep_account(provider, &entered) {
                self.account.note = Some((provider.to_owned(), AccountNote::NotSaved(problem)));
                return true;
            }
        } else if asked_with != self.token_file_of(provider) {
            self.note_replaced(provider);
            return true;
        }
        self.account
            .learned_at
            .insert(provider.to_owned(), generation);
        let of = self.token_file_of(provider);
        let login = Some(account.login().to_owned());
        let record = self
            .accounts
            .as_ref()
            .and_then(|accounts| accounts.record(provider));
        if let Some(record) = record
            && matches!(&record.standing, Standing::Limited(limit) if limit.met.is_some())
        {
            if let (Some(accounts), Some(of)) = (&self.accounts, of) {
                let _ = accounts.set_record(provider, of, &AccountRecord { login, ..record });
            }
            self.account.note = Some((provider.to_owned(), AccountNote::LimitStands));
            self.account.proving = Some(provider.to_owned());
            self.account.news = Some(AccountNews::Known(provider.to_owned()));
            return true;
        }
        self.record_account(provider, of, login, Standing::Accepted);
        self.account.news = Some(AccountNews::Works(provider.to_owned()));
        true
    }

    fn note_replaced(&mut self, provider: &str) {
        let why = "The token was changed while it was checked.".to_owned();
        self.account.note = Some((provider.to_owned(), AccountNote::NotChecked(why)));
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
        if let Some(entered) = entered {
            if let Err(problem) = self.keep_account(&provider, &entered) {
                self.account.note = Some((provider, AccountNote::NotSaved(problem)));
                return;
            }
        } else if job.token_file.is_some() && job.token_file != self.token_file_of(&provider) {
            self.note_replaced(&provider);
            return;
        }
        let standing = match failure.kind() {
            ForgeFailureKind::AccountRejected => Standing::Refused,
            ForgeFailureKind::AccountLimited => Standing::Limited(Limit { why, met: None }),
            _ => {
                self.account.note = Some((provider, AccountNote::NotChecked(why)));
                return;
            }
        };
        self.record_account(&provider, self.token_file_of(&provider), None, standing);
        self.account
            .learned_at
            .insert(provider, job.request.generation);
    }

    /// Asks again for each read that failed for want of an account, and drops
    /// what was said of a change that did: no change is made again by itself.
    /// What was read without an account, and what failed for another reason,
    /// stays as it is.
    pub(crate) fn retry_for_account(&mut self, provider: &str) -> bool {
        let opened = self.opened_url().is_some_and(|(of, _)| of == provider);
        let mut asked = false;
        if opened
            && self
                .failure
                .as_ref()
                .is_some_and(|failure| failure.kind().is_about_the_account())
        {
            // Opening reads the threads and the rest of it again.
            asked |= self.retry_open();
        } else if opened {
            asked |= self.settle_acts_for_account();
            asked |= self.forget_files_refused();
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

    use proofread_forge_protocol::{
        Operation, Request, Value, translate_account, translate_waiting,
    };

    use super::*;

    const PLUGIN: &str = "dev.proofread.github";
    const BASE: &str = "https://api.github.com";
    const REPOSITORY: &str = "https://github.com/octo/proofread";
    const PULL: &str = "https://github.com/octo/proofread/pull/12";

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

    fn waiting_list() -> WaitingList {
        let value = Value::Object(
            [
                (
                    "schema",
                    Value::String(proofread_forge_protocol::WAITING_SCHEMA.to_owned()),
                ),
                ("request", Value::Number(1.)),
                ("provider", Value::String("github".to_owned())),
                ("waiting", Value::Array(Vec::new())),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
        );
        let request = Request {
            generation: 1,
            provider: "github",
            operation: Operation::Waiting,
        };
        translate_waiting(&value, &request).unwrap()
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

        /// Sends the first read that waits, and says which it is.
        fn send(&mut self) -> u64 {
            let generation = self.state.side_requests("github", self.session)[0].generation();
            let request = ProviderRequest::new("it", "/it", None, BodyUse::Text, "test").unwrap();
            self.state
                .begin_side_fetch(self.session, generation, "github", vec![request])
                .expect("the read asks the forge");
            generation
        }

        fn ask_waiting(&mut self) -> u64 {
            self.state.request_waiting("github", REPOSITORY);
            self.send()
        }

        fn waiting_arrives(&mut self, generation: u64) {
            assert!(self.state.finish_fetch(generation, Ok(vec![response(200)])));
            assert!(
                self.state
                    .store_waiting(self.session, generation, "github", waiting_list(),)
            );
        }

        fn standing(&self) -> Option<Standing> {
            self.now().record.map(|record| record.standing)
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

    fn works() -> Option<AccountNews> {
        Some(AccountNews::Works("github".to_owned()))
    }

    fn limit(operation: &str, address: &str) -> Standing {
        Standing::Limited(Limit {
            why: "Because.".to_owned(),
            met: Some(LimitedRequest {
                address: address.to_owned(),
                operation: operation.to_owned(),
            }),
        })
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
        assert_eq!(forge.state.take_account_news(), works());
        assert_eq!(forge.state.take_account_news(), None);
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
        assert_eq!(forge.state.take_account_news(), None);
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
        assert_eq!(forge.state.take_account_news(), None);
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
            forge.state.take_account_news(),
            works(),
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
            Standing::Limited(Limit {
                why: "Because.".to_owned(),
                met: None
            })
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
            assert_eq!(forge.state.take_account_news(), None, "{end}");
        }
    }

    #[test]
    fn a_401_of_an_ordinary_request_is_remembered_of_the_token_it_was_sent_with() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_old").unwrap();
        forge.state.check_account("github", None).unwrap();
        let (generation, _) = forge.fetch();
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
    fn a_check_does_not_clear_a_limit_that_another_request_met() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_kept").unwrap();
        let read = forge.ask_waiting();
        forge
            .state
            .fail_side(read, failure(ForgeFailureKind::AccountLimited));
        let met = limit("waiting", REPOSITORY);
        assert_eq!(forge.standing(), Some(met.clone()));

        forge.state.check_account("github", None).unwrap();
        let (check, _) = forge.fetch();
        assert!(forge.accept(check, "ada"));
        assert_eq!(forge.standing(), Some(met.clone()));
        assert_eq!(
            forge.now().record.unwrap().login.as_deref(),
            Some("ada"),
            "whose token it is, is known all the same"
        );
        assert_eq!(
            forge.state.take_account_news(),
            Some(AccountNews::Known("github".to_owned()))
        );

        assert_eq!(forge.now().note, Some(AccountNote::LimitStands));

        assert!(forge.state.retry_for_account("github"));
        let read = forge.send();
        forge
            .state
            .fail_side(read, failure(ForgeFailureKind::AccountLimited));
        assert_eq!(forge.standing(), Some(met));
        assert_eq!(forge.now().note, None, "it was met again");
        assert_eq!(forge.state.take_account_news(), None);

        assert!(forge.state.retry_for_account("github"));
        let read = forge.send();
        forge.waiting_arrives(read);
        assert_eq!(forge.standing(), Some(Standing::Accepted));
        assert_eq!(
            forge.state.take_account_news(),
            works(),
            "the person who checked it waits for this"
        );
    }

    #[test]
    fn a_limit_is_gone_when_the_same_request_succeeds_and_for_no_other() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_kept").unwrap();
        for (met, gone) in [
            (limit("waiting", REPOSITORY), true),
            (limit("open", PULL), false),
            (limit("waiting", "https://github.com/octo/other"), false),
        ] {
            let of = forge.state.token_file_of("github");
            forge
                .state
                .record_account("github", of, Some("ada".to_owned()), met.clone());
            let read = forge.ask_waiting();
            forge.waiting_arrives(read);
            let expected = if gone { Standing::Accepted } else { met };
            assert_eq!(forge.standing(), Some(expected));
            assert_eq!(forge.state.take_account_news(), None, "nobody checked it");
        }
    }

    #[test]
    fn a_later_success_clears_a_refusal_and_an_earlier_one_does_not() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_kept").unwrap();
        forge.state.request_open(PULL).unwrap();
        let open = forge.state.request_for("github").unwrap().generation();
        let request = ProviderRequest::new("pull", "/it", None, BodyUse::Text, "test").unwrap();
        forge
            .state
            .begin_fetch(forge.session, open, "github", vec![request])
            .unwrap();
        let later = forge.ask_waiting();
        forge.state.finish_fetch(later, Ok(vec![response(401)]));
        assert_eq!(forge.standing(), Some(Standing::Refused));
        forge.state.finish_fetch(open, Ok(vec![response(200)]));
        assert_eq!(
            forge.standing(),
            Some(Standing::Refused),
            "it was asked before the refusal"
        );

        let public = forge.ask_waiting();
        let without = ProviderResponse {
            authenticated: false,
            ..response(200)
        };
        forge.state.finish_fetch(public, Ok(vec![without]));
        assert_eq!(forge.standing(), Some(Standing::Refused));
        let again = forge.ask_waiting();
        forge.state.finish_fetch(again, Ok(vec![response(200)]));
        assert_eq!(forge.standing(), Some(Standing::Accepted));
    }

    #[test]
    fn nothing_is_written_while_the_standing_stays_the_same() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_kept").unwrap();
        let file = forge.directory.join("accounts/github.json");
        let read = forge.ask_waiting();
        forge.waiting_arrives(read);
        assert!(!file.exists(), "a success is no check of whose it is");
        for status in [401, 200] {
            let read = forge.ask_waiting();
            forge.state.finish_fetch(read, Ok(vec![response(status)]));
            let written = std::fs::read(&file).unwrap();
            std::fs::write(&file, [written.as_slice(), b"\n"].concat()).unwrap();
            let read = forge.ask_waiting();
            forge.state.finish_fetch(read, Ok(vec![response(status)]));
            assert!(std::fs::read(&file).unwrap().ends_with(b"\n"), "{status}");
        }
    }

    #[test]
    fn an_answer_about_a_token_replaced_from_outside_is_not_recorded() {
        let mut forge = forge(line!(), ALL.to_vec());
        forge.state.connect_account("github", "ghp_old").unwrap();
        let read = forge.ask_waiting();
        // Off Unix a token file is told from the one before it by its time
        // alone, which moves in steps of some milliseconds.
        let later = || {
            std::thread::sleep(std::time::Duration::from_millis(if cfg!(unix) {
                0
            } else {
                50
            }))
        };
        later();
        AccountStore::in_data_home(Some(&forge.directory))
            .connect("github", BASE, "ghp_other")
            .unwrap();
        forge.state.finish_fetch(read, Ok(vec![response(401)]));
        assert_eq!(forge.now().record, None);

        forge.state.check_account("github", None).unwrap();
        let (check, _) = forge.fetch();
        later();
        AccountStore::in_data_home(Some(&forge.directory))
            .connect("github", BASE, "ghp_another")
            .unwrap();
        assert!(forge.accept(check, "ada"));
        let now = forge.now();
        assert_eq!(now.record, None);
        assert!(matches!(now.note, Some(AccountNote::NotChecked(_))));
        assert_eq!(forge.state.take_account_news(), None);
    }

    #[test]
    fn another_providers_check_goes_on_when_a_token_not_in_use_is_removed() {
        let mut forge = forge(line!(), ALL.to_vec());
        let accounts = AccountStore::in_data_home(Some(&forge.directory));
        accounts
            .connect("gitlab", "https://gitlab.com", "glpat_two")
            .unwrap();
        forge
            .state
            .check_account("github", Some(secret("ghp_new")))
            .unwrap();
        let (check, _) = forge.fetch();
        assert!(!forge.state.end_account_check_for("gitlab"));
        forge.state.forget_unused_account("gitlab").unwrap();
        assert!(forge.state.unused_accounts().is_empty());
        assert!(forge.accept(check, "ada"));
        assert_eq!(forge.kept_token().as_deref(), Some("ghp_new"));

        assert!(forge.state.forget_unused_account("github").is_err());
        assert_eq!(forge.kept_token().as_deref(), Some("ghp_new"));
        forge.state.check_account("github", None).unwrap();
        assert!(forge.state.end_account_check_for("github"));
        assert_eq!(forge.now().checking, None);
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

        forge.state.request_waiting("github", REPOSITORY);
        let generation = forge.state.side_requests("github", forge.session)[0].generation();
        let kind = ForgeFailureKind::AccountRequired;
        forge.state.fail_side(generation, failure(kind));
        forge.state.fail_with(kind, "Connect.");
        assert!(forge.state.retry_for_account("github"));
        assert!(forge.state.failure().is_none(), "it is being opened again");
        assert_eq!(waiting(&forge), ForgeWaiting::Loading, "and so is the list");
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
