use iced::{
    Element, Task,
    widget::{button, checkbox, column, pick_list, row, text, text_input},
};
use std::collections::BTreeSet;
use trogdor::{
    discovery::{self, Discovery},
    model::*,
    profiles, service,
    store::Store,
};

#[derive(Debug, Clone)]
pub enum Message {
    Scan,
    Scanned(Result<Discovery, String>),
    Choose(String, bool),
    Import,
    Name(String),
    Budget(String),
    Provider(Provider),
    Create,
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
    report: Option<Discovery>,
    selected: BTreeSet<String>,
    name: String,
    budget: String,
    provider: Provider,
    fallback: bool,
    threshold: String,
    notice: String,
    error: Option<String>,
}
impl Setup {
    pub fn new(policy: Option<&Policy>) -> Self {
        Self {
            step: 0,
            busy: false,
            report: None,
            selected: BTreeSet::new(),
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
    fn work(
        &mut self,
        store: Store,
        f: impl FnOnce(Store) -> anyhow::Result<String> + Send + 'static,
    ) -> Task<Message> {
        if self.busy {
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
            Message::Scan => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                return Task::perform(
                    async {
                        tokio::task::spawn_blocking(discovery::scan_default)
                            .await
                            .map_err(|_| "Discovery could not finish.".to_string())?
                            .map_err(|e| e.to_string())
                    },
                    Message::Scanned,
                );
            }
            Message::Scanned(result) => {
                self.busy = false;
                match result {
                    Ok(r) => {
                        self.report = Some(r);
                        self.selected.clear();
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Message::Choose(key, on) => {
                if on {
                    self.selected.insert(key);
                } else {
                    self.selected.remove(&key);
                }
            }
            Message::Name(v) => self.name = v,
            Message::Budget(v) => self.budget = v,
            Message::Provider(v) => self.provider = v,
            Message::Fallback(v) => self.fallback = v,
            Message::Threshold(v) => self.threshold = v,
            Message::Import => {
                let keys = self.selected.clone();
                let budget = self.budget.clone();
                return self.work(store.clone(),move|s|{
                    let budget=if budget.trim().is_empty(){None}else{Some(budget.parse::<u64>().map_err(|_|anyhow::anyhow!("Enter a whole-number daily token budget."))?)};
                    let mut imported=0; let mut errors=vec![];
                    for key in keys {match discovery::import_default(&s,&key,None,budget) {Ok(_)=>imported+=1,Err(e)=>errors.push(e.to_string())}}
                    if !errors.is_empty(){anyhow::bail!("Imported {imported} accounts. Remaining accounts: {}",errors.join(" "));}
                    Ok(format!("Imported {imported} accounts. Source profiles are unchanged. Refresh to verify capacity; keychain-only accounts need sign-in."))
                });
            }
            Message::Create => {
                let (name, provider, budget) =
                    (self.name.clone(), self.provider, self.budget.clone());
                return self.work(store.clone(),move|s|{
                    profiles::executable(provider)?;
                    let budget=if budget.trim().is_empty(){None}else{Some(budget.parse::<u64>().map_err(|_|anyhow::anyhow!("Enter a whole-number daily token budget."))?)};
                    anyhow::ensure!(provider!=Provider::Claude || budget.is_some(),"Claude needs a daily token budget for automatic routing.");
                    s.add(provider,&name,budget)?; Ok(format!("Created {name}. Copy its sign-in command below, run it in your terminal, then return here. Add another account to rotate within this provider."))
                });
            }
            Message::Login(id) => match service::cli_binary() {
                Ok(binary) => {
                    self.notice="Sign-in command copied. Run it in your terminal; Trogdor uses the provider's own login.".into();
                    return iced::clipboard::write(profiles::cli_command(
                        &binary,
                        &store.root,
                        &["login", &id],
                    ));
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Message::Next => {
                if !self.busy {
                    self.step = (self.step + 1).min(2);
                    self.error = None;
                }
            }
            Message::Back => {
                if !self.busy {
                    self.step = self.step.saturating_sub(1);
                    self.error = None;
                }
            }
            Message::Finish => {
                let (provider, fallback, threshold) =
                    (self.provider, self.fallback, self.threshold.clone());
                return self.work(store.clone(),move|s|{
                    let n=threshold.parse::<f64>().map_err(|_|anyhow::anyhow!("Enter a switch threshold from 1 to 100."))?;
                    let mut order=vec![provider];if fallback {order.extend(Provider::ALL.into_iter().filter(|p|*p!=provider));}
                    for p in &order {profiles::executable(*p)?; anyhow::ensure!(s.accounts()?.iter().any(|a|a.provider==*p),"Add an account for {p} before enabling it.");}
                    s.update_policy(|p|{p.provider_order=order;p.threshold_pct=n;Ok(())})?;
                    service::start(&s)?;
                    Ok("Setup saved. Monitor running. Use Conversation for context-preserving turns; routing waits for fresh capacity.".into())
                });
            }
            Message::Changed(result) => {
                self.busy = false;
                match result {
                    Ok(n) => {
                        let done = n.starts_with("Setup saved.");
                        self.notice = n;
                        self.error = None;
                        if done {
                            return Task::done(Message::Closed);
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Message::Closed => {}
        }
        Task::none()
    }
    pub fn view<'a>(&'a self, snapshot: Option<&'a Snapshot>) -> Element<'a, Message> {
        let mut body = column![
            text("Set up account routing").size(30),
            text(match self.step {
                0 => "1 · Discover accounts",
                1 => "2 · Add accounts and sign in",
                _ => "3 · Choose routing and context sharing",
            })
            .size(18)
        ]
        .spacing(16);
        if let Some(e) = &self.error {
            body = body.push(text(e).color(super::RED));
        }
        if !self.notice.is_empty() {
            body = body.push(text(&self.notice).color(super::GREEN));
        }
        match self.step {
            0 => {
                body=body.push(text("Find existing Crew profiles or native CLI accounts. Discovery reads metadata; importing copies only the accounts you select.").color(super::MUTED));
                body = body.push(
                    button(if self.busy {
                        "Scanning…"
                    } else {
                        "Scan this computer"
                    })
                    .on_press_maybe((!self.busy).then_some(Message::Scan)),
                );
                if let Some(r) = &self.report {
                    for h in &r.harnesses {
                        body = body.push(text(format!(
                            "{} · {}",
                            h.name,
                            if !h.supported {
                                "detected · adapter not supported yet"
                            } else if h.installed {
                                "installed · compatible"
                            } else {
                                "not installed · install its native CLI to continue"
                            }
                        )));
                    }
                    for n in &r.notices {
                        body = body.push(text(n).color(super::MUTED));
                    }
                    if r.accounts.is_empty() {
                        body = body.push(text(
                            "No accounts found. Continue to create isolated profiles and sign in.",
                        ));
                    }
                    for a in &r.accounts {
                        let key = a.key.clone();
                        body = body.push(
                            checkbox(self.selected.contains(&a.key))
                                .label(format!(
                                    "{} · {} · {}",
                                    a.suggested_name,
                                    a.origin,
                                    if a.credentials_present {
                                        "credential file found"
                                    } else {
                                        "sign-in needed"
                                    }
                                ))
                                .on_toggle(move |v| Message::Choose(key.clone(), v)),
                        );
                    }
                    if !r.accounts.is_empty() {
                        body = body
                            .push(
                                text_input(
                                    "Daily token budget for imports (required for Claude routing)",
                                    &self.budget,
                                )
                                .on_input(Message::Budget),
                            )
                            .push(
                                button("Import selected accounts").on_press_maybe(
                                    (!self.busy && !self.selected.is_empty())
                                        .then_some(Message::Import),
                                ),
                            );
                    }
                }
            }
            1 => {
                body=body.push(text("One profile per account. Add two accounts under the same provider to rotate, or add both providers to enable fallback.").color(super::MUTED));
                body = body.push(
                    row![
                        pick_list(Provider::ALL, Some(self.provider), Message::Provider),
                        text_input("Account name, e.g. work", &self.name).on_input(Message::Name),
                        text_input("Daily token budget (Claude requires this)", &self.budget)
                            .on_input(Message::Budget),
                        button("Create account")
                            .on_press_maybe((!self.busy).then_some(Message::Create))
                    ]
                    .spacing(12),
                );
                if let Some(s) = snapshot {
                    for a in &s.accounts {
                        body = body.push(
                            row![
                                text(format!(
                                    "{} · {} · {}",
                                    a.account.id, a.account.provider, a.readiness
                                )),
                                button("Copy sign-in")
                                    .on_press(Message::Login(a.account.id.clone()))
                            ]
                            .spacing(14),
                        );
                    }
                }
            }
            _ => {
                body=body.push(text("Use available accounts within your preferred provider first. Enable fallback only if this conversation may be sent to the other provider.").color(super::MUTED));
                body = body.push(
                    row![
                        text("Preferred provider"),
                        pick_list(Provider::ALL, Some(self.provider), Message::Provider)
                    ]
                    .spacing(12),
                );
                body = body.push(
                    checkbox(self.fallback)
                        .label("Allow context to move between Codex and Claude")
                        .on_toggle(Message::Fallback),
                );
                body = body.push(
                    row![
                        text("Switch at allowance used (%)"),
                        text_input("90", &self.threshold)
                            .on_input(Message::Threshold)
                            .width(100)
                    ]
                    .spacing(12),
                );
                body=body.push(text("Managed conversations carry saved requests, responses and reported tool activity into the next turn. In-flight work stays pinned; interrupted turns need review. Ordinary CLI launches do not transfer conversation context.").color(super::MUTED));
            }
        }
        let mut nav = row![
            button("Back").on_press_maybe((self.step > 0 && !self.busy).then_some(Message::Back))
        ]
        .spacing(12);
        nav = if self.step < 2 {
            nav.push(
                button("Continue").on_press_maybe(
                    (!self.busy
                        && (self.step == 0 || snapshot.is_some_and(|s| !s.accounts.is_empty())))
                    .then_some(Message::Next),
                ),
            )
        } else {
            nav.push(
                button("Save and start monitoring")
                    .on_press_maybe((!self.busy).then_some(Message::Finish)),
            )
        };
        body.push(nav).into()
    }
}
