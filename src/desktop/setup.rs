use iced::{
    Alignment, Element, Fill, Task,
    widget::{Space, button, checkbox, column, container, pick_list, row, text, text_input},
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
    Cancel,
    Page(usize),
    AccountsPage(usize),
    CopyStatus,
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
    page: usize,
    account_page: usize,
    creating: bool,
    importing: bool,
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
            page: 0,
            account_page: 0,
            creating: false,
            importing: false,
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
            Message::Cancel => {}
            Message::Page(page) => self.page = page,
            Message::AccountsPage(page) => self.account_page = page,
            Message::CopyStatus => {
                return iced::clipboard::write(self.error.as_ref().unwrap_or(&self.notice).clone());
            }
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
                        self.page = 0;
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
                if self.busy || self.selected.is_empty() {
                    return Task::none();
                }
                self.importing = true;
                let keys = self.selected.clone();
                let budget = self.budget.clone();
                return self.work(store.clone(),move|s|{
                    let budget=if budget.trim().is_empty(){None}else{Some(budget.trim().parse::<u64>().map_err(|_|anyhow::anyhow!("Enter a whole-number daily token budget."))?)};
                    let mut imported=0; let mut errors=vec![];
                    for key in keys {match discovery::import_default(&s,&key,None,budget) {Ok(_)=>imported+=1,Err(e)=>errors.push(e.to_string())}}
                    if !errors.is_empty(){anyhow::bail!("Imported {imported} accounts. Remaining accounts: {}",errors.join(" "));}
                    Ok(format!("Imported {imported} accounts. Source profiles are unchanged. Refresh to verify capacity; keychain-only accounts need sign-in."))
                });
            }
            Message::Create => {
                if self.busy {
                    return Task::none();
                }
                self.creating = true;
                let (name, provider, budget) =
                    (self.name.clone(), self.provider, self.budget.clone());
                return self.work(store.clone(),move|s|{
                    profiles::executable(provider)?;
                    let budget=if budget.trim().is_empty(){None}else{Some(budget.trim().parse::<u64>().map_err(|_|anyhow::anyhow!("Enter a whole-number daily token budget."))?)};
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
                    let n=threshold.trim().parse::<f64>().map_err(|_|anyhow::anyhow!("Enter a switch threshold from 1 to 100."))?;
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
                        if self.creating {
                            self.name.clear();
                            self.budget.clear();
                        }
                        if self.importing {
                            self.selected.clear();
                            self.step = 1;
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
    pub fn view<'a>(
        &'a self,
        snapshot: Option<&'a Snapshot>,
        c: super::appearance::Colors,
    ) -> Element<'a, Message> {
        use super::appearance::{compact, hint, page_range, panel, primary, secondary};
        let header = row![
            text("Set up Trogdor").size(22),
            Space::new().width(Fill),
            text(if self.step == 0 { "1  Discover" } else { "1" }).color(if self.step == 0 {
                c.accent
            } else {
                c.muted
            }),
            text(" / ").color(c.muted),
            text(if self.step == 1 { "2  Accounts" } else { "2" }).color(if self.step == 1 {
                c.accent
            } else {
                c.muted
            }),
            text(" / ").color(c.muted),
            text(if self.step == 2 { "3  Routing" } else { "3" }).color(if self.step == 2 {
                c.accent
            } else {
                c.muted
            })
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .height(34);
        let content: Element<'a, Message> = match self.step {
            0 => {
                let mut tools = column![
                    text("Find your setup").size(18),
                    text("Scan for Crew accounts and compatible command-line tools.")
                        .size(13)
                        .color(c.muted),
                    button(if self.busy {
                        "Scanning…"
                    } else {
                        "Scan again"
                    })
                    .padding(12)
                    .style(secondary)
                    .on_press_maybe((!self.busy).then_some(Message::Scan))
                ]
                .spacing(10);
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
                            .padding(12),
                    );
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
                    found = found
                        .push(Space::new().height(Fill))
                        .push(super::views::pager(
                            page,
                            r.accounts.len(),
                            4,
                            Message::Page,
                            c,
                        ));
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
            1 => {
                let valid = validate_id(&self.name).is_ok()
                    && valid_budget(&self.budget, self.provider == Provider::Claude);
                let mut accounts = column![
                    text("Connect accounts").size(18),
                    text("One profile per account. Add another to rotate within a provider.")
                        .size(13)
                        .color(c.muted),
                    row![
                        pick_list(Provider::ALL, Some(self.provider), Message::Provider)
                            .padding(12),
                        text_input("Account name (e.g. work)", &self.name)
                            .on_input(Message::Name)
                            .padding(12),
                        text_input(
                            if self.provider == Provider::Claude {
                                "24h token budget (required)"
                            } else {
                                "24h token budget (optional)"
                            },
                            &self.budget
                        )
                        .on_input(Message::Budget)
                        .padding(12)
                        .width(245),
                        button("Create")
                            .padding(12)
                            .style(primary)
                            .on_press_maybe((!self.busy && valid).then_some(Message::Create))
                    ]
                    .spacing(8)
                ]
                .spacing(4);
                let items = snapshot.map_or(&[][..], |s| s.accounts.as_slice());
                let range = page_range(self.account_page, items.len(), 3);
                let page = range.start / 3;
                for a in &items[range] {
                    accounts = accounts.push(
                        row![
                            container(hint(compact(&a.account.id, 32), &a.account.id, c))
                                .width(Fill),
                            text(a.account.provider.to_string())
                                .size(12)
                                .color(c.muted)
                                .width(65),
                            text(a.readiness.to_string())
                                .size(12)
                                .color(c.muted)
                                .width(110),
                            button("Copy sign-in")
                                .padding(12)
                                .style(secondary)
                                .on_press_maybe(
                                    (!self.busy).then(|| Message::Login(a.account.id.clone()))
                                )
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .height(44),
                    );
                }
                accounts
                    .push(Space::new().height(Fill))
                    .push(super::views::pager(
                        page,
                        items.len(),
                        3,
                        Message::AccountsPage,
                        c,
                    ))
                    .into()
            }
            _ => {
                let valid = self
                    .threshold
                    .trim()
                    .parse::<f64>()
                    .is_ok_and(|n| n.is_finite() && (1.0..=100.0).contains(&n));
                row![column![text("Choose your routing").size(18),text("Preferred provider").size(12).color(c.muted),
                    pick_list(Provider::ALL,Some(self.provider),Message::Provider).padding(12).width(Fill),
                    checkbox(self.fallback).label("Allow Codex ↔ Claude context sharing").on_toggle(Message::Fallback),
                    row![text("Switch at % used").size(14),text_input("90",&self.threshold).padding(12).on_input(Message::Threshold).width(90)].spacing(16).align_y(Alignment::Center),
                    text(if valid{"Leave headroom for the current turn to finish."}else{"Enter a threshold between 1 and 100."}).size(12).color(if valid{c.muted}else{c.negative})
                ].spacing(16).width(Fill),
                panel(column![text("What moves with you").size(18),text("Saved requests, responses and reported tool activity follow each managed turn.").size(14),
                    text("Running work stays on its account. Interrupted turns require review before continuing.").size(13).color(c.muted),
                    text("Sign in to each account, then refresh. Routing waits for a fresh capacity reading.").size(13).color(c.muted)
                ].spacing(18),c).width(320)].spacing(28).height(Fill).into()
            }
        };
        let status = self.error.as_ref().unwrap_or(&self.notice);
        let statusrow: Element<'a, Message> = if status.is_empty() {
            Space::new().height(24).into()
        } else {
            row![
                container(hint(
                    compact(status, 100),
                    status,
                    if self.error.is_some() {
                        super::appearance::Colors {
                            ink: c.negative,
                            ..c
                        }
                    } else {
                        c
                    }
                ))
                .width(Fill),
                button("Copy details")
                    .style(button::text)
                    .on_press(Message::CopyStatus)
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .height(24)
            .into()
        };
        let finish_ready = can_finish(snapshot, self.provider, self.fallback, &self.threshold);
        let (label, message, enabled) = if self.step == 0 && !self.selected.is_empty() {
            (
                format!("Import {} & continue", self.selected.len()),
                Message::Import,
                valid_budget(&self.budget, false),
            )
        } else if self.step < 2 {
            (
                "Continue".into(),
                Message::Next,
                self.step == 0 || snapshot.is_some_and(|s| !s.accounts.is_empty()),
            )
        } else {
            (
                "Save & start monitoring".into(),
                Message::Finish,
                finish_ready,
            )
        };
        let footer = row![
            button("Close setup")
                .padding(12)
                .style(secondary)
                .on_press_maybe((!self.busy).then_some(Message::Cancel)),
            text(format!("Step {} of 3", self.step + 1))
                .size(12)
                .color(c.muted),
            Space::new().width(Fill),
            button("Back")
                .padding(12)
                .style(secondary)
                .on_press_maybe((self.step > 0 && !self.busy).then_some(Message::Back)),
            button(text(if self.busy {
                "Working…".into()
            } else {
                label
            }))
            .padding(12)
            .style(primary)
            .on_press_maybe((enabled && !self.busy).then_some(message))
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .height(44);
        panel(
            column![
                header,
                container(content).height(Fill),
                statusrow,
                container(footer).id("wizard-footer")
            ]
            .spacing(10),
            c,
        )
        .height(Fill)
        .into()
    }
}
fn valid_budget(value: &str, required: bool) -> bool {
    if value.trim().is_empty() {
        !required
    } else {
        value
            .trim()
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n <= i64::MAX as u64)
    }
}
fn can_finish(
    snapshot: Option<&Snapshot>,
    provider: Provider,
    fallback: bool,
    threshold: &str,
) -> bool {
    threshold
        .trim()
        .parse::<f64>()
        .is_ok_and(|n| n.is_finite() && (1.0..=100.0).contains(&n))
        && snapshot.is_some_and(|s| {
            s.accounts.iter().any(|a| a.account.provider == provider)
                && (!fallback
                    || Provider::ALL
                        .iter()
                        .all(|p| s.accounts.iter().any(|a| a.account.provider == *p)))
        })
}
fn display_name(name: &str) -> String {
    let mut name = name.strip_prefix("crew-").unwrap_or(name);
    for prefix in ["codex-", "claude-"] {
        while let Some(rest) = name.strip_prefix(prefix) {
            name = rest;
        }
    }
    name.replace('-', " ")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_rejects_unusable_budgets_and_cleans_only_display_names() {
        assert!(!valid_budget("NaN", false));
        assert!(!valid_budget("0", true));
        assert!(!valid_budget("", true));
        assert!(valid_budget("", false));
        assert!(valid_budget("100000", true));
        assert_eq!(display_name("crew-claude-claude-work"), "work");
        assert!(!can_finish(None, Provider::Codex, true, "90"));
    }
}
