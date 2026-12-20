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

#[derive(Debug, Clone)]
pub enum Message {
    Cancel,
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
        let mut left = column![
            row![
                column![
                    text("Harnesses & CLI PATH")
                        .size(17)
                        .font(super::appearance::font_semibold()),
                    text("Detected AI CLIs on this computer. Running sessions stay untouched.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(2)
                .width(Fill),
                button(text(scan_label).size(12))
                    .padding([6, 11])
                    .style(secondary)
                    .on_press_maybe((!locked).then_some(Message::Scan)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(6);

        if let Some(env) = &self.env_scan {
            let mut list = column![].spacing(5);
            for item in &env.harnesses {
                let (badge_label, badge_color) = harness_badge(item, c);
                let pc = super::appearance::provider_colors(item.tool.provider_key(), c);
                let path_el: Element<'a, Message> = match &item.detected_path {
                    Some(path) => {
                        let full = path.display().to_string();
                        hint(compact(&full, 30), full, c)
                    }
                    None => text("Not found on PATH").size(11).color(c.muted).into(),
                };
                let badge_el: Element<'a, Message> = match &item.state {
                    PathResolutionState::Shadowed(blocker) => {
                        let tip = format!(
                            "Shadowed by {}",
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
                list = list.push(
                    super::appearance::sub_card(
                        row![
                            row![
                                super::appearance::status_dot(pc.accent, 7.0),
                                column![
                                    text(&item.display_name)
                                        .size(12)
                                        .font(super::appearance::font_semibold())
                                        .color(c.ink),
                                    text(&item.binary_name)
                                        .size(10)
                                        .font(Font::MONOSPACE)
                                        .color(c.muted),
                                ]
                                .spacing(1),
                            ]
                            .spacing(7)
                            .align_y(Alignment::Center)
                            .width(114),
                            container(path_el).width(Fill),
                            container(badge_el).width(108).align_x(Alignment::End),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    )
                    .padding([6, 10]),
                );
            }
            left = left
                .push(scrollable(container(list).padding(iced::padding::right(6))).height(Fill));
        } else {
            left = left.push(
                super::appearance::well_box(
                    text(if self.busy {
                        "Scanning installed CLIs, shell PATH, and Maestro…"
                    } else {
                        "Click Rescan to detect installed AI CLI tools."
                    })
                    .size(12)
                    .color(c.muted),
                    c,
                )
                .padding([12, 12]),
            );
        }

        let mut right = column![].spacing(8);
        if let Some(env) = &self.env_scan {
            if env.posix_shims_supported {
                let mut config_card = column![
                    row![
                        text("CLI integration")
                            .size(14)
                            .font(super::appearance::font_semibold())
                            .width(Fill),
                        super::appearance::status_pill(
                            if self.shims_configured() {
                                "Shims ready"
                            } else {
                                "Optional"
                            },
                            if self.shims_configured() {
                                c.positive
                            } else {
                                c.muted
                            },
                            c,
                        ),
                    ]
                    .align_y(Alignment::Center),
                    checkbox(self.install_shims)
                        .label("Install CLI shims & configure PATH")
                        .size(17)
                        .text_size(12)
                        .on_toggle_maybe((!locked).then_some(Message::ToggleInstallShims)),
                    text("Adds lightweight wrappers in ~/.trogdor/shims so new CLI launches follow your active account.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(6);

                if env.maestro_detected {
                    config_card = config_card
                        .push(
                            checkbox(self.enable_maestro)
                                .label("Connect Maestro to Trogdor shims")
                                .size(17)
                                .text_size(12)
                                .on_toggle_maybe((!locked).then_some(Message::ToggleEnableMaestro)),
                        )
                        .push(
                            text(if env.maestro_shims_enabled {
                                "Maestro is already wired to Trogdor shims."
                            } else {
                                "Maestro detected — new turns will use Trogdor's active account."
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
                    "Re-apply harness setup"
                } else {
                    "Configure harnesses"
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
                                .size(12)
                                .font(super::appearance::font_semibold())
                        )
                        .padding([7, 12])
                        .style(apply_style)
                        .on_press_maybe(apply_enabled.then_some(Message::ApplyHarnesses)),
                        Space::new().width(Fill),
                    ]
                    .align_y(Alignment::Center),
                );
                right = right.push(super::appearance::sub_card(config_card, c));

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
                                .padding([3, 8])
                                .style(secondary)
                                .on_press(Message::CopyReloadHint),
                            ]
                            .align_y(Alignment::Center),
                            text(reload_hint)
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.ink),
                        ]
                        .spacing(4),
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
                    right = right.push(
                        text("Crew detected — discovered accounts are ready on Step 2.")
                            .size(11)
                            .color(c.accent),
                    );
                }
            } else {
                let detected_count = env
                    .harnesses
                    .iter()
                    .filter(|h| h.detected_path.is_some())
                    .count();
                right = right.push(super::appearance::sub_card(
                    column![
                        text("Native Windows isolation")
                            .size(14)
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
                    c,
                ));
            }
        }

        right = right.push(Space::new().height(Fill)).push(
            text("No tools installed yet? You can continue now and configure shims anytime in Settings → System shims.")
                .size(11)
                .color(c.muted),
        );

        row![
            container(left).width(Length::FillPortion(12)).height(Fill),
            container(right).width(Length::FillPortion(9)).height(Fill),
        ]
        .spacing(16)
        .height(Fill)
        .into()
    }

    pub fn view<'a>(
        &'a self,
        snapshot: Option<&'a Snapshot>,
        c: super::appearance::Colors,
    ) -> Element<'a, Message> {
        use super::appearance::{compact, hint, page_range, panel, primary, secondary};
        let step_badge = |idx: usize, label: &'static str| {
            let active = self.step == idx;
            let done = self.step > idx;
            let dot_col = if done {
                c.positive
            } else if active {
                c.accent
            } else {
                c.muted
            };
            super::appearance::status_pill(label, dot_col, c)
        };
        let header = row![
            text("Set up Trogdor")
                .size(20)
                .font(super::appearance::font_semibold()),
            Space::new().width(Fill),
            step_badge(0, "1 Harnesses"),
            text("—").size(11).color(c.muted),
            step_badge(1, "2 Discover"),
            text("—").size(11).color(c.muted),
            step_badge(2, "3 Accounts"),
            text("—").size(11).color(c.muted),
            step_badge(3, "4 Routing"),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .height(34);

        let content: Element<'a, Message> = match self.step {
            0 => self.view_harnesses_step(c),
            1 => {
                let mut tools = column![
                    text("Find your accounts").size(18),
                    text("Import existing Crew or native profiles without touching source credentials.")
                        .size(12)
                        .color(c.muted),
                    button(if self.busy {
                        "Scanning…"
                    } else {
                        "Scan again"
                    })
                    .padding([9, 12])
                    .style(secondary)
                    .on_press_maybe((!self.is_locked()).then_some(Message::Scan))
                ]
                .spacing(8);
                if let Some(r) = &self.report {
                    for h in r.harnesses.iter().filter(|h| h.supported) {
                        tools = tools.push(
                            text(format!(
                                "{} · {}",
                                h.name,
                                if h.installed {
                                    "installed"
                                } else {
                                    "not installed"
                                }
                            ))
                            .size(12)
                            .color(if h.installed {
                                c.positive
                            } else {
                                c.muted
                            }),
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
                        tools = tools.push(hint(
                            "Other tools detected",
                            format!("{other}: adapters not supported yet."),
                            c,
                        ));
                    }
                    if !r.notices.is_empty() {
                        tools = tools.push(hint("Discovery details", r.notices.join("\n"), c));
                    }
                }
                tools = tools
                    .push(Space::new().height(Fill))
                    .push(
                        text("Daily token budget (optional)")
                            .size(12)
                            .color(c.muted),
                    )
                    .push(
                        text_input("e.g. 100000", &self.budget)
                            .on_input(Message::Budget)
                            .padding(10),
                    );
                if let Err(budget_err) = super::parse_optional_daily_budget(&self.budget) {
                    tools = tools.push(text(budget_err).size(11).color(c.warning));
                }
                let mut found = column![text("Choose accounts to import").size(18)].spacing(6);
                if let Some(r) = &self.report {
                    let range = page_range(self.page, r.accounts.len(), 4);
                    let page = range.start / 4;
                    for a in &r.accounts[range] {
                        let key = a.key.clone();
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
                        found = found.push(
                            container(
                                row![
                                    checkbox(self.selected.contains(&a.key))
                                        .on_toggle(move |v| Message::Choose(key.clone(), v))
                                        .size(18),
                                    container(
                                        column![
                                            hint(
                                                compact(&label, 31),
                                                format!("{} · {}", a.suggested_name, a.origin),
                                                c
                                            ),
                                            text(compact(
                                                &format!(
                                                    "{} · {}",
                                                    a.key,
                                                    if a.credentials_present {
                                                        "credentials found"
                                                    } else {
                                                        "sign-in needed"
                                                    }
                                                ),
                                                63
                                            ))
                                            .size(11)
                                            .color(c.muted)
                                        ]
                                        .spacing(3)
                                    )
                                    .width(Fill)
                                ]
                                .spacing(10)
                                .align_y(Alignment::Center),
                            )
                            .padding([3, 8])
                            .height(44),
                        );
                    }
                    if r.accounts.is_empty() {
                        found = found.push(
                            text("No accounts found. Continue to connect your first account.")
                                .size(14)
                                .color(c.muted),
                        );
                    }
                    found = found.push(Space::new().height(Fill));
                    if r.accounts.len() > 4 {
                        found = found.push(super::views::pager(
                            page,
                            r.accounts.len(),
                            4,
                            Message::Page,
                            c,
                        ));
                    }
                } else {
                    found = found.push(
                        text(if self.busy {
                            "Looking for existing accounts…"
                        } else {
                            "Scan this computer to find existing accounts."
                        })
                        .size(14)
                        .color(c.muted),
                    );
                }
                row![
                    tools.width(245),
                    container(found)
                        .padding(iced::padding::left(20))
                        .width(Fill)
                        .height(Fill)
                ]
                .spacing(16)
                .height(Fill)
                .into()
            }
            2 => {
                let trimmed = self.name.trim();
                let normalized = trogdor::model::normalize_account_id(trimmed);
                let budget_result = super::parse_optional_daily_budget(&self.budget);
                let locked = self.is_locked();
                let locked_msg = if self.creating {
                    "Creating account… wait for the current request to finish."
                } else if self.verifying {
                    "Verifying credentials… wait for the current check to finish."
                } else {
                    "Wait for the current setup task to finish."
                };
                let create_btn_raw = button(if self.creating {
                    "Creating…"
                } else {
                    "Create"
                })
                .padding([11, 14])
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
                let mut accounts = column![
                    row![
                        column![
                            text("Connect accounts").size(18),
                            text("Isolated 0700 profile per account. Launch sign-in to authenticate in Terminal and capture credentials automatically.")
                                .size(12)
                                .color(c.muted),
                        ]
                        .spacing(2)
                        .width(Fill),
                        button(if self.verifying {
                            "Verifying…"
                        } else {
                            "Verify all"
                        })
                        .padding([8, 12])
                        .style(secondary)
                        .on_press_maybe(
                            (!self.busy && !self.verifying && !items.is_empty())
                                .then_some(Message::VerifyAll)
                        ),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    row![
                        pick_list(Provider::ALL, Some(self.provider), Message::Provider)
                            .padding(11),
                        text_input("Account name (e.g. work)", &self.name)
                            .on_input(Message::Name)
                            .on_submit_maybe((!locked).then_some(Message::Create))
                            .padding(11),
                        text_input("24h token budget (optional)", &self.budget)
                            .on_input(Message::Budget)
                            .on_submit_maybe((!locked).then_some(Message::Create))
                            .padding(11)
                            .width(225),
                        create_btn,
                    ]
                    .spacing(8)
                ]
                .spacing(6);
                if locked {
                    accounts = accounts.push(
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
                    accounts = accounts.push(text(err.to_string()).size(11).color(c.warning));
                } else if let Err(budget_err) = &budget_result {
                    accounts = accounts.push(text(budget_err.clone()).size(11).color(c.warning));
                } else if !trimmed.is_empty()
                    && let Ok(id) = &normalized
                    && id != trimmed
                {
                    accounts = accounts.push(
                        text(format!(
                            "Profile ID will be saved as '{id}' (lowercase for cross-platform safety)."
                        ))
                        .size(11)
                        .color(c.muted),
                    );
                }
                let range = page_range(self.account_page, items.len(), 3);
                let page = range.start / 3;
                for a in &items[range] {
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
                                "Signed in · no quota".to_string(),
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
                        ("Sign-in needed".to_string(), c.muted, true, None)
                    };
                    let status_text = text(compact(&status_label, 24))
                        .size(12)
                        .color(status_color)
                        .width(165);
                    let status_el: Element<'a, Message> = if let Some(tip) = status_tip {
                        super::appearance::tip_styled(
                            status_text,
                            tip,
                            tooltip::Position::Top,
                            status_color,
                            360.0,
                            c,
                        )
                    } else {
                        status_text.into()
                    };
                    let launch_label = if is_waiting {
                        "Relaunch"
                    } else if needs_login {
                        "Launch sign-in"
                    } else {
                        "Re-auth"
                    };
                    accounts = accounts.push(
                        row![
                            container(hint(compact(&a.account.id, 26), &a.account.id, c))
                                .width(Fill),
                            text(a.account.provider.to_string())
                                .size(12)
                                .color(c.muted)
                                .width(76),
                            status_el,
                            button(text(launch_label).width(Fill).align_x(Alignment::Center))
                                .padding([9, 10])
                                .width(116)
                                .style(move |t, s| {
                                    if needs_login {
                                        primary(t, s)
                                    } else {
                                        secondary(t, s)
                                    }
                                })
                                .on_press_maybe(
                                    (!self.is_locked())
                                        .then(|| Message::LaunchLogin(a.account.id.clone()))
                                ),
                            button("Verify")
                                .padding([9, 10])
                                .style(secondary)
                                .on_press_maybe(
                                    (!self.is_locked())
                                        .then(|| Message::Verify(a.account.id.clone()))
                                ),
                            button("Copy cmd")
                                .padding([9, 10])
                                .style(secondary)
                                .on_press_maybe(
                                    (!self.is_locked())
                                        .then(|| Message::Login(a.account.id.clone()))
                                )
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .height(44),
                    );
                }
                accounts = accounts.push(Space::new().height(Fill));
                if items.len() > 3 {
                    accounts = accounts.push(super::views::pager(
                        page,
                        items.len(),
                        3,
                        Message::AccountsPage,
                        c,
                    ));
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
                let summary_text = format!(
                    "Start on {} and switch when usage reaches {}%. {}",
                    super::appearance::provider_name(&self.provider.to_string()),
                    parsed_pct.map_or("—".into(), |n| format!("{n:.0}")),
                    if self.fallback {
                        "Context may move across approved providers."
                    } else {
                        "Stay within the same provider."
                    }
                );
                let mut form = column![
                    text("Choose your routing")
                        .size(18)
                        .font(super::appearance::font_semibold()),
                    column![
                        super::appearance::kicker("Preferred provider", c),
                        pick_list(Provider::ALL, Some(self.provider), Message::Provider)
                            .padding(10)
                            .width(Fill),
                    ]
                    .spacing(5),
                    checkbox(self.fallback)
                        .label("Allow context sharing across connected providers")
                        .on_toggle(Message::Fallback),
                    row![
                        text("Switch at % used")
                            .size(13)
                            .font(super::appearance::font_semibold()),
                        text_input("90", &self.threshold)
                            .padding(9)
                            .on_input(Message::Threshold)
                            .width(96)
                    ]
                    .spacing(14)
                    .align_y(Alignment::Center),
                    super::appearance::well_box(
                        column![
                            super::appearance::kicker("Starting routing rule", c),
                            text(summary_text).size(12).color(c.ink),
                        ]
                        .spacing(4),
                        c,
                    )
                    .padding([8, 12]),
                ]
                .spacing(11)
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
                    form = form.push(text(guidance).size(12).color(c.muted));
                }

                let (harness_check, harness_dot) = if self
                    .env_scan
                    .as_ref()
                    .is_some_and(|e| !e.posix_shims_supported)
                {
                    ("Native Windows isolation", c.positive)
                } else if self.shims_configured() && self.maestro_configured() {
                    ("CLI shims + Maestro connected", c.positive)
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
                            .width(82),
                        text(compact(&detail, 34))
                            .size(11)
                            .color(c.muted)
                            .width(Fill),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                };

                let ready_checklist = super::appearance::sub_card(
                    column![
                        super::appearance::kicker("Ready checklist", c),
                        check_row("Harnesses", harness_check.to_string(), harness_dot),
                        check_row("Accounts", accounts_check, accounts_dot),
                        check_row("Policies", policy_check, policy_dot),
                    ]
                    .spacing(5),
                    c,
                )
                .padding([8, 10]);

                let guarantee = |title: &'static str, body: &'static str| {
                    super::appearance::sub_card(
                        column![
                            text(title)
                                .size(12)
                                .font(super::appearance::font_semibold())
                                .color(c.ink),
                            text(body).size(11).color(c.muted),
                        ]
                        .spacing(2),
                        c,
                    )
                    .padding([7, 10])
                };

                row![
                    form,
                    column![
                        ready_checklist,
                        guarantee(
                            "Portable checkpoints",
                            "Saved requests, responses, and tool activity follow each managed turn."
                        ),
                        guarantee(
                            "Isolated profiles & fresh-quota gating",
                            "Running work stays pinned. Automatic routing waits for verified capacity."
                        ),
                    ]
                    .spacing(8)
                    .width(340)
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
                row![
                    container(super::appearance::hint_colored(
                        compact(status, 100),
                        if self.error.is_some() {
                            c.negative
                        } else {
                            c.ink
                        },
                        status,
                        c,
                    ))
                    .width(Fill),
                    button("Copy details")
                        .style(button::text)
                        .on_press(Message::CopyStatus)
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .height(24)
                .into(),
            )
        };

        let finish_ready = self.can_finish_current(snapshot);
        let locked = self.is_locked();
        let cancel_label = if self.auto_launched {
            "Skip setup"
        } else {
            "Close setup"
        };

        let (label, message, enabled) = if self.step == 0 {
            ("Continue".into(), Message::Next, true)
        } else if self.step == 1 && !self.selected.is_empty() {
            (
                format!("Import {} & continue", self.selected.len()),
                Message::Import,
                valid_budget(&self.budget, false),
            )
        } else if self.step < TOTAL_STEPS - 1 {
            (
                "Continue".into(),
                Message::Next,
                self.step == 1 || snapshot.is_some_and(|s| !s.accounts.is_empty()),
            )
        } else {
            (
                "Save & start monitoring".into(),
                Message::Finish,
                finish_ready,
            )
        };

        let primary_cta_style: fn(&iced::Theme, button::Status) -> button::Style =
            if self.step == 0 && self.harness_outcome.is_none() && self.wants_harness_apply() {
                secondary
            } else {
                primary
            };
        let step0_label =
            if self.step == 0 && self.harness_outcome.is_none() && self.wants_harness_apply() {
                "Continue without shims".to_string()
            } else {
                label
            };

        let footer = row![
            button(cancel_label)
                .padding([10, 12])
                .style(secondary)
                .on_press_maybe((!locked).then_some(Message::Cancel)),
            text(format!("Step {} of {TOTAL_STEPS}", self.step + 1))
                .size(12)
                .color(c.muted),
            Space::new().width(Fill),
            button("Back")
                .padding([10, 12])
                .style(secondary)
                .on_press_maybe((self.step > 0 && !locked).then_some(Message::Back)),
            button(text(if locked {
                "Working…".into()
            } else {
                step0_label
            }))
            .padding([10, 14])
            .style(primary_cta_style)
            .on_press_maybe((enabled && !locked).then_some(message))
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(44);

        let mut wizard_col = column![header, container(content).height(Fill)].spacing(10);
        if let Some(statusrow) = statusrow {
            wizard_col = wizard_col.push(statusrow);
        }
        wizard_col = wizard_col.push(container(footer).id("wizard-footer"));
        panel(wizard_col, c).height(Fill).into()
    }
}

fn harness_badge(
    item: &HarnessScanItem,
    c: super::appearance::Colors,
) -> (&'static str, iced::Color) {
    match &item.state {
        PathResolutionState::Shimmed => ("Shimmed", c.positive),
        PathResolutionState::Shadowed(_) => ("Shadowed", c.warning),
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
            "Shimmed"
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
            "Shadowed"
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
