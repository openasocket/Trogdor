//! Read-only route previews shared by the CLI, desktop and menu. A preview is not a lease.
use crate::{
    conversation::Conversation,
    model::*,
    now_ms, profiles,
    store::{RouteUnavailable, Store},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutePlan {
    pub client: ClientKind,
    pub provider: Provider,
    pub account: String,
    pub from: Option<(Provider, String)>,
    pub completed_turns: usize,
    pub requires_approval: bool,
    pub approval: String,
    pub explanation: String,
}
impl RoutePlan {
    pub fn changed(&self) -> bool {
        self.from
            .as_ref()
            .is_some_and(|(p, a)| *p != self.provider || *a != self.account)
    }
}

pub fn preview(
    store: &Store,
    client: ClientKind,
    primary: Provider,
    conversation: Option<&Conversation>,
    id: &str,
) -> Result<(RoutePlan, Policy)> {
    validate_id(id)?;
    let policy = store.policy()?;
    let source = conversation
        .and_then(|c| c.turns.last())
        .map_or(primary, |t| t.provider);
    evaluate(store, client, primary, source, conversation, id, policy)
}

/// Advisory next destination from a source, without asserting a conversation approval.
/// Unlike an explicit requested destination, a source may have only outgoing routes.
pub fn preview_next(
    store: &Store,
    client: ClientKind,
    source: Provider,
) -> Result<(RoutePlan, Policy)> {
    let policy = store.policy()?;
    let rule = policy.client_rule(client, source);
    let primary = std::iter::once(source)
        .chain(rule.targets.iter().copied())
        .find(|p| rule.targets.contains(p) && policy.permits(*p))
        .ok_or_else(|| {
            RouteUnavailable("No permitted destination for this source/client.".into())
        })?;
    evaluate(store, client, primary, source, None, "menu-preview", policy)
}

fn evaluate(
    store: &Store,
    client: ClientKind,
    primary: Provider,
    source: Provider,
    conversation: Option<&Conversation>,
    id: &str,
    policy: Policy,
) -> Result<(RoutePlan, Policy)> {
    let from = conversation
        .and_then(|c| c.turns.last())
        .map(|t| (t.provider, t.account.clone()));
    let rule = policy.client_rule(client, source);
    ensure!(
        rule.targets.contains(&primary),
        "This client's routing policy does not allow the requested destination. Review Routing first."
    );
    let allowed = conversation
        .filter(|c| !c.allowed_providers.is_empty())
        .map(|c| c.allowed_providers.as_slice());
    ensure!(
        policy.permits(primary),
        "Requested provider is disabled in routing policy."
    );
    ensure!(
        allowed.is_none_or(|a| a.contains(&primary)),
        "This conversation has not approved the requested provider. Review its context and explicitly approve that provider first."
    );
    let candidates =
        std::iter::once(primary).chain(rule.targets.iter().copied().filter(|p| *p != primary));
    for provider in candidates {
        if !policy.permits(provider)
            || allowed.is_some_and(|a| !a.contains(&provider))
            || profiles::executable(provider).is_err()
        {
            continue;
        }
        let account = match store.preview(provider, None, now_ms()) {
            Ok(a) => a,
            Err(e) if e.is::<RouteUnavailable>() => continue,
            Err(e) => return Err(e),
        };
        let changed = from
            .as_ref()
            .is_some_and(|(p, a)| *p != provider || *a != account.id);
        let cross = source != provider;
        let completed_turns = conversation.map_or(0, |c| c.turns.len());
        let prior = from
            .as_ref()
            .map_or("new".into(), |(p, a)| format!("{p}:{a}"));
        let approval = format!(
            "{client}/{}/{completed_turns}/{prior}/{provider}:{}",
            id, account.id
        );
        return Ok((RoutePlan { client, provider, account: account.id, from, completed_turns,
            requires_approval: cross || (changed && rule.confirm), approval,
            explanation: if cross { "Cross-provider transfer: saved requests, responses and reported tool activity will be sent to the destination. Native external sessions are not moved." }
            else if changed { "Account change at the next turn boundary; saved context goes with this managed conversation. Existing native processes remain pinned." }
            else { "Next eligible account for a new managed turn. Rechecked when you continue." }.into(),
        }, policy));
    }
    bail!(RouteUnavailable("No permitted account has fresh eligible capacity. Check provider choices, sign-in and quota freshness.".into()))
}
