use iced::{
    Alignment, Element, Fill, Font, Length, Task,
    widget::{
        Space, button, checkbox, column, container, pick_list, row, scrollable, text, text_input,
        tooltip,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
use trogdor::{
    discovery::{self, Discovery},
    model::*,
    onboarding::{self, AuthVerification, LoginLaunchOutcome},
    profiles, service,
    setup_wizard::{self, EnvironmentScan, HarnessScanItem, HarnessSetupOutcome},
    shim::{MasterShimState, PathResolutionState},
    store::Store,
};

const WAIT_AUTH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const TOTAL_STEPS: usize = 4;

/// Capitalized display wrapper for `Provider` inside desktop dropdowns so users see
/// `"Claude"`, `"Codex"`, `"Antigravity"` instead of raw lowercase slugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProviderChoice(Provider);

impl ProviderChoice {
    fn all() -> Vec<Self> {
        Provider::ALL.into_iter().map(Self).collect()
    }
}

impl std::fmt::Display for ProviderChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(super::appearance::provider_name(self.0.as_str()))
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Cancel,
    JumpStep(usize),
    Page(usize),
    AccountsPage(usize),
    CopyStatus,
    Scan,
    EnvironmentScanned(Result<Box<EnvironmentScan>, String>),
    ToggleInstallShims(bool),
    ToggleEnableMaestro(bool),
    ApplyHarnesses,
    HarnessesApplied(Result<(HarnessSetupOutcome, Box<EnvironmentScan>), String>),
    CopyReloadHint,
    Choose(String, bool),
    Import,
    Name(String),
    Budget(String),
    Provider(Provider),
    Create,
    LaunchLogin(String),
    LoginLaunched(Result<LoginLaunchOutcome, String>),
    Verify(String),
    VerifyAll,
    Verified(Result<Vec<AuthVerification>, String>, bool),
    AuthRefreshed(String),
    Login(String),
    Next,
    Back,
    Fallback(bool),
    Threshold(String),
    Finish,
    Changed(Result<String, String>),
    Closed,
}

pub struct Setup {
    pub step: usize,
    pub busy: bool,
    pub auto_launched: bool,
    page: usize,
    account_page: usize,
    creating: bool,
    importing: bool,
    verifying: bool,
    applying_harnesses: bool,
    env_scan: Option<EnvironmentScan>,
    install_shims: bool,
    enable_maestro: bool,
    user_touched_install_shims: bool,
    user_touched_enable_maestro: bool,
    harness_outcome: Option<HarnessSetupOutcome>,
    reload_copied: bool,
    report: Option<Discovery>,
    selected: BTreeSet<String>,
    auth_status: BTreeMap<String, AuthVerification>,
    waiting_auth: Option<(String, Instant)>,
    name: String,
    budget: String,
    provider: Provider,
    fallback: bool,
    threshold: String,
    notice: String,
    error: Option<String>,
}

impl Setup {
    pub fn is_locked(&self) -> bool {
        self.busy || self.verifying
    }

    pub fn new(policy: Option<&Policy>) -> Self {
        Self {
            step: 0,
            busy: false,
            auto_launched: false,
            page: 0,
            account_page: 0,
            creating: false,
            importing: false,
            verifying: false,
            applying_harnesses: false,
            env_scan: None,
            install_shims: false,
            enable_maestro: false,
            user_touched_install_shims: false,
            user_touched_enable_maestro: false,
            harness_outcome: None,
            reload_copied: false,
            report: None,
            selected: BTreeSet::new(),
            auth_status: BTreeMap::new(),
            waiting_auth: None,
            name: String::new(),
            budget: String::new(),
            provider: policy
                .and_then(|p| p.provider_order.first().copied())
                .unwrap_or(Provider::Codex),
            fallback: policy.is_some_and(|p| p.provider_order.len() > 1),
            threshold: format!("{:.0}", policy.map_or(90., |p| p.threshold_pct)),
            notice: String::new(),
            error: None,
        }
    }

    /// Populate offline environment data for deterministic GPU captures without touching host files.
    pub fn set_capture_env(&mut self, scan: EnvironmentScan) {
        self.apply_env_scan(scan);
    }

    fn apply_env_scan(&mut self, scan: EnvironmentScan) {
        let (rec_shims, rec_maestro) = recommended_harness_checks(&scan);
        if !self.user_touched_install_shims {
            self.install_shims = rec_shims;
        }
        if !self.user_touched_enable_maestro {
            self.enable_maestro = rec_maestro;
        }
        self.report = Some(scan.discovery.clone());
        self.env_scan = Some(scan);
        self.selected.clear();
        self.page = 0;
    }

    fn shims_configured(&self) -> bool {
        self.harness_outcome
            .as_ref()
            .is_some_and(|o| o.shims_installed)
            || self.env_scan.as_ref().is_some_and(|env| {
                env.shim_status.as_ref().is_some_and(|s| {
                    matches!(
                        s.master,
                        MasterShimState::Active | MasterShimState::ShellConfigured
                    )
                })
            })
    }

    fn maestro_configured(&self) -> bool {
        self.harness_outcome
            .as_ref()
            .is_some_and(|o| o.maestro_enabled)
            || self
                .env_scan
                .as_ref()
                .is_some_and(|env| env.maestro_shims_enabled)
    }

    fn current_reload_hint(&self) -> Option<&str> {
        if let Some(hint) = self
            .harness_outcome
            .as_ref()
            .and_then(|o| o.shell_reload_hint.as_deref())
        {
            return Some(hint);
        }
        self.env_scan.as_ref().and_then(|env| {
            let show = env.posix_shims_supported
                && env.shim_status.as_ref().is_some_and(|s| {
                    matches!(
                        s.master,
                        MasterShimState::Active | MasterShimState::ShellConfigured
                    )
                });
            show.then_some(env.shell_reload_hint.as_str())
        })
    }

    fn is_provider_installed(&self, p: Provider) -> bool {
        if let Some(r) = &self.report
            && let Some(h) = r
                .harnesses
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case(p.as_str()))
        {
            return h.installed;
        }
        if let Some(env) = &self.env_scan
            && let Some(item) = env
                .harnesses
                .iter()
                .find(|item| item.tool.provider_key() == p.as_str())
        {
            return item.detected_path.is_some() || item.state != PathResolutionState::NotInstalled;
        }
        true
    }

    fn connected_provider_order(&self, snapshot: Option<&Snapshot>) -> Vec<Provider> {
        let Some(s) = snapshot else {
            return Vec::new();
        };
        if !self.is_provider_installed(self.provider)
            || !s
                .accounts
                .iter()
                .any(|a| a.account.provider == self.provider)
        {
            return Vec::new();
        }
        let mut order = vec![self.provider];
        if self.fallback {
            for p in Provider::ALL.into_iter().filter(|p| *p != self.provider) {
                if self.is_provider_installed(p)
                    && s.accounts.iter().any(|a| a.account.provider == p)
                {
                    order.push(p);
                }
            }
        }
        order
    }

    fn can_finish_current(&self, snapshot: Option<&Snapshot>) -> bool {
        let valid_threshold = self
            .threshold
            .trim()
            .parse::<f64>()
            .is_ok_and(|n| n.is_finite() && (1.0..=100.0).contains(&n));
        if !valid_threshold {
            return false;
        }
        let order = self.connected_provider_order(snapshot);
        if self.fallback {
            order.len() >= 2
        } else {
            !order.is_empty()
        }
    }

    fn wants_harness_apply(&self) -> bool {
        let Some(env) = &self.env_scan else {
            return false;
        };
        env.posix_shims_supported
            && (self.install_shims || (env.maestro_detected && self.enable_maestro))
    }

    /// Non-blocking background verification poll while waiting for a launched terminal sign-in.
    pub fn poll_waiting(&mut self, store: &Store) -> Task<Message> {
        if self.is_locked() {
            return Task::none();
        }
        let Some((id, started)) = self.waiting_auth.clone() else {
            return Task::none();
        };
        if started.elapsed() > WAIT_AUTH_TIMEOUT {
            self.waiting_auth = None;
            return Task::none();
        }
        self.verifying = true;
        let s = store.clone();
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || onboarding::verify_account(&s, &id))
                    .await
                    .map_err(|_| "Credential check stopped.".to_string())?
                    .map_err(|e| e.to_string())?;
                Ok(vec![res])
            },
            |r| Message::Verified(r, true),
        )
    }

    fn work(
        &mut self,
        store: Store,
        f: impl FnOnce(Store) -> anyhow::Result<String> + Send + 'static,
    ) -> Task<Message> {
        if self.is_locked() {
            return Task::none();
        }
        self.busy = true;
        self.error = None;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || f(store))
                    .await
                    .map_err(|_| "Setup task could not finish.".to_string())?
                    .map_err(|e| e.to_string())
            },
            Message::Changed,
        )
    }

    pub fn update(&mut self, message: Message, store: &Store) -> Task<Message> {
        match message {
            Message::Cancel => {}
            Message::JumpStep(idx) => {
                if !self.is_locked() && idx < TOTAL_STEPS {
                    self.step = idx;
                    self.error = None;
                }
            }
            Message::Page(page) => self.page = page,
            Message::AccountsPage(page) => self.account_page = page,
            Message::CopyStatus => {
                return iced::clipboard::write(self.error.as_ref().unwrap_or(&self.notice).clone());
            }
            Message::Scan => {
                if self.is_locked() {
                    return Task::none();
                }
                self.busy = true;
                self.applying_harnesses = false;
                self.error = None;
                let s = store.clone();
                return Task::perform(
                    async move {
                        let scan =
                            tokio::task::spawn_blocking(move || setup_wizard::scan_environment(&s))
                                .await
                                .map_err(|_| "Environment scan could not finish.".to_string())?;
                        Ok(Box::new(scan))
                    },
                    Message::EnvironmentScanned,
                );
            }
            Message::EnvironmentScanned(result) => {
                self.busy = false;
                self.applying_harnesses = false;
                match result {
                    Ok(scan) => {
                        self.apply_env_scan(*scan);
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Message::ToggleInstallShims(on) => {
                if !self.is_locked() {
                    self.install_shims = on;
                    self.user_touched_install_shims = true;
                    self.harness_outcome = None;
                }
            }
            Message::ToggleEnableMaestro(on) => {
                if !self.is_locked() {
                    self.enable_maestro = on;
                    self.user_touched_enable_maestro = true;
                    self.harness_outcome = None;
                }
            }
            Message::ApplyHarnesses => {
                if self.is_locked() || !self.wants_harness_apply() {
                    return Task::none();
                }
                let install_shims = self.install_shims;
                let enable_maestro = self
                    .env_scan
                    .as_ref()
                    .is_some_and(|env| env.maestro_detected && self.enable_maestro);
                self.busy = true;
                self.applying_harnesses = true;
                self.error = None;
                let s = store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let outcome = setup_wizard::apply_harness_setup(
                                &s,
                                install_shims,
                                enable_maestro,
                            )?;
                            let scan = setup_wizard::scan_environment(&s);
                            Ok::<_, anyhow::Error>((outcome, Box::new(scan)))
                        })
                        .await
                        .map_err(|_| "Harness setup could not finish.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::HarnessesApplied,
                );
            }
            Message::HarnessesApplied(result) => {
                self.busy = false;
                self.applying_harnesses = false;
                match result {
                    Ok((outcome, scan)) => {
                        self.user_touched_install_shims = false;
                        self.user_touched_enable_maestro = false;
                        self.apply_env_scan(*scan);
                        self.reload_copied = false;
                        self.notice = if outcome.warnings.is_empty() {
                            outcome.summary.clone()
                        } else {
                            format!("{} ({})", outcome.summary, outcome.warnings[0])
                        };
                        self.harness_outcome = Some(outcome);
                        self.error = None;
                    }
                    Err(e) => {
                        self.error = Some(e);
                    }
                }
            }
            Message::CopyReloadHint => {
                if let Some(snippet) = self.current_reload_hint().map(str::to_string) {
                    self.reload_copied = true;
                    self.notice =
                        format!("Copied '{snippet}' — run it in any already-open terminal tabs.");
                    return iced::clipboard::write(snippet);
                }
            }
            Message::Choose(key, on) => {
                if on {
                    self.selected.insert(key);
                } else {
                    self.selected.remove(&key);
                }
            }
            Message::Name(v) => {
                self.name = v;
                self.error = None;
            }
            Message::Budget(v) => {
                self.budget = v;
                self.error = None;
            }
            Message::Provider(v) => self.provider = v,
            Message::Fallback(v) => self.fallback = v,
            Message::Threshold(v) => self.threshold = v,
            Message::Import => {
                if self.is_locked() || self.selected.is_empty() {
                    return Task::none();
                }
                let budget = match super::parse_optional_daily_budget(&self.budget) {
                    Ok(budget) => budget,
                    Err(err) => {
                        self.error = Some(err);
                        return Task::none();
                    }
                };
                self.importing = true;
                let keys = self.selected.clone();
                return self.work(store.clone(), move |s| {
                    let mut imported = 0;
                    let mut errors = vec![];
                    for key in keys {
                        match discovery::import_default(&s, &key, None, budget) {
                            Ok(_) => imported += 1,
                            Err(e) => errors.push(e.to_string()),
                        }
                    }
                    if !errors.is_empty() {
                        anyhow::bail!(
                            "Imported {imported} accounts. Remaining accounts: {}",
                            errors.join(" ")
                        );
                    }
                    Ok(format!(
                        "Imported {imported} accounts. Source profiles are unchanged. Refresh to verify capacity; keychain-only accounts need sign-in."
                    ))
                });
            }
            Message::Create => {
                if self.is_locked() {
                    return Task::none();
                }
                let id = match trogdor::model::normalize_account_id(&self.name) {
                    Ok(id) => id,
                    Err(err) => {
                        self.error = Some(err.to_string());
                        return Task::none();
                    }
                };
                let budget = match super::parse_optional_daily_budget(&self.budget) {
                    Ok(budget) => budget,
                    Err(err) => {
                        self.error = Some(err);
                        return Task::none();
                    }
                };
                self.creating = true;
                let provider = self.provider;
                return self.work(store.clone(), move |s| {
                    profiles::executable(provider)?;
                    s.add(provider, &id, budget)?;
                    Ok(format!(
                        "Created {id}. Click Launch sign-in below to authenticate in an isolated terminal — Trogdor verifies credentials automatically."
                    ))
                });
            }
            Message::LaunchLogin(id) => {
                if self.is_locked() {
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                let s = store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            onboarding::launch_login_terminal(&s, &id)
                        })
                        .await
                        .map_err(|_| "Could not start sign-in terminal.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::LoginLaunched,
                );
            }
            Message::LoginLaunched(result) => {
                self.busy = false;
                match result {
                    Ok(LoginLaunchOutcome::TerminalLaunched {
                        terminal,
                        account_id,
                        env_preview,
                        ..
                    }) => {
                        self.waiting_auth = Some((account_id.clone(), Instant::now()));
                        self.error = None;
                        self.notice = format!(
                            "Opened {terminal} for {account_id} ({env_preview}). Complete login there — Trogdor checks automatically."
                        );
                    }
                    Ok(LoginLaunchOutcome::ClipboardOnly {
                        reason,
                        account_id,
                        fallback_command,
                        ..
                    }) => {
                        self.waiting_auth = Some((account_id, Instant::now()));
                        self.error = None;
                        self.notice = reason;
                        return iced::clipboard::write(fallback_command);
                    }
                    Err(e) => {
                        self.error = Some(e);
                    }
                }
            }
            Message::Verify(id) => {
                if self.is_locked() {
                    return Task::none();
                }
                self.verifying = true;
                self.error = None;
                let s = store.clone();
                return Task::perform(
                    async move {
                        let s_refresh = s.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            onboarding::verify_account(&s, &id)
                        })
                        .await
                        .map_err(|_| "Verification could not finish.".to_string())?
                        .map_err(|e| e.to_string())?;
                        if res.authenticated {
                            let _ = service::refresh(&s_refresh).await;
                        }
                        Ok(vec![res])
                    },
                    |r| Message::Verified(r, false),
                );
            }
            Message::VerifyAll => {
                if self.is_locked() {
                    return Task::none();
                }
                self.verifying = true;
                self.error = None;
                let s = store.clone();
                return Task::perform(
                    async move {
                        let s_refresh = s.clone();
                        let results = tokio::task::spawn_blocking(move || {
                            onboarding::verify_all_accounts(&s)
                        })
                        .await
                        .map_err(|_| "Verification could not finish.".to_string())?
                        .map_err(|e| e.to_string())?;
                        if results.iter().any(|r| r.authenticated) {
                            let _ = service::refresh(&s_refresh).await;
                        }
                        Ok(results)
                    },
                    |r| Message::Verified(r, false),
                );
            }
            Message::Verified(result, background) => {
                self.verifying = false;
                match result {
                    Ok(results) => {
                        let mut captured_waited = None;
                        for r in &results {
                            if let Some((waiting_id, _)) = &self.waiting_auth
                                && waiting_id == &r.account_id
                                && r.authenticated
                            {
                                captured_waited = Some((r.account_id.clone(), r.detail.clone()));
                            }
                            self.auth_status.insert(r.account_id.clone(), r.clone());
                        }
                        if let Some((id, detail)) = captured_waited {
                            self.waiting_auth = None;
                            self.error = None;
                            if background {
                                // Hold `verifying` lock and route to dedicated message so
                                // `busy`/`creating`/`importing` can never be clobbered.
                                self.verifying = true;
                                self.notice = format!("{id}: {detail} — checking quota…");
                                let s = store.clone();
                                return Task::perform(
                                    async move {
                                        let _ = service::refresh(&s).await;
                                        format!("{id}: {detail}")
                                    },
                                    Message::AuthRefreshed,
                                );
                            }
                            self.notice = format!("{id}: {detail}");
                        } else if !background {
                            self.error = None;
                            if results.len() == 1 {
                                let r = &results[0];
                                self.notice = format!("{}: {}", r.account_id, r.detail);
                            } else {
                                let ok_count = results.iter().filter(|r| r.authenticated).count();
                                self.notice =
                                    format!("Verified {} of {} accounts.", ok_count, results.len());
                            }
                        }
                    }
                    Err(e) => {
                        if !background {
                            self.error = Some(e);
                        }
                    }
                }
            }
            Message::AuthRefreshed(notice) => {
                self.verifying = false;
                self.error = None;
                self.notice = notice;
            }
            Message::Login(id) => match service::cli_binary() {
                Ok(binary) => {
                    self.notice = "Sign-in command copied. Run it in your terminal; Trogdor uses the provider's own login.".into();
                    return iced::clipboard::write(profiles::cli_command(
                        &binary,
                        &store.root,
                        &["login", &id],
                    ));
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Message::Next => {
                if !self.is_locked() {
                    self.step = (self.step + 1).min(TOTAL_STEPS - 1);
                    self.error = None;
                }
            }
            Message::Back => {
                if !self.is_locked() {
                    self.step = self.step.saturating_sub(1);
                    self.error = None;
                }
            }
            Message::Finish => {
                let (provider, fallback, threshold) =
                    (self.provider, self.fallback, self.threshold.clone());
                let shims_configured = self.shims_configured();
                let maestro_configured = self.maestro_configured();
                return self.work(store.clone(), move |s| {
                    let n = threshold
                        .trim()
                        .parse::<f64>()
                        .map_err(|_| anyhow::anyhow!("Enter a switch threshold from 1 to 100."))?;
                    let accounts = s.accounts()?;
                    profiles::executable(provider)?;
                    anyhow::ensure!(
                        accounts.iter().any(|a| a.provider == provider),
                        "Add an account for {provider} before enabling it."
                    );
                    let mut order = vec![provider];
                    if fallback {
                        for p in Provider::ALL.into_iter().filter(|p| *p != provider) {
                            if accounts.iter().any(|a| a.provider == p)
                                && profiles::executable(p).is_ok()
                            {
                                order.push(p);
                            }
                        }
                        anyhow::ensure!(
                            order.len() >= 2,
                            "Connect accounts for at least two installed providers to enable cross-provider sharing, or turn it off."
                        );
                    }
                    s.update_policy(|p| {
                        p.provider_order = order;
                        p.threshold_pct = n;
                        Ok(())
                    })?;
                    setup_wizard::mark_completed(
                        &s,
                        TOTAL_STEPS - 1,
                        shims_configured,
                        maestro_configured,
                    )?;
                    Ok("Setup saved. Monitor running. Use Conversation for context-preserving turns; routing waits for fresh capacity.".into())
                });
            }
            Message::Changed(result) => {
                self.busy = false;
                match result {
                    Ok(n) => {
                        let done = n.starts_with("Setup saved.");
                        if self.creating {
                            self.name.clear();
                            self.budget.clear();
                        }
                        if self.importing {
                            self.selected.clear();
                            self.step = 2;
                        }
                        self.creating = false;
                        self.importing = false;
                        self.notice = n;
                        self.error = None;
                        if done {
                            return Task::done(Message::Closed);
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.creating = false;
                        self.importing = false;
                    }
                }
            }
            Message::Closed => {}
        }
        Task::none()
    }

    fn view_harnesses_step<'a>(&'a self, c: super::appearance::Colors) -> Element<'a, Message> {
        use super::appearance::{compact, hint, primary, secondary};
        let locked = self.is_locked();

        let scan_label = if self.busy && !self.applying_harnesses {
            "Scanning…"
        } else {
            "Rescan"
        };
        let detected_count = self.env_scan.as_ref().map_or(0, |env| {
            env.harnesses
                .iter()
                .filter(|h| {
                    h.detected_path.is_some()
                        || matches!(
                            h.state,
                            PathResolutionState::Shimmed | PathResolutionState::Shadowed(_)
                        )
                })
                .count()
        });
        let mut left = column![
            row![
                column![
                    row![
                        text("Detected AI CLIs")
                            .size(16)
                            .font(super::appearance::font_semibold()),
                        super::appearance::pill(
                            format!("{detected_count} found"),
                            if detected_count > 0 {
                                c.positive
                            } else {
                                c.muted
                            },
                            super::appearance::mix(
                                c.surface,
                                if detected_count > 0 {
                                    c.positive
                                } else {
                                    c.muted
                                },
                                0.14
                            ),
                            super::appearance::mix(
                                c.border_subtle,
                                if detected_count > 0 {
                                    c.positive
                                } else {
                                    c.muted
                                },
                                0.42
                            ),
                        ),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text("Tools discovered on your PATH. Active sessions stay untouched.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(3)
                .width(Fill),
                button(
                    text(scan_label)
                        .size(12)
                        .font(super::appearance::font_semibold())
                )
                .padding([7, 12])
                .style(secondary)
                .on_press_maybe((!locked).then_some(Message::Scan)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if let Some(env) = &self.env_scan {
            let mut list = column![].spacing(7);
            for item in &env.harnesses {
                let (badge_label, badge_color) = harness_badge(item, c);
                let pc = super::appearance::provider_colors(item.tool.provider_key(), c);
                let path_el: Element<'a, Message> = match &item.detected_path {
                    Some(path) => {
                        let full = path.display().to_string();
                        hint(compact(&full, 32), full, c)
                    }
                    None => text("Not found on PATH").size(11).color(c.muted).into(),
                };
                let badge_el: Element<'a, Message> = match &item.state {
                    PathResolutionState::Shadowed(blocker) => {
                        let tip = format!(
                            "Shadowed by {} — enable automatic switching to place Trogdor shims ahead on PATH.",
                            compact(&blocker.display().to_string(), 52)
                        );
                        super::appearance::tip(
                            super::appearance::status_pill(badge_label, badge_color, c),
                            tip,
                            iced::widget::tooltip::Position::Top,
                            c,
                        )
                    }
                    _ => super::appearance::status_pill(badge_label, badge_color, c),
                };
                list = list.push(super::appearance::rail_row(
                    row![
                        column![
                            text(&item.display_name)
                                .size(13)
                                .font(super::appearance::font_semibold())
                                .color(c.ink),
                            text(&item.binary_name)
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(pc.accent),
                        ]
                        .spacing(2)
                        .width(104),
                        container(path_el).width(Fill),
                        container(badge_el).width(126).align_x(Alignment::End),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    if item.detected_path.is_some()
                        || item.state != PathResolutionState::NotInstalled
                    {
                        pc.accent
                    } else {
                        c.border_subtle
                    },
                    30.0,
                    c,
                ));
            }
            left = left
                .push(scrollable(container(list).padding(iced::padding::right(6))).height(Fill));
        } else {
            left = left.push(super::appearance::empty_state_card(
                "Environment scan",
                if self.busy {
                    "Scanning your Mac…"
                } else {
                    "Ready to detect AI CLIs"
                },
                if self.busy {
                    "Checking installed CLIs, shell PATH, and Maestro configuration."
                } else {
                    "Click Rescan to detect installed Claude, Codex, Antigravity, Gemini, and Grok CLIs."
                },
                c,
            ));
        }

        let mut right = column![].spacing(10);
        if let Some(env) = &self.env_scan {
            if env.posix_shims_supported {
                let mut config_card = column![
                    row![
                        column![
                            super::appearance::kicker("Recommended", c),
                            text("Automatic CLI switching")
                                .size(15)
                                .font(super::appearance::font_semibold()),
                        ]
                        .spacing(2)
                        .width(Fill),
                        super::appearance::status_pill(
                            if self.shims_configured() {
                                "Active"
                            } else {
                                "Optional"
                            },
                            if self.shims_configured() {
                                c.positive
                            } else {
                                c.accent
                            },
                            c,
                        ),
                    ]
                    .align_y(Alignment::Center),
                    checkbox(self.install_shims)
                        .label("Route terminal CLI launches through Trogdor")
                        .size(17)
                        .text_size(12)
                        .style(super::appearance::checkbox_style)
                        .on_toggle_maybe((!locked).then_some(Message::ToggleInstallShims)),
                    text("Adds lightweight wrappers in ~/.trogdor/shims so new CLI launches always use your active account.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(7);

                if env.maestro_detected {
                    config_card = config_card
                        .push(super::appearance::divider(c))
                        .push(
                            checkbox(self.enable_maestro)
                                .label("Connect Maestro agents automatically")
                                .size(17)
                                .text_size(12)
                                .style(super::appearance::checkbox_style)
                                .on_toggle_maybe((!locked).then_some(Message::ToggleEnableMaestro)),
                        )
                        .push(
                            text(if env.maestro_shims_enabled {
                                "Maestro is already wired to Trogdor shims."
                            } else {
                                "Maestro detected — new agent turns will switch accounts seamlessly."
                            })
                            .size(11)
                            .color(if env.maestro_shims_enabled {
                                c.positive
                            } else {
                                c.muted
                            }),
                        );
                }

                let apply_label = if self.applying_harnesses {
                    "Configuring…"
                } else if self.harness_outcome.is_some() {
                    "Re-apply setup"
                } else {
                    "Enable automatic switching"
                };
                let apply_enabled = !locked && self.wants_harness_apply();
                let apply_style: fn(&iced::Theme, button::Status) -> button::Style =
                    if self.harness_outcome.is_none() && self.wants_harness_apply() {
                        primary
                    } else {
                        secondary
                    };
                config_card = config_card.push(
                    row![
                        button(
                            text(apply_label)
                                .size(13)
                                .font(super::appearance::font_semibold())
                        )
                        .padding([9, 15])
                        .style(apply_style)
                        .on_press_maybe(apply_enabled.then_some(Message::ApplyHarnesses)),
                        Space::new().width(Fill),
                    ]
                    .align_y(Alignment::Center),
                );
                right = right.push(super::appearance::hero_card(
                    config_card,
                    if self.shims_configured() {
                        c.positive
                    } else {
                        c.accent
                    },
                    c,
                ));

                if let Some(reload_hint) = self.current_reload_hint() {
                    right = right.push(super::appearance::well_box(
                        column![
                            row![
                                super::appearance::kicker("Reload open terminal tabs", c),
                                Space::new().width(Fill),
                                button(
                                    text(if self.reload_copied {
                                        "Copied ✓"
                                    } else {
                                        "Copy"
                                    })
                                    .size(11)
                                    .font(super::appearance::font_semibold())
                                )
                                .padding([4, 9])
                                .style(secondary)
                                .on_press(Message::CopyReloadHint),
                            ]
                            .align_y(Alignment::Center),
                            text(reload_hint)
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.ink),
                        ]
                        .spacing(5),
                        c,
                    ));
                }

                if let Some(outcome) = &self.harness_outcome
                    && !outcome.warnings.is_empty()
                {
                    let warn_text = outcome.warnings.join(" ");
                    right = right.push(super::appearance::well_box(
                        hint(compact(&warn_text, 96), warn_text, c),
                        c,
                    ));
                }

                if env.crew_detected {
                    right = right.push(super::appearance::sub_card(
                        row![
                            super::appearance::status_dot(c.accent, 7.0),
                            text("Crew detected — discovered accounts are ready on Step 2.")
                                .size(11)
                                .color(c.ink),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    ));
                }
            } else {
                let detected_count = env
                    .harnesses
                    .iter()
                    .filter(|h| h.detected_path.is_some())
                    .count();
                right = right.push(super::appearance::hero_card(
                    column![
                        text("Native Windows isolation")
                            .size(15)
                            .font(super::appearance::font_semibold()),
                        text("Windows launches each CLI with isolated profile environment variables natively — no POSIX PATH shims or shell profile edits are required.")
                            .size(12)
                            .color(c.muted),
                        text(format!(
                            "{detected_count} of {} supported CLIs detected on PATH.",
                            env.harnesses.len()
                        ))
                        .size(11)
                        .color(if detected_count > 0 {
                            c.positive
                        } else {
                            c.muted
                        }),
                    ]
                    .spacing(6),
                    c.positive,
                    c,
                ));
            }
        }

        let trust_row = |dot: iced::Color, title: &'static str, detail: &'static str| {
            row![
                super::appearance::status_dot(dot, 6.0),
                column![
                    text(title)
                        .size(12)
                        .font(super::appearance::font_semibold())
                        .color(c.ink),
                    text(detail).size(11).color(c.muted),
                ]
                .spacing(1),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        };
        right = right
            .push(Space::new().height(Fill))
            .push(super::appearance::sub_card(
                column![
                    super::appearance::kicker("Safe by design", c),
                    trust_row(
                        c.positive,
                        "Zero disruption to active sessions",
                        "Running terminals keep their existing profile path."
                    ),
                    trust_row(
                        c.accent,
                        "Reversible anytime",
                        "Configure or cleanly revert shims in Settings → System shims."
                    ),
                ]
                .spacing(7),
                c,
            ));

        row![
            container(left).width(Length::FillPortion(12)).height(Fill),
            container(right).width(Length::FillPortion(10)).height(Fill),
        ]
        .spacing(18)
        .height(Fill)
        .into()
    }

    pub fn view<'a>(
        &'a self,
        snapshot: Option<&'a Snapshot>,
        c: super::appearance::Colors,
    ) -> Element<'a, Message> {
        use super::appearance::{compact, hint, page_range, panel, primary, secondary};
        let locked = self.is_locked();
        let step_badge =
            |idx: usize, num: &'static str, label: &'static str| -> Element<'a, Message> {
                let active = self.step == idx;
                let done = self.step > idx;
                let (fg, bg, border_col, prefix) = if active {
                    (c.on_accent, c.primary_bg, c.primary_bg, num)
                } else if done {
                    (
                        c.positive,
                        super::appearance::mix(c.surface, c.positive, 0.14),
                        super::appearance::mix(c.border_subtle, c.positive, 0.48),
                        "✓",
                    )
                } else {
                    (c.muted, c.well, c.border_subtle, num)
                };
                let content = row![
                    text(prefix)
                        .size(11)
                        .font(super::appearance::font_mono_bold())
                        .color(fg),
                    text(label)
                        .size(11)
                        .font(if active || done {
                            super::appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                        .color(if active {
                            fg
                        } else if done {
                            c.ink
                        } else {
                            c.muted
                        }),
                ]
                .spacing(5)
                .align_y(Alignment::Center);
                button(content)
                    .padding([5, 11])
                    .style(move |_, status| {
                        let hovered = matches!(status, button::Status::Hovered);
                        button::Style {
                            background: Some(
                                if active {
                                    bg
                                } else if hovered {
                                    super::appearance::mix(bg, c.raised, 0.55)
                                } else {
                                    bg
                                }
                                .into(),
                            ),
                            text_color: fg,
                            border: iced::Border {
                                radius: 999.into(),
                                width: 1.0,
                                color: if hovered && !active {
                                    c.accent
                                } else {
                                    border_col
                                },
                            },
                            ..Default::default()
                        }
                    })
                    .on_press_maybe((!locked).then_some(Message::JumpStep(idx)))
                    .into()
            };

        let (step_title, step_subtitle) = match self.step {
            0 => (
                "Welcome to Trogdor",
                "Step 1 of 4 · Detect your AI CLIs and enable seamless account switching.",
            ),
            1 => (
                "Import existing accounts",
                "Step 2 of 4 · Copy discovered Crew or native profiles without modifying the originals.",
            ),
            2 => (
                "Connect & verify accounts",
                "Step 3 of 4 · Create isolated 0700 profiles and sign in with each provider's native CLI.",
            ),
            _ => (
                "Choose your switching rule",
                "Step 4 of 4 · Pick your starting provider and quota threshold, then start monitoring.",
            ),
        };

        let header = row![
            column![
                text(step_title)
                    .size(21)
                    .font(super::appearance::font_semibold())
                    .color(c.ink),
                text(step_subtitle).size(12).color(c.muted),
            ]
            .spacing(3)
            .width(Fill),
            row![
                step_badge(0, "1", "Tools"),
                text("›").size(12).color(c.muted),
                step_badge(1, "2", "Import"),
                text("›").size(12).color(c.muted),
                step_badge(2, "3", "Accounts"),
                text("›").size(12).color(c.muted),
                step_badge(3, "4", "Routing"),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let content: Element<'a, Message> = match self.step {
            0 => self.view_harnesses_step(c),
            1 => {
                let mut tools_list = column![
                    row![
                        column![
                            super::appearance::kicker("Environment", c),
                            text("Detected providers")
                                .size(14)
                                .font(super::appearance::font_semibold()),
                        ]
                        .spacing(2)
                        .width(Fill),
                        button(
                            text(if self.busy { "Scanning…" } else { "Rescan" })
                                .size(11)
                                .font(super::appearance::font_semibold())
                        )
                        .padding([5, 10])
                        .style(secondary)
                        .on_press_maybe((!locked).then_some(Message::Scan)),
                    ]
                    .align_y(Alignment::Center),
                ]
                .spacing(7);
                if let Some(r) = &self.report {
                    let supported: Vec<_> = r.harnesses.iter().filter(|h| h.supported).collect();
                    if supported.is_empty() {
                        tools_list = tools_list.push(
                            text("No provider CLI scan results yet. Click Rescan to check.")
                                .size(11)
                                .color(c.muted),
                        );
                    }
                    for h in supported {
                        let pc = super::appearance::provider_colors(&h.name.to_lowercase(), c);
                        tools_list =
                            tools_list.push(
                                row![
                                    super::appearance::status_dot(
                                        if h.installed { pc.accent } else { c.muted },
                                        7.0
                                    ),
                                    text(
                                        super::appearance::provider_name(&h.name.to_lowercase())
                                            .to_string(),
                                    )
                                    .size(12)
                                    .font(super::appearance::font_semibold())
                                    .color(if h.installed { c.ink } else { c.muted })
                                    .width(Fill),
                                    text(if h.installed {
                                        "Installed"
                                    } else {
                                        "Not found"
                                    })
                                    .size(11)
                                    .color(if h.installed { c.positive } else { c.muted }),
                                ]
                                .spacing(7)
                                .align_y(Alignment::Center),
                            );
                    }
                    let other = r
                        .harnesses
                        .iter()
                        .filter(|h| !h.supported)
                        .map(|h| h.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !other.is_empty() {
                        tools_list = tools_list.push(hint(
                            "Other tools detected",
                            format!("{other}: adapters not supported yet."),
                            c,
                        ));
                    }
                    if !r.notices.is_empty() {
                        tools_list =
                            tools_list.push(hint("Discovery details", r.notices.join("\n"), c));
                    }
                } else {
                    tools_list = tools_list.push(
                        text("Click Rescan to check installed providers.")
                            .size(11)
                            .color(c.muted),
                    );
                }

                let mut budget_card = column![
                    super::appearance::kicker("Optional guardrail", c),
                    text("Daily token budget")
                        .size(13)
                        .font(super::appearance::font_semibold()),
                    text("Leave blank to track provider quotas without a local daily cap.")
                        .size(11)
                        .color(c.muted),
                    text_input("e.g. 100000", &self.budget)
                        .on_input(Message::Budget)
                        .style(super::appearance::input_style)
                        .padding([8, 10]),
                ]
                .spacing(5);
                if let Err(budget_err) = super::parse_optional_daily_budget(&self.budget) {
                    budget_card = budget_card.push(text(budget_err).size(11).color(c.warning));
                }

                let left_col = column![
                    super::appearance::sub_card(tools_list, c),
                    super::appearance::well_box(
                        row![
                            super::appearance::status_dot(c.positive, 6.0),
                            text("Read-only import · source logins and Crew config stay completely untouched.")
                                .size(11)
                                .color(c.muted),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    ),
                    Space::new().height(Fill),
                    super::appearance::sub_card(budget_card, c),
                ]
                .spacing(10)
                .width(288)
                .height(Fill);

                let account_count = self.report.as_ref().map_or(0, |r| r.accounts.len());
                let mut found_header = row![
                    text("Available profiles")
                        .size(16)
                        .font(super::appearance::font_semibold()),
                    super::appearance::pill(
                        format!("{account_count} found"),
                        if account_count > 0 {
                            c.positive
                        } else {
                            c.muted
                        },
                        super::appearance::mix(
                            c.surface,
                            if account_count > 0 {
                                c.positive
                            } else {
                                c.muted
                            },
                            0.14
                        ),
                        super::appearance::mix(
                            c.border_subtle,
                            if account_count > 0 {
                                c.positive
                            } else {
                                c.muted
                            },
                            0.42
                        ),
                    ),
                    Space::new().width(Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if let Some(r) = &self.report
                    && r.accounts.len() > 4
                {
                    let range = page_range(self.page, r.accounts.len(), 4);
                    let page = range.start / 4;
                    let total_pages = r.accounts.len().div_ceil(4);
                    found_header = found_header
                        .push(
                            text(format!(
                                "{}–{} of {}",
                                range.start + 1,
                                range.end,
                                r.accounts.len()
                            ))
                            .size(11)
                            .color(c.muted),
                        )
                        .push(
                            button(text("‹").size(13))
                                .padding([3, 9])
                                .style(secondary)
                                .on_press_maybe((page > 0).then(|| Message::Page(page - 1))),
                        )
                        .push(
                            button(text("›").size(13))
                                .padding([3, 9])
                                .style(secondary)
                                .on_press_maybe(
                                    (page + 1 < total_pages).then(|| Message::Page(page + 1)),
                                ),
                        );
                }

                let mut found = column![found_header].spacing(10).width(Fill).height(Fill);
                if let Some(r) = &self.report {
                    if r.accounts.is_empty() {
                        found = found.push(
                            container(super::appearance::empty_state_card(
                                "Clean slate",
                                "No existing profiles found on this Mac",
                                "You're ready to start fresh. Click Continue to create and sign in to your first account on Step 3 — takes about 30 seconds.",
                                c,
                            ))
                            .width(Fill)
                            .height(Fill)
                            .center_x(Fill)
                            .center_y(Fill),
                        );
                    } else {
                        let range = page_range(self.page, r.accounts.len(), 4);
                        for a in &r.accounts[range] {
                            let key = a.key.clone();
                            let checked = self.selected.contains(&a.key);
                            let cleaned = display_name(&a.suggested_name);
                            let label = if r
                                .accounts
                                .iter()
                                .filter(|other| display_name(&other.suggested_name) == cleaned)
                                .count()
                                > 1
                            {
                                a.key
                                    .rsplit(':')
                                    .next()
                                    .unwrap_or(&a.suggested_name)
                                    .replace('-', " ")
                            } else {
                                cleaned
                            };
                            let provider_slug = a.key.split(':').next().unwrap_or("codex");
                            let pc = super::appearance::provider_colors(provider_slug, c);
                            let cred_pill = super::appearance::status_pill(
                                if a.credentials_present {
                                    "Credentials ready"
                                } else {
                                    "Sign-in needed"
                                },
                                if a.credentials_present {
                                    c.positive
                                } else {
                                    c.warning
                                },
                                c,
                            );
                            found = found.push(super::appearance::rail_row(
                                row![
                                    checkbox(checked)
                                        .style(super::appearance::checkbox_style)
                                        .on_toggle(move |v| Message::Choose(key.clone(), v))
                                        .size(18),
                                    column![
                                        hint(
                                            compact(&label, 34),
                                            format!("{} · {}", a.suggested_name, a.origin),
                                            c
                                        ),
                                        text(compact(&a.key, 56))
                                            .size(11)
                                            .font(Font::MONOSPACE)
                                            .color(c.muted),
                                    ]
                                    .spacing(2)
                                    .width(Fill),
                                    cred_pill,
                                ]
                                .spacing(12)
                                .align_y(Alignment::Center),
                                if checked { c.accent } else { pc.accent },
                                30.0,
                                c,
                            ));
                        }
                        found = found.push(Space::new().height(Fill));
                    }
                } else {
                    found = found.push(
                        container(super::appearance::empty_state_card(
                            "Discovery",
                            if self.busy {
                                "Looking for existing accounts…"
                            } else {
                                "Scan to find existing profiles"
                            },
                            "Trogdor checks local Crew and native provider directories without changing credentials.",
                            c,
                        ))
                        .width(Fill)
                        .height(Fill)
                        .center_x(Fill)
                        .center_y(Fill),
                    );
                }

                row![left_col, found].spacing(18).height(Fill).into()
            }
            2 => {
                let trimmed = self.name.trim();
                let normalized = trogdor::model::normalize_account_id(trimmed);
                let budget_result = super::parse_optional_daily_budget(&self.budget);
                let locked_msg = if self.creating {
                    "Creating account… wait for the current request to finish."
                } else if self.verifying {
                    "Verifying credentials… wait for the current check to finish."
                } else {
                    "Wait for the current setup task to finish."
                };
                let create_btn_raw = button(
                    text(if self.creating {
                        "Adding…"
                    } else {
                        "+ Add account"
                    })
                    .size(12)
                    .font(super::appearance::font_semibold()),
                )
                .padding([10, 15])
                .style(primary)
                .on_press_maybe((!locked).then_some(Message::Create));
                let create_btn: Element<'a, Message> = if locked {
                    super::appearance::tip_styled(
                        create_btn_raw,
                        locked_msg,
                        tooltip::Position::Bottom,
                        c.warning,
                        360.0,
                        c,
                    )
                } else {
                    create_btn_raw.into()
                };
                let items = snapshot.map_or(&[][..], |s| s.accounts.as_slice());

                let mut add_form = column![
                    super::appearance::kicker("Add a new isolated account", c),
                    row![
                        pick_list(
                            ProviderChoice::all(),
                            Some(ProviderChoice(self.provider)),
                            |choice| Message::Provider(choice.0),
                        )
                        .style(super::appearance::pick_list_style)
                        .menu_style(super::appearance::pick_list_menu_style)
                        .width(142)
                        .padding([9, 12]),
                        text_input("Account name (e.g. work, personal)", &self.name)
                            .on_input(Message::Name)
                            .on_submit_maybe((!locked).then_some(Message::Create))
                            .style(super::appearance::input_style)
                            .padding([9, 12]),
                        text_input("Daily cap (optional)", &self.budget)
                            .on_input(Message::Budget)
                            .on_submit_maybe((!locked).then_some(Message::Create))
                            .style(super::appearance::input_style)
                            .padding([9, 12])
                            .width(180),
                        create_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(7);
                if locked {
                    add_form = add_form.push(
                        row![
                            super::appearance::status_dot(c.warning, 7.0),
                            text(locked_msg).size(12).color(c.warning),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    );
                } else if !trimmed.is_empty()
                    && let Err(err) = &normalized
                {
                    add_form = add_form.push(text(err.to_string()).size(11).color(c.warning));
                } else if let Err(budget_err) = &budget_result {
                    add_form = add_form.push(text(budget_err.clone()).size(11).color(c.warning));
                } else if !trimmed.is_empty()
                    && let Ok(id) = &normalized
                    && id != trimmed
                {
                    add_form = add_form.push(
                        text(format!(
                            "Profile ID will be saved as '{id}' (lowercase for cross-platform safety)."
                        ))
                        .size(11)
                        .color(c.muted),
                    );
                }

                let range = page_range(self.account_page, items.len(), 3);
                let page = range.start / 3;
                let total_pages = items.len().div_ceil(3);
                let mut list_header = row![
                    text("Connected accounts")
                        .size(15)
                        .font(super::appearance::font_semibold()),
                    super::appearance::pill(
                        format!("{}", items.len()),
                        if items.is_empty() { c.muted } else { c.accent },
                        super::appearance::mix(c.surface, c.accent, 0.12),
                        super::appearance::mix(c.border_subtle, c.accent, 0.35),
                    ),
                    Space::new().width(Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if items.len() > 3 {
                    list_header = list_header
                        .push(
                            text(format!(
                                "{}–{} of {}",
                                range.start + 1,
                                range.end,
                                items.len()
                            ))
                            .size(11)
                            .color(c.muted),
                        )
                        .push(
                            button(text("‹").size(13))
                                .padding([4, 9])
                                .style(secondary)
                                .on_press_maybe(
                                    (page > 0).then(|| Message::AccountsPage(page - 1)),
                                ),
                        )
                        .push(
                            button(text("›").size(13))
                                .padding([4, 9])
                                .style(secondary)
                                .on_press_maybe(
                                    (page + 1 < total_pages)
                                        .then(|| Message::AccountsPage(page + 1)),
                                ),
                        );
                }
                list_header = list_header.push(
                    button(
                        text(if self.verifying {
                            "Verifying…"
                        } else {
                            "Verify all"
                        })
                        .size(12)
                        .font(super::appearance::font_semibold()),
                    )
                    .padding([6, 12])
                    .style(secondary)
                    .on_press_maybe(
                        (!self.busy && !self.verifying && !items.is_empty())
                            .then_some(Message::VerifyAll),
                    ),
                );

                let mut accounts = column![
                    super::appearance::hero_card(add_form, c.accent, c),
                    list_header,
                ]
                .spacing(10)
                .height(Fill);

                if items.is_empty() {
                    accounts = accounts.push(
                        container(super::appearance::empty_state_card(
                            "No accounts yet",
                            "Add your first AI account above",
                            "Pick a provider, enter a short label like 'work' or 'personal', and click + Add account. Trogdor launches the provider's native sign-in in an isolated 0700 profile.",
                            c,
                        ))
                        .width(Fill)
                        .height(Fill)
                        .center_x(Fill)
                        .center_y(Fill),
                    );
                } else {
                    for a in &items[range] {
                        let pc = super::appearance::provider_colors(a.account.provider.as_str(), c);
                        let verified = self.auth_status.get(&a.account.id);
                        let is_waiting = self
                            .waiting_auth
                            .as_ref()
                            .is_some_and(|(id, _)| id == &a.account.id);
                        let (status_label, status_color, needs_login, status_tip) = if is_waiting {
                            let tip = match verified {
                                Some(v) if !v.detail.is_empty() => format!(
                                    "Waiting for terminal sign-in… Trogdor checks automatically every few seconds.\nLast check: {}",
                                    v.detail
                                ),
                                _ => "Waiting for terminal sign-in… Trogdor checks automatically every few seconds.".into(),
                            };
                            (
                                "Waiting for sign-in…".to_string(),
                                c.accent,
                                true,
                                Some(tip),
                            )
                        } else if let Some(v) = verified {
                            if v.authenticated && v.expired {
                                (
                                    "Signed in · refresh".to_string(),
                                    c.accent,
                                    false,
                                    Some(v.detail.clone()),
                                )
                            } else if v.authenticated {
                                (
                                    format!("Signed in · {}", v.storage),
                                    c.positive,
                                    false,
                                    Some(v.detail.clone()),
                                )
                            } else if v.expired {
                                (
                                    "Token expired".to_string(),
                                    c.negative,
                                    true,
                                    Some(v.detail.clone()),
                                )
                            } else {
                                (
                                    "Sign-in needed".to_string(),
                                    c.warning,
                                    true,
                                    Some(v.detail.clone()),
                                )
                            }
                        } else if a.readiness == Readiness::Ready {
                            ("Ready".to_string(), c.positive, false, None)
                        } else if a.account.authenticated {
                            if a.readiness == Readiness::Unknown {
                                (
                                    "Signed in · check quota".to_string(),
                                    c.accent,
                                    false,
                                    Some(
                                        "Signed in — provider quota is not confirmed yet. Click Verify or check Limits."
                                            .to_string(),
                                    ),
                                )
                            } else {
                                let label = format!("Signed in · {}", a.readiness);
                                (label.clone(), c.muted, false, Some(label))
                            }
                        } else {
                            ("Sign-in needed".to_string(), c.warning, true, None)
                        };
                        let status_pill_el = super::appearance::status_pill(
                            compact(&status_label, 24),
                            status_color,
                            c,
                        );
                        let status_el: Element<'a, Message> = if let Some(tip) = status_tip {
                            super::appearance::tip_styled(
                                status_pill_el,
                                tip,
                                tooltip::Position::Top,
                                status_color,
                                360.0,
                                c,
                            )
                        } else {
                            status_pill_el
                        };
                        let launch_label = if is_waiting {
                            "Relaunch"
                        } else if needs_login {
                            "Sign in"
                        } else {
                            "Re-auth"
                        };
                        let copy_btn = super::appearance::tip(
                            button(text("Copy").size(11))
                                .padding([7, 10])
                                .style(secondary)
                                .on_press_maybe(
                                    (!locked).then(|| Message::Login(a.account.id.clone())),
                                ),
                            "Copy the isolated login CLI command to your clipboard.",
                            tooltip::Position::Top,
                            c,
                        );
                        accounts = accounts.push(super::appearance::rail_row(
                            row![
                                column![
                                    row![
                                        hint(compact(&a.account.id, 28), &a.account.id, c),
                                        super::appearance::pill(
                                            super::appearance::provider_name(
                                                a.account.provider.as_str()
                                            ),
                                            pc.accent,
                                            super::appearance::mix(c.surface, pc.accent, 0.14),
                                            super::appearance::mix(
                                                c.border_subtle,
                                                pc.accent,
                                                0.42
                                            ),
                                        ),
                                    ]
                                    .spacing(8)
                                    .align_y(Alignment::Center),
                                ]
                                .width(Fill),
                                status_el,
                                button(
                                    text(launch_label)
                                        .size(12)
                                        .font(super::appearance::font_semibold())
                                        .width(Fill)
                                        .align_x(Alignment::Center)
                                )
                                .padding([7, 12])
                                .width(96)
                                .style(move |t, s| {
                                    if needs_login {
                                        primary(t, s)
                                    } else {
                                        secondary(t, s)
                                    }
                                })
                                .on_press_maybe(
                                    (!locked).then(|| Message::LaunchLogin(a.account.id.clone()))
                                ),
                                button(text("Verify").size(12))
                                    .padding([7, 10])
                                    .style(secondary)
                                    .on_press_maybe(
                                        (!locked).then(|| Message::Verify(a.account.id.clone()))
                                    ),
                                copy_btn,
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            pc.accent,
                            30.0,
                            c,
                        ));
                    }
                    accounts = accounts.push(Space::new().height(Fill));
                }
                accounts.into()
            }
            _ => {
                let parsed_pct = self
                    .threshold
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && (1.0..=100.0).contains(n));
                let valid = parsed_pct.is_some();
                let pc = super::appearance::provider_colors(self.provider.as_str(), c);
                let summary_text = format!(
                    "Start on {} and automatically switch when usage reaches {}%. {}",
                    super::appearance::provider_name(&self.provider.to_string()),
                    parsed_pct.map_or("—".into(), |n| format!("{n:.0}")),
                    if self.fallback {
                        "Context may hand off across your other connected providers."
                    } else {
                        "Stay strictly within the same provider."
                    }
                );

                let mut preset_row = row![].spacing(6).align_y(Alignment::Center);
                for preset in [80, 85, 90, 95] {
                    let active = parsed_pct.is_some_and(|n| (n - preset as f64).abs() < 0.5);
                    preset_row = preset_row.push(
                        button(text(format!("{preset}%")).size(12).font(if active {
                            super::appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }))
                        .padding([6, 11])
                        .style(move |t, s| {
                            if active {
                                primary(t, s)
                            } else {
                                secondary(t, s)
                            }
                        })
                        .on_press(Message::Threshold(preset.to_string())),
                    );
                }

                let mut form = column![
                    super::appearance::sub_card(
                        column![
                            super::appearance::kicker("Primary provider", c),
                            pick_list(
                                ProviderChoice::all(),
                                Some(ProviderChoice(self.provider)),
                                |choice| Message::Provider(choice.0),
                            )
                            .style(super::appearance::pick_list_style)
                            .menu_style(super::appearance::pick_list_menu_style)
                            .padding([9, 12])
                            .width(Fill),
                            super::appearance::divider(c),
                            super::appearance::kicker("Switch threshold", c),
                            row![
                                preset_row,
                                Space::new().width(Fill),
                                text_input("90", &self.threshold)
                                    .padding([7, 10])
                                    .style(super::appearance::input_style)
                                    .on_input(Message::Threshold)
                                    .width(72),
                                text("%").size(12).color(c.muted),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                            super::appearance::divider(c),
                            checkbox(self.fallback)
                                .label("Allow context sharing across connected providers")
                                .size(17)
                                .text_size(12)
                                .style(super::appearance::checkbox_style)
                                .on_toggle(Message::Fallback),
                        ]
                        .spacing(10),
                        c,
                    ),
                    super::appearance::hero_card(
                        column![
                            super::appearance::kicker("Live routing rule preview", c),
                            text(summary_text)
                                .size(13)
                                .font(super::appearance::font_semibold())
                                .color(c.ink),
                        ]
                        .spacing(5),
                        pc.accent,
                        c,
                    ),
                ]
                .spacing(12)
                .width(Fill);
                if !valid {
                    form = form.push(
                        text("Enter a threshold between 1 and 100.")
                            .size(12)
                            .color(c.negative),
                    );
                } else if !self.can_finish_current(snapshot) {
                    let primary_name = super::appearance::provider_name(self.provider.as_str());
                    let has_primary = snapshot.is_some_and(|s| {
                        s.accounts
                            .iter()
                            .any(|a| a.account.provider == self.provider)
                    });
                    let guidance = if !has_primary {
                        format!(
                            "Connect at least one {primary_name} account in Step 3 before starting."
                        )
                    } else if !self.is_provider_installed(self.provider) {
                        format!(
                            "{primary_name} CLI was not detected — install it or choose an installed preferred provider."
                        )
                    } else {
                        format!(
                            "Connect at least one account on a second installed provider for cross-provider sharing, or uncheck it to stay within {primary_name}."
                        )
                    };
                    form = form.push(super::appearance::well_box(
                        row![
                            super::appearance::status_dot(c.warning, 7.0),
                            text(guidance).size(12).color(c.ink),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    ));
                }

                let (harness_check, harness_dot) = if self
                    .env_scan
                    .as_ref()
                    .is_some_and(|e| !e.posix_shims_supported)
                {
                    ("Native Windows isolation", c.positive)
                } else if self.shims_configured() && self.maestro_configured() {
                    ("CLI shims + Maestro active", c.positive)
                } else if self.shims_configured() {
                    ("CLI shims configured", c.positive)
                } else {
                    ("Optional · configure in Settings", c.muted)
                };
                let accounts_slice = snapshot.map_or(&[][..], |s| s.accounts.as_slice());
                let ready_count = accounts_slice
                    .iter()
                    .filter(|a| a.readiness == Readiness::Ready || a.account.authenticated)
                    .count();
                let (accounts_check, accounts_dot) = if accounts_slice.is_empty() {
                    ("No accounts added yet".to_string(), c.warning)
                } else {
                    (
                        format!("{ready_count} of {} ready", accounts_slice.len()),
                        if ready_count > 0 {
                            c.positive
                        } else {
                            c.accent
                        },
                    )
                };
                let (policy_check, policy_dot) = if valid {
                    (
                        format!(
                            "{} · switch at {:.0}%",
                            super::appearance::provider_name(&self.provider.to_string()),
                            parsed_pct.unwrap_or(90.0)
                        ),
                        c.positive,
                    )
                } else {
                    ("Invalid threshold".to_string(), c.negative)
                };

                let check_row = |label: &'static str, detail: String, dot: iced::Color| {
                    row![
                        super::appearance::status_dot(dot, 7.0),
                        text(label)
                            .size(12)
                            .font(super::appearance::font_semibold())
                            .color(c.ink)
                            .width(76),
                        text(compact(&detail, 34))
                            .size(11)
                            .color(c.muted)
                            .width(Fill),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center)
                };

                let ready_checklist = super::appearance::hero_card(
                    column![
                        super::appearance::kicker("Launch readiness", c),
                        check_row("Tools", harness_check.to_string(), harness_dot),
                        check_row("Accounts", accounts_check, accounts_dot),
                        check_row("Routing", policy_check, policy_dot),
                    ]
                    .spacing(8),
                    if self.can_finish_current(snapshot) {
                        c.positive
                    } else {
                        c.accent
                    },
                    c,
                );

                let guarantee = |dot: iced::Color, title: &'static str, body: &'static str| {
                    super::appearance::sub_card(
                        row![
                            super::appearance::status_dot(dot, 7.0),
                            column![
                                text(title)
                                    .size(12)
                                    .font(super::appearance::font_semibold())
                                    .color(c.ink),
                                text(body).size(11).color(c.muted),
                            ]
                            .spacing(2),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    )
                };

                row![
                    form,
                    column![
                        ready_checklist,
                        guarantee(
                            c.accent,
                            "Portable checkpoints",
                            "Saved requests, responses, and tool activity follow each managed turn."
                        ),
                        guarantee(
                            c.positive,
                            "Isolated profiles & fresh-quota gating",
                            "Running work stays pinned. Automatic routing waits for verified capacity."
                        ),
                    ]
                    .spacing(10)
                    .width(348)
                ]
                .spacing(20)
                .height(Fill)
                .into()
            }
        };

        let status = self.error.as_ref().unwrap_or(&self.notice);
        let statusrow: Option<Element<'a, Message>> = if status.is_empty() {
            None
        } else {
            Some(
                super::appearance::well_box(
                    row![
                        super::appearance::status_dot(
                            if self.error.is_some() {
                                c.negative
                            } else {
                                c.positive
                            },
                            7.0
                        ),
                        container(super::appearance::hint_colored(
                            compact(status, 96),
                            if self.error.is_some() {
                                c.negative
                            } else {
                                c.ink
                            },
                            status,
                            c,
                        ))
                        .width(Fill),
                        button(text("Copy details").size(11))
                            .padding([3, 8])
                            .style(secondary)
                            .on_press(Message::CopyStatus),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    c,
                )
                .padding([6, 10])
                .into(),
            )
        };

        let finish_ready = self.can_finish_current(snapshot);
        let cancel_label = if self.auto_launched {
            "Skip for now"
        } else {
            "Close"
        };

        let (label, message, enabled) = if self.step == 0 {
            ("Continue →".into(), Message::Next, true)
        } else if self.step == 1 && !self.selected.is_empty() {
            (
                format!("Import {} & continue →", self.selected.len()),
                Message::Import,
                valid_budget(&self.budget, false),
            )
        } else if self.step < TOTAL_STEPS - 1 {
            (
                "Continue →".into(),
                Message::Next,
                self.step == 1 || snapshot.is_some_and(|s| !s.accounts.is_empty()),
            )
        } else {
            ("Start monitoring →".into(), Message::Finish, finish_ready)
        };

        let primary_cta_style: fn(&iced::Theme, button::Status) -> button::Style =
            if self.step == 0 && self.harness_outcome.is_none() && self.wants_harness_apply() {
                secondary
            } else {
                primary
            };
        let step0_label =
            if self.step == 0 && self.harness_outcome.is_none() && self.wants_harness_apply() {
                "Skip shims & continue →".to_string()
            } else {
                label
            };

        let footer = row![
            button(text(cancel_label).size(12))
                .padding([9, 13])
                .style(secondary)
                .on_press_maybe((!locked).then_some(Message::Cancel)),
            super::appearance::pill(
                format!("Step {} of {TOTAL_STEPS}", self.step + 1),
                c.muted,
                c.well,
                c.border_subtle,
            ),
            Space::new().width(Fill),
            button(text("← Back").size(12))
                .padding([9, 13])
                .style(secondary)
                .on_press_maybe((self.step > 0 && !locked).then_some(Message::Back)),
            button(
                text(if locked {
                    "Working…".into()
                } else {
                    step0_label
                })
                .size(13)
                .font(super::appearance::font_semibold())
            )
            .padding([9, 16])
            .style(primary_cta_style)
            .on_press_maybe((enabled && !locked).then_some(message))
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(44);

        let mut wizard_col = column![
            header,
            super::appearance::divider(c),
            container(content).height(Fill),
        ]
        .spacing(12);
        if let Some(statusrow) = statusrow {
            wizard_col = wizard_col.push(statusrow);
        }
        wizard_col = wizard_col
            .push(super::appearance::divider(c))
            .push(container(footer).id("wizard-footer"));
        panel(wizard_col, c).height(Fill).into()
    }
}

fn harness_badge(
    item: &HarnessScanItem,
    c: super::appearance::Colors,
) -> (&'static str, iced::Color) {
    match &item.state {
        PathResolutionState::Shimmed => ("Shims active", c.positive),
        PathResolutionState::Shadowed(_) => ("PATH needs fix", c.warning),
        PathResolutionState::NotInstalled => {
            if item.detected_path.is_some() {
                ("Detected", c.accent)
            } else {
                ("Not installed", c.muted)
            }
        }
    }
}

fn recommended_harness_checks(env: &EnvironmentScan) -> (bool, bool) {
    if !env.posix_shims_supported {
        return (false, false);
    }
    let any_detected = env.harnesses.iter().any(|h| {
        h.detected_path.is_some()
            || matches!(
                h.state,
                PathResolutionState::Shimmed | PathResolutionState::Shadowed(_)
            )
    });
    let shims_active = env.shim_status.as_ref().is_some_and(|s| {
        matches!(
            s.master,
            MasterShimState::Active | MasterShimState::ShellConfigured
        )
    });
    let install_shims = any_detected && !shims_active;
    let enable_maestro = env.maestro_detected && !env.maestro_shims_enabled;
    (install_shims, enable_maestro)
}

fn valid_budget(value: &str, required: bool) -> bool {
    match super::parse_optional_daily_budget(value) {
        Ok(Some(_)) => true,
        Ok(None) => !required,
        Err(_) => false,
    }
}

#[cfg(test)]
fn can_finish(
    snapshot: Option<&Snapshot>,
    provider: Provider,
    fallback: bool,
    threshold: &str,
) -> bool {
    let mut setup = Setup::new(None);
    setup.provider = provider;
    setup.fallback = fallback;
    setup.threshold = threshold.into();
    setup.can_finish_current(snapshot)
}

fn display_name(name: &str) -> String {
    let mut name = name.strip_prefix("crew-").unwrap_or(name);
    for prefix in ["codex-", "claude-", "antigravity-"] {
        while let Some(rest) = name.strip_prefix(prefix) {
            name = rest;
        }
    }
    name.replace('-', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use trogdor::shim::ShimTool;

    fn sample_env(
        posix: bool,
        shimmed: bool,
        maestro_detected: bool,
        maestro_enabled: bool,
    ) -> EnvironmentScan {
        EnvironmentScan {
            posix_shims_supported: posix,
            home_dir: Some(PathBuf::from("/Users/demo")),
            crew_detected: false,
            maestro_detected,
            maestro_shims_enabled: maestro_enabled,
            shim_status: None,
            maestro_status: None,
            harnesses: vec![
                HarnessScanItem {
                    tool: ShimTool::Claude,
                    display_name: "Claude".into(),
                    binary_name: "claude".into(),
                    detected_path: Some(PathBuf::from("/opt/homebrew/bin/claude")),
                    state: if shimmed {
                        PathResolutionState::Shimmed
                    } else {
                        PathResolutionState::NotInstalled
                    },
                    active_default: None,
                },
                HarnessScanItem {
                    tool: ShimTool::Grok,
                    display_name: "Grok".into(),
                    binary_name: "grok".into(),
                    detected_path: None,
                    state: PathResolutionState::NotInstalled,
                    active_default: None,
                },
            ],
            shell_reload_hint: "source ~/.zshrc".into(),
            discovery: Discovery::default(),
        }
    }

    #[test]
    fn setup_rejects_unusable_budgets_and_cleans_only_display_names() {
        assert!(!valid_budget("NaN", false));
        assert!(!valid_budget("0", true));
        assert!(!valid_budget("", true));
        assert!(valid_budget("", false));
        assert!(valid_budget("100000", true));
        assert!(valid_budget("500,000", false));
        assert!(valid_budget("500_000", false));
        assert!(!valid_budget("1000000000001", false));
        assert_eq!(display_name("crew-claude-claude-work"), "work");
        assert!(!can_finish(None, Provider::Codex, true, "90"));
    }

    #[test]
    fn setup_step2_create_validates_name_and_budget_synchronously_and_renders_states() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut setup = Setup::new(None);
        setup.step = 2;
        let c = super::super::appearance::colors(DesktopTheme::Graphite);

        // Empty name surfaces inline error immediately without locking wizard.
        let _ = setup.update(Message::Create, &store);
        assert!(!setup.busy);
        assert!(setup.error.is_some());
        let _ = setup.view(None, c);

        // Over-cap budget surfaces inline error immediately without locking wizard.
        let _ = setup.update(Message::Name("TokenBurner000".into()), &store);
        assert!(setup.error.is_none());
        let _ = setup.update(Message::Budget("1000000000001".into()), &store);
        let _ = setup.view(None, c);
        let _ = setup.update(Message::Create, &store);
        assert!(!setup.busy);
        assert!(
            setup
                .error
                .as_deref()
                .is_some_and(|e| e.contains("budget") || e.contains("1,000,000,000,000"))
        );

        // Comma/underscore-formatted budget + mixed-case name clears error and starts creation.
        let _ = setup.update(Message::Budget("500,000".into()), &store);
        assert!(setup.error.is_none());
        let _ = setup.view(None, c);
        let _ = setup.update(Message::Create, &store);
        assert!(setup.busy);
        let _ = setup.view(None, c);

        // Step 1 with invalid budget also renders cleanly with inline warning.
        setup.busy = false;
        setup.step = 1;
        let _ = setup.update(Message::Budget("bad-num".into()), &store);
        let _ = setup.view(None, c);
    }

    #[test]
    fn recommended_checks_precheck_unshimmed_posix_harnesses_and_maestro_only_when_needed() {
        let env = sample_env(true, false, true, false);
        assert_eq!(recommended_harness_checks(&env), (true, true));

        let win = sample_env(false, false, true, false);
        assert_eq!(recommended_harness_checks(&win), (false, false));

        let maestro_done = sample_env(true, false, true, true);
        assert_eq!(recommended_harness_checks(&maestro_done), (true, false));
    }

    #[test]
    fn harness_badge_distinguishes_shimmed_shadowed_detected_and_not_installed() {
        let c = super::super::appearance::colors(DesktopTheme::Graphite);
        let mk = |detected: bool, state: PathResolutionState| HarnessScanItem {
            tool: ShimTool::Claude,
            display_name: "Claude".into(),
            binary_name: "claude".into(),
            detected_path: detected.then(|| PathBuf::from("/opt/homebrew/bin/claude")),
            state,
            active_default: None,
        };
        assert_eq!(
            harness_badge(&mk(true, PathResolutionState::Shimmed), c).0,
            "Shims active"
        );
        assert_eq!(
            harness_badge(
                &mk(
                    true,
                    PathResolutionState::Shadowed(PathBuf::from("/usr/local/bin/claude"))
                ),
                c
            )
            .0,
            "PATH needs fix"
        );
        assert_eq!(
            harness_badge(&mk(true, PathResolutionState::NotInstalled), c).0,
            "Detected"
        );
        assert_eq!(
            harness_badge(&mk(false, PathResolutionState::NotInstalled), c).0,
            "Not installed"
        );
    }

    #[test]
    fn jump_step_navigates_within_bounds_and_respects_busy_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut setup = Setup::new(None);
        let _ = setup.update(Message::JumpStep(2), &store);
        assert_eq!(setup.step, 2);
        let _ = setup.update(Message::JumpStep(99), &store);
        assert_eq!(setup.step, 2);
        setup.busy = true;
        let _ = setup.update(Message::JumpStep(0), &store);
        assert_eq!(setup.step, 2);
    }

    #[test]
    fn wizard_steps_advance_through_all_four_steps_and_populate_discovery_from_env_scan() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut setup = Setup::new(None);
        assert_eq!(setup.step, 0);
        let env = sample_env(true, false, true, false);
        let _ = setup.update(Message::EnvironmentScanned(Ok(Box::new(env))), &store);
        assert!(setup.report.is_some());
        assert!(setup.install_shims);
        assert!(setup.enable_maestro);

        for expected in [1, 2, 3, 3] {
            let _ = setup.update(Message::Next, &store);
            assert_eq!(setup.step, expected);
        }
        let _ = setup.update(Message::Back, &store);
        assert_eq!(setup.step, 2);
    }

    #[test]
    fn setup_step2_clears_waiting_auth_when_authenticated_with_refresh_token_and_renders_details() {
        let dir = tempfile::tempdir().unwrap();
        let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Antigravity, "tokenburner000", None)
            .unwrap();
        let snap = store.snapshot(0).unwrap();
        let mut setup = Setup::new(None);
        setup.step = 2;
        setup.waiting_auth = Some(("tokenburner000".into(), Instant::now()));
        let c = super::super::appearance::colors(DesktopTheme::Graphite);

        // Waiting state renders cleanly with opaque detail tooltip.
        let _ = setup.view(Some(&snap), c);

        // Authenticated + expired access token with refresh_token clears waiting_auth cleanly.
        let verified = AuthVerification {
            account_id: "tokenburner000".into(),
            provider: Provider::Antigravity,
            authenticated: true,
            expired: true,
            expires_at_ms: Some(1_700_000_000_000),
            storage: "Profile file".into(),
            detail: "Signed in (Profile file · session refresh pending on next CLI run)".into(),
        };
        let _ = setup.update(Message::Verified(Ok(vec![verified]), true), &store);
        assert!(setup.waiting_auth.is_none());
        assert!(setup.notice.contains("session refresh pending"));
        let _ = setup.view(Some(&snap), c);
    }

    #[test]
    fn setup_step4_allows_two_provider_cross_sharing_without_requiring_all_three_providers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.add(Provider::Claude, "claude-primary", None).unwrap();
        let one_provider_snap = store.snapshot(0).unwrap();

        let mut setup = Setup::new(None);
        setup.step = 3;
        setup.provider = Provider::Claude;
        setup.fallback = true;
        setup.threshold = "85".into();
        let mut env = sample_env(true, true, false, false);
        env.harnesses.push(HarnessScanItem {
            tool: ShimTool::Codex,
            display_name: "Codex".into(),
            binary_name: "codex".into(),
            detected_path: Some(PathBuf::from("/opt/homebrew/bin/codex")),
            state: PathResolutionState::Shimmed,
            active_default: None,
        });
        env.harnesses.push(HarnessScanItem {
            tool: ShimTool::Antigravity,
            display_name: "Antigravity".into(),
            binary_name: "agy".into(),
            detected_path: None,
            state: PathResolutionState::NotInstalled,
            active_default: None,
        });
        setup.set_capture_env(env);
        let c = super::super::appearance::colors(DesktopTheme::Graphite);

        // Only 1 provider connected with cross-provider sharing enabled -> blocked until 2nd connected.
        assert!(!setup.can_finish_current(Some(&one_provider_snap)));
        let _ = setup.view(Some(&one_provider_snap), c);

        // Connect 2nd installed provider (Codex) while Antigravity remains uninstalled/unconnected.
        store.add(Provider::Codex, "codex-backup", None).unwrap();
        let two_provider_snap = store.snapshot(0).unwrap();
        assert!(setup.can_finish_current(Some(&two_provider_snap)));
        assert_eq!(
            setup.connected_provider_order(Some(&two_provider_snap)),
            vec![Provider::Claude, Provider::Codex]
        );
        let _ = setup.view(Some(&two_provider_snap), c);
    }
}
