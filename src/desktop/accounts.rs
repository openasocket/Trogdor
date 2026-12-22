use super::*;
use appearance::{
    Colors, compact, hint, page_range, panel, primary, provider_button, provider_colors,
    provider_name, secondary,
};
use iced::{
    Alignment, Color, Fill, Font, Length,
    widget::{
        Space, button, column, combo_box, container, pick_list, progress_bar, responsive, row,
        scrollable, shader, stack, text, text_input, tooltip,
    },
};
use monitoring::{age, amount, rate, reset};
use trogdor::quota::is_five_hour_window as hourly;
use trogdor::{crew, openrouter};
const TILE_HEIGHT: f32 = 158.;
const TILE_MIN_WIDTH: f32 = 300.;
const TILE_GAP: f32 = 12.;
/// Matches `views::pager` (`height(44)`). The layout audit rejects anything under 43px.
const PAGER_HEIGHT: f32 = 44.;
/// Columns and page size for the responsive grid slot.
///
/// `size` is that slot in logical pixels. A visible limit banner (48px, plus the
/// shell's 10px gap) sits above `#workspace`, so this height is already the
/// reduced one — do not subtract the banner again. Hiding the pager gives the
/// tiles its 44px back. When paging, the stack is tile rows, one gap, then the
/// pager. The leftover filler stays inside the tile column; a filler sibling
/// would insert a second gap and collapse the pager (37.2px at 980×640).
fn grid_capacity(size: iced::Size, count: usize) -> (usize, usize, bool) {
    let columns =
        (((size.width + TILE_GAP) / (TILE_MIN_WIDTH + TILE_GAP)).floor() as usize).clamp(1, 64);
    let rows = |height: f32| {
        (((height + TILE_GAP) / (TILE_HEIGHT + TILE_GAP)).floor() as usize).clamp(1, 64)
    };
    let open_rows = rows(size.height);
    let all_fit = count <= columns * open_rows;
    if all_fit {
        return (columns, columns * open_rows, false);
    }
    // `rows(h)` counts gaps between rows only. Subtract the pager and the single
    // gap that separates it from the tile stack, then let `rows` add that gap back.
    let paged_rows = rows(size.height - (PAGER_HEIGHT + TILE_GAP));
    debug_assert!(
        paged_rows == 1 || paged_stack_height(paged_rows) <= size.height,
        "paged account grid {}px exceeds the {}px slot",
        paged_stack_height(paged_rows),
        size.height
    );
    (columns, columns * paged_rows, true)
}
fn paged_stack_height(rows: usize) -> f32 {
    rows as f32 * (TILE_HEIGHT + TILE_GAP) + PAGER_HEIGHT
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Detail {
    Usage,
    Limits,
    Models,
    Routing,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelChoice {
    pub(super) id: String,
    name: String,
}
impl std::fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.name.is_empty() || self.name == self.id {
            f.write_str(&self.id)
        } else {
            write!(f, "{} · {}", self.name, self.id)
        }
    }
}
#[derive(Default)]
pub(super) struct ModelPicker {
    pub(super) options: combo_box::State<ModelChoice>,
    selected: Option<ModelChoice>,
}
impl ModelPicker {
    pub(super) fn refresh(&mut self, models: &[openrouter::Model]) {
        let mut choices: Vec<_> = models
            .iter()
            .map(|m| ModelChoice {
                id: m.id.clone(),
                name: m.name.clone(),
            })
            .collect();
        choices.sort_by(|a, b| a.id.cmp(&b.id));
        if choices == self.options.options() {
            // Price/credit refreshes must not reset an in-progress dropdown search.
            return;
        }
        self.selected = self
            .selected
            .as_ref()
            .and_then(|s| choices.iter().find(|m| m.id == s.id))
            .cloned();
        // Open the complete catalog, even when a model was previously selected.
        self.options = combo_box::State::new(choices);
    }
    pub(super) fn select(&mut self, choice: ModelChoice) {
        if let Some(model) = self.options.options().iter().find(|m| m.id == choice.id) {
            self.selected = Some(model.clone());
        }
    }
    fn model<'a>(&self, overview: &'a openrouter::Overview) -> Option<&'a openrouter::Model> {
        let selected = self.selected.as_ref()?;
        overview.models.iter().find(|m| m.id == selected.id)
    }
}
#[derive(Clone, Copy)]
pub(super) enum Account<'a> {
    Local(bool, &'a crew::Account),
    Cloud,
}
impl Account<'_> {
    pub(super) fn key(self) -> String {
        match self {
            Self::Local(crew, a) => format!("{}:{}", if crew { "crew" } else { "private" }, a.key),
            Self::Cloud => "openrouter".into(),
        }
    }
    pub(super) fn provider(self) -> String {
        match self {
            Self::Local(_, a) => a.harness.clone(),
            Self::Cloud => "openrouter".into(),
        }
    }
    pub(super) fn label(self) -> String {
        match self {
            Self::Local(_, a) => a.label.clone(),
            Self::Cloud => "OpenRouter".into(),
        }
    }
    pub(super) fn owner(self) -> &'static str {
        match self {
            Self::Local(true, _) => "Crew",
            Self::Local(false, _) => "Trogdor",
            Self::Cloud => "Shared API credential",
        }
    }
}
pub(super) fn dollars(n: Option<f64>) -> String {
    n.map_or("Not reported".into(), |n| format!("${n:.4}"))
}
fn key_budget(o: &openrouter::Overview) -> String {
    if o.remaining.is_some() {
        dollars(o.remaining)
    } else if o.key_has_no_cap() {
        "No key cap".into()
    } else {
        "Not reported".into()
    }
}
pub(super) fn model_count(o: &openrouter::Overview) -> String {
    if o.catalog_at == 0 {
        "Models unavailable".into()
    } else {
        format!(
            "{} {}",
            o.models.len(),
            match o.catalog_scope {
                openrouter::CatalogScope::Key => "available models",
                openrouter::CatalogScope::Public => "public models",
                openrouter::CatalogScope::Unknown => "unconfirmed models",
            }
        )
    }
}
pub(super) fn stat<'a>(label: &str, value: String, c: Colors) -> Element<'a, Message> {
    appearance::sub_card(
        column![
            appearance::kicker(label, c),
            text(value).size(20).font(appearance::font_mono_bold()),
        ]
        .spacing(3)
        .width(Fill),
        c,
    )
    .width(Length::FillPortion(1))
    .into()
}
pub(super) fn usd_bars<'a>(values: &[f64], height: f32, c: Colors) -> Element<'a, Message> {
    let peak = values
        .iter()
        .copied()
        .map(trogdor::analytics::finite_non_neg)
        .fold(0.001_f64, f64::max);
    let mut chart = row![].spacing(8).height(height);
    for (i, raw) in values.iter().copied().enumerate() {
        let value = trogdor::analytics::finite_non_neg(raw);
        let h = ((value / peak).clamp(0.0, 1.0) * f64::from(height)).max(1.0) as f32;
        let bar = container(Space::new().height(h))
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(if value > 0. { c.accent } else { c.line }.into()),
                ..Default::default()
            });
        chart = chart.push(appearance::tip(
            column![Space::new().height(Fill), bar]
                .height(height)
                .width(Length::FillPortion(1)),
            format!("Interval {} · ${value:.4} recorded", i + 1),
            tooltip::Position::Top,
            c,
        ));
    }
    chart.into()
}
/// Unified UI classification of an account's provider quota observation.
/// `Standby` and `Stale` never authorize automatic routing (`INV-STANDBY-01`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum QuotaDisplayState {
    Fresh(f64),
    Standby(f64),
    Stale(f64),
    Unconfirmed,
}

/// True when a quota window is scoped to a single model tier (e.g. `"Weekly · Fable"`,
/// `"Weekly · Opus"`, `"Weekly · Sonnet"`, `"5-hour · Fable"`) rather than an account-wide allowance
/// (`"5-hour · All models"`, `"Weekly · All models"`, `"Weekly · OAuth apps"`).
pub(super) fn is_model_scoped_window(label: &str) -> bool {
    let mut parts = label.splitn(2, '·');
    let Some(head) = parts.next().map(str::trim) else {
        return false;
    };
    let Some(scope) = parts.next().map(str::trim) else {
        return false;
    };
    if !(head.eq_ignore_ascii_case("weekly") || head.eq_ignore_ascii_case("5-hour"))
        || scope.is_empty()
    {
        return false;
    }
    !scope.eq_ignore_ascii_case("all models") && !scope.eq_ignore_ascii_case("oauth apps")
}

/// True when a quota window belongs to Antigravity's primary Gemini model group
/// (e.g. `"Gemini Models · Weekly Limit"`, `"Gemini Models · Five Hour Limit"`).
pub(super) fn is_antigravity_gemini_window(label: &str) -> bool {
    label
        .split_once('·')
        .is_some_and(|(group, _)| group.trim().eq_ignore_ascii_case("gemini models"))
}

/// Non-local provider quota windows used for headline capacity, classification, and blocking resets.
/// Prefers Antigravity's `"Gemini Models · ..."` windows when present so untouched third-party
/// `"Claude and GPT models · ..."` buckets never masquerade as active Gemini capacity (e.g. when
/// `gemini-5h` is disabled on a near-depleted weekly pool). Otherwise prefers general account-wide
/// windows (`All models`, `5-hour`, `Weekly`) so a saturated model-scoped cap (e.g. `Weekly · Fable = 100%`)
/// never masks available `All models` capacity. Falls back to all non-local windows only when neither exists.
pub(super) fn primary_quota_limits_from_slice(
    limits: &[trogdor::usage::Limit],
) -> Vec<&trogdor::usage::Limit> {
    let non_local: Vec<&trogdor::usage::Limit> =
        limits.iter().filter(|l| !l.local_budget).collect();
    let gemini: Vec<&trogdor::usage::Limit> = non_local
        .iter()
        .copied()
        .filter(|l| is_antigravity_gemini_window(&l.label))
        .collect();
    if !gemini.is_empty() {
        return gemini;
    }
    let general: Vec<&trogdor::usage::Limit> = non_local
        .iter()
        .copied()
        .filter(|l| !is_model_scoped_window(&l.label))
        .collect();
    if general.is_empty() {
        non_local
    } else {
        general
    }
}

pub(super) fn primary_quota_limits(a: &crew::Account) -> Vec<&trogdor::usage::Limit> {
    primary_quota_limits_from_slice(&a.limits)
}

fn has_elapsed_primary_reset(a: &crew::Account, now: i64) -> bool {
    primary_quota_limits(a)
        .iter()
        .any(|l| !l.unconfirmed && l.reset_at.is_some_and(|r| r > 0 && r <= now))
}

/// Concise suffix when a model-scoped weekly window (e.g. `Weekly · Fable`) is >= 90% used
/// while general `All models` capacity still has remaining headroom.
fn model_scoped_warning_suffix(a: &crew::Account) -> Option<String> {
    let non_local: Vec<&trogdor::usage::Limit> =
        a.limits.iter().filter(|l| !l.local_budget).collect();
    let has_general = non_local.iter().any(|l| !is_model_scoped_window(&l.label));
    if !has_general {
        return None;
    }
    let tightest = non_local
        .iter()
        .copied()
        .filter(|l| {
            is_model_scoped_window(&l.label)
                && l.used_pct.is_finite()
                && (0.0..=100.0).contains(&l.used_pct)
                && l.used_pct >= 90.0
        })
        .max_by(|a, b| a.used_pct.total_cmp(&b.used_pct))?;
    let model = tightest
        .label
        .split_once('·')
        .map(|(_, s)| s.trim())
        .filter(|s| !s.is_empty())?;
    let rem = (100.0 - tightest.used_pct).clamp(0.0, 100.0);
    Some(format!(" · {} {:.0}%", compact(model, 14), rem))
}

pub(super) fn classify_quota(a: &crew::Account, now: i64) -> QuotaDisplayState {
    let limits = primary_quota_limits(a);
    let Some(peak) = peak_used_pct(&limits) else {
        return QuotaDisplayState::Unconfirmed;
    };
    let primary_elapsed = limits
        .iter()
        .any(|l| l.reset_at.is_some_and(|r| r > 0 && r <= now));
    if limits.iter().all(|l| l.fresh(now)) {
        QuotaDisplayState::Fresh(peak)
    } else if a.quota_status == "standby_daily"
        && limits.iter().all(|l| !l.unconfirmed)
        && !primary_elapsed
    {
        QuotaDisplayState::Standby(peak)
    } else {
        QuotaDisplayState::Stale(peak)
    }
}

pub(super) fn tile_badge_label(state: QuotaDisplayState, is_active_role: bool) -> &'static str {
    match state {
        QuotaDisplayState::Fresh(p) if p >= 100.0 => "Exhausted",
        QuotaDisplayState::Fresh(p) if p >= 70.0 => "Low quota",
        QuotaDisplayState::Fresh(_) => {
            if is_active_role {
                "Active"
            } else {
                "Standby"
            }
        }
        QuotaDisplayState::Standby(_) => "Standby",
        QuotaDisplayState::Stale(_) => "Last known",
        QuotaDisplayState::Unconfirmed => "Unavailable",
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PrivateUnconfirmedTile {
    badge_label: &'static str,
    badge_color: Color,
    headline: &'static str,
    gauge_label: &'static str,
    tooltip: &'static str,
}

const ANTIGRAVITY_REFRESH_PENDING_GUIDANCE: &str = "Signed in — Antigravity's 60m session token expired (refresh token saved). Click Launch CLI once to refresh, or enable Background session keep-alive in Settings → Refresh.";

fn private_unconfirmed_tile(
    authenticated: bool,
    waiting: bool,
    is_403: bool,
    is_refresh_pending: bool,
    quota_polling: bool,
    c: Colors,
) -> PrivateUnconfirmedTile {
    if !authenticated && !is_refresh_pending && waiting {
        PrivateUnconfirmedTile {
            badge_label: "Waiting",
            badge_color: c.warning,
            headline: "Waiting for sign-in…",
            gauge_label: "Complete sign-in in terminal",
            tooltip: "Waiting for terminal sign-in. Trogdor checks automatically every few seconds.",
        }
    } else if !authenticated && !is_refresh_pending {
        PrivateUnconfirmedTile {
            badge_label: "Sign-in needed",
            badge_color: c.warning,
            headline: "Sign-in required",
            gauge_label: "Open account to sign in",
            tooltip: "Isolated Trogdor profile needs sign-in before Trogdor can check provider quota or route work.",
        }
    } else if is_refresh_pending {
        PrivateUnconfirmedTile {
            badge_label: "Signed in",
            badge_color: c.accent,
            headline: "Signed in · refresh session",
            gauge_label: "Launch CLI once to refresh",
            tooltip: ANTIGRAVITY_REFRESH_PENDING_GUIDANCE,
        }
    } else if is_403 {
        PrivateUnconfirmedTile {
            badge_label: "Signed in",
            badge_color: c.accent,
            headline: "Signed in · quota HTTP 403",
            gauge_label: "Launch CLI once to finish setup",
            tooltip: "Signed in, but provider returned HTTP 403 for quota. Click Launch CLI once to complete first-run setup/terms, then Check quota now.",
        }
    } else if quota_polling {
        PrivateUnconfirmedTile {
            badge_label: "Signed in",
            badge_color: c.accent,
            headline: "Signed in · checking quota…",
            gauge_label: "Reading provider allowance…",
            tooltip: "Signed in — checking provider quota now.",
        }
    } else {
        PrivateUnconfirmedTile {
            badge_label: "Signed in",
            badge_color: c.accent,
            headline: "Signed in · quota unavailable",
            gauge_label: "Open limits to check quota",
            tooltip: "Signed in, but provider quota is currently unavailable. Open limits to check quota.",
        }
    }
}

fn private_limits_guidance(
    authenticated: bool,
    waiting: bool,
    is_403: bool,
    is_refresh_pending: bool,
    quota_polling: bool,
    c: Colors,
) -> (&'static str, Color) {
    if authenticated || is_refresh_pending {
        if is_refresh_pending {
            (ANTIGRAVITY_REFRESH_PENDING_GUIDANCE, c.warning)
        } else if is_403 {
            (
                "Signed in — provider returned HTTP 403 for quota. Click Launch CLI once to complete first-run setup/terms, then Check quota now.",
                c.warning,
            )
        } else if quota_polling {
            ("Signed in — checking provider quota…", c.accent)
        } else {
            (
                "Signed in — provider quota is currently unavailable. Click Check quota now or inspect Profile sign-in & controls.",
                c.muted,
            )
        }
    } else if waiting {
        (
            "Waiting for terminal sign-in… Trogdor checks automatically every few seconds.",
            c.accent,
        )
    } else {
        (
            "Sign-in needed — launch isolated sign-in before routing.",
            c.muted,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LimitsRecoveryPlan {
    show_plan_row_check_quota: bool,
    show_actions_check_quota: bool,
    show_launch_cli_action: bool,
    suppress_state_note: bool,
}

fn limits_recovery_plan(
    owner: bool,
    unconfirmed_limits: bool,
    is_private_authenticated: bool,
    is_403: bool,
    is_refresh_pending: bool,
    quota_polling: bool,
    quota_status: &str,
) -> LimitsRecoveryPlan {
    let needs_reauth = trogdor::quota::needs_reauth(quota_status);
    let crew_cli_recovery =
        owner && unconfirmed_limits && (is_refresh_pending || is_403 || needs_reauth);
    let private_auth = !owner && (is_private_authenticated || is_refresh_pending);
    let private_actions_check =
        private_auth && unconfirmed_limits && (is_403 || is_refresh_pending || !quota_polling);
    let show_actions_check_quota = private_actions_check || crew_cli_recovery;
    let show_launch_cli_action =
        crew_cli_recovery || (private_auth && unconfirmed_limits && (is_403 || is_refresh_pending));
    let suppress_state_note = crew_cli_recovery
        || (private_auth
            && (is_403
                || is_refresh_pending
                || matches!(quota_status, "auth_required" | "unavailable")));
    LimitsRecoveryPlan {
        show_plan_row_check_quota: !show_actions_check_quota,
        show_actions_check_quota,
        show_launch_cli_action,
        suppress_state_note,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PrivateAuthCardState {
    pill_label: &'static str,
    pill_color: Color,
    subtitle: &'static str,
}

fn private_auth_card_state(
    has_private_acct: bool,
    authenticated: bool,
    waiting: bool,
    is_403: bool,
    is_refresh_pending: bool,
    c: Colors,
) -> PrivateAuthCardState {
    if is_refresh_pending {
        PrivateAuthCardState {
            pill_label: "Signed in",
            pill_color: c.positive,
            subtitle: ANTIGRAVITY_REFRESH_PENDING_GUIDANCE,
        }
    } else if authenticated && is_403 {
        PrivateAuthCardState {
            pill_label: "Signed in",
            pill_color: c.positive,
            subtitle: "Sign-in is verified, but the provider returned HTTP 403 for quota. Click Launch CLI once to complete first-run onboarding/terms or confirm plan eligibility, then Check quota now.",
        }
    } else if authenticated {
        PrivateAuthCardState {
            pill_label: "Signed in",
            pill_color: c.positive,
            subtitle: "Isolated Trogdor profile credentials are verified. Re-auth anytime without changing Crew or native CLI logins.",
        }
    } else if waiting {
        PrivateAuthCardState {
            pill_label: "Waiting for sign-in…",
            pill_color: c.accent,
            subtitle: "Waiting for terminal sign-in… Trogdor checks automatically every few seconds (or click Verify sign-in).",
        }
    } else if has_private_acct {
        PrivateAuthCardState {
            pill_label: "Sign-in needed",
            pill_color: c.warning,
            subtitle: "Launch an isolated terminal to sign in to this Trogdor profile, then click Verify sign-in.",
        }
    } else {
        PrivateAuthCardState {
            pill_label: "Sign-in needed",
            pill_color: c.muted,
            subtitle: "Private Trogdor profile. Launch sign-in or click Verify sign-in to check stored credentials.",
        }
    }
}

pub(super) fn earliest_reset_at(limits: &[&trogdor::usage::Limit], now: i64) -> Option<i64> {
    limits
        .iter()
        .filter_map(|l| l.reset_at.filter(|&r| r > 0 && r > now))
        .min()
}

pub(super) fn compact_dual_reset(
    limits: &[&trogdor::usage::Limit],
    now: i64,
    harness: &str,
) -> Option<String> {
    let five_h = limits
        .iter()
        .filter(|l| hourly(&l.label))
        .filter_map(|l| {
            l.reset_at
                .map(|at| (at, trogdor::quota::reset_is_estimate(harness, l)))
        })
        .filter(|(at, _)| *at > 0 && *at > now)
        .min_by_key(|(at, _)| *at)?;
    let weekly = limits
        .iter()
        .filter(|l| !hourly(&l.label) && l.label.to_lowercase().contains("weekly"))
        .filter_map(|l| {
            l.reset_at
                .map(|at| (at, trogdor::quota::reset_is_estimate(harness, l)))
        })
        .filter(|(at, _)| *at > 0 && *at > now)
        .min_by_key(|(at, _)| *at)?;
    Some(format!(
        "5h {}{} · Wk {}{}",
        if five_h.1 { "≈" } else { "" },
        monitoring::compact_duration(five_h.0.saturating_sub(now)),
        if weekly.1 { "≈" } else { "" },
        monitoring::compact_duration(weekly.0.saturating_sub(now))
    ))
}

/// Reset timing is independent of local activity and observation freshness.
/// When several windows are exhausted, the last blocking reset matters; an earlier
/// non-exhausted window must never imply that the account will be usable sooner.
pub(super) fn quota_reset_summary(a: &crew::Account, now: i64) -> String {
    let limits = primary_quota_limits(a);
    let is_fresh = !limits.is_empty() && limits.iter().all(|l| l.fresh(now));
    if !is_fresh {
        if trogdor::quota::needs_keychain_access(&a.quota_status) {
            return "Keychain access needed · open Limits".into();
        }
        if trogdor::quota::is_antigravity_refresh_pending(&a.quota_status) {
            return "Session expired · click Launch CLI".into();
        }
        if trogdor::quota::is_quota_forbidden(&a.quota_status) {
            return "Quota HTTP 403 · click Launch CLI".into();
        }
    }
    if limits.is_empty() {
        return "Open limits for quota details".into();
    }
    let exhausted: Vec<_> = limits.iter().filter(|l| l.used_pct == 100.0).collect();
    if !exhausted.is_empty() {
        let resets: Option<Vec<_>> = exhausted
            .iter()
            .map(|l| l.reset_at.filter(|r| *r > 0))
            .collect();
        return reset(resets.and_then(|r| r.into_iter().max()), now);
    }
    // Do not conceal an elapsed primary window behind another window's future reset.
    if limits
        .iter()
        .any(|l| l.reset_at.is_some_and(|r| r > 0 && r <= now))
    {
        return "Reset due · awaiting refresh".into();
    }
    compact_dual_reset(&limits, now, &a.harness).unwrap_or_else(|| {
        let at = earliest_reset_at(&limits, now);
        let summary = reset(at, now);
        if at.is_some()
            && limits.iter().any(|l| {
                l.reset_at.filter(|&r| r > 0) == at
                    && trogdor::quota::reset_is_estimate(&a.harness, l)
            })
        {
            format!("{summary} · estimate")
        } else {
            summary
        }
    })
}

pub(super) fn effective_reset_credits(
    rc: &trogdor::quota::ResetCredits,
    now: i64,
) -> (u32, Vec<&trogdor::quota::ResetCreditItem>) {
    let all_avail: Vec<_> = rc
        .items
        .iter()
        .filter(|it| it.status == "available")
        .collect();
    let unexpired: Vec<_> = all_avail
        .iter()
        .copied()
        .filter(|it| it.expires_at_ms.is_none_or(|t| t > now))
        .collect();
    let count = if !all_avail.is_empty() && unexpired.is_empty() {
        0
    } else if !unexpired.is_empty() && rc.available_count > 0 {
        let expired_units: u32 = all_avail
            .iter()
            .filter(|it| it.expires_at_ms.is_some_and(|t| t <= now))
            .fold(0u32, |acc, it| {
                acc.saturating_add(it.remaining_count.unwrap_or(1))
            });
        rc.available_count.saturating_sub(expired_units)
    } else {
        rc.available_count
    };
    (count, unexpired)
}

/// Unified read-only summary of provider reset availability for an account card and Limits view.
/// Distinguishes per-account API reset credits from provider-wide banked reset tracker grants,
/// and never fabricates per-account counts when a provider lacks a reset-credit API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AccountResetAvailability {
    pub tile_label: String,
    pub detail_pill: String,
    pub positive: bool,
    pub tooltip: String,
    pub per_account: bool,
    pub count: u32,
    pub active_banked_events: Vec<trogdor::resets::GlobalResetEvent>,
}

pub(super) fn account_reset_availability(
    a: &crew::Account,
    tracker: Option<&trogdor::resets::ResetTrackerCache>,
    is_fresh_quota: bool,
    is_standby_quota: bool,
    now: i64,
) -> AccountResetAvailability {
    if let Some(rc) = &a.reset_credits {
        let (n, unexpired) = effective_reset_credits(rc, now);
        let tile_label = format!("{n} {}", if n == 1 { "reset" } else { "resets" });
        let detail_pill = if is_fresh_quota {
            format!("{n} available")
        } else if is_standby_quota {
            format!("{n} standby")
        } else {
            format!("{n} last known")
        };
        let mut tip = format!(
            "{n} banked quota {} left ({})",
            if n == 1 { "reset" } else { "resets" },
            if is_fresh_quota {
                "per-account API · read-only"
            } else {
                "last known · read-only"
            }
        );
        if let Some(first) = unexpired.first() {
            tip.push_str(" · ");
            tip.push_str(&compact(&first.title, 48));
            if let Some(n_item) = first.remaining_count.filter(|&c| c > 1) {
                tip.push_str(&format!(" (×{n_item})"));
            }
            if let Some(exp) = first.expires_at_ms.filter(|&t| t > now) {
                tip.push_str(&format!(
                    " · expires in {}",
                    monitoring::compact_duration(exp.saturating_sub(now))
                ));
            }
        }
        return AccountResetAvailability {
            tile_label,
            detail_pill,
            positive: n > 0 && is_fresh_quota,
            tooltip: tip,
            per_account: true,
            count: n,
            active_banked_events: Vec::new(),
        };
    }

    let provider_label = provider_name(&a.harness);
    let active_banked_events: Vec<trogdor::resets::GlobalResetEvent> = tracker
        .and_then(|cache| {
            trogdor::resets::ResetProvider::parse(&a.harness)
                .map(|rp| (rp, cache.provider_events(rp)))
        })
        .map(|(_, evs)| {
            evs.iter()
                .filter(|ev| {
                    ev.kind == trogdor::resets::ResetKind::Banked
                        && ev.usable_until_ms.is_some_and(|until| until > now)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    if !active_banked_events.is_empty() {
        let count = active_banked_events.len() as u32;
        let soonest_exp = active_banked_events
            .iter()
            .filter_map(|ev| ev.usable_until_ms.filter(|&t| t > now))
            .min();
        let src = active_banked_events[0].source_label.as_str();
        let mut tip = format!(
            "{count} active {provider_label} banked reset {} reported by {src} (provider-wide window · verify eligibility on your account)",
            if count == 1 { "window" } else { "windows" }
        );
        if let Some(exp) = soonest_exp {
            tip.push_str(&format!(
                " · expires in {}",
                monitoring::compact_duration(exp.saturating_sub(now))
            ));
        }
        return AccountResetAvailability {
            tile_label: format!("{count} {}", if count == 1 { "reset" } else { "resets" }),
            detail_pill: format!("{count} provider banked"),
            positive: true,
            tooltip: tip,
            per_account: false,
            count,
            active_banked_events,
        };
    }

    if a.harness == "codex" {
        let checked = is_fresh_quota || is_standby_quota;
        return AccountResetAvailability {
            tile_label: if checked {
                "0 resets".into()
            } else {
                "— resets".into()
            },
            detail_pill: if checked {
                "0 available".into()
            } else {
                "Not checked".into()
            },
            positive: false,
            tooltip: if checked {
                "0 unused Codex reset credits reported for this account (per-account API · read-only).".into()
            } else {
                "Codex reset credits have not been checked yet. Refresh quota to read per-account reset credits.".into()
            },
            per_account: true,
            count: 0,
            active_banked_events: Vec::new(),
        };
    }

    if a.harness == "claude" {
        let checked = is_fresh_quota || is_standby_quota;
        let via_native = a.vendor_source == trogdor::quota::SOURCE_NATIVE_CLAUDE;
        let (detail_pill, tooltip) = if via_native {
            (
                "Needs API access".to_string(),
                "Per-account Claude resets could not be read via native CLI fallback. Click Check quota now to grant Keychain access (or sign in with a profile .credentials.json) to read exact Claude reset grants.".to_string(),
            )
        } else if checked {
            (
                "Not returned".to_string(),
                "Claude did not return per-account reset grants on the last quota check. Click Check quota now to re-check via /api/oauth/usage.".to_string(),
            )
        } else {
            (
                "Not checked".to_string(),
                "Claude reset credits have not been checked yet. Refresh quota to read per-account Claude reset grants.".to_string(),
            )
        };
        return AccountResetAvailability {
            tile_label: "— resets".into(),
            detail_pill,
            positive: false,
            tooltip,
            per_account: true,
            count: 0,
            active_banked_events: Vec::new(),
        };
    }

    if a.harness == "antigravity" {
        let checked = is_fresh_quota || is_standby_quota;
        return AccountResetAvailability {
            tile_label: if checked {
                "0 resets".into()
            } else {
                "— resets".into()
            },
            detail_pill: if checked {
                "0 available".into()
            } else {
                "Not checked".into()
            },
            positive: false,
            tooltip: if checked {
                "0 banked Antigravity resets reported for this account (per-account API · read-only).".into()
            } else {
                "Antigravity banked resets have not been checked yet. Refresh quota to read per-account banked resets.".into()
            },
            per_account: true,
            count: 0,
            active_banked_events: Vec::new(),
        };
    }

    let tracker_note = trogdor::resets::ResetProvider::parse(&a.harness)
        .map(|rp| {
            format!(
                "0 resets reported. {provider_label} does not expose a per-account reset-credit API; active provider-wide banked reset windows from {} appear here automatically.",
                rp.tracker_label()
            )
        })
        .unwrap_or_else(|| {
            format!(
                "0 resets reported. {provider_label} does not expose a per-account reset-credit API."
            )
        });
    AccountResetAvailability {
        tile_label: "0 resets".into(),
        detail_pill: "0 reported".into(),
        positive: false,
        tooltip: tracker_note,
        per_account: false,
        count: 0,
        active_banked_events: Vec::new(),
    }
}

/// Concise single-line quota headline for account cards showing both 5-hour and Weekly
/// remaining capacity when reported, and explicitly noting when Claude/Codex returned
/// weekly-only (no 5-hour window). Keeps `quota_summary` contract unchanged.
pub(super) fn tile_quota_headline(a: &crew::Account, now: i64) -> String {
    let state = classify_quota(a, now);
    let (peak, last_known) = match state {
        QuotaDisplayState::Fresh(p) => (p, false),
        QuotaDisplayState::Standby(p) | QuotaDisplayState::Stale(p) => (p, true),
        QuotaDisplayState::Unconfirmed => {
            if trogdor::quota::is_antigravity_refresh_pending(&a.quota_status) {
                return "Signed in · refresh session".into();
            }
            return "Provider quota unavailable".into();
        }
    };
    let primary = primary_quota_limits(a);
    let five_h_used = primary
        .iter()
        .filter(|l| {
            hourly(&l.label) && l.used_pct.is_finite() && (0.0..=100.0).contains(&l.used_pct)
        })
        .map(|l| l.used_pct)
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |m| m.max(v))));
    let weekly_used = primary
        .iter()
        .filter(|l| {
            !hourly(&l.label)
                && l.label.to_lowercase().contains("weekly")
                && l.used_pct.is_finite()
                && (0.0..=100.0).contains(&l.used_pct)
        })
        .map(|l| l.used_pct)
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |m| m.max(v))));
    let scoped_warn = if peak < 100.0 {
        model_scoped_warning_suffix(a)
    } else {
        None
    };

    match (five_h_used, weekly_used) {
        (Some(f5_used), Some(wk_used)) => {
            let f5 = (100.0 - f5_used).clamp(0.0, 100.0);
            let wk = (100.0 - wk_used).clamp(0.0, 100.0);
            if last_known {
                format!("5h {f5:.0}% · Wk {wk:.0}% · last known")
            } else if let Some(suffix) = scoped_warn {
                format!("5h {f5:.0}% · Wk {wk:.0}%{suffix}")
            } else {
                format!("5h {f5:.1}% · Wk {wk:.1}% left")
            }
        }
        (None, Some(wk_used)) if matches!(a.harness.as_str(), "claude" | "codex") => {
            let wk = (100.0 - wk_used).clamp(0.0, 100.0);
            if last_known {
                format!("Wk {wk:.1}% · 5h — · last known")
            } else if let Some(suffix) = scoped_warn {
                format!("Wk {wk:.1}%{suffix} · 5h —")
            } else {
                format!("Wk {wk:.1}% left · 5h —")
            }
        }
        (None, Some(wk_used)) if a.harness == "antigravity" => {
            let wk = (100.0 - wk_used).clamp(0.0, 100.0);
            if last_known {
                format!("Wk {wk:.1}% · 5h — · last known")
            } else if wk_used >= 95.0 {
                format!("Wk {wk:.1}% left · 5h disabled")
            } else {
                format!("Wk {wk:.1}% left · 5h —")
            }
        }
        (Some(f5_used), None) => {
            let f5 = (100.0 - f5_used).clamp(0.0, 100.0);
            if last_known {
                format!("5h {f5:.1}% · last known")
            } else if let Some(suffix) = scoped_warn {
                format!("5h {f5:.1}%{suffix}")
            } else {
                format!("5h {f5:.1}% left")
            }
        }
        _ => quota_summary(a, now),
    }
}

fn sanitize_pct(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && (0.0..=100.0).contains(x))
        .map(|x| if x == 0.0 { 0.0 } else { x })
}

fn sanitize_nonneg(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x >= 0.0)
        .map(|x| if x == 0.0 { 0.0 } else { x })
}

fn newest_observed_at(limits: &[&trogdor::usage::Limit]) -> i64 {
    limits.iter().map(|l| l.observed_at).max().unwrap_or(0)
}

/// Peak valid utilization percentage across quota windows.
/// Returns `None` if no limits exist or if any window reports a non-finite or out-of-range value
/// so corrupted telemetry can never masquerade as safe capacity.
pub(super) fn peak_used_pct(limits: &[&trogdor::usage::Limit]) -> Option<f64> {
    if limits.is_empty() {
        return None;
    }
    let mut peak = 0.0_f64;
    for limit in limits {
        if !limit.used_pct.is_finite() || !(0.0..=100.0).contains(&limit.used_pct) {
            return None;
        }
        if limit.used_pct > peak {
            peak = limit.used_pct;
        }
    }
    Some(peak)
}
/// A capacity share is not a time series. Missing values never become a zero-use graph.
pub(super) fn capacity_percent(used: Option<f64>, total: Option<f64>) -> Option<f64> {
    let (used, total) = (used?, total?);
    (used.is_finite() && total.is_finite() && used >= 0. && total > 0.)
        .then(|| (used / total * 100.).clamp(0., 100.))
}
pub(super) fn capacity_bar<'a>(
    used: Option<f64>,
    fresh: bool,
    height: f32,
    c: Colors,
) -> Element<'a, Message> {
    let h = height.clamp(5.0, 10.0);
    let r = (h * 0.5).min(4.0);
    match used.filter(|n| n.is_finite() && (0.0..=100.).contains(n)) {
        Some(value) => {
            let fill = if fresh {
                appearance::semantic_quota_color(value as f32, c.accent, c)
            } else {
                c.muted
            };
            progress_bar(0.0..=100., value as f32)
                .girth(h)
                .style(move |_| progress_bar::Style {
                    background: c.well.into(),
                    bar: fill.into(),
                    border: iced::Border {
                        radius: r.into(),
                        ..Default::default()
                    },
                })
                .into()
        }
        None => {
            // Dashed neutral track when quota is unavailable/uncapped — zero text clipping!
            let mut dashes = row![].spacing(4).width(Fill).height(h);
            for _ in 0..8 {
                dashes = dashes.push(
                    container(Space::new().width(Fill).height(2))
                        .width(Fill)
                        .style(move |_| container::Style {
                            background: Some(c.border_subtle.into()),
                            border: iced::Border {
                                radius: 1.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                );
            }
            container(dashes)
                .width(Fill)
                .height(h)
                .align_y(Alignment::Center)
                .into()
        }
    }
}
fn capacity_card<'a>(
    title: &str,
    used: Option<f64>,
    value: String,
    legend: String,
    footer: String,
    fresh: bool,
    c: Colors,
) -> Element<'a, Message> {
    capacity_card_with_badge(title, used, value, None, legend, footer, fresh, c)
}

#[allow(clippy::too_many_arguments)]
fn capacity_card_with_badge<'a>(
    title: &str,
    used: Option<f64>,
    value: String,
    badge: Option<&'static str>,
    legend: String,
    footer: String,
    fresh: bool,
    c: Colors,
) -> Element<'a, Message> {
    let used = used.filter(|v| v.is_finite() && (0.0..=100.0).contains(v));
    let badge_text = badge.unwrap_or(if used.is_none() && fresh {
        "No percentage"
    } else if used.is_none() {
        "Unavailable"
    } else if fresh {
        "Current"
    } else {
        "Last known"
    });
    container(
        column![
            text(compact(title, 44)).size(14),
            row![
                text(value).size(24).width(Fill),
                text(badge_text).size(11).color(c.muted)
            ]
            .align_y(Alignment::Center)
            .spacing(8),
            capacity_bar(used, fresh, 22., c),
            text(legend).size(12).color(c.muted),
            text(footer).size(11).color(c.muted)
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Fill)
    .style(move |_| container::Style {
        background: Some(c.raised.into()),
        border: iced::Border {
            color: c.line,
            width: 1.,
            radius: 8.into(),
        },
        ..Default::default()
    })
    .into()
}
pub(super) fn quota_windows(a: &crew::Account) -> Vec<(&str, Option<&trogdor::usage::Limit>)> {
    let mut windows: Vec<(&str, Option<&trogdor::usage::Limit>)> = vec![];
    if matches!(a.harness.as_str(), "claude" | "codex") {
        if !a.limits.iter().any(|l| !l.local_budget && hourly(&l.label)) {
            windows.push(("5-hour window", None));
        }
        if !a
            .limits
            .iter()
            .any(|l| !l.local_budget && l.label.to_lowercase().contains("weekly"))
        {
            windows.push(("Weekly window", None));
        }
    }
    windows.extend(a.limits.iter().map(|l| (l.label.as_str(), Some(l))));
    if windows.is_empty() {
        windows.push(("Provider allowance", None));
    }
    windows
}
pub(super) fn format_quota_card_footer(
    harness: &str,
    l: &trogdor::usage::Limit,
    next_due: Option<&str>,
    standby: bool,
    now: i64,
) -> String {
    let valid_reset = l.reset_at.filter(|&r| r > 0);
    let mut foot = format!(
        "{} · {}",
        if valid_reset.is_some() && trogdor::quota::reset_is_estimate(harness, l) {
            format!("{} · estimate", reset(valid_reset, now))
        } else {
            reset(valid_reset, now)
        },
        if l.observed_at > 0 {
            format!("observed {}", age(l.observed_at, now))
        } else {
            "Observation time not supplied".into()
        }
    );
    if let Some(at) = valid_reset.and_then(chrono::DateTime::from_timestamp_millis) {
        foot.push_str(&format!(
            " · {}",
            at.with_timezone(&chrono::Local)
                .format("%b %-d, %-I:%M %p %Z")
        ));
    }
    if standby && let Some(next) = next_due {
        foot.push_str(" · ");
        foot.push_str(next);
    }
    foot
}

fn quota_cards<'a>(
    a: &crew::Account,
    standby_quota_secs: u64,
    mut extra_cards: Vec<Element<'a, Message>>,
    c: Colors,
) -> Element<'a, Message> {
    let now = now_ms();
    let windows = quota_windows(a);
    let next_due = if a.quota_status == "standby_daily" {
        monitoring::next_check(a.quota_checked_at, standby_quota_secs, now)
    } else {
        None
    };
    let mut cards = column![].spacing(12);
    let mut extra_iter = extra_cards.drain(..);
    for chunk in windows.chunks(2) {
        let mut line = row![].spacing(12);
        for (label, limit) in chunk {
            let (used, value, badge, legend, footer, fresh) = match limit {
                Some(l) => {
                    let fresh = l.fresh(now);
                    let valid_pct = l
                        .used_pct
                        .is_finite()
                        .then_some(l.used_pct)
                        .filter(|v| (0.0..=100.0).contains(v));
                    let standby = !fresh
                        && !l.unconfirmed
                        && a.quota_status == "standby_daily"
                        && l.reset_at.filter(|&r| r > 0).is_none_or(|r| r > now);
                    let foot =
                        format_quota_card_footer(&a.harness, l, next_due.as_deref(), standby, now);
                    (
                        valid_pct,
                        match valid_pct {
                            Some(v) => format!("{:.1}% remaining", 100. - v),
                            None => "Not available".into(),
                        },
                        standby.then_some("Standby"),
                        match valid_pct {
                            Some(v) => format!(
                                "{v:.1}% used{}",
                                if l.local_budget {
                                    " · your local budget"
                                } else if fresh {
                                    " · filled portion"
                                } else if standby {
                                    " · standby check (refresh before routing)"
                                } else {
                                    " · last report, not verified capacity"
                                }
                            ),
                            None => "No valid percentage reported".into(),
                        },
                        foot,
                        fresh,
                    )
                }
                None => (
                    None,
                    if a.quota_status == "fresh" {
                        "Not reported".into()
                    } else {
                        "Not available".into()
                    },
                    None,
                    if a.quota_status == "fresh" {
                        "Weekly-only response from provider".into()
                    } else {
                        "No reported allowance to plot".into()
                    },
                    if a.quota_status == "fresh" {
                        format!(
                            "{} did not return a {} for this account/plan",
                            provider_name(&a.harness),
                            label.to_ascii_lowercase()
                        )
                    } else if trogdor::quota::is_rate_limited(&a.quota_status) {
                        "Provider cooldown · Trogdor will check again automatically".into()
                    } else if trogdor::quota::needs_keychain_access(&a.quota_status) {
                        "Allow Keychain access below to read this account".into()
                    } else if trogdor::quota::is_antigravity_refresh_pending(&a.quota_status) {
                        "Session expired · click Launch CLI below to refresh".into()
                    } else if trogdor::quota::is_quota_forbidden(&a.quota_status) {
                        "Quota HTTP 403 · click Launch CLI below to finish setup".into()
                    } else {
                        "See the quota status below for the next step".into()
                    },
                    false,
                ),
            };
            line = line.push(capacity_card_with_badge(
                label, used, value, badge, legend, footer, fresh, c,
            ));
        }
        if chunk.len() == 1 {
            if let Some(extra) = extra_iter.next() {
                line = line.push(extra);
            } else {
                line = line.push(Space::new().width(Fill));
            }
        }
        cards = cards.push(line);
    }
    for extra in extra_iter {
        cards = cards.push(extra);
    }
    cards.into()
}
impl App {
    pub(super) fn load_quotas(&mut self, force: bool) -> Task<Message> {
        if self.args.demo || (self.args.capture.is_some() && !self.args.capture_live_quotas) {
            return Task::none();
        }
        if force {
            self.quota_refresh_pending = [true; 2];
        }
        if self.quota_polling {
            // Coalesce refreshes instead of discarding a click or an inventory arriving mid-check.
            self.quota_reload_pending = true;
            return Task::none();
        }
        let mut crew_snap = self.crew_inventory.clone();
        let mut private_snap = self.private_inventory.clone();
        if crew_snap.is_none() && private_snap.is_none() {
            return Task::none();
        }
        let Some(home) = self.shim_home() else {
            return Task::none();
        };
        let force_crew = self.quota_refresh_pending[0];
        let force_private = self.quota_refresh_pending[1];
        if crew_snap.is_some() {
            self.quota_refresh_pending[0] = false;
        }
        if private_snap.is_some() {
            self.quota_refresh_pending[1] = false;
        }
        self.quota_reload_pending = false;
        let store_root = self.store.root.clone();
        self.quota_polling = true;
        let settings = self.refresh.clone();
        let standby_quota_secs = self.standby_quota_secs;
        let auto_refresh_sessions =
            self.auto_refresh_sessions && !self.args.demo && self.args.capture.is_none();
        let active_defaults = self.shim_status.as_ref().map(|s| s.defaults.clone());
        let collector = self.quota_collector.clone();
        let persist_store =
            (!self.args.demo && self.args.capture.is_none()).then(|| self.store.clone());
        Task::perform(
            async move {
                let crew_before = crew_snap.as_ref().map(snapshot_quota_state);
                let priv_before = private_snap.as_ref().map(snapshot_quota_state);
                let persisted = {
                    let mut guard = collector.lock().await;
                    let mut dirty = false;
                    if let Some(snap) = crew_snap.as_mut() {
                        dirty |= guard
                            .refresh_with_options(
                                snap,
                                &home,
                                &settings,
                                trogdor::quota::RefreshOptions {
                                    store_root: None,
                                    force: force_crew,
                                    only_key: None,
                                    authorize_keychain: false,
                                    allow_native_fallback: true,
                                    auto_refresh_sessions,
                                    filter: trogdor::quota::RefreshFilter::All,
                                    standby_quota_secs,
                                    active_defaults: active_defaults.as_ref(),
                                },
                            )
                            .await;
                    }
                    if let Some(snap) = private_snap.as_mut() {
                        dirty |= guard
                            .refresh_with_options(
                                snap,
                                &home,
                                &settings,
                                trogdor::quota::RefreshOptions {
                                    store_root: Some(store_root.as_path()),
                                    force: force_private,
                                    only_key: None,
                                    authorize_keychain: false,
                                    allow_native_fallback: true,
                                    auto_refresh_sessions,
                                    filter: trogdor::quota::RefreshFilter::All,
                                    standby_quota_secs,
                                    active_defaults: active_defaults.as_ref(),
                                },
                            )
                            .await;
                    }
                    (dirty && persist_store.is_some()).then(|| guard.export_persisted())
                };
                if let (Some(store), Some(cache)) = (persist_store, persisted) {
                    let _ =
                        tokio::task::spawn_blocking(move || store.save_quota_cache(&cache)).await;
                }
                let crew_out = crew_snap.map(|s| {
                    let scope = compute_refresh_scope(
                        crew_before.as_ref(),
                        &s,
                        None,
                        trogdor::quota::RefreshFilter::All,
                    );
                    (s, scope)
                });
                let priv_out = private_snap.map(|s| {
                    let scope = compute_refresh_scope(
                        priv_before.as_ref(),
                        &s,
                        None,
                        trogdor::quota::RefreshFilter::All,
                    );
                    (s, scope)
                });
                (crew_out, priv_out)
            },
            |(crew_q, priv_q)| Message::PoolQuotasLoaded(Box::new((crew_q, priv_q))),
        )
    }
    pub(super) fn resume_quotas(&mut self) -> Task<Message> {
        if self.quota_reload_pending
            || (self.quota_refresh_pending[0] && self.crew_inventory.is_some())
            || (self.quota_refresh_pending[1] && self.private_inventory.is_some())
        {
            self.load_quotas(false)
        } else {
            Task::none()
        }
    }
    pub(super) fn load_standby_quotas_for_harness(
        &mut self,
        harness: trogdor::harvest::Harness,
    ) -> Task<Message> {
        if self.quota_polling
            || self.args.demo
            || (self.args.capture.is_some() && !self.args.capture_live_quotas)
        {
            return Task::none();
        }
        let mut crew_snap = self.crew_inventory.clone();
        let mut private_snap = self.private_inventory.clone();
        if crew_snap.is_none() && private_snap.is_none() {
            return Task::none();
        }
        let Some(home) = self.shim_home() else {
            return Task::none();
        };
        let store_root = self.store.root.clone();
        self.quota_polling = true;
        let settings = self.refresh.clone();
        let standby_quota_secs = self.standby_quota_secs;
        let auto_refresh_sessions =
            self.auto_refresh_sessions && !self.args.demo && self.args.capture.is_none();
        let active_defaults = self.shim_status.as_ref().map(|s| s.defaults.clone());
        let collector = self.quota_collector.clone();
        let persist_store =
            (!self.args.demo && self.args.capture.is_none()).then(|| self.store.clone());
        let harness_key = harness.as_str();
        Task::perform(
            async move {
                let crew_before = crew_snap.as_ref().map(snapshot_quota_state);
                let priv_before = private_snap.as_ref().map(snapshot_quota_state);
                let persisted = {
                    let mut guard = collector.lock().await;
                    let mut dirty = false;
                    if let Some(snap) = crew_snap.as_mut() {
                        dirty |= guard
                            .refresh_with_options(
                                snap,
                                &home,
                                &settings,
                                trogdor::quota::RefreshOptions {
                                    store_root: None,
                                    force: true,
                                    only_key: None,
                                    authorize_keychain: false,
                                    allow_native_fallback: true,
                                    auto_refresh_sessions,
                                    filter: trogdor::quota::RefreshFilter::ProviderStandby(
                                        harness_key,
                                    ),
                                    standby_quota_secs,
                                    active_defaults: active_defaults.as_ref(),
                                },
                            )
                            .await;
                    }
                    if let Some(snap) = private_snap.as_mut() {
                        dirty |= guard
                            .refresh_with_options(
                                snap,
                                &home,
                                &settings,
                                trogdor::quota::RefreshOptions {
                                    store_root: Some(store_root.as_path()),
                                    force: true,
                                    only_key: None,
                                    authorize_keychain: false,
                                    allow_native_fallback: true,
                                    auto_refresh_sessions,
                                    filter: trogdor::quota::RefreshFilter::ProviderStandby(
                                        harness_key,
                                    ),
                                    standby_quota_secs,
                                    active_defaults: active_defaults.as_ref(),
                                },
                            )
                            .await;
                    }
                    (dirty && persist_store.is_some()).then(|| guard.export_persisted())
                };
                if let (Some(store), Some(cache)) = (persist_store, persisted) {
                    let _ =
                        tokio::task::spawn_blocking(move || store.save_quota_cache(&cache)).await;
                }
                let crew_out = crew_snap.map(|s| {
                    let scope = compute_refresh_scope(
                        crew_before.as_ref(),
                        &s,
                        None,
                        trogdor::quota::RefreshFilter::ProviderStandby(harness_key),
                    );
                    (s, scope)
                });
                let priv_out = private_snap.map(|s| {
                    let scope = compute_refresh_scope(
                        priv_before.as_ref(),
                        &s,
                        None,
                        trogdor::quota::RefreshFilter::ProviderStandby(harness_key),
                    );
                    (s, scope)
                });
                (crew_out, priv_out)
            },
            |(crew_q, priv_q)| Message::PoolQuotasLoaded(Box::new((crew_q, priv_q))),
        )
    }
    pub(super) fn refresh_screen_quotas(&mut self) -> Task<Message> {
        Task::batch([self.load_quotas(true), self.load_openrouter(true)])
    }
    pub(super) fn load_account_quota(&mut self, crew_owner: bool, key: String) -> Task<Message> {
        // Manual checks use the same in-process transport as background polling.
        self.load_quotas_for(
            crew_owner,
            true,
            Some(key),
            trogdor::quota::RefreshFilter::All,
            false,
        )
    }
    pub(super) fn can_authorize_account_keychain(a: &crew::Account) -> bool {
        a.harness.parse::<Provider>().is_ok()
            && (trogdor::quota::needs_keychain_access(&a.quota_status)
                || (cfg!(target_os = "macos")
                    && a.harness == "claude"
                    && a.vendor_source == trogdor::quota::SOURCE_NATIVE_CLAUDE))
    }

    pub(super) fn authorize_account_quota(
        &mut self,
        crew_owner: bool,
        key: String,
    ) -> Task<Message> {
        let snapshot = if crew_owner {
            &self.crew_inventory
        } else {
            &self.private_inventory
        };
        let found = snapshot
            .as_ref()
            .and_then(|s| s.accounts.iter().find(|a| a.key == key));
        let Some(acc) = found else {
            return Task::none();
        };
        if acc.harness.parse::<Provider>().is_err() {
            let name = appearance::provider_name(&acc.harness);
            self.error = None;
            self.notice = Some(format!(
                "{name} quota reads local profile files rather than macOS Keychain; use Check quota now."
            ));
            return Task::none();
        }
        if !Self::can_authorize_account_keychain(acc) {
            return Task::none();
        }
        self.load_quotas_for(
            crew_owner,
            true,
            Some(key),
            trogdor::quota::RefreshFilter::All,
            true,
        )
    }
    fn load_quotas_for(
        &mut self,
        crew_owner: bool,
        force: bool,
        only_key: Option<String>,
        filter: trogdor::quota::RefreshFilter<'static>,
        authorize_keychain: bool,
    ) -> Task<Message> {
        if self.quota_polling
            || self.args.demo
            || (self.args.capture.is_some() && !self.args.capture_live_quotas)
        {
            return Task::none();
        }
        let Some(mut snapshot) = (if crew_owner {
            self.crew_inventory.clone()
        } else {
            self.private_inventory.clone()
        }) else {
            return Task::none();
        };
        let Some(home) = self.shim_home() else {
            return Task::none();
        };
        let store_root = (!crew_owner).then(|| self.store.root.clone());
        self.quota_polling = true;
        self.quota_authorizing = only_key
            .as_ref()
            .filter(|_| authorize_keychain)
            .map(|key| (crew_owner, key.clone()));
        let settings = self.refresh.clone();
        let standby_quota_secs = self.standby_quota_secs;
        let auto_refresh_sessions =
            self.auto_refresh_sessions && !self.args.demo && self.args.capture.is_none();
        let active_defaults = self.shim_status.as_ref().map(|s| s.defaults.clone());
        let collector = self.quota_collector.clone();
        let persist_store =
            (!self.args.demo && self.args.capture.is_none()).then(|| self.store.clone());
        Task::perform(
            async move {
                let before = snapshot_quota_state(&snapshot);
                let (persisted, authorization) = {
                    let mut guard = collector.lock().await;
                    let dirty = guard
                        .refresh_with_options(
                            &mut snapshot,
                            &home,
                            &settings,
                            trogdor::quota::RefreshOptions {
                                store_root: store_root.as_deref(),
                                force,
                                only_key: only_key.as_deref(),
                                authorize_keychain,
                                allow_native_fallback: true,
                                auto_refresh_sessions,
                                filter,
                                standby_quota_secs,
                                active_defaults: active_defaults.as_ref(),
                            },
                        )
                        .await;
                    let authorization =
                        only_key.as_ref().filter(|_| authorize_keychain).map(|key| {
                            snapshot
                                .accounts
                                .iter()
                                .find(|a| a.key == *key)
                                .ok_or_else(|| "Account is no longer available.".to_string())
                                .and_then(|a| guard.account_result(!crew_owner, a))
                        });
                    (
                        (dirty && persist_store.is_some()).then(|| guard.export_persisted()),
                        authorization,
                    )
                };
                if let (Some(store), Some(cache)) = (persist_store, persisted) {
                    let _ =
                        tokio::task::spawn_blocking(move || store.save_quota_cache(&cache)).await;
                }
                let scope =
                    compute_refresh_scope(Some(&before), &snapshot, only_key.as_deref(), filter);
                (crew_owner, Ok(snapshot), authorization, scope)
            },
            |(owner, res, authorization, scope)| {
                Message::QuotasLoaded(owner, res, authorization, scope)
            },
        )
    }
    pub(super) fn apply_quotas_scoped(
        &mut self,
        crew_owner: bool,
        quotas: &crew::Snapshot,
        scope: &QuotaRefreshScope,
    ) {
        if crew_owner {
            if let Some(current) = &mut self.crew_inventory {
                merge_quotas_scoped(current, quotas, scope);
            }
            if self.routing_mode() == RoutingMode::Crew
                && let Some(current) = &mut self.crew_snapshot
            {
                merge_quotas_scoped(current, quotas, scope);
            }
        } else {
            if let Some(current) = &mut self.private_inventory {
                merge_quotas_scoped(current, quotas, scope);
            }
            if self.routing_mode() == RoutingMode::Standalone
                && let Some(current) = &mut self.crew_snapshot
            {
                merge_quotas_scoped(current, quotas, scope);
            }
        }
    }
    pub(super) fn cloud_burn(&self) -> Option<(&'static str, Vec<f64>)> {
        let deltas = self.openrouter.spend_deltas();
        if !deltas.is_empty() {
            return Some(("Key spend · recent intervals (USD)", deltas));
        }
        let activity = self
            .openrouter
            .api_activity
            .as_ref()
            .unwrap_or(&self.openrouter_activity);
        activity.last_activity.map(|_| {
            (
                "Recorded spend · seven days (USD)",
                activity.daily_usd.clone(),
            )
        })
    }
    pub(super) fn select_capture_model(&mut self) {
        if self.args.capture.is_some()
            && let Some(id) = &self.args.capture_openrouter_model
            && let Some(choice) = self
                .openrouter_models
                .options
                .options()
                .iter()
                .find(|m| &m.id == id)
                .cloned()
        {
            let _ = self.update(Message::OpenRouterModelSelected(choice));
        }
    }
    pub(super) fn initial_private_usage(&mut self, force: bool) -> Task<Message> {
        if self.usage_polling {
            return Task::none();
        }
        self.usage_polling = true;
        let observer = self.private_observer.clone();
        let store = self.store.clone();
        let epoch = self.mode_epoch;
        let settings = self.refresh.clone();
        let home = self.shim_home();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut snap = observer
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Account reader stopped."))
                        .and_then(|mut o| {
                            o.standalone_scheduled(&store, now_ms(), &settings, force)
                        })?;
                    precanonicalize_snapshot_blocking(&mut snap, home.as_deref());
                    Ok::<_, anyhow::Error>(snap)
                })
                .await
                .map_err(|_| "Account reader could not finish.".to_string())?
                .map_err(|_| "Private usage could not be read.".to_string())
            },
            move |s| Message::StandaloneUsage(epoch, s),
        )
    }

    pub(super) fn load_openrouter(&mut self, force: bool) -> Task<Message> {
        if (self.args.capture.is_some() && !self.args.capture_live_openrouter)
            || self.args.demo
            || self.openrouter_polling
            || self.openrouter_polled.is_some_and(|t| {
                !force
                    && t.elapsed() < Duration::from_secs(self.refresh.get("openrouter").quota_secs)
            })
        {
            return Task::none();
        }
        let Some(l) = self.crew_candidate.as_ref() else {
            return Task::none();
        };
        self.openrouter_polling = true;
        self.openrouter_polled = Some(Instant::now());
        Task::perform(
            openrouter::refresh_scheduled(
                l.home.clone(),
                self.openrouter.clone(),
                self.refresh.get("openrouter").quota_secs,
            ),
            Message::OpenRouterLoaded,
        )
    }
    pub(super) fn load_inventory(&mut self, force: bool) -> Task<Message> {
        if self.inventory_polling {
            return Task::none();
        }
        self.inventory_polling = true;
        let read_crew = self.routing_mode() == RoutingMode::Standalone;
        let observer = if read_crew {
            self.crew_observer.clone()
        } else {
            self.private_observer.clone()
        };
        let locations = self.crew_candidate.clone();
        let store = self.store.clone();
        let settings = self.refresh.clone();
        let read_activity = force
            || self.activity_polled.is_none_or(|t| {
                t.elapsed() >= Duration::from_secs(settings.get("openrouter").usage_secs)
            });
        if read_activity {
            self.activity_polled = Some(Instant::now());
        }
        let home = self.shim_home();
        Task::perform(
            async move {
                let activity = if let Some(l) = locations.clone().filter(|_| read_activity) {
                    Some(
                        tokio::task::spawn_blocking(move || openrouter::activity(&l, now_ms()))
                            .await
                            .unwrap_or_default(),
                    )
                } else {
                    Default::default()
                };
                let result = if read_crew {
                    if let Some(l) = locations {
                        read_observed(observer, l, settings, force, false).await
                    } else {
                        Ok(Default::default())
                    }
                } else {
                    tokio::task::spawn_blocking(move || {
                        let mut snap = observer
                            .lock()
                            .map_err(|_| "Account reader stopped.".to_string())
                            .and_then(|mut o| {
                                o.standalone_scheduled(&store, now_ms(), &settings, force)
                                    .map_err(|_| "Private usage could not be read.".to_string())
                            })?;
                        precanonicalize_snapshot_blocking(&mut snap, home.as_deref());
                        Ok(snap)
                    })
                    .await
                    .unwrap_or_else(|_| Err("Account reader stopped.".into()))
                };
                (read_crew, result, activity)
            },
            |(crew, s, a)| Message::InventoryLoaded(crew, s, a),
        )
    }

    pub(super) fn all_accounts(&self) -> Vec<Account<'_>> {
        let mut rows = Vec::new();
        for (owner, snapshot) in [
            (true, &self.crew_inventory),
            (false, &self.private_inventory),
        ] {
            if let Some(s) = snapshot {
                rows.extend(s.accounts.iter().map(|a| Account::Local(owner, a)));
            }
        }
        // Keep the cloud account visible through loading, missing-access and partial-data states.
        rows.push(Account::Cloud);
        rows.sort_by_key(|a| {
            (
                if matches!(a, Account::Cloud) { 0 } else { 1 },
                a.provider(),
                a.label().to_lowercase(),
                a.key(),
            )
        });
        rows.retain(|a| !self.removed_accounts.contains(&a.key()));
        rows
    }
    pub(super) fn account_gauge(&self, account: Account<'_>, c: Colors) -> Element<'_, Message> {
        let (percent, fresh) = match account {
            Account::Local(_, a) => {
                let limits = primary_quota_limits(a);
                (
                    peak_used_pct(&limits),
                    !limits.is_empty() && limits.iter().all(|l| l.fresh(now_ms())),
                )
            }
            Account::Cloud => (
                capacity_percent(self.openrouter.total_usage, self.openrouter.total_credits),
                self.openrouter.credits_at > 0
                    && now_ms().saturating_sub(self.openrouter.credits_at) < 120_000,
            ),
        };
        capacity_bar(percent, fresh, 12., c)
    }
    pub(super) fn account_tiles(&self, c: Colors) -> Element<'_, Message> {
        if self.show_removed {
            let mut list=column![row![text("Removed accounts").size(22), Space::new().width(Fill),button("Back to accounts").on_press(Message::ShowRemoved(false))].spacing(12),text("Restoring a managed account keeps it disabled. Credentials and conversation history are preserved.").size(13)].spacing(16);
            for key in &self.removed_accounts {
                list = list.push(
                    row![
                        text(key).width(Fill),
                        button("Restore").on_press_maybe(
                            (!self.busy).then(|| Message::RestoreAccount(key.clone()))
                        )
                    ]
                    .spacing(12),
                );
            }
            if self.removed_accounts.is_empty() {
                list = list.push(text("No removed accounts."));
            }
            return scrollable(list).into();
        }
        let all = self.all_accounts();
        let mut providers = vec!["All providers".to_string()];
        providers.extend(
            all.iter()
                .map(|a| a.provider())
                .collect::<std::collections::BTreeSet<_>>(),
        );
        let filter = self.account_filter.to_lowercase();
        let rows: Vec<_> = all
            .iter()
            .copied()
            .filter(|a| {
                (self.usage_provider == "All providers" || a.provider() == self.usage_provider)
                    && format!("{} {} {} {}", a.key(), a.label(), a.provider(), a.owner())
                        .to_lowercase()
                        .contains(&filter)
            })
            .collect();
        let header_add_blocker = if self.add_account_open {
            (self.args.demo || self.add_account_busy)
                .then(|| self.add_account_blocker())
                .flatten()
        } else {
            self.add_account_blocker()
        };
        let can_add_account = header_add_blocker.is_none();
        let add_btn_raw = button(
            text(if self.add_account_open {
                "Close add"
            } else {
                "+ Add account"
            })
            .size(12)
            .font(appearance::font_semibold()),
        )
        .padding([9, 12])
        .style(if self.add_account_open {
            secondary
        } else {
            primary
        })
        .on_press_maybe(
            can_add_account.then_some(Message::AddAccountToggle(!self.add_account_open)),
        );
        let add_account_btn: Element<'_, Message> = if let Some(reason) = header_add_blocker {
            appearance::tip_styled(
                add_btn_raw,
                reason,
                tooltip::Position::Bottom,
                c.warning,
                360.0,
                c,
            )
        } else {
            add_btn_raw.into()
        };
        let header = row![
            column![
                text("All accounts").size(22),
                text(
                    if self.routing_mode() == RoutingMode::Standalone
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.accounts.is_empty())
                    {
                        format!("{} monitored · routing setup needed", all.len())
                    } else {
                        format!("{} accounts · Crew + Trogdor", all.len())
                    }
                )
                .size(11)
                .color(c.muted)
            ]
            .spacing(3)
            .width(156),
            add_account_btn,
            button("Removed")
                .padding([9, 10])
                .style(secondary)
                .on_press(Message::ShowRemoved(true)),
            text_input("Find any account…", &self.account_filter)
                .on_input(Message::Filter)
                .style(appearance::input_style)
                .padding([8, 11]),
            pick_list(
                providers,
                Some(self.usage_provider.clone()),
                Message::UsageProvider
            )
            .style(appearance::pick_list_style)
            .menu_style(appearance::pick_list_menu_style)
            .width(126)
            .padding([8, 10]),
            appearance::tip(
                button(
                    text(if self.quota_polling {
                        "Checking…"
                    } else {
                        "Check quotas"
                    })
                    .size(12)
                    .font(appearance::font_semibold()),
                )
                .padding([8, 11])
                .style(secondary)
                .on_press_maybe((!self.quota_polling).then_some(Message::RefreshQuotas)),
                "Re-probe live quota windows for connected accounts.",
                tooltip::Position::Bottom,
                c,
            ),
            appearance::tip(
                button(
                    text(if self.openrouter_polling || self.inventory_polling {
                        "Reloading…"
                    } else {
                        "Reload"
                    })
                    .size(12),
                )
                .padding([8, 10])
                .style(secondary)
                .on_press_maybe(
                    (!self.inventory_polling && !self.openrouter_polling)
                        .then_some(Message::Refresh)
                ),
                "Rescan local logs, Crew inventory, and OpenRouter balance.",
                tooltip::Position::Bottom,
                c,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let mut body = column![header].spacing(12).height(Fill);
        if self.add_account_open {
            body = body.push(self.add_account_panel(c));
        }
        let selected = rows.iter().copied().find(|a| {
            self.inspected.as_deref() == Some(&a.key())
                || matches!(a,Account::Local(false,v) if self.inspected.as_deref()==Some(&v.id))
        });
        if let Some(a) = selected {
            let c = provider_colors(&a.provider(), c);
            let launch_actions: Element<'_, Message> = match a {
                Account::Local(_, acc) => {
                    if let Some(tool) = trogdor::shim::ShimTool::parse(&acc.harness) {
                        let can_launch = !self.account_launching
                            && !self.args.demo
                            && self.args.capture.is_none();
                        let desktop_reason =
                            trogdor::account_launch::desktop_unavailable_reason(tool);
                        let cli_tip = if trogdor::quota::is_antigravity_refresh_pending(
                            &acc.quota_status,
                        ) {
                            "Open this account in a new terminal to refresh Antigravity's 60m session token. System default stays unchanged."
                        } else if trogdor::quota::is_quota_forbidden(&acc.quota_status) {
                            "Open this account in a new terminal to finish first-run setup or terms. System default stays unchanged."
                        } else {
                            "Open this account in a new terminal. System default stays unchanged."
                        };
                        row![
                            appearance::tip(
                                button(text(if self.account_launching { "Opening…" } else { "Launch CLI" }).size(12))
                                    .padding([8, 11]).style(primary)
                                    .on_press_maybe(can_launch.then(|| Message::AccountLaunch(a.key(), trogdor::account_launch::LaunchKind::Cli))),
                                cli_tip,
                                tooltip::Position::Bottom,
                                c,
                            ),
                            appearance::tip(
                                button(text("Launch desktop").size(12)).padding([8, 11]).style(secondary)
                                    .on_press_maybe((can_launch && desktop_reason.is_none()).then(|| Message::AccountLaunch(a.key(), trogdor::account_launch::LaunchKind::Desktop))),
                                desktop_reason.unwrap_or("Open a separate desktop profile for this account. First use may require desktop sign-in."),
                                tooltip::Position::Bottom,
                                c,
                            ),
                        ].spacing(6).into()
                    } else {
                        Space::new().width(0).into()
                    }
                }
                Account::Cloud => Space::new().width(0).into(),
            };
            let header_sub = match a {
                Account::Local(_, acc) => match acc
                    .account_org
                    .as_deref()
                    .map(|org| compact(org, 36))
                    .filter(|org| !org.is_empty())
                {
                    Some(org) => {
                        format!("{} · {} · {org}", provider_name(&a.provider()), a.owner())
                    }
                    None => format!("{} · {}", provider_name(&a.provider()), a.owner()),
                },
                Account::Cloud => format!("{} · {}", provider_name(&a.provider()), a.owner()),
            };
            let title = row![
                container(Space::new().width(3).height(34)).style(move |_| container::Style {
                    background: Some(c.accent.into()),
                    border: iced::Border {
                        radius: 2.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                column![
                    text(compact(&a.label(), 64))
                        .size(18)
                        .font(appearance::font_semibold()),
                    text(header_sub)
                        .size(11)
                        .font(appearance::font_semibold())
                        .color(c.accent)
                ]
                .spacing(2)
                .width(Fill),
                launch_actions,
                button(text("Remove").size(12))
                    .padding([8, 12])
                    .style(secondary)
                    .on_press_maybe((!self.busy).then(|| Message::RemoveAccount(a.key()))),
                button(
                    text("← All accounts")
                        .size(12)
                        .font(appearance::font_semibold())
                )
                .padding([8, 12])
                .style(secondary)
                .on_press(Message::CloseInspector)
            ]
            .align_y(Alignment::Center)
            .spacing(10);
            let mut tab_items = row![].spacing(3);
            let choices = if matches!(a, Account::Cloud) {
                [
                    (Detail::Models, "Balance & models"),
                    (Detail::Usage, "Usage & burn"),
                    (Detail::Limits, "Limits"),
                    (Detail::Routing, "Connection"),
                ]
            } else {
                [
                    (Detail::Limits, "Limits & balance"),
                    (Detail::Usage, "Usage & burn"),
                    (Detail::Models, "Models"),
                    (Detail::Routing, "Details & controls"),
                ]
            };
            for (detail, label) in choices {
                let active = detail == self.account_tab;
                tab_items = tab_items.push(
                    button(text(label).size(12).font(if active {
                        appearance::font_semibold()
                    } else {
                        iced::Font::DEFAULT
                    }))
                    .padding([7, 12])
                    .style(appearance::segment_button(active))
                    .on_press(Message::AccountTab(detail)),
                );
            }
            let tabs = appearance::segmented_track(tab_items, c);
            if self.removal.as_deref() == Some(&a.key()) {
                let effect = if matches!(a, Account::Local(false, _)) {
                    "Remove this account from Trogdor routing? Running sessions keep their profile. Credentials and history are kept for restoration."
                } else {
                    "Remove this account from Trogdor's view? Its provider credentials and Crew configuration will stay intact."
                };
                return column![panel(
                    column![
                        title,
                        text(effect).size(16),
                        row![
                            button("Remove from Trogdor")
                                .on_press_maybe((!self.busy).then_some(Message::ConfirmRemoval)),
                            button("Cancel")
                                .style(secondary)
                                .on_press(Message::CancelRemoval)
                        ]
                        .spacing(12)
                    ]
                    .spacing(20),
                    c
                )]
                .spacing(12)
                .into();
            }
            let mut inspector_header = column![title].spacing(10);
            let mut tabs_row = row![tabs, Space::new().width(Fill)]
                .spacing(10)
                .align_y(Alignment::Center);
            let mut inline_choice_strip: Option<Element<'_, Message>> = None;

            if let Account::Local(_, acc) = a
                && let Some(tool) = trogdor::shim::ShimTool::parse(&acc.harness)
            {
                let full_key = a.key();
                let is_default = self.is_account_system_default(tool, &full_key, &acc.root);
                let pending_for_tool = self.pending_drains.get(&tool);
                let is_queued = pending_for_tool.is_some_and(|d| d.target.account_key == full_key);
                let can_mutate = !self.shim_busy && !self.args.demo;
                let shims_active = self.shim_status.as_ref().is_some_and(|s| {
                    matches!(
                        s.master,
                        trogdor::shim::MasterShimState::Active
                            | trogdor::shim::MasterShimState::ShellConfigured
                    )
                });
                let entry = trogdor::shim::ToolDefault {
                    account_key: full_key.clone(),
                    label: acc.label.clone(),
                    env_home: tool.env_home_from_config_root(&acc.root),
                    config_root: acc.root.clone(),
                    set_at_ms: now_ms(),
                };

                if is_default {
                    tabs_row =
                        tabs_row.push(appearance::status_pill("System default", c.positive, c));
                    if !shims_active {
                        tabs_row = tabs_row.push(
                            button(text("System shims →").size(11).color(c.warning))
                                .padding([5, 8])
                                .style(button::text)
                                .on_press(Message::OpenShimSettings),
                        );
                    }
                    tabs_row = tabs_row.push(
                        button(text("Reset").size(11))
                            .padding([6, 10])
                            .style(secondary)
                            .on_press_maybe(can_mutate.then_some(Message::ShimClearDefault(tool))),
                    );
                } else if is_queued {
                    tabs_row = tabs_row
                        .push(appearance::status_pill("Queued next", c.warning, c))
                        .push(
                            button(text("Flip now").size(11).font(appearance::font_semibold()))
                                .padding([6, 10])
                                .style(secondary)
                                .on_press_maybe(can_mutate.then_some(Message::ShimFlipNow(tool))),
                        )
                        .push(
                            button(text("Cancel").size(11))
                                .padding([6, 8])
                                .style(button::text)
                                .on_press(Message::ShimCancelDrain(tool)),
                        );
                } else {
                    let (active_sessions, burning) = self.provider_active_work(tool);
                    let has_active_work = active_sessions > 0 || burning;
                    let confirming =
                        self.shim_confirm_account.as_deref() == Some(full_key.as_str());
                    let on_click = if !can_mutate {
                        None
                    } else if has_active_work {
                        Some(Message::ShimPromptSwitch(if confirming {
                            None
                        } else {
                            Some(full_key.clone())
                        }))
                    } else {
                        Some(Message::ShimSetDefaultNow(tool, entry.clone()))
                    };
                    tabs_row = tabs_row.push(
                        button(
                            text(if self.shim_busy {
                                "Switching…"
                            } else {
                                "Set as system default"
                            })
                            .size(12)
                            .font(appearance::font_semibold()),
                        )
                        .padding([6, 11])
                        .style(secondary)
                        .on_press_maybe(on_click),
                    );
                    if confirming {
                        let drain_bg = appearance::drain_strip_bg(c);
                        let summary = if active_sessions > 0 {
                            format!(
                                "{} active {} {} detected — flip after idle or now?",
                                active_sessions,
                                tool.binary_name(),
                                if active_sessions == 1 {
                                    "session"
                                } else {
                                    "sessions"
                                }
                            )
                        } else {
                            format!(
                                "Live {} activity detected — flip after idle or now?",
                                tool.binary_name()
                            )
                        };
                        inline_choice_strip = Some(
                            container(
                                row![
                                    appearance::status_dot(c.warning, 7.0),
                                    text(summary).size(12).color(c.ink).width(Fill),
                                    button(
                                        text("Wait, then flip")
                                            .size(11)
                                            .font(appearance::font_semibold())
                                    )
                                    .padding([5, 10])
                                    .style(primary)
                                    .on_press_maybe(
                                        can_mutate.then_some(Message::ShimQueueDrain(
                                            tool,
                                            entry.clone()
                                        ))
                                    ),
                                    button(text("Switch now (new launches)").size(11))
                                        .padding([5, 10])
                                        .style(secondary)
                                        .on_press_maybe(
                                            can_mutate
                                                .then_some(Message::ShimSetDefaultNow(tool, entry))
                                        ),
                                    button(text("Cancel").size(11))
                                        .padding([5, 8])
                                        .style(button::text)
                                        .on_press(Message::ShimPromptSwitch(None)),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .width(Fill)
                            .style(move |_| container::Style {
                                background: Some(drain_bg.into()),
                                border: iced::Border {
                                    width: 1.0,
                                    color: c.warning,
                                    radius: 8.into(),
                                },
                                ..Default::default()
                            })
                            .into(),
                        );
                    }
                }
            }
            inspector_header = inspector_header.push(tabs_row);
            if let Some(strip) = inline_choice_strip {
                inspector_header = inspector_header.push(strip);
            }
            if let Account::Local(_, acc) = a {
                let full_key = a.key();
                let dup_siblings = self.duplicate_claude_siblings(&full_key, acc);
                if !dup_siblings.is_empty() {
                    let siblings = compact(&dup_siblings.join(", "), 120);
                    let org_desc = acc
                        .account_org
                        .as_deref()
                        .map(|org| compact(org, 36))
                        .filter(|org| !org.is_empty())
                        .map(|org| format!(" ({org})"))
                        .unwrap_or_default();
                    let shared_banner = container(
                        column![
                            row![
                                appearance::status_dot(c.warning, 7.0),
                                text("Shared Anthropic login detected")
                                    .size(12)
                                    .font(appearance::font_semibold())
                                    .color(c.warning),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                            text(format!(
                                "This profile shares the exact same Anthropic login{org_desc} with {siblings}. Both profiles draw from one quota pool, so Trogdor will not fail over between them. Sign out and re-sign in one profile with a different Anthropic account to separate quota pools."
                            ))
                            .size(11)
                            .color(c.ink),
                        ]
                        .spacing(4),
                    )
                    .padding([9, 12])
                    .width(Fill)
                    .style(move |_| container::Style {
                        background: Some(appearance::drain_strip_bg(c).into()),
                        border: iced::Border {
                            width: 1.0,
                            color: appearance::mix(c.border_subtle, c.warning, 0.55),
                            radius: 9.into(),
                        },
                        ..Default::default()
                    });
                    inspector_header = inspector_header.push(shared_banner);
                }
            }
            let detail = match a {
                Account::Cloud => self.cloud_detail(c),
                Account::Local(owner, a) => self.local_detail(owner, a, c),
            };
            body = body.push(
                panel(
                    column![inspector_header, detail].spacing(12).height(Fill),
                    c,
                )
                .height(Fill),
            );
        } else {
            if !self.add_account_open {
                body = body.push(self.capacity_by_provider(c));
            }
            if rows.is_empty() {
                body = body.push(
                    panel(
                        column![
                            text("No matching accounts").size(22),
                            text("Clear the search or select All providers.").size(14)
                        ]
                        .spacing(12),
                        c,
                    )
                    .height(Fill),
                );
            }
            if !rows.is_empty() {
                body = body.push(responsive(move |size| self.account_grid(&rows, size, c)));
            }
        }
        body.into()
    }
    fn add_account_panel<'a>(&'a self, c: Colors) -> Element<'a, Message> {
        let trimmed_name = self.add_account_name.trim();
        let normalized_name = trogdor::model::normalize_account_id(trimmed_name);
        let budget_result = parse_optional_daily_budget(&self.add_account_budget);
        let blocker = self.add_account_blocker();
        let can_submit = blocker.is_none();

        let wrap_if_blocked =
            |btn: Element<'a, Message>, reason: Option<&str>| -> Element<'a, Message> {
                if let Some(reason) = reason {
                    appearance::tip_styled(
                        btn,
                        reason.to_string(),
                        tooltip::Position::Bottom,
                        c.warning,
                        360.0,
                        c,
                    )
                } else {
                    btn
                }
            };
        let bounded_message = |msg: &str, color: Color| -> Element<'a, Message> {
            let short = compact(msg, 180);
            let txt = text(short).size(12).color(color);
            if msg.chars().count() > 180 {
                appearance::tip(txt, msg.to_string(), tooltip::Position::Bottom, c)
            } else {
                txt.into()
            }
        };

        let cancel_reason = self
            .add_account_busy
            .then_some("Creating account… wait for the current request to finish.");
        let cancel_btn = wrap_if_blocked(
            button(text("Cancel").size(12))
                .padding([6, 10])
                .style(secondary)
                .on_press_maybe(
                    (!self.add_account_busy).then_some(Message::AddAccountToggle(false)),
                )
                .into(),
            cancel_reason,
        );
        let submit_btn = wrap_if_blocked(
            button(
                text(if self.add_account_busy {
                    "Creating…"
                } else {
                    "Create & sign in"
                })
                .size(12)
                .font(appearance::font_semibold()),
            )
            .padding([9, 14])
            .style(primary)
            .on_press_maybe(can_submit.then_some(Message::AddAccountSubmit))
            .into(),
            blocker.as_deref(),
        );

        let mut content = column![
            row![
                column![
                    text("Add isolated account")
                        .size(15)
                        .font(appearance::font_semibold()),
                    text("Creates an isolated 0700 profile (Claude, Codex, or Antigravity) without modifying your native CLI login.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(2)
                .width(Fill),
                cancel_btn,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if self.add_account_created.is_none() {
            content = content.push(
                row![
                    pick_list(
                        Provider::ALL,
                        Some(self.add_account_provider),
                        Message::AddAccountProvider
                    )
                    .padding(9)
                    .width(128),
                    text_input("Account name (e.g. work, backup)", &self.add_account_name)
                        .on_input(Message::AddAccountName)
                        .on_submit_maybe(can_submit.then_some(Message::AddAccountSubmit))
                        .padding(9),
                    text_input("24h budget (optional)", &self.add_account_budget)
                        .on_input(Message::AddAccountBudget)
                        .on_submit_maybe(can_submit.then_some(Message::AddAccountSubmit))
                        .padding(9)
                        .width(185),
                    submit_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }

        if let Some(reason) = &blocker {
            content = content.push(
                row![
                    appearance::status_dot(c.warning, 7.0),
                    bounded_message(reason, c.warning),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        } else if let Some(err) = &self.add_account_error {
            content = content.push(
                row![
                    appearance::status_dot(c.negative, 7.0),
                    bounded_message(err, c.negative),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        } else if !trimmed_name.is_empty()
            && let Err(name_err) = &normalized_name
        {
            content = content.push(text(name_err.to_string()).size(11).color(c.warning));
        } else if let Err(budget_err) = &budget_result {
            content = content.push(text(budget_err.clone()).size(11).color(c.warning));
        } else if let Ok(normalized) = &normalized_name
            && normalized != trimmed_name
        {
            content = content.push(
                text(format!(
                    "Profile ID will be saved as '{normalized}' (lowercase for cross-platform safety)."
                ))
                .size(11)
                .color(c.muted),
            );
        } else if let Some(status) = &self.add_account_status {
            let is_pending = status.starts_with("Sign-in not detected yet");
            let dot_col = if is_pending { c.warning } else { c.positive };
            let txt_col = if is_pending { c.warning } else { c.ink };
            content = content.push(
                row![
                    appearance::status_dot(dot_col, 7.0),
                    bounded_message(status, txt_col),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }

        if let Some((provider, id)) = &self.add_account_created {
            let can_act = blocker.is_none();
            let waiting = self.is_waiting_auth(id);
            let auth_detail = self.private_auth_detail(id);
            let authenticated = self
                .private_account_auth_ready(id)
                .is_some_and(|acct| acct.authenticated);
            let (dot_col, status_pill, subtitle) = if authenticated {
                (
                    c.positive,
                    Some(("Signed in", c.positive)),
                    "Sign-in verified — profile credentials detected.",
                )
            } else if waiting {
                (
                    c.accent,
                    Some(("Waiting…", c.accent)),
                    "Waiting for sign-in… Trogdor checks automatically every few seconds (or click Verify sign-in).",
                )
            } else {
                (
                    c.warning,
                    None,
                    "Finish sign-in in the terminal window, then click Verify sign-in.",
                )
            };
            let launch_btn = wrap_if_blocked(
                button(text("Launch sign-in").size(12))
                    .padding([7, 11])
                    .style(secondary)
                    .on_press_maybe(can_act.then(|| Message::AddAccountLaunchLogin(id.clone())))
                    .into(),
                blocker.as_deref(),
            );
            let verify_btn = wrap_if_blocked(
                button(
                    text(if self.busy {
                        "Verifying…"
                    } else {
                        "Verify sign-in"
                    })
                    .size(12)
                    .font(appearance::font_semibold()),
                )
                .padding([7, 11])
                .style(primary)
                .on_press_maybe(can_act.then(|| Message::AddAccountVerify(id.clone())))
                .into(),
                blocker.as_deref(),
            );
            let copy_btn = wrap_if_blocked(
                button(text("Copy cmd").size(12))
                    .padding([7, 10])
                    .style(secondary)
                    .on_press_maybe(can_act.then(|| Message::AddAccountCopyLogin(id.clone())))
                    .into(),
                blocker.as_deref(),
            );
            let done_btn = wrap_if_blocked(
                button(text("Done").size(12))
                    .padding([7, 10])
                    .style(secondary)
                    .on_press_maybe(can_act.then_some(Message::AddAccountToggle(false)))
                    .into(),
                blocker.as_deref(),
            );
            let mut title_row = row![
                text(format!("Created {provider} account '{id}'"))
                    .size(12)
                    .font(appearance::font_semibold()),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            if let Some((pill_lbl, pill_col)) = status_pill {
                title_row = title_row.push(appearance::status_pill(pill_lbl, pill_col, c));
            }
            let mut info_col = column![
                title_row,
                text(subtitle).size(11).color(if waiting && !authenticated {
                    c.accent
                } else {
                    c.muted
                }),
            ]
            .spacing(2)
            .width(Fill);
            if let Some(v) = auth_detail {
                let detail_col = if v.authenticated && !v.expired {
                    c.positive
                } else if v.authenticated {
                    c.accent
                } else if v.expired {
                    c.negative
                } else {
                    c.muted
                };
                info_col = info_col.push(bounded_message(&v.detail, detail_col));
            }
            content = content.push(appearance::sub_card(
                row![
                    appearance::status_dot(dot_col, 7.0),
                    info_col,
                    launch_btn,
                    verify_btn,
                    copy_btn,
                    done_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                c,
            ));
        }

        panel(content, c).width(Fill).into()
    }
    fn account_grid<'a>(
        &'a self,
        rows: &[Account<'a>],
        size: iced::Size,
        c: Colors,
    ) -> Element<'a, Message> {
        let (columns, capacity, paged) = grid_capacity(size, rows.len());
        let range = page_range(self.account_page, rows.len(), capacity);
        let tight_height = if paged {
            size.height < paged_stack_height(1)
        } else {
            size.height < TILE_HEIGHT
        };
        // Filler stays in this column. A spacer sibling between the tiles and the
        // pager would add a second `TILE_GAP` that `grid_capacity` does not reserve.
        let mut tiles =
            column![]
                .spacing(TILE_GAP)
                .height(if tight_height { Length::Shrink } else { Fill });
        for chunk in rows[range.clone()].chunks(columns) {
            let mut line = row![].spacing(TILE_GAP).height(TILE_HEIGHT);
            for &a in chunk {
                line = line.push(
                    container(self.account_tile(a, c))
                        .id("account-tile")
                        .width(Length::FillPortion(1))
                        .height(TILE_HEIGHT),
                );
            }
            for _ in chunk.len()..columns {
                line = line.push(Space::new().width(Length::FillPortion(1)));
            }
            tiles = tiles.push(line);
        }
        if !paged
            && rows.len() <= 2
            && self.account_filter.trim().is_empty()
            && !self.args.demo
            && self.routing_mode() == RoutingMode::Standalone
        {
            let connect_strip = appearance::sub_card(
                row![
                    column![
                        text("Connect more accounts for automatic failover")
                            .size(13)
                            .font(appearance::font_semibold()),
                        text("Add isolated Claude, Codex, Antigravity, or Grok profiles — or import discovered Crew metadata.")
                            .size(11)
                            .color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    button(
                        text("Setup / import")
                            .size(12)
                            .font(appearance::font_semibold())
                    )
                    .padding([8, 14])
                    .style(primary)
                    .on_press_maybe((!self.busy).then_some(Message::OpenSetup)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                c,
            );
            tiles = tiles.push(connect_strip);
        }
        if paged {
            let pager = super::views::pager_for_monitor(
                range.start / capacity,
                rows.len(),
                capacity,
                Message::AccountsPage,
                c,
            );
            if tight_height {
                if size.height >= PAGER_HEIGHT + TILE_GAP + 40.0 {
                    column![scrollable(tiles).height(Fill), pager]
                        .spacing(TILE_GAP)
                        .height(Fill)
                        .into()
                } else {
                    scrollable(column![tiles, pager].spacing(TILE_GAP))
                        .height(Fill)
                        .into()
                }
            } else {
                column![tiles, pager].spacing(TILE_GAP).height(Fill).into()
            }
        } else if tight_height {
            scrollable(tiles).height(Fill).into()
        } else {
            tiles.into()
        }
    }
    fn account_tile<'a>(&'a self, a: Account<'a>, c: Colors) -> Element<'a, Message> {
        let now = now_ms();
        let pc = provider_colors(&a.provider(), c);
        let local_quota_state = match a {
            Account::Local(_, acc) => Some(classify_quota(acc, now)),
            Account::Cloud => None,
        };
        let private_unconfirmed = match (a, local_quota_state) {
            (Account::Local(false, acc), Some(QuotaDisplayState::Unconfirmed)) => {
                let is_refresh_pending =
                    trogdor::quota::is_antigravity_refresh_pending(&acc.quota_status);
                let is_authenticated = self
                    .private_account_auth_ready(&acc.id)
                    .is_some_and(|acct| acct.authenticated)
                    || is_refresh_pending;
                let waiting = self.is_waiting_auth(&acc.id);
                let is_403 = trogdor::quota::is_quota_forbidden(&acc.quota_status);
                Some((
                    private_unconfirmed_tile(
                        is_authenticated,
                        waiting,
                        is_403,
                        is_refresh_pending,
                        self.quota_polling,
                        c,
                    ),
                    is_authenticated,
                ))
            }
            _ => None,
        };
        let is_active_role = match a {
            Account::Local(is_crew, acc) => {
                let full_key = a.key();
                let tool = trogdor::shim::ShimTool::parse(&acc.harness);
                self.is_account_active_role(tool, &full_key, acc, !is_crew, now)
            }
            Account::Cloud => false,
        };
        let (badge_label, badge_color): (String, Color) = if let Some((tile, _)) =
            private_unconfirmed
        {
            (tile.badge_label.into(), tile.badge_color)
        } else {
            match (a, local_quota_state) {
                (Account::Local(_, acc), Some(QuotaDisplayState::Unconfirmed))
                    if trogdor::quota::is_antigravity_refresh_pending(&acc.quota_status) =>
                {
                    ("Signed in".into(), c.accent)
                }
                (_, Some(state)) => {
                    let lbl = tile_badge_label(state, is_active_role);
                    let col = match state {
                        QuotaDisplayState::Fresh(p) if p >= 90.0 => c.negative,
                        QuotaDisplayState::Fresh(p) if p >= 70.0 => c.warning,
                        QuotaDisplayState::Fresh(_) => {
                            if is_active_role {
                                c.positive
                            } else {
                                c.muted
                            }
                        }
                        QuotaDisplayState::Standby(_) | QuotaDisplayState::Unconfirmed => c.muted,
                        QuotaDisplayState::Stale(_) => c.warning,
                    };
                    (lbl.into(), col)
                }
                (_, None) => {
                    if self.openrouter.fresh(now) {
                        ("Connected".into(), c.positive)
                    } else if self.openrouter.configured {
                        ("Refresh".into(), c.warning)
                    } else {
                        ("Not linked".into(), c.muted)
                    }
                }
            }
        };
        let tile_default_badge: Option<(&'static str, Color)> = match a {
            Account::Local(_, acc) => {
                trogdor::shim::ShimTool::parse(&acc.harness).and_then(|tool| {
                    let full_key = a.key();
                    if self.is_account_system_default(tool, &full_key, &acc.root) {
                        Some(("System default", c.positive))
                    } else if self
                        .pending_drains
                        .get(&tool)
                        .is_some_and(|d| d.target.account_key == full_key)
                    {
                        Some(("Next default", c.warning))
                    } else {
                        None
                    }
                })
            }
            Account::Cloud => None,
        };
        let mut row2 = row![
            container(
                text(format!("{} · {}", provider_name(&a.provider()), a.owner()))
                    .size(11)
                    .wrapping(iced::widget::text::Wrapping::None)
                    .font(appearance::font_semibold())
                    .color(pc.accent)
            )
            .width(Fill)
            .clip(true),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Account::Local(_, acc) = a {
            let full_key = a.key();
            let dup_siblings = self.duplicate_claude_siblings(&full_key, acc);
            if !dup_siblings.is_empty() {
                let siblings = compact(&dup_siblings.join(", "), 96);
                let org_part = acc
                    .account_org
                    .as_deref()
                    .map(|org| compact(org, 36))
                    .filter(|org| !org.is_empty())
                    .map(|org| format!(" ({org})"))
                    .unwrap_or_default();
                let tip = format!(
                    "Shared Anthropic login{org_part} with {siblings}. These profiles draw from the same quota pool; Trogdor will not fail over between them."
                );
                row2 = row2.push(appearance::tip_styled(
                    row![
                        appearance::status_dot(c.warning, 6.0),
                        text("Shared login")
                            .size(10)
                            .wrapping(iced::widget::text::Wrapping::None)
                            .font(appearance::font_semibold())
                            .color(c.warning),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                    tip,
                    tooltip::Position::Top,
                    c.warning,
                    340.0,
                    c,
                ));
            }
            let is_fresh_quota = matches!(local_quota_state, Some(QuotaDisplayState::Fresh(_)));
            let is_standby_quota = matches!(local_quota_state, Some(QuotaDisplayState::Standby(_)));
            let reset_avail = account_reset_availability(
                acc,
                Some(&self.reset_tracker_cache),
                is_fresh_quota,
                is_standby_quota,
                now,
            );
            let reset_dot_col = if reset_avail.positive {
                c.positive
            } else {
                pc.muted
            };
            row2 = row2.push(appearance::tip_styled(
                row![
                    appearance::status_dot(reset_dot_col, 6.0),
                    text(reset_avail.tile_label)
                        .size(10)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .font(appearance::font_mono_bold())
                        .color(reset_dot_col),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
                reset_avail.tooltip,
                tooltip::Position::Top,
                if reset_avail.positive {
                    c.positive
                } else {
                    c.line
                },
                330.0,
                c,
            ));
            if let Some(eu) = acc.extra_usage.as_ref().filter(|e| e.is_enabled) {
                let dot_col = if is_fresh_quota { pc.accent } else { pc.muted };
                let util = sanitize_pct(eu.utilization_pct);
                let lbl = match util {
                    Some(u) => format!("Extra {u:.0}%"),
                    None => "Extra on".into(),
                };
                let tip = match (
                    sanitize_nonneg(eu.used_credits),
                    sanitize_nonneg(eu.monthly_limit),
                ) {
                    (Some(used), Some(lim)) => {
                        format!("Claude extra usage enabled · {used:.2} / {lim:.2} credits")
                    }
                    _ => "Claude extra usage overage is enabled on this account.".into(),
                };
                row2 = row2.push(appearance::tip(
                    row![
                        appearance::status_dot(dot_col, 6.0),
                        text(lbl)
                            .size(10)
                            .wrapping(iced::widget::text::Wrapping::None)
                            .font(appearance::font_semibold())
                            .color(dot_col),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                    tip,
                    tooltip::Position::Top,
                    c,
                ));
            }
        }
        if let Some((lbl, dot_col)) = tile_default_badge {
            row2 = row2.push(
                row![
                    appearance::status_dot(dot_col, 6.0),
                    text(lbl)
                        .size(10)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .font(appearance::font_semibold())
                        .color(dot_col),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
        let mut content = column![
            row![
                text(compact(&a.label(), 24))
                    .size(14)
                    .font(appearance::font_semibold())
                    .width(Fill),
                appearance::status_pill(badge_label, badge_color, pc),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row2,
        ]
        .spacing(3);
        match a {
            Account::Local(_, a) => {
                let limits: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
                let newest_obs = newest_observed_at(&limits);
                let headline = private_unconfirmed
                    .map(|(tile, _)| tile.headline.to_string())
                    .unwrap_or_else(|| tile_quota_headline(a, now));
                // Subscription capacity is independent of the local usage time window.
                // A quiet account can still have quota left, or be waiting on a reset.
                content = content.push(
                    container(
                        text(headline)
                            .size(12)
                            .wrapping(iced::widget::text::Wrapping::None)
                            .font(appearance::font_mono_bold()),
                    )
                    .width(Fill)
                    .clip(true),
                );
                let activity = if a.metrics.last_activity.is_some() {
                    format!("{} tokens / 24h", amount(a.metrics.tokens_24h))
                } else {
                    "No recorded usage".into()
                };
                content = content.push(
                    text(format!("{activity} · quota {}", age(newest_obs, now)))
                        .size(10)
                        .color(pc.muted),
                );
                let (used, bar_col) =
                    match local_quota_state.unwrap_or(QuotaDisplayState::Unconfirmed) {
                        QuotaDisplayState::Fresh(p) => (
                            Some(p),
                            appearance::semantic_quota_color(p as f32, pc.accent, pc),
                        ),
                        QuotaDisplayState::Standby(p) | QuotaDisplayState::Stale(p) => {
                            (Some(p), pc.muted)
                        }
                        QuotaDisplayState::Unconfirmed => (None, pc.muted),
                    };
                let gauge_label = private_unconfirmed
                    .map(|(tile, _)| tile.gauge_label.to_string())
                    .unwrap_or_else(|| quota_reset_summary(a, now));
                let gauge = appearance::quota_gauge(
                    gauge_label,
                    String::new(),
                    used.map(|p| ((100.0 - p) / 100.0) as f32),
                    bar_col,
                    bar_col,
                    pc,
                );
                let primary = primary_quota_limits(a);
                let missing_5h_on_fresh = a.quota_status == "fresh"
                    && matches!(a.harness.as_str(), "claude" | "codex")
                    && !primary.iter().any(|l| hourly(&l.label));
                let disabled_agy_5h_on_fresh = a.quota_status == "fresh"
                    && a.harness == "antigravity"
                    && !primary.iter().any(|l| hourly(&l.label))
                    && primary.iter().any(|l| {
                        l.label.to_lowercase().contains("weekly")
                            && l.used_pct.is_finite()
                            && l.used_pct >= 95.0
                    });
                let explanation = if let Some((tile, is_authenticated)) = private_unconfirmed {
                    if is_authenticated
                        && !self.quota_polling
                        && !matches!(a.quota_status.as_str(), "auth_required" | "unavailable")
                        && let Some(note) = quota_state(a, self.standby_quota_secs, now)
                    {
                        note
                    } else {
                        tile.tooltip.to_string()
                    }
                } else {
                    quota_state(a, self.standby_quota_secs, now).unwrap_or_else(|| {
                        if disabled_agy_5h_on_fresh {
                            "Remaining share of the tightest Gemini allowance. Antigravity disabled the 5-hour window while Weekly quota is near-depleted. Open limits for all model windows.".into()
                        } else if missing_5h_on_fresh {
                            format!(
                                "Remaining share of the tightest allowance. {} returned weekly quota only (no active 5-hour window reported). Open limits for details.",
                                provider_name(&a.harness)
                            )
                        } else {
                            "Remaining share of the tightest provider allowance. Open limits for each window.".into()
                        }
                    })
                };
                content = content.push(appearance::tip_styled(
                    gauge,
                    explanation,
                    tooltip::Position::Top,
                    c.line,
                    350.0,
                    c,
                ));
            }
            Account::Cloud => {
                content = content.push(row![
                    text(format!("{} credit", dollars(self.openrouter.balance())))
                        .size(13)
                        .font(iced::Font::MONOSPACE)
                        .width(Fill),
                    text(model_count(&self.openrouter))
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(pc.accent)
                ]);
                if let Some((_, values)) = self.cloud_burn() {
                    content = content.push(usd_bars(&values, 16., pc));
                } else {
                    content = content.push(
                        container(
                            text("Recorded model burn not yet available")
                                .size(10)
                                .color(pc.muted),
                        )
                        .height(16)
                        .center_y(16),
                    );
                }
                let pct =
                    capacity_percent(self.openrouter.total_usage, self.openrouter.total_credits);
                let fresh = self.openrouter.credits_at > 0
                    && now_ms().saturating_sub(self.openrouter.credits_at) < 120_000;
                let fill_col = pct.map_or(pc.muted, |p| {
                    if fresh {
                        appearance::semantic_quota_color(p as f32, pc.accent, pc)
                    } else {
                        pc.muted
                    }
                });
                let sub = if self.openrouter_polling {
                    "Reading OpenRouter…"
                } else if self.openrouter.fresh(now_ms()) {
                    "Key spend · current"
                } else if self.openrouter.configured {
                    "Configured · needs refresh"
                } else {
                    "Link via Crew or API key"
                };
                content = content.push(appearance::quota_gauge(
                    sub,
                    pct.map_or("Not reported".into(), |p| format!("{p:.0}% spent")),
                    pct.map(|p| (p / 100.0) as f32),
                    if fresh { fill_col } else { pc.muted },
                    fill_col,
                    pc,
                ));
            }
        }
        if let Account::Local(_, acc) = a
            && let Some(tool) = trogdor::shim::ShimTool::parse(&acc.harness)
        {
            let can_launch =
                !self.account_launching && !self.args.demo && self.args.capture.is_none();
            let desktop_reason = trogdor::account_launch::desktop_unavailable_reason(tool);
            let account_key = a.key();
            let inspect_area = button(container(content).padding([8, 12]).width(Fill).height(Fill))
                .padding(0)
                .width(Fill)
                .height(Fill)
                .style(move |_, status| {
                    let bg = match status {
                        button::Status::Hovered => appearance::mix(pc.surface, pc.accent, 0.08),
                        button::Status::Pressed => appearance::mix(pc.surface, pc.accent, 0.14),
                        _ => Color::TRANSPARENT,
                    };
                    button::Style {
                        background: Some(bg.into()),
                        text_color: pc.ink,
                        border: iced::Border::default(),
                        ..Default::default()
                    }
                })
                .on_press(Message::Inspect(account_key.clone()));

            let cli_tip = if trogdor::quota::is_antigravity_refresh_pending(&acc.quota_status) {
                "Open this account in a new terminal to refresh Antigravity's 60m session token. System default stays unchanged."
            } else if trogdor::quota::is_quota_forbidden(&acc.quota_status) {
                "Open this account in a new terminal to finish first-run setup or terms. System default stays unchanged."
            } else {
                "Open this account in a new terminal. System default stays unchanged."
            };
            let cli_btn = appearance::tip(
                button(
                    text(if self.account_launching {
                        "Opening…"
                    } else {
                        "Launch CLI"
                    })
                    .size(11)
                    .font(appearance::font_semibold()),
                )
                .padding([4, 9])
                .style(secondary)
                .on_press_maybe(can_launch.then(|| {
                    Message::AccountLaunch(
                        account_key.clone(),
                        trogdor::account_launch::LaunchKind::Cli,
                    )
                })),
                cli_tip,
                tooltip::Position::Top,
                c,
            );
            let desktop_btn = appearance::tip_styled(
                button(text("Desktop").size(11))
                    .padding([4, 9])
                    .style(secondary)
                    .on_press_maybe((can_launch && desktop_reason.is_none()).then(|| {
                        Message::AccountLaunch(
                            account_key.clone(),
                            trogdor::account_launch::LaunchKind::Desktop,
                        )
                    })),
                desktop_reason.unwrap_or(
                    "Open a separate desktop profile for this account. First use may require desktop sign-in.",
                ),
                tooltip::Position::Top,
                c.line,
                300.0,
                c,
            );
            let launch_strip = container(
                row![
                    cli_btn,
                    desktop_btn,
                    Space::new().width(Fill),
                    button(text("Details →").size(10).color(pc.muted))
                        .padding([3, 4])
                        .style(button::text)
                        .on_press(Message::Inspect(account_key)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([4, 12])
            .width(Fill);

            let card_body = column![inspect_area, appearance::divider(pc), launch_strip]
                .width(Fill)
                .height(Fill);

            let inner = row![
                container(Space::new().width(3).height(Fill)).style(move |_| container::Style {
                    background: Some(pc.accent.into()),
                    ..Default::default()
                }),
                card_body,
            ]
            .width(Fill)
            .height(Fill);

            return container(inner)
                .clip(true)
                .width(Length::FillPortion(1))
                .height(Fill)
                .style(move |_| container::Style {
                    background: Some(pc.surface.into()),
                    border: iced::Border {
                        width: 1.0,
                        color: pc.line,
                        radius: 12.into(),
                    },
                    ..Default::default()
                })
                .into();
        }
        let inner = row![
            container(Space::new().width(3).height(Fill)).style(move |_| container::Style {
                background: Some(pc.accent.into()),
                ..Default::default()
            }),
            container(content)
                .padding([12, 13])
                .width(Fill)
                .height(Fill),
        ]
        .width(Fill)
        .height(Fill);
        button(inner)
            .padding(0)
            .clip(true)
            .width(Length::FillPortion(1))
            .height(Fill)
            .style(move |_, status| provider_button(pc, status))
            .on_press(Message::Inspect(a.key()))
            .into()
    }
    pub(super) fn cloud_detail(&self, c: Colors) -> Element<'_, Message> {
        let o = &self.openrouter;
        let activity = o.api_activity.as_ref().unwrap_or(&self.openrouter_activity);
        let mut body = column![].spacing(12);
        match self.account_tab {
            Detail::Usage => {
                let cloud_switcher = appearance::chart_switcher(
                    &[
                        (trogdor::model::TimeSeriesViz::Bars, "Bars"),
                        (trogdor::model::TimeSeriesViz::Area, "Area"),
                        (trogdor::model::TimeSeriesViz::Lollipop, "Lollipop"),
                    ],
                    self.charts.cloud_usage,
                    Message::CloudUsageViz,
                    c,
                );
                body = body.push(
                    row![
                        stat("Key spend today", dollars(o.daily), c),
                        stat("This week", dollars(o.weekly), c),
                        stat("This month", dollars(o.monthly), c),
                        stat("Key lifetime", dollars(o.usage), c)
                    ]
                    .spacing(12),
                );
                let deltas = o.spend_deltas();
                body = body.push(
                    row![
                        text("Live key burn · USD between one-minute observations")
                            .size(14)
                            .width(Fill),
                        cloud_switcher,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
                if deltas.is_empty() {
                    body = body.push(text("Collecting observations. The first live burn interval appears after the next successful refresh.").size(12).color(c.muted));
                } else {
                    let d_labels: Vec<String> = (0..deltas.len())
                        .map(|i| {
                            let rem = deltas.len().saturating_sub(1 + i);
                            if rem == 0 {
                                "Latest interval".into()
                            } else {
                                format!("{rem}m ago")
                            }
                        })
                        .collect();
                    body = body.push(appearance::well_box(
                        charts::usd_series_chart(
                            self.charts.cloud_usage,
                            &deltas,
                            &d_labels,
                            56.,
                            self.theme,
                            c,
                        ),
                        c,
                    ));
                }
                let daily_usd = &self
                    .openrouter
                    .api_activity
                    .as_ref()
                    .unwrap_or(&self.openrouter_activity)
                    .daily_usd;
                let day_labels: Vec<String> = (0..daily_usd.len())
                    .map(|i| {
                        let ago = daily_usd.len().saturating_sub(1 + i);
                        if ago == 0 {
                            "Latest UTC day".into()
                        } else {
                            format!("{ago}d ago")
                        }
                    })
                    .collect();
                body = body
                    .push(
                        text(if o.api_activity.is_some() {
                            "OpenRouter model burn · last 7 completed UTC days"
                        } else {
                            "Crew-recorded model burn · last seven UTC days"
                        })
                        .size(14),
                    )
                    .push(appearance::well_box(
                        charts::usd_series_chart(
                            self.charts.cloud_usage,
                            daily_usd,
                            &day_labels,
                            72.,
                            self.theme,
                            c,
                        ),
                        c,
                    ));
                if activity.models.is_empty() {
                    body = body.push(
                        text(if o.api_activity.is_some() {
                            "No model activity reported for the last seven completed days."
                        } else {
                            "No OpenRouter model attempts recorded yet."
                        })
                        .size(13),
                    );
                }
                body = body.push(
                    text(format!(
                        "{} · observed {}",
                        if o.api_activity.is_some() {
                            "Account-wide across keys (excludes today)"
                        } else {
                            "Crew-recorded requests only"
                        },
                        age(activity.observed_at, now_ms())
                    ))
                    .size(11)
                    .color(c.muted),
                );
                let max_usd = activity
                    .models
                    .iter()
                    .map(|m| if m.usd.is_finite() { m.usd } else { 0.0 })
                    .fold(0.0f64, f64::max);
                let max_req = activity
                    .models
                    .iter()
                    .map(|m| m.requests)
                    .max()
                    .unwrap_or(1)
                    .max(1);
                let activity_range = page_range(self.model_page, activity.models.len(), 4);
                for (idx, m) in activity
                    .models
                    .iter()
                    .skip(activity_range.start)
                    .take(activity_range.len())
                    .enumerate()
                {
                    let slot_col = charts::model_slot_color((activity_range.start + idx) % 6, c);
                    let ratio = if max_usd > 0.0 && m.priced_requests > 0 && m.usd.is_finite() {
                        (m.usd / max_usd).clamp(0.0, 1.0) as f32
                    } else {
                        (m.requests as f64 / max_req as f64).clamp(0.0, 1.0) as f32
                    };
                    body = body.push(
                        column![
                            row![
                                appearance::status_dot(slot_col, 7.0),
                                hint(compact(&m.model, 48), &m.model, c),
                                Space::new().width(Fill),
                                text(format!(
                                    "{} requests · {} · {}",
                                    m.requests,
                                    if m.token_requests > 0 {
                                        format!(
                                            "{} in / {} out ({}/{} measured)",
                                            amount(m.input),
                                            amount(m.output),
                                            m.token_requests,
                                            m.requests
                                        )
                                    } else {
                                        "tokens unreported".into()
                                    },
                                    if m.priced_requests > 0 {
                                        format!(
                                            "${:.4} ({}/{} priced)",
                                            m.usd, m.priced_requests, m.requests
                                        )
                                    } else {
                                        "cost unreported".into()
                                    }
                                ))
                                .size(12)
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            charts::rank_bar(ratio, slot_col, true, 5.0, c),
                        ]
                        .spacing(4),
                    );
                }
                if activity.models.len() > 4 {
                    body = body.push(super::views::pager_for_monitor(
                        activity_range.start / 4,
                        activity.models.len(),
                        4,
                        Message::ModelPage,
                        c,
                    ));
                }
                if activity.models.iter().any(|m| m.estimated_requests > 0) {
                    body = body.push(
                        text(
                            "Estimated attempts are excluded from provider-reported charge totals.",
                        )
                        .size(12)
                        .color(c.muted),
                    );
                }
            }
            Detail::Limits => {
                let credit_pct = capacity_percent(o.total_usage, o.total_credits);
                let key_pct = capacity_percent(
                    o.limit
                        .zip(o.remaining)
                        .map(|(limit, remaining)| (limit - remaining).max(0.)),
                    o.limit,
                );
                body = body.push(
                    row![
                        capacity_card(
                            "Account credits",
                            credit_pct,
                            format!("{} remaining", dollars(o.balance())),
                            format!(
                                "{} spent / {} total credits",
                                dollars(o.total_usage),
                                dollars(o.total_credits)
                            ),
                            format!("Observed {}", age(o.credits_at, now_ms())),
                            o.credits_at > 0 && now_ms() - o.credits_at < 120_000,
                            c
                        ),
                        capacity_card(
                            "API key budget",
                            key_pct,
                            key_budget(o),
                            if o.key_has_no_cap() {
                                "No key cap · no finite percentage to plot".into()
                            } else {
                                format!(
                                    "{} key limit · separate from account credits",
                                    dollars(o.limit)
                                )
                            },
                            format!("Observed {}", age(o.observed_at, now_ms())),
                            o.fresh(now_ms()),
                            c
                        )
                    ]
                    .spacing(12),
                );

                body = body.push(
                    row![
                        stat("Account balance", dollars(o.balance()), c),
                        stat("Key budget left", key_budget(o), c),
                        stat(
                            "Key limit",
                            if o.key_has_no_cap() {
                                "No key cap".into()
                            } else {
                                dollars(o.limit)
                            },
                            c
                        )
                    ]
                    .spacing(12),
                );
                body = body
                    .push(
                        row![
                            stat("Total credits", dollars(o.total_credits), c),
                            stat("Account total spend", dollars(o.total_usage), c),
                            stat("BYOK lifetime usage", dollars(o.byok), c)
                        ]
                        .spacing(12),
                    )
                    .push(
                        text(format!(
                            "Tier: {} · expires: {}",
                            o.free_tier.map_or("Not reported", |free| if free {
                                "Free tier"
                            } else {
                                "Paid tier"
                            }),
                            o.expires.as_deref().unwrap_or("Not reported / no expiry")
                        ))
                        .size(13),
                    );
            }
            Detail::Models => {
                let summary = row![
                    stat(
                        "Account credit balance",
                        o.balance()
                            .map_or("Unavailable".into(), |n| format!("${n:.2}")),
                        c
                    ),
                    stat("API key budget left", key_budget(o), c),
                    stat("Key spend today", dollars(o.daily), c)
                ]
                .spacing(12);
                let status = format!(
                    "Shared account credits · observed {} · key {}{}",
                    age(o.credits_at, now_ms()),
                    age(o.observed_at, now_ms()),
                    if o.credits_at > 0 && now_ms() - o.credits_at >= 120_000 {
                        " · balance is stale"
                    } else {
                        ""
                    }
                );
                let scope = match o.catalog_scope {
                    openrouter::CatalogScope::Key => "Available to this API key",
                    openrouter::CatalogScope::Public => {
                        "Public catalog · access for this key is unconfirmed"
                    }
                    openrouter::CatalogScope::Unknown => {
                        "Model availability has not been confirmed"
                    }
                };
                let caption = format!(
                    "{scope} · USD / million tokens{}",
                    if o.catalog_at == 0 || now_ms() - o.catalog_at >= 120_000 {
                        " · stale / unavailable"
                    } else {
                        ""
                    }
                );
                let mut content = column![
                    summary,
                    text(status).size(11).color(c.muted),
                    row![
                        text("Available models").size(13),
                        Space::new().width(Fill),
                        text(model_count(o)).size(12).color(c.muted)
                    ],
                    text(caption).size(11).color(c.muted),
                ]
                .spacing(6)
                .height(Fill);
                if o.models.is_empty() {
                    content = content.push(text(if self.openrouter_polling {"Loading models for the configured API key…"}
                        else if o.catalog_at == 0 {"Model lookup failed. Open Connection for the reason and refresh to retry."}
                        else {"OpenRouter reports no available models for this API key."}).size(13));
                } else {
                    content = content.push(
                        container(
                            combo_box(
                                &self.openrouter_models.options,
                                "Search or choose a model…",
                                self.openrouter_models.selected.as_ref(),
                                Message::OpenRouterModelSelected,
                            )
                            .icon(text_input::Icon {
                                font: iced::Font::DEFAULT,
                                code_point: '▾',
                                size: Some(16.into()),
                                spacing: 10.,
                                side: text_input::Side::Right,
                            })
                            .size(13)
                            .padding(10)
                            .width(Fill)
                            .menu_height(180),
                        )
                        .id("openrouter-model-picker")
                        .width(Fill),
                    );
                    if let Some(model) = self.openrouter_models.model(o) {
                        let mut detail_col = column![
                            text(&model.name).size(17).font(appearance::font_semibold()),
                            text(&model.id)
                                .size(12)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
                            row![
                                stat(
                                    "Context · tokens",
                                    model
                                        .context
                                        .map_or("Not reported".into(), |n| n.to_string()),
                                    c
                                ),
                                stat(
                                    "Input · USD / million tokens",
                                    dollars(model.input_usd_per_million),
                                    c
                                ),
                                stat(
                                    "Output · USD / million tokens",
                                    dollars(model.output_usd_per_million),
                                    c
                                )
                            ]
                            .spacing(12),
                        ]
                        .spacing(8);
                        if let (Some(inp), Some(outp)) =
                            (model.input_usd_per_million, model.output_usd_per_million)
                            && inp.is_finite()
                            && outp.is_finite()
                            && (inp > 0.0 || outp > 0.0)
                        {
                            let out_col = charts::model_slot_color(2, c);
                            detail_col = detail_col
                                .push(
                                    text("Input vs output price ratio (per 1M tokens)")
                                        .size(11)
                                        .color(c.muted),
                                )
                                .push(charts::stacked_bar_titled(
                                    &[
                                        (
                                            c.accent,
                                            inp.max(0.0) as f32,
                                            format!("Input · ${inp:.4} / 1M"),
                                        ),
                                        (
                                            out_col,
                                            outp.max(0.0) as f32,
                                            format!("Output · ${outp:.4} / 1M"),
                                        ),
                                    ],
                                    8.0,
                                    c,
                                ));
                        }
                        content = content.push(
                            scrollable(appearance::sub_card(detail_col, c))
                                .height(Fill)
                                .width(Fill),
                        );
                    } else {
                        content = content.push(
                            text("Choose a model to see its context size and pricing.")
                                .size(13)
                                .color(c.muted),
                        );
                    }
                }
                if o.balance().is_none() && !self.openrouter_polling {
                    content = content.push(
                        button("Balance unavailable · view connection details")
                            .style(button::text)
                            .on_press(Message::AccountTab(Detail::Routing)),
                    );
                }
                return content.into();
            }
            Detail::Routing => {
                let now = now_ms();
                let key_fresh = o.fresh(now);
                let cat_fresh = o.catalog_at > 0 && now.saturating_sub(o.catalog_at) < 120_000;
                let act_fresh = self.openrouter_activity.observed_at > 0
                    && now.saturating_sub(self.openrouter_activity.observed_at) < 120_000;
                body =
                    body.push(appearance::sub_card(
                        column![
                        row![
                            column![
                                text("OpenRouter · shared cloud API account")
                                    .size(17)
                                    .font(appearance::font_semibold()),
                                text(format!(
                                    "Credential source: {}",
                                    if o.source.is_empty() {
                                        "Not resolved"
                                    } else {
                                        &o.source
                                    }
                                ))
                                .size(12)
                                .color(c.muted),
                            ]
                            .spacing(3)
                            .width(Fill),
                            appearance::status_pill(
                                if key_fresh { "Key fresh" } else { "Key stale" },
                                if key_fresh { c.positive } else { c.warning },
                                c,
                            ),
                            appearance::status_pill(
                                if cat_fresh {
                                    "Catalog fresh"
                                } else {
                                    "Catalog stale"
                                },
                                if cat_fresh { c.positive } else { c.muted },
                                c,
                            ),
                            appearance::status_pill(
                                if act_fresh {
                                    "Usage fresh"
                                } else {
                                    "Usage stale"
                                },
                                if act_fresh { c.positive } else { c.muted },
                                c,
                            ),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        text("Read-only key metadata from Crew · no inference requests are issued.")
                            .size(12)
                            .color(c.muted),
                        row![
                            stat("Key observed", age(o.observed_at, now), c),
                            stat("Catalog observed", age(o.catalog_at, now), c),
                            stat(
                                "Usage observed",
                                age(self.openrouter_activity.observed_at, now),
                                c
                            ),
                        ]
                        .spacing(10),
                    ]
                        .spacing(10),
                        c,
                    ));
            }
        }
        for notice in o
            .notices
            .iter()
            .chain(self.openrouter_activity.notices.iter())
        {
            body = body.push(text(notice).size(12).color(c.muted));
        }
        if !o.fresh(now_ms()) {
            body=body.push(text(if self.openrouter_polling {"Refreshing OpenRouter metadata…"}else{"OpenRouter key information is missing or stale. Refresh retries after the one-minute cooldown."}).size(12).color(c.accent));
        }
        scrollable(body.padding(iced::Padding {
            top: 0.,
            right: 24.,
            bottom: 0.,
            left: 8.,
        }))
        .width(Fill)
        .height(Fill)
        .into()
    }
    fn local_detail<'a>(
        &'a self,
        owner: bool,
        a: &'a crew::Account,
        c: Colors,
    ) -> Element<'a, Message> {
        let m = &a.metrics;
        let mut body = column![
            text(format!(
                "{} · Usage observed {}{}",
                a.coverage,
                age(m.observed_at, now_ms()),
                if m.fresh(now_ms()) { "" } else { " · stale" }
            ))
            .size(11)
            .color(c.muted)
        ]
        .spacing(12);
        match self.account_tab {
            Detail::Usage => {
                body = body.push(
                    button(text(format!("{} · View limits", quota_summary(a, now_ms()))).size(12))
                        .on_press(Message::AccountTab(Detail::Limits))
                        .style(secondary)
                        .padding(8),
                );
                let known = m.last_activity.is_some();
                let tf = self.account_timeframe;
                let series_mode = self.charts.usage_series_mode;
                let now = now_ms();
                let win = m.window(tf);
                let raw_series = m.series(tf);
                let meta =
                    self.cached_timeframe_chart_meta(tf, m, raw_series.len(), now, series_mode);
                let avg_win = trogdor::analytics::rolling_avg_window_for_len(tf, raw_series.len());
                let labels = &meta.labels;
                let raw_unobs = meta.unobs_prefix;
                let x_l = meta.x_left.clone();
                let x_m = meta.x_mid.clone();
                let x_r = meta.x_right.clone();
                let unit_short = meta.unit_short;
                let first_data = raw_series
                    .iter()
                    .position(|&v| v > 0)
                    .unwrap_or(raw_series.len());
                let unobs = raw_unobs.min(first_data);
                let plot_series = match series_mode {
                    trogdor::model::UsageSeriesMode::Actual => raw_series.clone(),
                    trogdor::model::UsageSeriesMode::RollingAvg => {
                        trogdor::analytics::rolling_average_series(&raw_series, unobs, avg_win)
                    }
                };
                let peak = plot_series.iter().copied().max().unwrap_or(0);
                let obs_buckets = plot_series.len().saturating_sub(unobs).max(1) as u64;
                let avg = plot_series.iter().copied().fold(0u64, u64::saturating_add) / obs_buckets;
                let value = |n| {
                    if known {
                        amount(n)
                    } else {
                        "Not reported".into()
                    }
                };
                let usage_switcher = appearance::chart_switcher(
                    &[
                        (trogdor::model::TimeSeriesViz::Bars, "Bars"),
                        (trogdor::model::TimeSeriesViz::Area, "Area"),
                        (trogdor::model::TimeSeriesViz::Lollipop, "Lollipop"),
                    ],
                    self.charts.account_usage,
                    Message::AccountUsageViz,
                    c,
                );
                let mode_switcher = appearance::chart_switcher(
                    &[
                        (trogdor::model::UsageSeriesMode::Actual, "Actual"),
                        (trogdor::model::UsageSeriesMode::RollingAvg, "Rolling avg"),
                    ],
                    series_mode,
                    Message::UsageSeriesMode,
                    c,
                );
                let mode_tag = match series_mode {
                    trogdor::model::UsageSeriesMode::Actual => meta.actual_tag,
                    trogdor::model::UsageSeriesMode::RollingAvg => meta.rolling_tag,
                };
                let mut tf_bar = row![
                    text(format!("{} token burn", tf.title()))
                        .size(14)
                        .font(appearance::font_semibold()),
                    Space::new().width(Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if let Some(badge) = monitoring::coverage_badge(tf, m, now, c) {
                    tf_bar = tf_bar.push(badge);
                }
                tf_bar = tf_bar.push(monitoring::timeframe_selector_with(
                    tf,
                    Message::AccountTimeframe,
                    c,
                ));

                let chart_controls = row![
                    text(mode_tag)
                        .size(10)
                        .font(appearance::font_semibold())
                        .color(c.muted),
                    Space::new().width(Fill),
                    mode_switcher,
                    usage_switcher,
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let chart_height = 124.0;
                let chart_widget: Element<'_, Message> = charts::time_series_chart(
                    self.charts.account_usage,
                    &plot_series,
                    labels,
                    unobs,
                    unit_short,
                    Length::Fixed(chart_height),
                    self.theme,
                    c,
                );
                let chart_well =
                    container(chart_widget)
                        .padding([8, 10])
                        .width(Fill)
                        .style(move |_| container::Style {
                            background: Some(c.background.into()),
                            border: iced::Border {
                                width: 1.,
                                color: c.line,
                                radius: 8.into(),
                            },
                            ..Default::default()
                        });
                let (y_top, y_mid) = if peak >= 2 {
                    (amount(peak), amount(peak / 2))
                } else if peak == 1 {
                    (amount(1), String::new())
                } else {
                    ("—".into(), String::new())
                };
                let y_axis = container(
                    column![
                        Space::new().height(Length::FillPortion(8)),
                        text(y_top)
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted)
                            .width(Fill)
                            .align_x(Alignment::End),
                        Space::new().height(Length::FillPortion(42)),
                        text(y_mid)
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted)
                            .width(Fill)
                            .align_x(Alignment::End),
                        Space::new().height(Length::FillPortion(42)),
                        text("0")
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted)
                            .width(Fill)
                            .align_x(Alignment::End),
                        Space::new().height(Length::FillPortion(8)),
                    ]
                    .height(Length::Fixed(chart_height + 16.0)),
                )
                .padding([6, 0])
                .width(44);
                let chart_row = row![y_axis, chart_well]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .width(Fill);
                let comp = &win.composition;
                let out_col = charts::model_slot_color(2, c);
                let comp_total = comp
                    .cache_read
                    .saturating_add(comp.input)
                    .saturating_add(comp.output)
                    .saturating_add(comp.cache_write)
                    .max(1) as f64;
                body = body
                    .push(tf_bar)
                    .push(
                        row![
                            stat(tf.title(), value(win.tokens), c),
                            stat(
                                &format!("Avg / {unit_short}"),
                                if known {
                                    format!("{}/{unit_short}", amount(avg))
                                } else {
                                    "—".into()
                                },
                                c
                            ),
                            stat(
                                &format!("Peak / {unit_short}"),
                                if known { amount(peak) } else { "—".into() },
                                c
                            ),
                            stat(
                                "Live tok/min",
                                if known && m.fresh(now) {
                                    rate(m.velocity)
                                } else {
                                    "—".into()
                                },
                                c
                            )
                        ]
                        .spacing(10),
                    )
                    .push(chart_controls)
                    .push(chart_row)
                    .push(row![
                        Space::new().width(50),
                        text(x_l).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(x_m).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(x_r).size(10).color(c.muted),
                    ]);
                if win.tokens == 0 {
                    let other_window = trogdor::analytics::Timeframe::ALL
                        .into_iter()
                        .filter(|&cand| cand != tf)
                        .find_map(|cand| {
                            let t = m.window(cand).tokens;
                            (t > 0).then_some((cand, t))
                        });
                    if let Some((other_tf, other_tok)) = other_window {
                        body = body.push(appearance::sub_card(
                            row![
                                text(format!(
                                    "No usage in {} · {} recorded in {}",
                                    tf.short_label(),
                                    amount(other_tok),
                                    other_tf.title().to_lowercase()
                                ))
                                .size(12)
                                .color(c.muted)
                                .width(Fill),
                                button(
                                    text(format!("View {}", other_tf.short_label()))
                                        .size(11)
                                        .font(appearance::font_semibold())
                                )
                                .padding([5, 10])
                                .style(secondary)
                                .on_press(Message::AccountTimeframe(other_tf)),
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                            c,
                        ));
                    } else {
                        let provider_unassigned_24h = self
                            .usage_snapshot_arc()
                            .and_then(|snap| {
                                snap.providers
                                    .iter()
                                    .find(|p| p.harness == a.harness)
                                    .map(|p| p.unassigned_tokens_24h)
                            })
                            .unwrap_or(0);
                        if provider_unassigned_24h > 0 {
                            let pname = provider_name(&a.harness);
                            body = body.push(appearance::sub_card(
                                row![
                                    text(format!(
                                        "{} in shared {pname} logs without single-account attribution.",
                                        amount(provider_unassigned_24h)
                                    ))
                                    .size(12)
                                    .color(c.muted)
                                    .width(Fill),
                                    button(
                                        text(format!("View all {pname} usage"))
                                            .size(11)
                                            .font(appearance::font_semibold())
                                    )
                                    .padding([5, 10])
                                    .style(secondary)
                                    .on_press(Message::ViewProviderUsage(a.harness.clone())),
                                ]
                                .spacing(10)
                                .align_y(Alignment::Center),
                                c,
                            ));
                        }
                    }
                }
                body = body
                    .push(charts::stacked_bar_titled(
                        &[
                            (
                                c.positive,
                                comp.cache_read as f32,
                                format!(
                                    "Cache read · {} ({:.0}%)",
                                    amount(comp.cache_read),
                                    comp.cache_read as f64 / comp_total * 100.0
                                ),
                            ),
                            (
                                c.accent,
                                comp.input as f32,
                                format!(
                                    "Input · {} ({:.0}%)",
                                    amount(comp.input),
                                    comp.input as f64 / comp_total * 100.0
                                ),
                            ),
                            (
                                out_col,
                                comp.output as f32,
                                format!(
                                    "Output · {} ({:.0}%)",
                                    amount(comp.output),
                                    comp.output as f64 / comp_total * 100.0
                                ),
                            ),
                            (
                                c.muted,
                                comp.cache_write as f32,
                                format!(
                                    "Cache write · {} ({:.0}%)",
                                    amount(comp.cache_write),
                                    comp.cache_write as f64 / comp_total * 100.0
                                ),
                            ),
                        ],
                        10.,
                        c,
                    ))
                    .push(
                        text(format!(
                            "{} mix: input {} · output {} · cached {} · reasoning {} · {} {} · {} {}",
                            tf.short_label(),
                            amount(comp.input),
                            amount(comp.output),
                            amount(comp.cache_read),
                            amount(comp.reasoning),
                            win.turns,
                            if win.turns == 1 { "turn" } else { "turns" },
                            win.sessions,
                            if win.sessions == 1 {
                                "session"
                            } else {
                                "sessions"
                            }
                        ))
                        .size(11)
                        .color(c.muted),
                    );
                let api_usd = if win.estimated_api_usd.is_finite() && win.estimated_api_usd > 0.0 {
                    win.estimated_api_usd
                } else {
                    0.0
                };
                let saved_usd = if win.cache_savings_usd.is_finite() && win.cache_savings_usd > 0.0
                {
                    win.cache_savings_usd
                } else {
                    0.0
                };
                if api_usd > 0.0 || saved_usd > 0.0 {
                    body = body.push(
                        text(format!(
                            "{} API-value estimate ${:.4} · cache savings ${:.4}",
                            tf.short_label(),
                            api_usd,
                            saved_usd
                        ))
                        .size(11)
                        .color(c.positive),
                    );
                }
            }
            Detail::Limits => {
                let effective_standby_secs = self
                    .refresh
                    .get(&a.harness)
                    .quota_secs
                    .max(self.standby_quota_secs);
                let now = now_ms();
                let quota_class = classify_quota(a, now);
                let is_fresh_quota = matches!(quota_class, QuotaDisplayState::Fresh(_));
                let is_standby_quota = matches!(quota_class, QuotaDisplayState::Standby(_));
                let mut extra_cards: Vec<Element<'_, Message>> = Vec::new();
                let reset_avail = account_reset_availability(
                    a,
                    Some(&self.reset_tracker_cache),
                    is_fresh_quota,
                    is_standby_quota,
                    now,
                );
                {
                    let badge_col = if reset_avail.positive {
                        c.positive
                    } else {
                        c.muted
                    };
                    let mut rc_col = column![
                        row![
                            text("Provider resets available")
                                .size(14)
                                .font(appearance::font_semibold())
                                .width(Fill),
                            appearance::status_pill(reset_avail.detail_pill.clone(), badge_col, c),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(6);
                    if let Some(rc) = &a.reset_credits {
                        let (eff_count, unexpired) = effective_reset_credits(rc, now);
                        let avail_items: Vec<_> = unexpired.into_iter().take(3).collect();
                        if avail_items.is_empty() {
                            rc_col = rc_col.push(
                                text(if eff_count == 0 {
                                    "No unused quota reset credits remaining on this account."
                                        .to_string()
                                } else {
                                    format!(
                                        "{eff_count} reset {} available; open {} to redeem manually.",
                                        if eff_count == 1 { "credit" } else { "credits" },
                                        provider_name(&a.harness)
                                    )
                                })
                                .size(12)
                                .color(c.muted),
                            );
                        } else {
                            for item in avail_items {
                                let item_dot = if is_fresh_quota { c.positive } else { c.muted };
                                let exp = match item.expires_at_ms {
                                    Some(t) if t > now => format!(
                                        "Expires in {}",
                                        monitoring::compact_duration(t.saturating_sub(now))
                                    ),
                                    Some(_) => "Expired".into(),
                                    None => "No expiry reported".into(),
                                };
                                let item_label = match item.remaining_count.filter(|&n| n > 1) {
                                    Some(n) => format!("{} (×{n})", compact(&item.title, 28)),
                                    None => compact(&item.title, 34),
                                };
                                rc_col = rc_col.push(
                                    row![
                                        appearance::status_dot(item_dot, 6.0),
                                        text(item_label).size(12).color(c.ink).width(Fill),
                                        text(exp).size(11).font(Font::MONOSPACE).color(c.muted),
                                    ]
                                    .spacing(8)
                                    .align_y(Alignment::Center),
                                );
                            }
                        }
                    } else if !reset_avail.active_banked_events.is_empty() {
                        for ev in reset_avail.active_banked_events.iter().take(3) {
                            let exp = match ev.usable_until_ms {
                                Some(t) if t > now => format!(
                                    "Expires in {}",
                                    monitoring::compact_duration(t.saturating_sub(now))
                                ),
                                _ => "Active".into(),
                            };
                            rc_col = rc_col.push(
                                row![
                                    appearance::status_dot(c.positive, 6.0),
                                    text(compact(&ev.scope, 34))
                                        .size(12)
                                        .color(c.ink)
                                        .width(Fill),
                                    text(exp).size(11).font(Font::MONOSPACE).color(c.muted),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            );
                        }
                        rc_col = rc_col.push(
                            text(format!(
                                "Provider-wide banked reset reported by {} · verify account eligibility before use.",
                                reset_avail.active_banked_events[0].source_label
                            ))
                            .size(11)
                            .color(c.muted),
                        );
                    } else {
                        rc_col =
                            rc_col.push(text(reset_avail.tooltip.clone()).size(12).color(c.muted));
                    }
                    rc_col = rc_col.push(
                        text("Read-only · never redeemed automatically")
                            .size(11)
                            .color(c.muted),
                    );
                    extra_cards.push(
                        container(rc_col)
                            .padding(14)
                            .width(Fill)
                            .style(move |_| container::Style {
                                background: Some(c.raised.into()),
                                border: iced::Border {
                                    color: c.line,
                                    width: 1.,
                                    radius: 8.into(),
                                },
                                ..Default::default()
                            })
                            .into(),
                    );
                }
                if let Some(eu) = a.extra_usage.as_ref().filter(|e| e.is_enabled) {
                    let util = sanitize_pct(eu.utilization_pct);
                    let val = match util {
                        Some(u) if is_fresh_quota || is_standby_quota => {
                            format!("{:.1}% remaining", (100.0 - u).clamp(0.0, 100.0))
                        }
                        Some(_) => "Refresh needed".into(),
                        None => "Enabled".into(),
                    };
                    let badge = if is_fresh_quota {
                        Some("Extra usage")
                    } else if is_standby_quota {
                        Some("Standby")
                    } else {
                        Some("Last known")
                    };
                    let legend = match (
                        sanitize_nonneg(eu.used_credits),
                        sanitize_nonneg(eu.monthly_limit),
                    ) {
                        (Some(used), Some(lim)) => format!("{used:.2} / {lim:.2} credits used"),
                        (Some(used), None) => format!("{used:.2} credits used"),
                        _ => "Extra usage overage enabled".into(),
                    };
                    extra_cards.push(capacity_card_with_badge(
                        "Extra usage overage",
                        util,
                        val,
                        badge,
                        legend,
                        "Read-only · reported by Claude usage endpoint".into(),
                        is_fresh_quota,
                        c,
                    ));
                }
                body = column![quota_cards(a, effective_standby_secs, extra_cards, c)].spacing(12);
                let mut plan_row = row![
                    text(format!(
                        "Plan: {} · {}",
                        a.plan_type.as_deref().unwrap_or("Not reported"),
                        if a.vendor_source.is_empty() {
                            "Quota source unavailable"
                        } else {
                            &a.vendor_source
                        }
                    ))
                    .size(12)
                    .color(c.muted)
                    .width(Fill)
                ]
                .spacing(10)
                .align_y(Alignment::Center);
                let is_403 = trogdor::quota::is_quota_forbidden(&a.quota_status);
                let is_refresh_pending =
                    trogdor::quota::is_antigravity_refresh_pending(&a.quota_status);
                let is_private_authenticated = !owner
                    && (self
                        .private_account_auth_ready(&a.id)
                        .is_some_and(|acct| acct.authenticated)
                        || is_refresh_pending);
                let primary_limits = primary_quota_limits(a);
                let healthy_standby = a.quota_status == "standby_daily"
                    && !primary_limits.is_empty()
                    && primary_limits.iter().all(|l| !l.unconfirmed)
                    && !has_elapsed_primary_reset(a, now);
                let unconfirmed_limits =
                    !healthy_standby && !primary_limits.iter().any(|l| l.fresh(now));
                let recovery_plan = limits_recovery_plan(
                    owner,
                    unconfirmed_limits,
                    is_private_authenticated,
                    is_403,
                    is_refresh_pending,
                    self.quota_polling,
                    &a.quota_status,
                );
                if matches!(
                    a.harness.as_str(),
                    "claude" | "codex" | "antigravity" | "gemini" | "copilot" | "grok"
                ) {
                    if Self::can_authorize_account_keychain(a) {
                        let authorizing = self
                            .quota_authorizing
                            .as_ref()
                            .is_some_and(|(who, key)| *who == owner && key == &a.key);
                        plan_row = plan_row.push(
                            button(if authorizing {
                                "Waiting for macOS…"
                            } else {
                                "Allow Keychain access"
                            })
                            .style(if trogdor::quota::needs_keychain_access(&a.quota_status) {
                                primary
                            } else {
                                secondary
                            })
                            .padding([6, 12])
                            .on_press_maybe(
                                (!self.quota_polling)
                                    .then(|| Message::AuthorizeQuotaAccess(owner, a.key.clone())),
                            ),
                        );
                    }
                    if a.harness == "claude" && trogdor::quota::needs_native_claude(&a.quota_status)
                    {
                        plan_row = plan_row.push(
                            button("Open Claude")
                                .style(primary)
                                .padding([6, 12])
                                .on_press_maybe(
                                    (!self.busy && !self.quota_polling)
                                        .then(|| Message::OpenNativeClaude(owner, a.key.clone())),
                                ),
                        );
                    }
                    if recovery_plan.show_plan_row_check_quota {
                        plan_row = plan_row.push(
                            button(if self.quota_polling {
                                "Checking…"
                            } else {
                                "Check quota now"
                            })
                            .style(secondary)
                            .padding([6, 12])
                            .on_press_maybe(
                                (!self.quota_polling)
                                    .then(|| Message::CheckAccountQuota(owner, a.key.clone())),
                            ),
                        );
                    }
                }
                body = body.push(plan_row);
                let state_note = quota_state(a, effective_standby_secs, now)
                    .filter(|_| !recovery_plan.suppress_state_note);
                if let Some(note) = &state_note {
                    body = body.push(text(note.clone()).size(12).color(c.muted));
                }
                if let Some(summary) = &a.quota_summary {
                    body = body.push(text(summary).size(12));
                }
                if !a.limits.iter().any(|l| !l.local_budget)
                    && let Some(used) = a.cached_quota.and_then(valid_quota_pct)
                {
                    body = body.push(capacity_card(
                        "Cached account aggregate",
                        Some(f64::from(used)),
                        "Unverified".into(),
                        format!("{used:.1}% last reported · not a subscription window"),
                        "Original observation time unavailable; refresh required".into(),
                        false,
                        c,
                    ));
                }
                if unconfirmed_limits {
                    if !owner {
                        let waiting = self.is_waiting_auth(&a.id);
                        let (guidance, guidance_color) = private_limits_guidance(
                            is_private_authenticated,
                            waiting,
                            is_403,
                            is_refresh_pending,
                            self.quota_polling,
                            c,
                        );
                        body = body.push(text(guidance).size(13).color(guidance_color));
                        let mut actions = row![].spacing(8).align_y(Alignment::Center);
                        if is_private_authenticated {
                            if recovery_plan.show_launch_cli_action {
                                if trogdor::shim::ShimTool::parse(&a.harness).is_some() {
                                    let can_launch = !self.account_launching
                                        && !self.args.demo
                                        && self.args.capture.is_none();
                                    let full_key = format!("private:{}", a.key);
                                    let launch_tip = if is_refresh_pending {
                                        "Open this profile in a new terminal to refresh Antigravity's 60m session token."
                                    } else {
                                        "Open this profile in a new terminal to finish first-run setup or terms."
                                    };
                                    actions =
                                        actions.push(appearance::tip(
                                            button(
                                                text(if self.account_launching {
                                                    "Opening…"
                                                } else {
                                                    "Launch CLI"
                                                })
                                                .size(12)
                                                .font(appearance::font_semibold()),
                                            )
                                            .style(primary)
                                            .padding([8, 12])
                                            .on_press_maybe(can_launch.then(|| {
                                                Message::AccountLaunch(
                                                    full_key,
                                                    trogdor::account_launch::LaunchKind::Cli,
                                                )
                                            })),
                                            launch_tip,
                                            tooltip::Position::Bottom,
                                            c,
                                        ));
                                }
                                actions = actions.push(
                                    button(if self.quota_polling {
                                        "Checking…"
                                    } else {
                                        "Check quota now"
                                    })
                                    .style(secondary)
                                    .padding([8, 12])
                                    .on_press_maybe(
                                        (!self.quota_polling).then(|| {
                                            Message::CheckAccountQuota(owner, a.key.clone())
                                        }),
                                    ),
                                );
                            } else if recovery_plan.show_actions_check_quota {
                                actions = actions.push(
                                    button("Check quota now")
                                        .style(primary)
                                        .padding([8, 12])
                                        .on_press(Message::CheckAccountQuota(owner, a.key.clone())),
                                );
                            }
                            actions = actions.push(
                                button("Profile sign-in & controls")
                                    .style(secondary)
                                    .padding([8, 12])
                                    .on_press(Message::AccountTab(Detail::Routing)),
                            );
                        } else if waiting {
                            let blocker = self.add_account_blocker();
                            let verify_btn: Element<'a, Message> = button(
                                text(if self.busy {
                                    "Verifying…"
                                } else {
                                    "Verify sign-in"
                                })
                                .size(12)
                                .font(appearance::font_semibold()),
                            )
                            .style(primary)
                            .padding([8, 12])
                            .on_press_maybe(
                                blocker.is_none().then(|| Message::VerifyAuth(a.id.clone())),
                            )
                            .into();
                            let verify_el = if let Some(reason) = blocker {
                                appearance::tip_styled(
                                    verify_btn,
                                    reason,
                                    tooltip::Position::Bottom,
                                    c.warning,
                                    360.0,
                                    c,
                                )
                            } else {
                                verify_btn
                            };
                            actions = actions.push(verify_el).push(
                                button("Profile sign-in & controls")
                                    .style(secondary)
                                    .padding([8, 12])
                                    .on_press(Message::AccountTab(Detail::Routing)),
                            );
                        } else {
                            actions = actions.push(
                                button("Profile sign-in & controls")
                                    .style(primary)
                                    .padding([8, 12])
                                    .on_press(Message::AccountTab(Detail::Routing)),
                            );
                        }
                        body = body.push(actions);
                    } else if is_refresh_pending
                        || is_403
                        || trogdor::quota::needs_reauth(&a.quota_status)
                    {
                        let is_missing_profile =
                            a.quota_status.contains("Profile folder does not exist");
                        let guidance = if is_missing_profile {
                            "Profile folder does not exist on disk yet. Click Launch CLI to create this isolated profile and sign in, then Check quota now."
                        } else if is_refresh_pending {
                            ANTIGRAVITY_REFRESH_PENDING_GUIDANCE
                        } else if is_403 {
                            "Signed in — provider returned HTTP 403 for quota. Click Launch CLI once to complete first-run setup/terms, then Check quota now."
                        } else {
                            "Authentication expired or sign-in required. Click Launch CLI to re-authenticate this profile; Trogdor will re-check automatically."
                        };
                        let launch_tip = if is_missing_profile {
                            "Create this isolated profile directory and open its CLI in a new terminal to sign in."
                        } else if is_refresh_pending {
                            "Open this profile in a new terminal to refresh Antigravity's 60m session token."
                        } else if is_403 {
                            "Open this profile in a new terminal to finish first-run setup or terms."
                        } else {
                            "Open this isolated profile in a new terminal to re-authenticate."
                        };
                        body = body.push(text(guidance).size(13).color(c.warning));
                        let mut actions = row![].spacing(8).align_y(Alignment::Center);
                        if trogdor::shim::ShimTool::parse(&a.harness).is_some() {
                            let can_launch = !self.account_launching
                                && !self.args.demo
                                && self.args.capture.is_none();
                            let full_key = format!("crew:{}", a.key);
                            actions = actions.push(appearance::tip(
                                button(
                                    text(if self.account_launching {
                                        "Opening…"
                                    } else {
                                        "Launch CLI"
                                    })
                                    .size(12)
                                    .font(appearance::font_semibold()),
                                )
                                .style(primary)
                                .padding([8, 12])
                                .on_press_maybe(can_launch.then(|| {
                                    Message::AccountLaunch(
                                        full_key,
                                        trogdor::account_launch::LaunchKind::Cli,
                                    )
                                })),
                                launch_tip,
                                tooltip::Position::Bottom,
                                c,
                            ));
                        }
                        actions = actions.push(
                            button(if self.quota_polling {
                                "Checking…"
                            } else {
                                "Check quota now"
                            })
                            .style(secondary)
                            .padding([8, 12])
                            .on_press_maybe(
                                (!self.quota_polling)
                                    .then(|| Message::CheckAccountQuota(owner, a.key.clone())),
                            ),
                        );
                        body = body.push(actions);
                    } else if state_note.is_none() && a.quota_summary.is_none() {
                        body = body.push(
                            text(
                                "Check this account's native sign-in, then click Check quota now.",
                            )
                            .size(13)
                            .color(c.muted),
                        );
                    }
                }
            }
            Detail::Models => {
                let tf = self.account_timeframe;
                // Gate the 1h -> 5h fallback strictly to Crew-only snapshots so local logs never
                // mislabel 5h models as 1h; instead surface the nearest non-empty wider timeframe.
                let source_models = {
                    let wm = &m.window(tf).top_models;
                    if wm.is_empty() && tf == trogdor::analytics::Timeframe::Hour1 && m.from_crew {
                        &m.top_models
                    } else {
                        wm
                    }
                };
                let filter = self.model_filter.trim().to_lowercase();
                let models: Vec<_> = source_models
                    .iter()
                    .filter(|item| item.tokens > 0 && item.model.to_lowercase().contains(&filter))
                    .collect();
                let max_tok = models.iter().map(|x| x.tokens).max().unwrap_or(1).max(1);
                let total_tok: u64 = models
                    .iter()
                    .map(|x| x.tokens)
                    .fold(0u64, u64::saturating_add);
                let total_turns: u64 = models
                    .iter()
                    .map(|x| x.turns)
                    .fold(0u64, u64::saturating_add);
                let models_switcher = appearance::chart_switcher(
                    &[
                        (trogdor::model::ModelMixViz::Bars, "Bars"),
                        (trogdor::model::ModelMixViz::Donut, "Donut"),
                        (trogdor::model::ModelMixViz::Share, "Share"),
                    ],
                    self.charts.account_models,
                    Message::AccountModelsViz,
                    c,
                );
                let active_label = if !filter.is_empty() && source_models.len() != models.len() {
                    format!("{}/{}", models.len(), source_models.len())
                } else {
                    models.len().to_string()
                };
                let top_label = models.first().map_or_else(
                    || "—".into(),
                    |top| {
                        let pct = if total_tok > 0 {
                            top.tokens as f64 / total_tok as f64 * 100.0
                        } else {
                            0.0
                        };
                        format!("{} ({pct:.0}%)", compact(&top.model, 16))
                    },
                );
                let avg_turn_label = total_tok.checked_div(total_turns).map_or_else(
                    || "—".into(),
                    |avg| format!("{} ({}t)", amount(avg), total_turns),
                );

                body = body
                    .push(
                        row![
                            text(format!("Models · {}", tf.title().to_lowercase()))
                                .size(16)
                                .font(appearance::font_semibold())
                                .width(Fill),
                            models_switcher,
                            monitoring::timeframe_selector_with(tf, Message::AccountTimeframe, c,),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .push(
                        row![
                            stat("Active models", active_label, c),
                            stat("Top model", top_label, c),
                            stat(
                                &format!("{} tokens", tf.short_label()),
                                amount(total_tok),
                                c
                            ),
                            stat("Avg tok / turn", avg_turn_label, c),
                        ]
                        .spacing(10),
                    );

                if models.is_empty() {
                    let mut empty_col = column![].spacing(6).align_x(Alignment::Center);
                    if !filter.is_empty() {
                        empty_col = empty_col
                            .push(
                                text(format!(
                                    "No models match \"{}\"",
                                    compact(&self.model_filter, 40)
                                ))
                                .size(13)
                                .font(appearance::font_semibold()),
                            )
                            .push(
                                button(
                                    text("Clear filter")
                                        .size(11)
                                        .font(appearance::font_semibold()),
                                )
                                .padding([6, 12])
                                .style(secondary)
                                .on_press(Message::ModelFilter(String::new())),
                            );
                    } else if let Some((next_tf, count, tok)) = m.nearest_nonempty_models_window(tf)
                    {
                        empty_col = empty_col
                            .push(
                                text(format!("No models recorded in {}", tf.short_label()))
                                    .size(14)
                                    .font(appearance::font_semibold()),
                            )
                            .push(
                                text(format!(
                                    "{count} {} ({} tokens) recorded in {}",
                                    if count == 1 { "model" } else { "models" },
                                    amount(tok),
                                    next_tf.title().to_lowercase()
                                ))
                                .size(12)
                                .color(c.muted),
                            )
                            .push(
                                button(
                                    text(format!("Switch to {}", next_tf.short_label()))
                                        .size(11)
                                        .font(appearance::font_semibold()),
                                )
                                .padding([7, 14])
                                .style(secondary)
                                .on_press(Message::AccountTimeframe(next_tf)),
                            );
                    } else if a.coverage.contains("Partial") && m.last_activity.is_none() {
                        empty_col = empty_col
                            .push(
                                text("Indexing local history…")
                                    .size(13)
                                    .font(appearance::font_semibold()),
                            )
                            .push(text(&a.coverage).size(11).color(c.muted));
                    } else {
                        empty_col = empty_col
                            .push(
                                text("No attributed model usage recorded for this account yet.")
                                    .size(13)
                                    .color(c.muted),
                            )
                            .push(text(&a.coverage).size(11).color(c.muted));
                    }
                    body = body.push(appearance::sub_card(
                        container(empty_col)
                            .width(Fill)
                            .center_x(Fill)
                            .padding([12, 8]),
                        c,
                    ));
                } else {
                    // Build top-5 + "Other" rollup slice for clean hero visualizations.
                    let mut viz_items: Vec<(String, u64, u64, usize)> = Vec::new();
                    if models.len() <= 6 {
                        for (idx, item) in models.iter().enumerate() {
                            viz_items.push((item.model.clone(), item.tokens, item.turns, idx));
                        }
                    } else {
                        for (idx, item) in models.iter().take(5).enumerate() {
                            viz_items.push((item.model.clone(), item.tokens, item.turns, idx));
                        }
                        let other_tok: u64 = models
                            .iter()
                            .skip(5)
                            .map(|x| x.tokens)
                            .fold(0u64, u64::saturating_add);
                        let other_turns: u64 = models
                            .iter()
                            .skip(5)
                            .map(|x| x.turns)
                            .fold(0u64, u64::saturating_add);
                        viz_items.push((
                            format!("Other ({} models)", models.len() - 5),
                            other_tok,
                            other_turns,
                            5,
                        ));
                    }
                    let viz_max = viz_items.iter().map(|x| x.1).max().unwrap_or(1).max(1);
                    let hero_viz: Element<'_, Message> = match self.charts.account_models {
                        trogdor::model::ModelMixViz::Bars => {
                            let mut col = column![].spacing(8).width(Fill);
                            for (name, tok, turns, slot) in &viz_items {
                                let slot_col = charts::model_slot_color(*slot % 6, c);
                                let share = if total_tok > 0 {
                                    *tok as f64 / total_tok as f64 * 100.0
                                } else {
                                    0.0
                                };
                                let ratio = (*tok as f64 / viz_max as f64).clamp(0.0, 1.0) as f32;
                                let avg_t = *tok / (*turns).max(1);
                                col = col.push(
                                    column![
                                        row![
                                            appearance::status_dot(slot_col, 8.0),
                                            container(hint(compact(name, 46), name, c)).width(Fill),
                                            text(format!(
                                                "{} · {share:.0}% · {}t ({}/t)",
                                                amount(*tok),
                                                turns,
                                                amount(avg_t)
                                            ))
                                            .size(11)
                                            .font(Font::MONOSPACE),
                                        ]
                                        .spacing(8)
                                        .align_y(Alignment::Center),
                                        charts::rank_bar(ratio, slot_col, true, 10.0, c),
                                    ]
                                    .spacing(4),
                                );
                            }
                            col.into()
                        }
                        trogdor::model::ModelMixViz::Donut => {
                            let segs: Vec<(Color, f32)> = viz_items
                                .iter()
                                .map(|(_, tok, _, slot)| {
                                    (
                                        charts::model_slot_color(*slot % 6, c),
                                        if total_tok > 0 {
                                            (*tok as f64 / total_tok as f64) as f32
                                        } else {
                                            0.0
                                        },
                                    )
                                })
                                .collect();
                            let ring = container(
                                stack![
                                    shader(charts::DonutChart {
                                        segments: segs,
                                        theme: self.theme,
                                        colors: c,
                                    })
                                    .width(148)
                                    .height(148),
                                    container(
                                        column![
                                            text(amount(total_tok))
                                                .size(17)
                                                .font(appearance::font_mono_bold()),
                                            text(format!("{} tokens", tf.short_label()))
                                                .size(10)
                                                .color(c.muted),
                                        ]
                                        .align_x(Alignment::Center)
                                        .spacing(1),
                                    )
                                    .width(148)
                                    .height(148)
                                    .center_x(148)
                                    .center_y(148),
                                ]
                                .width(148)
                                .height(148),
                            )
                            .width(156)
                            .center_x(156);
                            let mut legend = column![].spacing(7).width(Fill);
                            for (name, tok, turns, slot) in &viz_items {
                                let slot_col = charts::model_slot_color(*slot % 6, c);
                                let share = if total_tok > 0 {
                                    *tok as f64 / total_tok as f64 * 100.0
                                } else {
                                    0.0
                                };
                                legend = legend.push(
                                    row![
                                        appearance::status_dot(slot_col, 8.0),
                                        container(hint(compact(name, 34), name, c)).width(Fill),
                                        text(format!("{share:.0}%"))
                                            .size(12)
                                            .font(appearance::font_mono_bold()),
                                        text(format!("{} · {}t", amount(*tok), turns))
                                            .size(11)
                                            .font(Font::MONOSPACE)
                                            .color(c.muted),
                                    ]
                                    .spacing(8)
                                    .align_y(Alignment::Center),
                                );
                            }
                            row![ring, legend]
                                .spacing(16)
                                .align_y(Alignment::Center)
                                .width(Fill)
                                .into()
                        }
                        trogdor::model::ModelMixViz::Share => {
                            let segs: Vec<(Color, f32, String)> = viz_items
                                .iter()
                                .map(|(name, tok, turns, slot)| {
                                    let share = if total_tok > 0 {
                                        *tok as f64 / total_tok as f64 * 100.0
                                    } else {
                                        0.0
                                    };
                                    (
                                        charts::model_slot_color(*slot % 6, c),
                                        *tok as f32,
                                        format!(
                                            "{} · {} ({share:.0}%) · {turns} {}",
                                            compact(name, 48),
                                            amount(*tok),
                                            if *turns == 1 { "turn" } else { "turns" }
                                        ),
                                    )
                                })
                                .collect();
                            let mut grid = column![charts::stacked_bar_titled(&segs, 22.0, c)]
                                .spacing(10)
                                .width(Fill);
                            for pair in viz_items.chunks(2) {
                                let mut line = row![].spacing(8).width(Fill);
                                for (name, tok, turns, slot) in pair {
                                    let slot_col = charts::model_slot_color(*slot % 6, c);
                                    let share = if total_tok > 0 {
                                        *tok as f64 / total_tok as f64 * 100.0
                                    } else {
                                        0.0
                                    };
                                    let avg_t = *tok / (*turns).max(1);
                                    let chip = appearance::well_box(
                                        column![
                                            row![
                                                appearance::status_dot(slot_col, 8.0),
                                                container(hint(compact(name, 26), name, c))
                                                    .width(Fill),
                                                text(format!("{share:.0}%"))
                                                    .size(12)
                                                    .font(appearance::font_mono_bold()),
                                            ]
                                            .spacing(6)
                                            .align_y(Alignment::Center),
                                            text(format!(
                                                "{} · {} {} · {}/turn",
                                                amount(*tok),
                                                turns,
                                                if *turns == 1 { "turn" } else { "turns" },
                                                amount(avg_t)
                                            ))
                                            .size(10)
                                            .font(Font::MONOSPACE)
                                            .color(c.muted),
                                        ]
                                        .spacing(3),
                                        c,
                                    )
                                    .width(Length::FillPortion(1));
                                    line = line.push(chip);
                                }
                                if pair.len() == 1 {
                                    line = line.push(Space::new().width(Length::FillPortion(1)));
                                }
                                grid = grid.push(line);
                            }
                            grid.into()
                        }
                    };
                    body = body.push(appearance::sub_card(hero_viz, c));
                }

                // Searchable full model detail table when filtering or when >6 models roll into "Other".
                if source_models.len() > 3 || !filter.is_empty() {
                    body = body.push(
                        text_input("Find a model…", &self.model_filter)
                            .on_input(Message::ModelFilter)
                            .padding(9),
                    );
                }
                if models.len() > 6 || !filter.is_empty() {
                    let range = page_range(self.model_page, models.len(), 5);
                    for (idx, model) in models
                        .iter()
                        .skip(range.start)
                        .take(range.len())
                        .enumerate()
                    {
                        let slot_col = charts::model_slot_color((range.start + idx) % 6, c);
                        let share = if total_tok > 0 {
                            model.tokens as f64 / total_tok as f64 * 100.0
                        } else {
                            0.0
                        };
                        let ratio = (model.tokens as f64 / max_tok as f64).clamp(0.0, 1.0) as f32;
                        body = body.push(
                            column![
                                row![
                                    appearance::status_dot(slot_col, 7.0),
                                    container(hint(compact(&model.model, 52), &model.model, c))
                                        .width(Fill),
                                    text(format!(
                                        "{} · {:.0}% · {} turns",
                                        amount(model.tokens),
                                        share,
                                        model.turns
                                    ))
                                    .size(12)
                                    .font(Font::MONOSPACE)
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                                charts::rank_bar(ratio, slot_col, true, 5.0, c),
                            ]
                            .spacing(4),
                        );
                    }
                    if models.len() > 5 {
                        body = body.push(super::views::pager_for_monitor(
                            range.start / 5,
                            models.len(),
                            5,
                            Message::ModelPage,
                            c,
                        ));
                    }
                }
            }
            Detail::Routing => {
                if !owner
                    && self.routing_mode() == RoutingMode::Standalone
                    && let Some(view) = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.accounts.iter().find(|v| v.account.id == a.id))
                {
                    let left = scrollable(
                        self.account_details_overview(owner, a, true, c)
                            .padding(iced::Padding {
                                top: 0.,
                                right: 16.,
                                bottom: 0.,
                                left: 4.,
                            }),
                    )
                    .width(Fill)
                    .height(Fill);
                    return row![
                        panel(left, c).width(Fill).height(Fill),
                        container(self.account_detail(view, c))
                            .width(332)
                            .height(Fill),
                    ]
                    .spacing(12)
                    .height(Fill)
                    .into();
                }
                if !owner {
                    body = body.push(self.private_account_auth_card(a, c));
                }
                body = body.push(self.account_details_overview(owner, a, false, c));
            }
        }
        scrollable(body.padding(iced::Padding {
            top: 0.,
            right: 24.,
            bottom: 0.,
            left: 8.,
        }))
        .width(Fill)
        .height(Fill)
        .into()
    }

    fn private_account_auth_card<'a>(
        &'a self,
        a: &'a crew::Account,
        c: Colors,
    ) -> Element<'a, Message> {
        let private_acct = self.private_account_auth_ready(&a.id);
        let is_refresh_pending = trogdor::quota::is_antigravity_refresh_pending(&a.quota_status);
        let authenticated =
            private_acct.is_some_and(|acct| acct.authenticated) || is_refresh_pending;
        let waiting = self.is_waiting_auth(&a.id);
        let auth_detail = self.private_auth_detail(&a.id);
        let is_403 = trogdor::quota::is_quota_forbidden(&a.quota_status);
        let card_state = private_auth_card_state(
            private_acct.is_some(),
            authenticated,
            waiting,
            is_403,
            is_refresh_pending,
            c,
        );
        let needs_cli_recovery = is_refresh_pending || (authenticated && is_403);
        let blocker = self.add_account_blocker();
        let can_act = blocker.is_none();
        let wrap_if_blocked = |btn: Element<'a, Message>| -> Element<'a, Message> {
            if let Some(reason) = &blocker {
                appearance::tip_styled(
                    btn,
                    reason.clone(),
                    tooltip::Position::Bottom,
                    c.warning,
                    360.0,
                    c,
                )
            } else {
                btn
            }
        };
        let bounded_detail = |msg: &str, color: Color| -> Element<'a, Message> {
            let short = compact(msg, 180);
            let txt = text(short).size(11).color(color);
            if msg.chars().count() > 180 {
                appearance::tip(txt, msg.to_string(), tooltip::Position::Bottom, c)
            } else {
                txt.into()
            }
        };
        let launch_btn = wrap_if_blocked(
            button(
                text("Launch sign-in")
                    .size(12)
                    .font(appearance::font_semibold()),
            )
            .padding([8, 12])
            .style(if authenticated || waiting {
                secondary
            } else {
                primary
            })
            .on_press_maybe(can_act.then(|| Message::LaunchLogin(a.id.clone())))
            .into(),
        );
        let verify_btn = wrap_if_blocked(
            button(
                text(if self.busy {
                    "Verifying…"
                } else {
                    "Verify sign-in"
                })
                .size(12),
            )
            .padding([8, 12])
            .style(if waiting && !authenticated {
                primary
            } else {
                secondary
            })
            .on_press_maybe(can_act.then(|| Message::VerifyAuth(a.id.clone())))
            .into(),
        );
        let copy_btn = wrap_if_blocked(
            button(text("Copy cmd").size(12))
                .padding([8, 12])
                .style(secondary)
                .on_press_maybe(can_act.then(|| Message::Login(a.id.clone())))
                .into(),
        );
        let mut actions = row![].spacing(8).align_y(Alignment::Center);
        if needs_cli_recovery && trogdor::shim::ShimTool::parse(&a.harness).is_some() {
            let can_launch =
                !self.account_launching && !self.args.demo && self.args.capture.is_none();
            let full_key = format!("private:{}", a.key);
            let launch_tip = if is_refresh_pending {
                "Open this profile in a new terminal to refresh Antigravity's 60m session token."
            } else {
                "Open this profile in a new terminal to finish first-run onboarding/terms."
            };
            actions = actions.push(appearance::tip(
                button(
                    text(if self.account_launching {
                        "Opening…"
                    } else {
                        "Launch CLI"
                    })
                    .size(12)
                    .font(appearance::font_semibold()),
                )
                .padding([8, 12])
                .style(primary)
                .on_press_maybe(can_launch.then(|| {
                    Message::AccountLaunch(full_key, trogdor::account_launch::LaunchKind::Cli)
                })),
                launch_tip,
                tooltip::Position::Bottom,
                c,
            ));
        }
        actions = actions.push(launch_btn).push(verify_btn).push(copy_btn);
        let subtitle_el: Element<'a, Message> = if needs_cli_recovery {
            row![
                appearance::status_dot(c.warning, 7.0),
                text(card_state.subtitle).size(11).color(c.warning),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        } else {
            text(card_state.subtitle).size(11).color(c.muted).into()
        };
        let mut card = column![
            row![
                appearance::kicker("Trogdor profile sign-in", c),
                Space::new().width(Fill),
                appearance::status_pill(card_state.pill_label, card_state.pill_color, c),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            subtitle_el,
        ]
        .spacing(8);
        if let Some(v) = auth_detail {
            let (dot_col, txt_col) = if v.authenticated && !v.expired {
                (c.positive, c.ink)
            } else if v.authenticated {
                (c.accent, c.ink)
            } else if v.expired {
                (c.negative, c.negative)
            } else {
                (c.warning, c.warning)
            };
            card = card.push(
                row![
                    appearance::status_dot(dot_col, 7.0),
                    bounded_detail(&v.detail, txt_col),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        card = card.push(actions);
        if let Some(reason) = &blocker {
            card = card.push(
                row![
                    appearance::status_dot(c.warning, 7.0),
                    text(compact(reason, 180)).size(11).color(c.warning),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        appearance::sub_card(card, c).padding([12, 14]).into()
    }

    fn account_details_overview<'a>(
        &'a self,
        owner: bool,
        a: &'a crew::Account,
        compact_split: bool,
        c: Colors,
    ) -> iced::widget::Container<'a, Message> {
        let now = now_ms();
        let m = &a.metrics;
        let tf = self.usage_timeframe;
        let win = m.window(tf);
        let comp = &win.composition;
        let comp_total = comp
            .cache_read
            .saturating_add(comp.input)
            .saturating_add(comp.output)
            .saturating_add(comp.cache_write);
        let out_col = charts::model_slot_color(2, c);
        let provider_limits: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
        let quota_state_class = classify_quota(a, now);
        let policy_thresh = self
            .snapshot
            .as_ref()
            .map(|s| s.policy.threshold_pct as f32);

        let health_clean = compact(&a.health, 28);
        let health_col = match health_clean.to_lowercase().as_str() {
            "healthy" | "ready" | "active" | "ok" => c.positive,
            "degraded" | "warning" | "stale" | "standby" | "missing" => c.warning,
            "limited" | "exhausted" | "error" | "blocked" => c.negative,
            _ => c.muted,
        };
        let full_key = format!("{}:{}", if owner { "crew" } else { "private" }, a.key);
        let tool = trogdor::shim::ShimTool::parse(&a.harness);
        let is_active = self.is_account_active_role(tool, &full_key, a, !owner, now);
        let active_col = if is_active { c.positive } else { c.muted };
        let strategy_clean = compact(&a.strategy, 32);
        let strategy_label = if strategy_clean.trim().is_empty() {
            "Default strategy"
        } else {
            strategy_clean.as_str()
        };

        let subtitle = match a.account_org.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(org) => format!(
                "{} · {} · {}",
                compact(&a.id, 30),
                provider_name(&a.harness),
                compact(org, 36)
            ),
            None => format!("{} · {}", compact(&a.id, 36), provider_name(&a.harness)),
        };

        // 1. Identity & Readiness Strip
        let identity_row = row![
            column![
                text(if owner {
                    "Crew-managed account"
                } else {
                    "Trogdor private profile"
                })
                .size(16)
                .font(appearance::font_semibold()),
                text(subtitle).size(11).font(Font::MONOSPACE).color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            appearance::status_pill(
                if health_clean.is_empty() {
                    "Unknown"
                } else {
                    health_clean.as_str()
                },
                health_col,
                c,
            ),
            appearance::status_pill(if is_active { "Active" } else { "Standby" }, active_col, c),
            appearance::pill(strategy_label, c.ink, c.raised, c.border_subtle),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        // 2. Hero KPI Strip (4-up row in full width, 2x2 grid in Standalone split pane)
        let headroom_val = match classify_quota(a, now) {
            QuotaDisplayState::Fresh(p) => format!("{:.0}% left", (100.0 - p).clamp(0.0, 100.0)),
            QuotaDisplayState::Standby(p) => {
                format!("{:.0}% standby", (100.0 - p).clamp(0.0, 100.0))
            }
            QuotaDisplayState::Stale(_) => "Stale".into(),
            QuotaDisplayState::Unconfirmed => "Unverified".into(),
        };
        let api_val_opt = a
            .estimated_api_usd
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| {
                (win.estimated_api_usd.is_finite() && win.estimated_api_usd > 0.0)
                    .then_some(win.estimated_api_usd)
            });
        let saved_usd = if win.cache_savings_usd.is_finite() && win.cache_savings_usd > 0.0 {
            win.cache_savings_usd
        } else {
            0.0
        };
        let api_kpi_text = format_usd_compact(api_val_opt);
        let cache_hit_label = comp
            .cache_hit()
            .or_else(|| m.cache_hit())
            .map_or_else(|| "—".into(), |h| format!("{h:.0}%"));
        let kpi_strip: Element<'_, Message> = if compact_split {
            column![
                row![
                    stat("Quota headroom", headroom_val.clone(), c),
                    stat("Live sessions", a.active_sessions.to_string(), c),
                ]
                .spacing(8),
                row![
                    stat("Est. API value", api_kpi_text.clone(), c),
                    stat("Cache hit", cache_hit_label.clone(), c),
                ]
                .spacing(8),
            ]
            .spacing(8)
            .into()
        } else {
            row![
                stat("Quota headroom", headroom_val.clone(), c),
                stat("Live sessions", a.active_sessions.to_string(), c),
                stat("Est. API value", api_kpi_text, c),
                stat("Cache hit", cache_hit_label.clone(), c),
            ]
            .spacing(10)
            .into()
        };

        // 3. Switchable Account Telemetry Visualization Card (`Bars | Gauges | Breakdown`)
        let details_switcher = appearance::chart_switcher(
            &[
                (trogdor::model::AccountDetailsViz::Bars, "Bars"),
                (trogdor::model::AccountDetailsViz::Gauges, "Gauges"),
                (trogdor::model::AccountDetailsViz::Breakdown, "Breakdown"),
            ],
            self.charts.account_details,
            Message::AccountDetailsViz,
            c,
        );
        let viz_header = row![
            text("Capacity, mix & value")
                .size(13)
                .font(appearance::font_semibold())
                .width(Fill),
            details_switcher,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let viz_body: Element<'_, Message> = match self.charts.account_details {
            trogdor::model::AccountDetailsViz::Bars => {
                let mut col = column![].spacing(10).width(Fill);
                // Sub-block 1: Quota windows vs routing threshold
                let mut q_head = row![
                    appearance::kicker(
                        if policy_thresh.is_some() {
                            "Quota windows vs routing threshold"
                        } else {
                            "Quota windows"
                        },
                        c,
                    ),
                    Space::new().width(Fill),
                ]
                .align_y(Alignment::Center);
                if let Some(t) = policy_thresh {
                    q_head = q_head.push(
                        text(format!("Switch at {t:.0}%"))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.warning),
                    );
                }
                let mut q_col = column![q_head].spacing(6);
                if !provider_limits.is_empty() {
                    for lim in &provider_limits {
                        let fresh = lim.fresh(now);
                        let standby = !fresh
                            && !lim.unconfirmed
                            && a.quota_status == "standby_daily"
                            && lim.reset_at.filter(|&r| r > 0).is_none_or(|r| r > now);
                        let valid_pct = valid_quota_pct(lim.used_pct);
                        let (val_text, val_col) = match valid_pct {
                            Some(used) => (
                                format!("{used:.0}% used"),
                                if fresh {
                                    appearance::semantic_quota_color(used, c.accent, c)
                                } else {
                                    c.muted
                                },
                            ),
                            None => ("Not available".into(), c.muted),
                        };
                        q_col = q_col.push(
                            column![
                                row![
                                    text(compact(&lim.label, 36))
                                        .size(12)
                                        .font(appearance::font_semibold()),
                                    text(format!(
                                        "· {} · {}",
                                        if fresh {
                                            "fresh"
                                        } else if standby {
                                            "standby"
                                        } else {
                                            "stale"
                                        },
                                        reset(lim.reset_at, now)
                                    ))
                                    .size(10)
                                    .color(c.muted)
                                    .width(Fill),
                                    text(val_text)
                                        .size(11)
                                        .font(appearance::font_mono_bold())
                                        .color(val_col),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                                charts::threshold_bar(valid_pct, policy_thresh, fresh, 8.0, c,),
                            ]
                            .spacing(3),
                        );
                    }
                } else if let Some(cached) = a.cached_quota.and_then(valid_quota_pct) {
                    q_col = q_col.push(
                        column![
                            row![
                                text("Cached aggregate · unverified")
                                    .size(12)
                                    .color(c.muted)
                                    .width(Fill),
                                text(format!("{cached:.0}% last reported"))
                                    .size(11)
                                    .font(Font::MONOSPACE)
                                    .color(c.muted),
                            ],
                            charts::threshold_bar(Some(cached), policy_thresh, false, 8.0, c,),
                        ]
                        .spacing(3),
                    );
                } else {
                    q_col = q_col.push(
                        column![
                            text("No verified provider quota windows reported.")
                                .size(11)
                                .color(c.muted),
                            charts::dashed_track(8.0, c),
                        ]
                        .spacing(4),
                    );
                }
                col = col.push(q_col);

                // Sub-block 2: Token composition bars
                let mut mix_col = column![
                    row![
                        appearance::kicker(format!("Token composition · {}", tf.short_label()), c),
                        Space::new().width(Fill),
                        text(format!("{} total", amount(comp_total)))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                    ]
                    .align_y(Alignment::Center),
                ]
                .spacing(6);
                let mix_max = comp
                    .cache_read
                    .max(comp.input)
                    .max(comp.output)
                    .max(comp.cache_write)
                    .max(1) as f64;
                let mix_denom = comp_total.max(1) as f64;
                for (label, val, col_bar) in [
                    ("Cache read", comp.cache_read, c.positive),
                    ("Input", comp.input, c.accent),
                    ("Output", comp.output, out_col),
                    ("Cache write", comp.cache_write, c.muted),
                ] {
                    let ratio = if comp_total > 0 {
                        (val as f64 / mix_max).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    let pct = if comp_total > 0 {
                        val as f64 / mix_denom * 100.0
                    } else {
                        0.0
                    };
                    mix_col = mix_col.push(
                        row![
                            appearance::status_dot(col_bar, 7.0),
                            text(label).size(11).width(78),
                            container(charts::rank_bar(ratio, col_bar, comp_total > 0, 7.0, c))
                                .width(Fill),
                            text(format!("{} · {pct:.0}%", amount(val)))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(c.muted)
                                .width(86)
                                .align_x(Alignment::End),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }
                col = col.push(mix_col);

                // Sub-block 3: Comparative Value / Attribution bar
                let net_usd = api_val_opt.unwrap_or(0.0);
                if net_usd > 0.0 || saved_usd > 0.0 {
                    let (s_net, s_saved) = safe_pair_shares(net_usd, saved_usd);
                    col = col.push(
                        column![
                            row![
                                appearance::kicker("Value split · API estimate vs cache saved", c),
                                Space::new().width(Fill),
                                text(format!(
                                    "{} API · {} saved",
                                    format_usd_compact(Some(net_usd)),
                                    format_usd_compact(Some(saved_usd))
                                ))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(c.positive),
                            ],
                            charts::stacked_bar_titled(
                                &[
                                    (
                                        c.accent,
                                        s_net,
                                        format!("Estimated API value · ${net_usd:.4}"),
                                    ),
                                    (
                                        c.positive,
                                        s_saved,
                                        format!("Cache savings · ${saved_usd:.4}"),
                                    ),
                                ],
                                10.0,
                                c,
                            ),
                        ]
                        .spacing(5),
                    );
                } else {
                    col = col.push(
                        column![
                            row![
                                appearance::kicker("Attribution · Crew recorded vs local 7d", c),
                                Space::new().width(Fill),
                                text(format!(
                                    "Crew {} · Local 7d {}",
                                    amount(a.crew_tokens),
                                    amount(m.tokens_7d)
                                ))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
                            ],
                            charts::stacked_bar_titled(
                                &[
                                    (
                                        c.accent,
                                        a.crew_tokens as f32,
                                        format!("Crew recorded · {}", amount(a.crew_tokens)),
                                    ),
                                    (
                                        c.positive,
                                        m.tokens_7d as f32,
                                        format!("Local 7d · {}", amount(m.tokens_7d)),
                                    ),
                                ],
                                10.0,
                                c,
                            ),
                        ]
                        .spacing(5),
                    );
                }
                col.into()
            }
            trogdor::model::AccountDetailsViz::Gauges => {
                // 3-up executive GPU ring cockpit (108x108 each, fits comfortably even in split pane)
                let ring_tile = |title: &str,
                                 segs: Vec<(Color, f32)>,
                                 center_val: String,
                                 center_sub: String,
                                 caption: String|
                 -> Element<'_, Message> {
                    appearance::well_box(
                        column![
                            text(title.to_string())
                                .size(11)
                                .font(appearance::font_semibold()),
                            container(
                                stack![
                                    shader(charts::DonutChart {
                                        segments: segs,
                                        theme: self.theme,
                                        colors: c,
                                    })
                                    .width(108)
                                    .height(108),
                                    container(
                                        column![
                                            text(center_val)
                                                .size(14)
                                                .font(appearance::font_mono_bold()),
                                            text(center_sub).size(9).color(c.muted),
                                        ]
                                        .align_x(Alignment::Center)
                                        .spacing(1),
                                    )
                                    .width(108)
                                    .height(108)
                                    .center_x(108)
                                    .center_y(108),
                                ]
                                .width(108)
                                .height(108),
                            )
                            .width(Fill)
                            .center_x(Fill),
                            text(caption).size(10).color(c.muted),
                        ]
                        .align_x(Alignment::Center)
                        .spacing(6),
                        c,
                    )
                    .width(Length::FillPortion(1))
                    .into()
                };

                // Ring 1: Quota
                let (q_segs, q_val, q_sub, q_cap) = match quota_state_class {
                    QuotaDisplayState::Fresh(p) => {
                        let used = p.clamp(0.0, 100.0) as f32;
                        let col = appearance::semantic_quota_color(used, c.accent, c);
                        (
                            vec![(col, used.max(0.5)), (c.raised, (100.0 - used).max(0.5))],
                            format!("{used:.0}%"),
                            "peak used".into(),
                            format!("{:.0}% headroom", (100.0 - used).max(0.0)),
                        )
                    }
                    QuotaDisplayState::Standby(p) => {
                        let used = p.clamp(0.0, 100.0) as f32;
                        let soft = appearance::mix(
                            appearance::semantic_quota_color(used, c.accent, c),
                            c.muted,
                            0.35,
                        );
                        (
                            vec![(soft, used.max(0.5)), (c.raised, (100.0 - used).max(0.5))],
                            format!("{used:.0}%"),
                            "standby".into(),
                            format!("{:.0}% standby left", (100.0 - used).max(0.0)),
                        )
                    }
                    QuotaDisplayState::Stale(p) => (
                        vec![],
                        format!("{p:.0}%"),
                        "stale".into(),
                        "Refresh required".into(),
                    ),
                    QuotaDisplayState::Unconfirmed => (
                        vec![],
                        "—".into(),
                        "unverified".into(),
                        "No live quota window".into(),
                    ),
                };

                // Ring 2: Token Mix
                let mix_segs = if comp_total > 0 {
                    vec![
                        (c.positive, comp.cache_read as f32),
                        (c.accent, comp.input as f32),
                        (out_col, comp.output as f32),
                        (c.muted, comp.cache_write as f32),
                    ]
                } else {
                    vec![]
                };
                let (m_val, m_sub, m_cap) = if comp_total > 0 {
                    (
                        comp.cache_hit()
                            .map_or_else(|| amount(comp_total), |h| format!("{h:.0}%")),
                        if comp.cache_hit().is_some() {
                            "cache hit".into()
                        } else {
                            format!("{} tok", tf.short_label())
                        },
                        format!("{} in · {} out", amount(comp.input), amount(comp.output)),
                    )
                } else {
                    (
                        "—".into(),
                        "no tokens".into(),
                        format!("No {} mix", tf.short_label()),
                    )
                };

                // Ring 3: Value Split (or Crew vs Local attribution when USD unreported)
                let net_usd = api_val_opt.unwrap_or(0.0);
                let (v_title, v_segs, v_val, v_sub, v_cap) = if net_usd > 0.0 || saved_usd > 0.0 {
                    let (s_net, s_saved) = safe_pair_shares(net_usd, saved_usd);
                    let gross = saturating_sum_usd(net_usd, saved_usd);
                    (
                        "Value split",
                        vec![(c.accent, s_net), (c.positive, s_saved)],
                        format_usd_compact(gross),
                        "gross value".into(),
                        format!("{} cache saved", format_usd_compact(Some(saved_usd))),
                    )
                } else if a.crew_tokens > 0 || m.tokens_7d > 0 {
                    let (s_crew, s_local) =
                        safe_pair_shares(a.crew_tokens as f64, m.tokens_7d as f64);
                    (
                        "Attribution",
                        vec![(c.accent, s_crew), (c.positive, s_local)],
                        amount(a.crew_tokens.max(m.tokens_7d)),
                        "tracked tok".into(),
                        format!(
                            "Crew {} · Local {}",
                            amount(a.crew_tokens),
                            amount(m.tokens_7d)
                        ),
                    )
                } else {
                    (
                        "Value split",
                        vec![],
                        "—".into(),
                        "unreported".into(),
                        "No priced usage yet".into(),
                    )
                };

                row![
                    ring_tile("Quota", q_segs, q_val, q_sub, q_cap),
                    ring_tile("Token mix", mix_segs, m_val, m_sub, m_cap),
                    ring_tile(v_title, v_segs, v_val, v_sub, v_cap),
                ]
                .spacing(10)
                .width(Fill)
                .into()
            }
            trogdor::model::AccountDetailsViz::Breakdown => {
                let mut col = column![].spacing(10).width(Fill);
                // Quota headroom ribbon
                let quota_ribbon: Element<'_, Message> = match quota_state_class {
                    QuotaDisplayState::Fresh(p) | QuotaDisplayState::Standby(p) => {
                        let is_standby = matches!(quota_state_class, QuotaDisplayState::Standby(_));
                        let used = p.clamp(0.0, 100.0) as f32;
                        let base_col = appearance::semantic_quota_color(used, c.accent, c);
                        let used_col = if is_standby {
                            appearance::mix(base_col, c.muted, 0.35)
                        } else {
                            base_col
                        };
                        let rem_col = if is_standby {
                            appearance::mix(c.positive, c.muted, 0.45)
                        } else {
                            c.positive
                        };
                        let suffix = if is_standby { " (standby)" } else { "" };
                        if let Some(t) = policy_thresh {
                            let to_thresh = (t - used).max(0.0);
                            let reserve = (100.0 - used.max(t)).max(0.0);
                            charts::stacked_bar_titled(
                                &[
                                    (used_col, used, format!("Used{suffix} · {used:.0}%")),
                                    (
                                        rem_col,
                                        to_thresh,
                                        format!(
                                            "Headroom to {t:.0}% threshold{suffix} · {to_thresh:.0}%"
                                        ),
                                    ),
                                    (
                                        c.muted,
                                        reserve,
                                        format!("Reserve above threshold · {reserve:.0}%"),
                                    ),
                                ],
                                14.0,
                                c,
                            )
                        } else {
                            let rem = (100.0 - used).max(0.0);
                            charts::stacked_bar_titled(
                                &[
                                    (used_col, used, format!("Used{suffix} · {used:.0}%")),
                                    (
                                        rem_col,
                                        rem,
                                        format!("Remaining headroom{suffix} · {rem:.0}%"),
                                    ),
                                ],
                                14.0,
                                c,
                            )
                        }
                    }
                    _ => charts::dashed_track(14.0, c),
                };
                col = col.push(
                    column![
                        row![
                            appearance::kicker("Quota headroom ribbon", c),
                            Space::new().width(Fill),
                            text(headroom_val)
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
                        ],
                        quota_ribbon,
                    ]
                    .spacing(4),
                );

                // Token composition ribbon
                let mix_denom = comp_total.max(1) as f64;
                col = col.push(
                    column![
                        row![
                            appearance::kicker(
                                format!("Token composition · {}", tf.short_label()),
                                c,
                            ),
                            Space::new().width(Fill),
                            text(format!("Reasoning {}", amount(comp.reasoning)))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
                        ],
                        charts::stacked_bar_titled(
                            &[
                                (
                                    c.positive,
                                    comp.cache_read as f32,
                                    format!(
                                        "Cache read · {} ({:.0}%)",
                                        amount(comp.cache_read),
                                        comp.cache_read as f64 / mix_denom * 100.0
                                    ),
                                ),
                                (
                                    c.accent,
                                    comp.input as f32,
                                    format!(
                                        "Input · {} ({:.0}%)",
                                        amount(comp.input),
                                        comp.input as f64 / mix_denom * 100.0
                                    ),
                                ),
                                (
                                    out_col,
                                    comp.output as f32,
                                    format!(
                                        "Output · {} ({:.0}%)",
                                        amount(comp.output),
                                        comp.output as f64 / mix_denom * 100.0
                                    ),
                                ),
                                (
                                    c.muted,
                                    comp.cache_write as f32,
                                    format!(
                                        "Cache write · {} ({:.0}%)",
                                        amount(comp.cache_write),
                                        comp.cache_write as f64 / mix_denom * 100.0
                                    ),
                                ),
                            ],
                            14.0,
                            c,
                        ),
                    ]
                    .spacing(4),
                );

                // 2-column Structured Metadata Ledger
                let kv = |k: &str, v: String| -> Element<'_, Message> {
                    row![
                        text(k.to_string()).size(11).color(c.muted).width(92),
                        text(v).size(11).font(Font::MONOSPACE).width(Fill),
                    ]
                    .spacing(6)
                    .into()
                };
                let ledger = appearance::well_box(
                    row![
                        column![
                            kv("Account ID", compact(&a.id, 24)),
                            kv(
                                "Plan",
                                a.plan_type
                                    .as_deref()
                                    .map(|p| compact(p, 26))
                                    .unwrap_or_else(|| "Not reported".into())
                            ),
                            kv(
                                "Quota source",
                                if a.vendor_source.is_empty() {
                                    "Unavailable".into()
                                } else {
                                    compact(&a.vendor_source, 26)
                                }
                            ),
                            kv("Strategy", strategy_label.to_string()),
                        ]
                        .spacing(5)
                        .width(Length::FillPortion(1)),
                        column![
                            kv("Crew tokens", amount(a.crew_tokens)),
                            kv(
                                "Verified val",
                                if a.verified_value.is_finite() && a.verified_value > 0.0 {
                                    format!("{:.2}", a.verified_value)
                                } else {
                                    "—".into()
                                }
                            ),
                            kv(
                                "Quota checked",
                                if a.quota_checked_at > 0 {
                                    age(a.quota_checked_at, now)
                                } else {
                                    age(a.updated_at, now)
                                }
                            ),
                            kv("Coverage", compact(&a.coverage, 26)),
                        ]
                        .spacing(5)
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(12),
                    c,
                );
                col = col.push(ledger);
                col.into()
            }
        };

        let mut stack_col = column![identity_row]
            .spacing(12)
            .width(Fill)
            .push(kpi_strip)
            .push(appearance::sub_card(
                column![viz_header, viz_body].spacing(10),
                c,
            ));

        if !compact_split {
            let gov_note = if owner {
                "Managed by Crew. Launch buttons open separate account sessions; System default chooses the account for future terminal commands."
            } else {
                "Launch this account without changing defaults. Switch Crew mode off in Settings to edit credentials or routing."
            };
            stack_col = stack_col.push(appearance::well_box(
                row![
                    text(gov_note).size(12).color(c.muted).width(Fill),
                    button(
                        text("View limits")
                            .size(11)
                            .font(appearance::font_semibold())
                    )
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::AccountTab(Detail::Limits)),
                    button(
                        text("View usage")
                            .size(11)
                            .font(appearance::font_semibold())
                    )
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::AccountTab(Detail::Usage)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                c,
            ));
        }
        container(stack_col).width(Fill)
    }
}
/// Fail-closed validation for quota percentages: rejects `NaN`, `±Inf`, `< 0`, and `> 100`.
fn valid_quota_pct(v: f64) -> Option<f32> {
    (v.is_finite() && (0.0..=100.0).contains(&v)).then_some(v as f32)
}

/// Normalize a non-negative `f64` pair into finite `[0.0, 1.0]` `f32` proportions without `f32::MAX` overflow.
fn safe_pair_shares(a: f64, b: f64) -> (f32, f32) {
    let a = if a.is_finite() && a > 0.0 { a } else { 0.0 };
    let b = if b.is_finite() && b > 0.0 { b } else { 0.0 };
    let max = a.max(b);
    if max <= 0.0 {
        (0.0, 0.0)
    } else {
        ((a / max) as f32, (b / max) as f32)
    }
}

/// Finite-safe USD addition that never produces `+Inf` or `NaN`.
fn saturating_sum_usd(a: f64, b: f64) -> Option<f64> {
    let a = if a.is_finite() && a >= 0.0 { a } else { 0.0 };
    let b = if b.is_finite() && b >= 0.0 { b } else { 0.0 };
    let sum = a + b;
    if sum.is_finite() {
        Some(sum)
    } else {
        Some(f64::MAX)
    }
}

/// Compact, consistent USD formatter (`$5.32`, `$0.0042` when sub-cent, `"Not reported"` when absent/invalid).
fn format_usd_compact(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() && x >= 0.0 => {
            if x == 0.0 || x >= 0.01 {
                format!("${x:.2}")
            } else {
                format!("${x:.4}")
            }
        }
        _ => "Not reported".into(),
    }
}

fn quota_state(a: &crew::Account, standby_quota_secs: u64, now: i64) -> Option<String> {
    let state: Option<String> = if trogdor::quota::is_antigravity_refresh_pending(&a.quota_status) {
        if a.quota_status.starts_with("stale") {
            Some(
                "Signed in — Antigravity's 60m session token expired (refresh token saved). Previous windows are retained as last known. Click Launch CLI once to refresh, then Check quota now."
                    .into(),
            )
        } else {
            Some(ANTIGRAVITY_REFRESH_PENDING_GUIDANCE.into())
        }
    } else {
        match a.quota_status.as_str() {
            "" | "fresh" => None,
            "standby_daily" if !has_elapsed_primary_reset(a, now) => {
                let cadence = monitoring::standby_cadence_label(standby_quota_secs);
                let next = monitoring::next_check(a.quota_checked_at, standby_quota_secs, now)
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default();
                Some(format!(
                    "Inactive standby account (checked every {cadence}{next}). Run Check quota now for live routing capacity."
                ))
            }
            "standby_daily" => Some(
                "Standby window reset has elapsed. Run Check quota now or wait for the next check."
                    .into(),
            ),
            state if state.starts_with("stale · Native Claude quota; ") => Some(
                if a.limits.iter().all(|l| l.observed_at > 0) {
                    "Claude quota is shown with its original observation time. Last-known readings do not authorize automatic routing."
                } else {
                    "Claude returned quota without an observation time. Values are shown as last known; refresh time does not confirm their age."
                }.into(),
            ),
            state if state.starts_with("stale · ") => {
                let reason = state.trim_start_matches("stale · ");
                let trimmed = compact(reason, 180);
                let trimmed = trimmed.trim_end_matches('.');
                Some(format!(
                    "Latest quota refresh failed ({trimmed}). Previous windows are retained as stale."
                ))
            }
            state if state.starts_with("stale") => {
                Some("Latest quota refresh failed. Previous windows are retained as stale.".into())
            }
            state if state.starts_with("unavailable · ") => {
                let reason = state.trim_start_matches("unavailable · ");
                let trimmed = compact(reason, 180);
                let trimmed = trimmed.trim_end_matches('.');
                Some(format!("Quota unavailable: {trimmed}."))
            }
            "unavailable" => {
                Some("Provider did not return quota. Click Check quota now to retry.".into())
            }
            "auth_required" => Some("Sign in to this account using its native CLI.".into()),
            "cli_missing" => Some("Provider CLI is not installed or could not be found.".into()),
            "pending" => Some("Native quota refresh is queued.".into()),
            "unsupported" => {
                Some("This provider does not expose a supported subscription quota protocol.".into())
            }
            "not_applicable" => Some("No subscription quota applies to this account.".into()),
            _ => Some("Provider did not return quota. Check native sign-in and retry.".into()),
        }
    };
    if a.limits
        .iter()
        .any(|l| trogdor::quota::reset_is_estimate(&a.harness, l))
    {
        let note = "Antigravity reset estimates (≈) can move while quota is full. Dates retain the provider's last report.";
        Some(match state {
            Some(state) => format!("{state} {note}"),
            None => note.into(),
        })
    } else {
        state
    }
}

pub(super) fn quota_summary(a: &crew::Account, now: i64) -> String {
    match classify_quota(a, now) {
        QuotaDisplayState::Fresh(peak) => {
            let base = format!("{:.1}% remaining", (100.0 - peak).clamp(0.0, 100.0));
            if peak < 100.0
                && let Some(suffix) = model_scoped_warning_suffix(a)
            {
                format!("{base}{suffix}")
            } else {
                base
            }
        }
        QuotaDisplayState::Standby(peak) | QuotaDisplayState::Stale(peak) => {
            let base = format!("{:.1}% remaining", (100.0 - peak).clamp(0.0, 100.0));
            if peak < 100.0
                && let Some(suffix) = model_scoped_warning_suffix(a)
            {
                format!("{base}{suffix} · last known")
            } else {
                format!("{base} · last known")
            }
        }
        QuotaDisplayState::Unconfirmed => "Provider quota unavailable".into(),
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum QuotaRefreshScope {
    #[default]
    All,
    Keys(std::collections::BTreeSet<String>),
}

type AccountQuotaFingerprint = (
    i64,
    String,
    String,
    Option<String>,
    Vec<trogdor::usage::Limit>,
    Option<trogdor::quota::ResetCredits>,
    Option<trogdor::quota::ExtraUsage>,
);

fn snapshot_quota_state(
    snap: &crew::Snapshot,
) -> std::collections::BTreeMap<String, AccountQuotaFingerprint> {
    snap.accounts
        .iter()
        .map(|a| {
            (
                a.key.clone(),
                (
                    a.quota_checked_at,
                    a.quota_status.clone(),
                    a.vendor_source.clone(),
                    a.quota_summary.clone(),
                    a.limits.clone(),
                    a.reset_credits.clone(),
                    a.extra_usage.clone(),
                ),
            )
        })
        .collect()
}

fn limits_eq(a: &[trogdor::usage::Limit], b: &[trogdor::usage::Limit]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.label == y.label
                && x.used_pct.to_bits() == y.used_pct.to_bits()
                && x.reset_at == y.reset_at
                && x.observed_at == y.observed_at
                && x.local_budget == y.local_budget
                && x.unconfirmed == y.unconfirmed
        })
}

fn compute_refresh_scope(
    before: Option<&std::collections::BTreeMap<String, AccountQuotaFingerprint>>,
    after: &crew::Snapshot,
    only_key: Option<&str>,
    filter: trogdor::quota::RefreshFilter<'_>,
) -> QuotaRefreshScope {
    if let Some(k) = only_key {
        return QuotaRefreshScope::Keys(std::collections::BTreeSet::from([k.to_string()]));
    }
    let mut keys = std::collections::BTreeSet::new();
    for a in &after.accounts {
        if let trogdor::quota::RefreshFilter::ProviderStandby(h) = filter
            && a.harness != h
        {
            continue;
        }
        let changed = before.and_then(|m| m.get(&a.key)).is_none_or(|prev| {
            prev.0 != a.quota_checked_at
                || prev.1 != a.quota_status
                || prev.2 != a.vendor_source
                || prev.3 != a.quota_summary
                || !limits_eq(&prev.4, &a.limits)
                || prev.5 != a.reset_credits
                || prev.6 != a.extra_usage
        });
        if changed {
            keys.insert(a.key.clone());
        }
    }
    QuotaRefreshScope::Keys(keys)
}

fn max_non_local_observed_at(limits: &[trogdor::usage::Limit]) -> i64 {
    limits
        .iter()
        .filter(|l| !l.local_budget)
        .map(|l| l.observed_at)
        .max()
        .unwrap_or(0)
}

/// A slow quota job may update allowances for targeted accounts, never replace newer usage,
/// untouched sibling accounts, or fresher concurrent quota observations.
pub(super) fn merge_quotas(current: &mut crew::Snapshot, quotas: &crew::Snapshot) {
    merge_quotas_scoped(current, quotas, &QuotaRefreshScope::All);
}

pub(super) fn merge_quotas_scoped(
    current: &mut crew::Snapshot,
    quotas: &crew::Snapshot,
    scope: &QuotaRefreshScope,
) {
    for note in quotas
        .notices
        .iter()
        .filter(|n| n.contains(" direct quota: "))
    {
        if current.notices.len() < 32 && !current.notices.contains(note) {
            current.notices.push(note.clone());
        }
    }
    for account in &mut current.accounts {
        if let QuotaRefreshScope::Keys(keys) = scope
            && !keys.contains(&account.key)
        {
            continue;
        }
        if let Some(q) = quotas.accounts.iter().find(|q| {
            q.key == account.key
                && trogdor::handoff::paths_match_in_memory(&q.root, &account.root)
                && trogdor::quota::is_trogdor_source(&q.vendor_source)
        }) {
            if account.quota_checked_at > 0 && q.quota_checked_at < account.quota_checked_at {
                continue;
            }
            let existing_obs = max_non_local_observed_at(&account.limits);
            let incoming_obs = max_non_local_observed_at(&q.limits);
            if existing_obs > 0 {
                if incoming_obs > 0 && incoming_obs < existing_obs {
                    continue;
                }
                if incoming_obs == 0 && q.quota_checked_at < existing_obs {
                    continue;
                }
            }
            account.limits = q.limits.clone();
            account.plan_type = q.plan_type.clone();
            account.vendor_source = q.vendor_source.clone();
            account.quota_status = q.quota_status.clone();
            account.quota_summary = q.quota_summary.clone();
            account.quota_checked_at = q.quota_checked_at;
            account.reset_credits = q.reset_credits.clone();
            account.extra_usage = q.extra_usage.clone();
        }
    }
}

pub(super) fn precanonicalize_snapshot_blocking(
    snapshot: &mut crew::Snapshot,
    home: Option<&std::path::Path>,
) {
    let canon_home = home.map(trogdor::handoff::precanonicalize_safe_path_blocking);
    for a in &mut snapshot.accounts {
        if !a.root.as_os_str().is_empty() {
            a.root = trogdor::handoff::precanonicalize_safe_path_blocking(&a.root);
        }
        if a.harness == "claude" && a.account_uuid.is_none() && !a.root.as_os_str().is_empty() {
            a.account_uuid =
                trogdor::handoff::resolve_claude_uuid_blocking(&a.root, canon_home.as_deref());
        }
    }
}

pub(super) async fn read_observed(
    observer: std::sync::Arc<std::sync::Mutex<crew::Observer>>,
    locations: crew::Locations,
    settings: refresh::Settings,
    force: bool,
    published: bool,
) -> Result<crew::Snapshot, String> {
    let snapshot = tokio::task::spawn_blocking(move || {
        let mut snap = observer
            .lock()
            .map_err(|_| anyhow::anyhow!("Account reader stopped."))
            .and_then(|mut o| {
                o.read_scheduled(&locations, now_ms(), published, &settings, force)
            })?;
        precanonicalize_snapshot_blocking(&mut snap, Some(&locations.home));
        Ok::<_, anyhow::Error>(snap)
    })
    .await
    .map_err(|_| "Account reader stopped.".to_string())?
    .map_err(|_| {
        "Account data could not be read; previous observations are retained.".to_string()
    })?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota_refresh_app(root: &std::path::Path) -> App {
        let store = Store::open(root.join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(root.join("capture.png"));
        args.capture_home = Some(root.into());
        let mut app = App::new(store, args).0;
        // Exercise live scheduling against isolated inventories without running initial UI tasks.
        app.args.capture_live_quotas = true;
        app.crew_inventory = None;
        app.private_inventory = None;
        app
    }

    #[test]
    fn authorization_completion_reports_provider_failure_in_successful_task_result() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        app.quota_refresh_pending = [false; 2];
        for status in [
            "unavailable · Provider temporarily limited quota checks (HTTP 429). Next automatic check after cooldown.",
            "unavailable · Keychain access required (macOS -25293).",
            "fresh",
        ] {
            app.quota_polling = true;
            app.quota_authorizing = Some((true, "claude:fyc".into()));
            let _ = app.update(Message::QuotasLoaded(
                true,
                Ok(crew::Snapshot {
                    accounts: vec![crew::Account {
                        key: "claude:fyc".into(),
                        label: "Claude — fyc".into(),
                        harness: "claude".into(),
                        quota_status: status.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                Some(if status == "fresh" {
                    Ok(())
                } else {
                    Err(status.into())
                }),
                QuotaRefreshScope::All,
            ));
            assert!(app.quota_authorizing.is_none());
            assert!(!app.quota_polling);
            if status == "fresh" {
                assert!(app.error.is_none());
                assert!(
                    app.notice
                        .as_deref()
                        .unwrap()
                        .contains("access approved and quota updated")
                );
            } else {
                let error = app.error.as_deref().unwrap();
                assert!(error.contains("fyc") && error.contains(status));
                assert_eq!(
                    error.contains("credentials read successfully"),
                    status.contains("HTTP 429")
                );
            }
        }
        // A fresh observation from Crew is not proof the direct credential read succeeded.
        app.quota_authorizing = Some((true, "claude:fyc".into()));
        let _ = app.update(Message::QuotasLoaded(
            true,
            Ok(crew::Snapshot {
                accounts: vec![crew::Account {
                    key: "claude:fyc".into(),
                    label: "Claude — fyc".into(),
                    quota_status: "fresh".into(),
                    vendor_source: "Crew".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            Some(Err("Keychain access required".into())),
            QuotaRefreshScope::All,
        ));
        assert!(
            app.error
                .as_deref()
                .unwrap()
                .contains("Keychain access required")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn explicit_keychain_recovery_is_scoped_guarded_and_cleared_after_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        app.quota_refresh_pending = [false; 2];
        app.crew_inventory = Some(crew::Snapshot {
            accounts: ["fyc", "iquint"]
                .iter()
                .map(|name| crew::Account {
                    key: format!("claude:{name}"),
                    harness: "claude".into(),
                    quota_status: "unavailable · Keychain access required (macOS -25293).".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        assert_eq!(
            app.authorize_account_quota(false, "claude:fyc".into())
                .units(),
            0
        );
        assert_eq!(
            app.authorize_account_quota(true, "claude:missing".into())
                .units(),
            0
        );
        app.args.capture_live_quotas = false;
        assert_eq!(
            app.authorize_account_quota(true, "claude:fyc".into())
                .units(),
            0
        );
        assert!(app.quota_authorizing.is_none());
        app.args.capture_live_quotas = true;
        let task = app.update(Message::AuthorizeQuotaAccess(true, "claude:fyc".into()));
        assert!(task.units() > 0);
        assert_eq!(app.quota_authorizing, Some((true, "claude:fyc".into())));
        // Do not execute these tasks: no live credential access is used in this state test.
        assert_eq!(
            app.authorize_account_quota(true, "claude:iquint".into())
                .units(),
            0
        );
        assert_eq!(app.quota_authorizing, Some((true, "claude:fyc".into())));
        let _ = app.update(Message::RefreshQuotas);
        let follow_up = app.update(Message::QuotasLoaded(
            true,
            Err("Authorization cancelled".into()),
            None,
            QuotaRefreshScope::All,
        ));
        assert!(app.quota_authorizing.is_none());
        assert!(follow_up.units() > 0);
        assert!(app.quota_polling);
        let _ = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert!(!app.quota_polling);
        assert!(
            app.authorize_account_quota(true, "claude:iquint".into())
                .units()
                > 0
        );
        assert_eq!(app.quota_authorizing, Some((true, "claude:iquint".into())));
    }

    #[test]
    fn opening_quota_screens_and_refreshing_while_busy_coalesce_a_full_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        app.crew_inventory = Some(Default::default());
        app.private_inventory = Some(Default::default());
        app.quota_refresh_pending = [false; 2];
        app.quota_polling = true;
        app.account_filter = "one account".into();
        app.usage_provider = "codex".into();
        for page in [Page::Accounts, Page::Providers] {
            let _ = app.update(Message::Navigate(page));
            assert_eq!(app.quota_refresh_pending, [true; 2]);
        }
        for _ in 0..20 {
            let _ = app.update(Message::RefreshQuotas);
        }
        assert!(app.quota_reload_pending);
        assert_eq!(app.quota_refresh_pending, [true; 2]);
        let next = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert!(next.units() > 0);
        assert!(app.quota_polling);
        assert!(!app.quota_reload_pending);
        assert_eq!(app.quota_refresh_pending, [false; 2]);
        let idle = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert_eq!(idle.units(), 0);
        assert!(!app.quota_polling);
    }

    #[test]
    fn initial_check_waits_for_each_inventory_and_resumes_after_single_account_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        assert_eq!(app.quota_refresh_pending, [true; 2]);
        assert_eq!(app.load_quotas(false).units(), 0);
        assert!(!app.quota_polling);
        app.crew_inventory = Some(Default::default());
        assert!(app.load_quotas(false).units() > 0);
        assert_eq!(app.quota_refresh_pending, [false, true]);
        // The private inventory arrives while the first owner's quota check is running.
        let _ = app.update(Message::InventoryLoaded(
            false,
            Ok(Default::default()),
            None,
        ));
        assert!(app.quota_reload_pending);
        assert!(app.private_inventory.is_some());
        let _ = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert!(app.quota_polling);
        assert_eq!(app.quota_refresh_pending, [false; 2]);
        let _ = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert!(!app.quota_polling);
        let _ = app.load_account_quota(false, "codex:standby".into());
        let _ = app.update(Message::RefreshQuotas);
        assert_eq!(app.quota_refresh_pending, [true; 2]);
        // A failed single-account request must still release the queued whole-pool refresh.
        let next = app.update(Message::QuotasLoaded(
            false,
            Err("unavailable".into()),
            None,
            QuotaRefreshScope::All,
        ));
        assert!(next.units() > 0);
        assert_eq!(app.quota_refresh_pending, [false; 2]);
        assert!(app.quota_polling);
    }

    #[test]
    fn standalone_inventory_and_capture_guards_do_not_lose_initial_quota_requests() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        let epoch = app.mode_epoch;
        let _ = app.update(Message::StandaloneUsage(epoch, Ok(Default::default())));
        assert!(app.quota_polling);
        assert_eq!(app.quota_refresh_pending, [true, false]);
        let _ = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert!(!app.quota_polling);
        // Ordinary offline captures and demo launches must never schedule real quota reads.
        app.args.capture_live_quotas = false;
        let _ = app.update(Message::Navigate(Page::Accounts));
        assert!(!app.quota_polling);
        app.args.capture_live_quotas = true;
        app.args.demo = true;
        let _ = app.update(Message::RefreshQuotas);
        assert!(!app.quota_polling);
    }
    #[test]
    fn account_grid_uses_available_space_before_reserving_pagination() {
        let (cols, capacity, paged) = grid_capacity(iced::Size::new(948., 500.), 9);
        assert_eq!((cols, capacity, paged), (3, 9, false));
        assert_eq!(page_range(99, 9, capacity), 0..9);
        assert_eq!(
            grid_capacity(iced::Size::new(1888., 800.), 24),
            (6, 24, false)
        );
        let (cols, capacity, paged) = grid_capacity(iced::Size::new(948., 400.), 24);
        assert_eq!((cols, capacity, paged), (3, 6, true));
        let shown: Vec<_> = (0..24usize.div_ceil(capacity))
            .flat_map(|page| page_range(page, 24, capacity))
            .collect();
        assert_eq!(shown, (0..24).collect::<Vec<_>>());
        assert!(!grid_capacity(iced::Size::new(948., 400.), 0).2);
        assert!(grid_capacity(iced::Size::ZERO, usize::MAX).1 > 0);
    }

    #[test]
    fn account_grid_keeps_two_rows_when_the_limit_banner_shrinks_980x640() {
        // Responsive slot once the 48px banner and shell chrome sit outside the
        // grid: 640 − 32 padding − 30 shell gaps − 46 header − 36.9 nav − 48
        // banner − 45.9 accounts header − 12 body gap = 389.2. Two rows plus the
        // 44px pager (384px) fit. The old spacer sibling needed 396px and
        // collapsed the pager to 37.2px. Without the banner the slot is 447.2.
        let with_banner = iced::Size::new(948., 389.2);
        let (cols, capacity, paged) = grid_capacity(with_banner, 24);
        assert_eq!((cols, capacity, paged), (3, 6, true));
        assert!(paged_stack_height(capacity / cols) <= with_banner.height);
        let (cols, capacity, paged) = grid_capacity(iced::Size::new(948., 447.2), 24);
        assert_eq!((cols, capacity, paged), (3, 6, true));
        assert!(paged_stack_height(capacity / cols) <= 447.2);
        // Just under two paged rows, drop a row instead of squeezing the pager.
        let tight = iced::Size::new(948., 383.9);
        let (cols, capacity, paged) = grid_capacity(tight, 24);
        assert_eq!((cols, capacity, paged), (3, 3, true));
        assert!(paged_stack_height(capacity / cols) <= tight.height);
    }

    #[test]
    fn delayed_quotas_preserve_newer_usage_and_cannot_populate_a_replaced_profile() {
        let a = crew::Account {
            key: "codex:one".into(),
            root: "one".into(),
            quota_summary: Some("Old source reports quota is unavailable".into()),
            metrics: trogdor::analytics::Metrics {
                observed_at: 500,
                tokens_24h: 123,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut current = crew::Snapshot {
            accounts: vec![a.clone()],
            observed_at: 500,
            ..Default::default()
        };
        let mut old = a;
        old.metrics.tokens_24h = 1;
        old.vendor_source = trogdor::quota::SOURCE.into();
        old.quota_summary = None;
        old.limits = vec![trogdor::usage::Limit {
            label: "Weekly".into(),
            used_pct: 20.,
            observed_at: 100,
            reset_at: None,
            local_budget: false,
            unconfirmed: false,
        }];
        let mut quotas = crew::Snapshot {
            accounts: vec![old],
            observed_at: 100,
            ..Default::default()
        };
        merge_quotas(&mut current, &quotas);
        assert_eq!(current.accounts[0].metrics.tokens_24h, 123);
        assert_eq!(current.observed_at, 500);
        assert_eq!(current.accounts[0].limits[0].observed_at, 100);
        assert!(current.accounts[0].quota_summary.is_none());
        current.accounts[0].root = "replacement".into();
        quotas.accounts[0].limits[0].used_pct = 99.;
        merge_quotas(&mut current, &quotas);
        assert_eq!(current.accounts[0].limits[0].used_pct, 20.);
    }
    #[test]
    fn capacity_charts_keep_unknown_and_uncapped_distinct_from_zero_spend() {
        for (used, total) in [
            (None, Some(100.)),
            (Some(0.), None),
            (Some(0.), Some(0.)),
            (Some(f64::NAN), Some(100.)),
            (Some(1.), Some(f64::INFINITY)),
            (Some(-1.), Some(100.)),
        ] {
            assert_eq!(capacity_percent(used, total), None);
        }
        assert_eq!(capacity_percent(Some(0.), Some(100.)), Some(0.));
        assert_eq!(capacity_percent(Some(38.), Some(100.)), Some(38.));
        assert_eq!(capacity_percent(Some(150.), Some(100.)), Some(100.));
    }
    #[test]
    fn complete_catalog_selection_tracks_ids_and_fresh_details_without_changing_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["app", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let mut overview = openrouter::Overview::default();
        overview.catalog_at = now_ms();
        overview.catalog_scope = openrouter::CatalogScope::Key;
        overview.models = (0..4096)
            .rev()
            .map(|i| openrouter::Model {
                id: format!("vendor/model-{i:04}"),
                name: format!("Model {i}"),
                context: Some(128_000),
                input_usd_per_million: Some(1.),
                ..Default::default()
            })
            .collect();
        let before = std::fs::read(app.store.root.join("state.sqlite3")).unwrap();
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        let choices = app.openrouter_models.options.options();
        assert_eq!(choices.len(), 4096);
        assert_eq!(choices.first().unwrap().id, "vendor/model-0000");
        let chosen = choices.last().unwrap().clone();
        let _ = app.update(Message::OpenRouterModelSelected(chosen.clone()));
        assert_eq!(
            app.openrouter_models.model(&app.openrouter).unwrap().id,
            "vendor/model-4095"
        );
        // Reordered responses and price-only updates keep the same picker options allocation.
        let options = app.openrouter_models.options.options().as_ptr();
        overview.models.reverse();
        overview.models.last_mut().unwrap().input_usd_per_million = Some(2.5);
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        assert_eq!(options, app.openrouter_models.options.options().as_ptr());
        assert_eq!(
            app.openrouter_models
                .model(&app.openrouter)
                .unwrap()
                .input_usd_per_million,
            Some(2.5)
        );
        overview.models.last_mut().unwrap().name = "Renamed model".into();
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        assert_eq!(
            app.openrouter_models.selected.as_ref().unwrap().name,
            "Renamed model"
        );
        let _ = app.update(Message::OpenRouterModelSelected(ModelChoice {
            id: "missing/model".into(),
            name: "Bogus".into(),
        }));
        assert_eq!(
            app.openrouter_models.selected.as_ref().unwrap().id,
            chosen.id
        );
        overview.models.pop();
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        assert!(app.openrouter_models.selected.is_none());
        let _ = app.update(Message::OpenRouterModelSelected(chosen));
        assert!(app.openrouter_models.selected.is_none());
        overview.models.clear();
        let _ = app.update(Message::OpenRouterLoaded(overview));
        assert!(app.openrouter_models.options.options().is_empty());
        assert_eq!(app.mode, RoutingMode::Standalone);
        assert!(app.routing_target.is_none());
        assert_eq!(
            before,
            std::fs::read(app.store.root.join("state.sqlite3")).unwrap()
        );
    }

    #[test]
    fn capture_fixture_populates_the_same_picker_and_selects_by_id() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = dir.path().join("openrouter.json");
        std::fs::write(
            &fixture,
            r#"{"models":[{"id":"vendor/example","name":"Example","context":200000}]}"#,
        )
        .unwrap();
        let mut args = Args::try_parse_from(["app", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        args.capture_openrouter = Some(fixture);
        args.capture_openrouter_model = Some("vendor/example".into());
        let app = App::new(Store::open(dir.path().join("private")).unwrap(), args).0;
        assert_eq!(app.openrouter_models.options.options().len(), 1);
        assert_eq!(
            app.openrouter_models
                .model(&app.openrouter)
                .unwrap()
                .context,
            Some(200_000)
        );
    }
    #[test]
    fn capture_cloud_access_requires_explicit_opt_in_and_cannot_mix_fixtures() {
        let base = ["app", "--capture", "test.png", "--data-dir", "private"];
        assert!(!Args::try_parse_from(base).unwrap().capture_live_openrouter);
        assert!(Args::try_parse_from(["app", "--capture-live-openrouter"]).is_err());
        assert!(
            Args::try_parse_from(base.into_iter().chain(["--capture-live-openrouter"]))
                .unwrap()
                .capture_live_openrouter
        );
        for extra in [
            ["--capture-home", "fixture"],
            ["--capture-openrouter", "fixture.json"],
        ] {
            assert!(
                Args::try_parse_from(
                    base.into_iter()
                        .chain(["--capture-live-openrouter"])
                        .chain(extra)
                )
                .is_err()
            );
        }
    }
    #[test]
    fn inventory_keeps_both_owners_and_selection_survives_background_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let account = crew::Account {
            key: "codex:work".into(),
            id: "work".into(),
            label: "Work".into(),
            harness: "codex".into(),
            ..Default::default()
        };
        let snapshot = crew::Snapshot {
            accounts: vec![account],
            ..Default::default()
        };
        let _ = app.update(Message::InventoryLoaded(
            true,
            Ok(snapshot.clone()),
            Default::default(),
        ));
        let _ = app.update(Message::StandaloneUsage(
            app.mode_epoch,
            Ok(snapshot.clone()),
        ));
        let keys = app
            .all_accounts()
            .iter()
            .map(|a| a.key())
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec!["openrouter", "crew:codex:work", "private:codex:work"]
        );
        let _ = app.update(Message::Inspect("openrouter".into()));
        assert_eq!(app.account_tab, Detail::Models);
        assert_eq!(app.inspected.as_deref(), Some("openrouter"));
        let _ = app.update(Message::ModelFilter("vendor/model".into()));
        let _ = app.update(Message::Inspect("crew:codex:work".into()));
        assert_eq!(app.inspected.as_deref(), Some("crew:codex:work"));
        assert_eq!(app.account_tab, Detail::Limits);
        assert!(app.model_filter.is_empty());
        let _ = app.update(Message::InventoryLoaded(
            true,
            Ok(snapshot.clone()),
            Default::default(),
        ));
        assert_eq!(app.inspected.as_deref(), Some("crew:codex:work"));
        let _ = app.update(Message::Inspect("crew:codex:work".into()));
        assert!(app.inspected.is_none());
        app.account_page = 2;
        let _ = app.update(Message::Filter("openrouter".into()));
        assert_eq!(app.account_page, 0);
        // Routing ownership is independent of observed account inventory.
        app.mode = RoutingMode::Crew;
        assert_eq!(
            app.all_accounts()
                .iter()
                .map(|a| a.key())
                .collect::<Vec<_>>(),
            keys
        );
        let _ = app.update(Message::InventoryLoaded(
            false,
            Err("temporarily unreadable".into()),
            Default::default(),
        ));
        assert_eq!(app.private_inventory.as_ref().unwrap().accounts.len(), 1);
    }

    #[test]
    fn idle_accounts_show_remaining_and_resets_independently_of_usage() {
        let now = 1_800_000_000_000;
        let mut a = crew::Account {
            harness: "claude".into(),
            limits: vec![trogdor::usage::Limit {
                label: "Weekly · All models".into(),
                used_pct: 35.,
                reset_at: Some(now + 3 * 86_400_000),
                observed_at: now,
                local_budget: false,
                unconfirmed: false,
            }],
            ..Default::default()
        };
        // No transcript history, no recent use, and no active sessions are required.
        for last_activity in [None, Some(now - 86_400_000), Some(now - 10 * 86_400_000)] {
            a.metrics.last_activity = last_activity;
            assert_eq!(quota_summary(&a, now), "65.0% remaining");
            assert_eq!(quota_reset_summary(&a, now), "Resets in 3d");
        }
        a.limits[0].used_pct = 0.;
        assert_eq!(quota_summary(&a, now), "100.0% remaining");
        a.limits[0].used_pct = 100.;
        assert_eq!(quota_summary(&a, now), "0.0% remaining");
        assert_eq!(quota_reset_summary(&a, now), "Resets in 3d");

        // Stale readings stay useful without being relabeled as confirmed capacity.
        a.limits[0].observed_at = now - 4 * 86_400_000;
        for status in ["standby_daily", "stale · credential access denied"] {
            a.quota_status = status.into();
            a.limits[0].unconfirmed = status.starts_with("stale");
            assert_eq!(quota_summary(&a, now), "0.0% remaining · last known");
            assert_eq!(quota_reset_summary(&a, now), "Resets in 3d");
            let pool = super::super::capacity::project(&[Account::Local(true, &a)], now);
            assert_eq!(pool.total.reported, 0);
            assert_eq!(pool.total.remaining, 0.);
        }
        a.limits[0].used_pct = 35.;
        assert_eq!(quota_summary(&a, now), "65.0% remaining · last known");
        a.quota_status =
            "stale · Native Claude quota; observation time not supplied. Shown as last known."
                .into();
        a.limits[0].observed_at = 0;
        let note = quota_state(&a, 86_400, now).unwrap();
        assert!(note.contains("without an observation time"));
        assert!(!note.contains("failed"));
        assert_eq!(quota_summary(&a, now), "65.0% remaining · last known");
        a.limits[0].reset_at = Some(now - 1);
        assert_eq!(quota_reset_summary(&a, now), "Reset due · awaiting refresh");
        assert_eq!(quota_summary(&a, now), "65.0% remaining · last known");
    }

    #[test]
    fn exhausted_quota_uses_blocking_reset_instead_of_earliest_nonblocking_window() {
        let now = 1_800_000_000_000;
        let mut a = crew::Account {
            limits: vec![
                trogdor::usage::Limit {
                    label: "5-hour · All models".into(),
                    used_pct: 12.,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                },
                trogdor::usage::Limit {
                    label: "Weekly · All models".into(),
                    used_pct: 100.,
                    reset_at: Some(now + 4 * 86_400_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(quota_reset_summary(&a, now), "Resets in 4d");
        a.limits[0].used_pct = 100.;
        assert_eq!(quota_reset_summary(&a, now), "Resets in 4d");
        a.limits.reverse();
        assert_eq!(quota_reset_summary(&a, now), "Resets in 4d");
        // Unknown blocking resets cannot be replaced by a known but insufficient one.
        a.limits[0].reset_at = None;
        assert_eq!(quota_reset_summary(&a, now), "Reset not reported");
        a.limits[0].reset_at = Some(0);
        assert_eq!(quota_reset_summary(&a, now), "Reset not reported");
        a.limits[0].reset_at = Some(now - 1);
        a.limits[1].reset_at = Some(now - 2);
        assert_eq!(quota_reset_summary(&a, now), "Reset due · awaiting refresh");
    }

    #[test]
    fn missing_and_invalid_quota_never_infer_unused_capacity_from_idle_history() {
        let now = 1_800_000_000_000;
        let mut a = crew::Account::default();
        assert_eq!(quota_summary(&a, now), "Provider quota unavailable");
        for used_pct in [f64::NAN, f64::INFINITY, -1., 101.] {
            a.limits = vec![trogdor::usage::Limit {
                label: "Weekly".into(),
                used_pct,
                reset_at: None,
                observed_at: now,
                local_budget: false,
                unconfirmed: false,
            }];
            assert_eq!(quota_summary(&a, now), "Provider quota unavailable");
        }
        a.limits[0].used_pct = 100.;
        a.limits[0].local_budget = true;
        a.limits[0].reset_at = Some(now + 86_400_000);
        assert_eq!(quota_summary(&a, now), "Provider quota unavailable");
        assert_eq!(
            quota_reset_summary(&a, now),
            "Open limits for quota details"
        );
    }

    #[test]
    fn peak_used_pct_rejects_non_finite_and_out_of_range_values() {
        let make = |pct: f64| trogdor::usage::Limit {
            label: "5h".into(),
            used_pct: pct,
            reset_at: None,
            observed_at: 1,
            local_budget: false,
            unconfirmed: false,
        };
        assert_eq!(peak_used_pct(&[]), None);
        let a = make(42.0);
        let b = make(88.5);
        assert_eq!(peak_used_pct(&[&a, &b]), Some(88.5));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, 100.1] {
            let corrupt = make(bad);
            assert_eq!(peak_used_pct(&[&a, &corrupt]), None);
            assert_eq!(valid_quota_pct(bad), None);
        }
        assert_eq!(valid_quota_pct(0.0), Some(0.0));
        assert_eq!(valid_quota_pct(100.0), Some(100.0));
        assert_eq!(safe_pair_shares(f64::MAX, f64::MAX), (1.0, 1.0));
        assert_eq!(safe_pair_shares(f64::NAN, -5.0), (0.0, 0.0));
        assert_eq!(saturating_sum_usd(f64::MAX, f64::MAX), Some(f64::MAX));
        assert_eq!(format_usd_compact(Some(5.325)), "$5.33");
        assert_eq!(format_usd_compact(Some(f64::NAN)), "Not reported");
    }

    #[test]
    fn classify_quota_and_reset_formatting_handle_standby_elapsed_and_multiday() {
        let now = 1_800_000_000_000i64;
        let fresh_acc = crew::Account {
            quota_status: "fresh".into(),
            limits: vec![trogdor::usage::Limit {
                label: "Weekly".into(),
                used_pct: 42.0,
                reset_at: Some(now + 5 * 86_400_000 + 2 * 3_600_000),
                observed_at: now - 10_000,
                local_budget: false,
                unconfirmed: false,
            }],
            ..Default::default()
        };
        assert_eq!(
            classify_quota(&fresh_acc, now),
            QuotaDisplayState::Fresh(42.0)
        );
        let lims: Vec<_> = fresh_acc.limits.iter().collect();
        assert_eq!(reset(earliest_reset_at(&lims, now), now), "Resets in 5d 2h");

        let standby_acc = crew::Account {
            quota_status: "standby_daily".into(),
            quota_checked_at: now - 4 * 3_600_000,
            limits: vec![trogdor::usage::Limit {
                label: "Weekly".into(),
                used_pct: 43.0,
                reset_at: Some(now + 86_400_000),
                observed_at: now - 4 * 3_600_000,
                local_budget: false,
                unconfirmed: false,
            }],
            ..Default::default()
        };
        assert_eq!(
            classify_quota(&standby_acc, now),
            QuotaDisplayState::Standby(43.0)
        );
        assert_eq!(
            monitoring::next_check(standby_acc.quota_checked_at, 86_400, now).as_deref(),
            Some("Next check in 20h 0m")
        );

        // Elapsed reset degrades Standby -> Stale (never stays Standby after reset_at <= now).
        let mut elapsed_acc = standby_acc.clone();
        elapsed_acc.limits[0].reset_at = Some(now - 1_000);
        assert_eq!(
            classify_quota(&elapsed_acc, now),
            QuotaDisplayState::Stale(43.0)
        );

        // Unconfirmed limit degrades to Stale even if quota_status says standby_daily.
        let mut unconf_acc = standby_acc;
        unconf_acc.limits[0].unconfirmed = true;
        assert_eq!(
            classify_quota(&unconf_acc, now),
            QuotaDisplayState::Stale(43.0)
        );

        assert_eq!(
            classify_quota(&crew::Account::default(), now),
            QuotaDisplayState::Unconfirmed
        );

        // PoolQuotasLoaded arriving mid-routing-transition must still clear quota_polling.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        app.quota_polling = true;
        app.routing_target = Some(RoutingMode::Standalone);
        let _ = app.update(Message::PoolQuotasLoaded(Box::new((None, None))));
        assert!(!app.quota_polling);
    }

    #[test]
    fn dual_reset_and_merge_quotas_preserve_reset_credits_and_extra_usage() {
        let now = 1_796_000_000_000_i64;
        let l5h = trogdor::usage::Limit {
            label: "5-hour allowance".into(),
            used_pct: 18.0,
            reset_at: Some(now + 2 * 3_600_000 + 14 * 60_000),
            observed_at: now,
            local_budget: false,
            unconfirmed: false,
        };
        let lwk = trogdor::usage::Limit {
            label: "Weekly allowance".into(),
            used_pct: 44.0,
            reset_at: Some(now + 4 * 86_400_000 + 3 * 3_600_000),
            observed_at: now,
            local_budget: false,
            unconfirmed: false,
        };
        assert_eq!(
            compact_dual_reset(&[&l5h, &lwk], now, "codex").as_deref(),
            Some("5h 2h 14m · Wk 4d 3h")
        );
        // Single window returns None even if label mentions both "weekly" and "5h".
        assert_eq!(compact_dual_reset(&[&l5h], now, "codex"), None);
        let hybrid = trogdor::usage::Limit {
            label: "Weekly · Claude 5h".into(),
            used_pct: 10.0,
            reset_at: Some(now + 4 * 86_400_000),
            observed_at: now,
            local_budget: false,
            unconfirmed: false,
        };
        assert_eq!(compact_dual_reset(&[&hybrid], now, "codex"), None);

        // Expired reset credits never count as active available.
        let expired_rc = trogdor::quota::ResetCredits {
            available_count: 1,
            items: vec![trogdor::quota::ResetCreditItem {
                title: "Expired reset".into(),
                status: "available".into(),
                expires_at_ms: Some(now - 60_000),
                remaining_count: None,
            }],
        };
        let (eff_n, eff_items) = effective_reset_credits(&expired_rc, now);
        assert_eq!(eff_n, 0);
        assert!(eff_items.is_empty());

        let root = std::path::PathBuf::from("/tmp/codex-test");
        let mut current = crew::Snapshot {
            accounts: vec![crew::Account {
                key: "codex:work".into(),
                id: "work".into(),
                harness: "codex".into(),
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let quotas = crew::Snapshot {
            accounts: vec![crew::Account {
                key: "codex:work".into(),
                id: "work".into(),
                harness: "codex".into(),
                root,
                vendor_source: trogdor::quota::SOURCE.into(),
                limits: vec![l5h, lwk],
                reset_credits: Some(trogdor::quota::ResetCredits {
                    available_count: 2,
                    items: vec![trogdor::quota::ResetCreditItem {
                        title: "Full reset (Weekly + 5 hr)".into(),
                        status: "available".into(),
                        expires_at_ms: Some(now + 10 * 86_400_000),
                        remaining_count: None,
                    }],
                }),
                extra_usage: Some(trogdor::quota::ExtraUsage {
                    is_enabled: true,
                    used_credits: Some(10.0),
                    monthly_limit: Some(100.0),
                    utilization_pct: Some(10.0),
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        merge_quotas(&mut current, &quotas);
        assert_eq!(
            current.accounts[0]
                .reset_credits
                .as_ref()
                .map(|r| r.available_count),
            Some(2)
        );
        assert!(
            current.accounts[0]
                .extra_usage
                .as_ref()
                .is_some_and(|e| e.is_enabled && e.utilization_pct == Some(10.0))
        );
    }

    #[test]
    fn desktop_standalone_and_crew_usage_pipeline_preserves_live_local_burn_over_stale_crew_ledger()
    {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let home = base.join("home");
        let config = home.join(".config/crew");
        std::fs::create_dir_all(&config).unwrap();
        let now = now_ms();
        let recent = now - 10_000;
        let iso_recent = chrono::DateTime::from_timestamp_millis(recent)
            .unwrap()
            .to_rfc3339();

        // Real Crew ledger with stale/zero telemetry cache for codex and grok.
        let db = rusqlite::Connection::open(config.join("ledger.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE account_profiles(
                profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
                routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
                total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
                est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
            );
            CREATE TABLE account_telemetry_cache(
                profile_id TEXT, harness_type TEXT, schema_version INTEGER,
                observed_at_ms INTEGER, body TEXT
            );",
        )
        .unwrap();
        for (id, harness) in [("codex-local", "codex"), ("grok-local", "grok")] {
            db.execute(
                "INSERT INTO account_profiles VALUES (?1,?2,?1,'healthy','least_used',5.0,?3,0,0.0,0.0,0.0,?4)",
                rusqlite::params![id, harness, now + 3_600_000, now - 60_000],
            )
            .unwrap();
            let zero_body = serde_json::json!({
                "harness": harness,
                "profileId": id,
                "dataSource": "local_session_logs",
                "quotaStatus": "fresh",
                "quotaObservedAtMs": now - 60_000,
                "planType": "pro",
                "vendorUnitSummary": "Provider windows",
                "vendorLimits": [],
                "tokens1m": 0, "tokensPrev1m": 0,
                "tokens1h": 0, "tokensPrev1h": 0,
                "tokens5h": 0, "tokensPrev5h": 0,
                "tokens24h": 0, "tokensPrev24h": 0,
                "tokens7d": 0,
                "dailyBurn7d": [0, 0, 0, 0, 0, 0, 0],
                "minuteBurn1h": vec![0; 60],
                "fiveHourAnalysis": {
                    "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
                    "turns": 0, "sessions": 0, "estimatedApiUsd": 0.0, "cacheSavingsUsd": 0.0, "models": []
                },
                "burnTokensPerSec": 0.0,
                "burnVelocityTokensPerMin": 0.0,
                "estApiValue7dUsd": 0.0,
                "lastActivityAtMs": null,
                "observedAtMs": now - 30_000
            });
            db.execute(
                "INSERT INTO account_telemetry_cache VALUES (?1,?2,1,?3,?4)",
                rusqlite::params![id, harness, now - 30_000, zero_body.to_string()],
            )
            .unwrap();
        }
        drop(db);

        // Fresh local transcripts for Codex (2400 tok) and Grok (3300 tok).
        let cx_dir = home.join(".codex/sessions/2026/12/03");
        std::fs::create_dir_all(&cx_dir).unwrap();
        std::fs::write(
            cx_dir.join("rollout-live.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::json!({"timestamp": iso_recent, "type": "turn_context", "payload": {"model": "gpt-6-astra"}}),
                serde_json::json!({"timestamp": iso_recent, "type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 2000, "output_tokens": 400, "cached_input_tokens": 500, "reasoning_output_tokens": 100}}}})
            ),
        )
        .unwrap();
        let gk_dir = home.join(".grok/agent-host/sessions/live-g1");
        std::fs::create_dir_all(&gk_dir).unwrap();
        std::fs::write(
            gk_dir.join("usage.json"),
            serde_json::to_vec(&serde_json::json!({
                "sessionId": "live-g1",
                "updatedAt": iso_recent,
                "turns": [{
                    "turnId": "t1",
                    "endedAt": iso_recent,
                    "inputTokens": 3000,
                    "outputTokens": 300,
                    "cachedReadTokens": 1000,
                    "primaryModelId": "grok-4.7"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let locs = crew::Locations::new(home, config);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // 1. Standalone desktop pipeline: read_observed(published=false) -> InventoryLoaded -> usage_snapshot().
        let standalone_obs = rt
            .block_on(read_observed(
                std::sync::Arc::new(std::sync::Mutex::new(crew::Observer::default())),
                locs.clone(),
                refresh::Settings::default(),
                true,
                false,
            ))
            .unwrap();
        let mut standalone_app = quota_refresh_app(dir.path());
        let _ = standalone_app.update(Message::InventoryLoaded(true, Ok(standalone_obs), None));
        let usage = standalone_app
            .usage_snapshot()
            .expect("standalone usage snapshot");
        assert_eq!(usage.metrics.tokens_1m, 5_700);
        assert_eq!(usage.metrics.tokens_1h, 5_700);
        assert_eq!(usage.metrics.tokens_24h, 5_700);
        assert_eq!(
            usage
                .providers
                .iter()
                .find(|p| p.harness == "codex")
                .unwrap()
                .metrics
                .tokens_1m,
            2_400
        );
        assert_eq!(
            usage
                .providers
                .iter()
                .find(|p| p.harness == "grok")
                .unwrap()
                .metrics
                .tokens_1m,
            3_300
        );

        // 2. Crew mode desktop pipeline: read_observed(published=true) -> CrewLoaded -> usage_snapshot().
        let crew_obs = rt
            .block_on(read_observed(
                std::sync::Arc::new(std::sync::Mutex::new(crew::Observer::default())),
                locs,
                refresh::Settings::default(),
                true,
                true,
            ))
            .unwrap();
        let mut crew_app = quota_refresh_app(&base);
        crew_app.crew_locations = Some(crew::Locations::new(
            base.join("home"),
            base.join("home/.config/crew"),
        ));
        crew_app.crew_availability.detected = true;
        crew_app.mode = RoutingMode::Crew;
        let epoch = crew_app.mode_epoch;
        let _ = crew_app.update(Message::CrewLoaded(epoch, Ok(crew_obs)));
        let crew_usage = crew_app.usage_snapshot().expect("crew usage snapshot");
        assert_eq!(crew_usage.metrics.tokens_1m, 5_700);
        assert_eq!(crew_usage.metrics.tokens_24h, 5_700);
    }

    #[test]
    fn inspect_account_auto_selects_nearest_nonempty_timeframe_without_mutating_usage_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        app.usage_timeframe = trogdor::analytics::Timeframe::Hour1;

        let now = now_ms();
        let make_account =
            |harness: &str, id: &str, samples: Vec<trogdor::analytics::Sample>| crew::Account {
                key: format!("{harness}:{id}"),
                id: id.into(),
                label: id.into(),
                harness: harness.into(),
                metrics: trogdor::analytics::Metrics::from_samples(samples.iter(), now),
                ..Default::default()
            };
        let sample = |at: i64, tok: u64, model: &str| trogdor::analytics::Sample {
            at,
            model: model.into(),
            session: format!("s-{at}"),
            tokens: trogdor::analytics::Tokens {
                input: tok,
                ..Default::default()
            },
        };

        let snapshot = crew::Snapshot {
            observed_at: now,
            accounts: vec![
                make_account(
                    "codex",
                    "codex-local",
                    vec![sample(now - 5 * 60_000, 12_000, "gpt-6-astra")],
                ),
                make_account(
                    "claude",
                    "claude-local",
                    vec![sample(now - 10 * 60_000, 9_500, "claude-opus-5-5")],
                ),
                make_account(
                    "grok",
                    "grok-local",
                    vec![sample(now - 3 * 3_600_000, 170_000_000, "grok-4.7")],
                ),
                make_account(
                    "antigravity",
                    "antigravity-tablet",
                    vec![sample(now - 4 * 86_400_000, 156_000, "gemini-4-neon-high")],
                ),
            ],
            ..Default::default()
        };
        let _ = app.update(Message::InventoryLoaded(true, Ok(snapshot), None));

        // Grok has 0 in 1h and 170M in 24h -> auto-selects 24h without touching Usage tab's 1h.
        let _ = app.update(Message::Inspect("crew:grok:grok-local".into()));
        assert_eq!(
            app.account_timeframe,
            trogdor::analytics::Timeframe::Hours24
        );
        assert_eq!(app.usage_timeframe, trogdor::analytics::Timeframe::Hour1);

        // Antigravity tablet has 0 in 1h/24h and 156k in 7d -> auto-selects 7d.
        let _ = app.update(Message::Inspect(
            "crew:antigravity:antigravity-tablet".into(),
        ));
        assert_eq!(app.account_timeframe, trogdor::analytics::Timeframe::Days7);
        assert_eq!(app.usage_timeframe, trogdor::analytics::Timeframe::Hour1);

        // Explicit account timeframe click sticks for the current account, without touching Usage tab.
        let _ = app.update(Message::AccountTimeframe(
            trogdor::analytics::Timeframe::Days30,
        ));
        assert_eq!(app.account_timeframe, trogdor::analytics::Timeframe::Days30);
        assert!(app.account_timeframe_manual);
        assert_eq!(app.usage_timeframe, trogdor::analytics::Timeframe::Hour1);

        // Inspecting Codex (active in 1h) resets manual override and returns to 1h.
        let _ = app.update(Message::Inspect("crew:codex:codex-local".into()));
        assert_eq!(app.account_timeframe, trogdor::analytics::Timeframe::Hour1);
        assert!(!app.account_timeframe_manual);
    }

    #[test]
    fn claude_model_scoped_cap_never_masks_all_models_quota_or_reset() {
        let now = 1_800_000_000_000_i64;
        assert!(is_model_scoped_window("Weekly · Fable"));
        assert!(is_model_scoped_window("Weekly · Opus"));
        assert!(is_model_scoped_window("Weekly · Sonnet"));
        assert!(!is_model_scoped_window("Weekly · All models"));
        assert!(!is_model_scoped_window("Weekly · OAuth apps"));
        assert!(!is_model_scoped_window("5-hour · All models"));

        let mut acc = crew::Account {
            harness: "claude".into(),
            quota_status: "fresh".into(),
            limits: vec![
                trogdor::usage::Limit {
                    label: "5-hour · All models".into(),
                    used_pct: 22.0,
                    reset_at: Some(now + 2 * 3_600_000),
                    observed_at: now - 5_000,
                    local_budget: false,
                    unconfirmed: false,
                },
                trogdor::usage::Limit {
                    label: "Weekly · All models".into(),
                    used_pct: 71.0,
                    reset_at: Some(now + 3 * 86_400_000),
                    observed_at: now - 5_000,
                    local_budget: false,
                    unconfirmed: false,
                },
                trogdor::usage::Limit {
                    label: "Weekly · Fable".into(),
                    used_pct: 100.0,
                    reset_at: Some(now + 6 * 86_400_000),
                    observed_at: now - 5_000,
                    local_budget: false,
                    unconfirmed: false,
                },
            ],
            ..Default::default()
        };

        // Primary classification uses All models (71% -> Low quota), NOT Fable (100% -> Exhausted).
        assert_eq!(classify_quota(&acc, now), QuotaDisplayState::Fresh(71.0));
        assert_eq!(
            tile_badge_label(classify_quota(&acc, now), true),
            "Low quota"
        );
        assert_eq!(quota_summary(&acc, now), "29.0% remaining · Fable 0%");
        assert_eq!(quota_reset_summary(&acc, now), "5h 2h · Wk 3d");

        // When All models itself hits 100%, headline becomes Exhausted with All models reset.
        acc.limits[1].used_pct = 100.0;
        assert_eq!(classify_quota(&acc, now), QuotaDisplayState::Fresh(100.0));
        assert_eq!(
            tile_badge_label(classify_quota(&acc, now), true),
            "Exhausted"
        );
        assert_eq!(quota_summary(&acc, now), "0.0% remaining");
        assert_eq!(quota_reset_summary(&acc, now), "Resets in 3d");
    }

    #[test]
    fn idle_fresh_backup_renders_standby_and_system_default_deduplicates_crew_and_private() {
        // Fresh healthy backup that is NOT active/default shows Standby instead of Active.
        assert_eq!(
            tile_badge_label(QuotaDisplayState::Fresh(22.0), false),
            "Standby"
        );
        assert_eq!(
            tile_badge_label(QuotaDisplayState::Fresh(22.0), true),
            "Active"
        );

        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        let shared_root = dir.path().join(".claude-iquint");
        std::fs::create_dir_all(&shared_root).unwrap();

        let crew_acc = crew::Account {
            key: "claude:claude-iquint".into(),
            id: "claude-iquint".into(),
            label: "Claude — iquint".into(),
            harness: "claude".into(),
            root: shared_root.clone(),
            account_org: Some("Acme Corp".into()),
            duplicate_identity_of: vec!["claude-dup".into()],
            ..Default::default()
        };
        let priv_acc = crew::Account {
            key: "claude:claude-iquint".into(),
            id: "claude-iquint".into(),
            label: "Claude — iquint".into(),
            harness: "claude".into(),
            root: shared_root.clone(),
            ..Default::default()
        };
        app.crew_inventory = Some(crew::Snapshot {
            accounts: vec![crew_acc],
            ..Default::default()
        });
        app.private_inventory = Some(crew::Snapshot {
            accounts: vec![priv_acc],
            ..Default::default()
        });

        let mut defaults = trogdor::shim::ActiveDefaults::empty(now_ms());
        defaults.tools.insert(
            "claude".into(),
            trogdor::shim::ToolDefault {
                account_key: "crew:claude:claude-iquint".into(),
                label: "Claude — iquint".into(),
                env_home: shared_root.clone(),
                config_root: shared_root.clone(),
                set_at_ms: now_ms(),
            },
        );
        app.shim_status = Some(trogdor::shim::ShimSystemStatus {
            master: trogdor::shim::MasterShimState::Active,
            shims_dir: dir.path().join("shims"),
            path_snippet: String::new(),
            reload_snippet: String::new(),
            defaults,
            defaults_error: None,
            path_diagnostic: None,
            tools: Vec::new(),
        });

        // Crew exact match gets System default; Private row sharing the same config_root does NOT!
        assert!(app.is_account_system_default(
            trogdor::shim::ShimTool::Claude,
            "crew:claude:claude-iquint",
            &shared_root,
        ));
        assert!(!app.is_account_system_default(
            trogdor::shim::ShimTool::Claude,
            "private:claude:claude-iquint",
            &shared_root,
        ));
    }

    #[test]
    fn idle_active_role_is_mutually_exclusive_and_cross_inventory_duplicate_uuids_detected() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let native_root = home.join(".claude");
        let iquint_root = home.join(".crew-homes/claude-iquint/.claude");
        let priv_root = dir.path().join("private-claude");
        std::fs::create_dir_all(&native_root).unwrap();
        std::fs::create_dir_all(&iquint_root).unwrap();
        std::fs::create_dir_all(&priv_root).unwrap();

        let mut app = quota_refresh_app(dir.path());
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        let now = now_ms();

        let claude_local = crew::Account {
            key: "claude:claude-local".into(),
            id: "claude-local".into(),
            label: "Claude Local".into(),
            harness: "claude".into(),
            root: native_root.clone(),
            active: true, // stale Crew active flag!
            account_uuid: Some("uuid-native".into()),
            ..Default::default()
        };
        let claude_iquint = crew::Account {
            key: "claude:claude-iquint".into(),
            id: "claude-iquint".into(),
            label: "Claude iQuint".into(),
            harness: "claude".into(),
            root: iquint_root.clone(),
            active: false,
            account_uuid: Some("uuid-shared".into()),
            ..Default::default()
        };
        let private_dup = crew::Account {
            key: "claude:claude-priv".into(),
            id: "claude-priv".into(),
            label: "Private\u{202E}Shared".into(), // contains RLO bidi control char!
            harness: "claude".into(),
            root: priv_root.clone(),
            active: false,
            account_uuid: Some("uuid-shared".into()),
            ..Default::default()
        };
        app.crew_inventory = Some(crew::Snapshot {
            accounts: vec![claude_local.clone(), claude_iquint.clone()],
            ..Default::default()
        });
        app.private_inventory = Some(crew::Snapshot {
            accounts: vec![private_dup.clone()],
            ..Default::default()
        });

        // Case 1: explicit active-defaults.json selects claude-iquint while stale Crew acc.active is true on claude-local.
        // ONLY claude-iquint may render Active!
        let mut defaults = trogdor::shim::ActiveDefaults::empty(now);
        defaults.tools.insert(
            "claude".into(),
            trogdor::shim::ToolDefault {
                account_key: "crew:claude:claude-iquint".into(),
                label: "Claude iQuint".into(),
                env_home: iquint_root.clone(),
                config_root: iquint_root.clone(),
                set_at_ms: now,
            },
        );
        app.shim_status = Some(trogdor::shim::ShimSystemStatus {
            master: trogdor::shim::MasterShimState::Active,
            shims_dir: dir.path().join("shims"),
            path_snippet: String::new(),
            reload_snippet: String::new(),
            defaults,
            defaults_error: None,
            path_diagnostic: None,
            tools: Vec::new(),
        });
        assert!(app.is_account_active_role(
            Some(trogdor::shim::ShimTool::Claude),
            "crew:claude:claude-iquint",
            &claude_iquint,
            false,
            now,
        ));
        assert!(
            !app.is_account_active_role(
                Some(trogdor::shim::ShimTool::Claude),
                "crew:claude:claude-local",
                &claude_local,
                false,
                now,
            ),
            "stale Crew acc.active on claude-local must NOT create a second Active idle badge when shim default points elsewhere"
        );

        // Case 2: NO explicit shim default; Crew acc.active is true on claude-iquint while claude-local is native ~/.claude.
        // ONLY claude-iquint may render Active (do NOT also promote native ~/.claude)!
        app.shim_status.as_mut().unwrap().defaults.tools.clear();
        if let Some(inv) = app.crew_inventory.as_mut() {
            inv.accounts[0].active = false;
            inv.accounts[1].active = true;
        }
        let claude_local_idle = app.crew_inventory.as_ref().unwrap().accounts[0].clone();
        let claude_iquint_crew_active = app.crew_inventory.as_ref().unwrap().accounts[1].clone();
        assert!(app.is_account_active_role(
            Some(trogdor::shim::ShimTool::Claude),
            "crew:claude:claude-iquint",
            &claude_iquint_crew_active,
            false,
            now,
        ));
        assert!(
            !app.is_account_active_role(
                Some(trogdor::shim::ShimTool::Claude),
                "crew:claude:claude-local",
                &claude_local_idle,
                false,
                now,
            ),
            "native ~/.claude must NOT also render Active when another Crew account is marked active"
        );

        // Cross-inventory duplicate UUID detection combines Crew + Private and strips bidi control chars.
        let siblings = app.duplicate_claude_siblings("crew:claude:claude-iquint", &claude_iquint);
        assert_eq!(siblings, vec!["Private Shared".to_string()]);
    }

    #[test]
    fn standby_quota_state_uses_primary_limits_and_ignores_elapsed_model_scoped_window() {
        let now = 1_800_000_000_000_i64;
        let a = crew::Account {
            key: "claude:claude-backup".into(),
            id: "claude-backup".into(),
            harness: "claude".into(),
            label: "Claude Backup".into(),
            quota_status: "standby_daily".into(),
            quota_checked_at: now - 3_600_000,
            limits: vec![
                trogdor::usage::Limit {
                    label: "Weekly · All models".into(),
                    used_pct: 71.0,
                    reset_at: Some(now + 3 * 86_400_000),
                    observed_at: now - 3_600_000,
                    local_budget: false,
                    unconfirmed: false,
                },
                trogdor::usage::Limit {
                    label: "Weekly · Fable".into(),
                    used_pct: 100.0,
                    reset_at: Some(now - 60_000), // elapsed model-scoped window only!
                    observed_at: now - 3_600_000,
                    local_budget: false,
                    unconfirmed: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(classify_quota(&a, now), QuotaDisplayState::Standby(71.0));
        assert!(!has_elapsed_primary_reset(&a, now));
        let note = quota_state(&a, 86_400, now).unwrap();
        assert!(
            note.contains("Inactive standby account"),
            "standby Limits note must match classify_quota Standby state; got: {note}"
        );
    }

    #[test]
    fn accounts_page_add_account_flow_works_in_crew_and_standalone_and_validates_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.mode = RoutingMode::Crew;
        app.usage_provider = "codex".into();

        // Opening Add Account in Crew mode succeeds and smart-selects filtered provider.
        let _ = app.update(Message::AddAccountToggle(true));
        assert!(app.add_account_open);
        assert_eq!(app.add_account_provider, Provider::Codex);
        assert!(app.error.is_none());

        // Hostile / invalid account name fails closed before spawning work.
        let _ = app.update(Message::AddAccountName("../escape".into()));
        let _ = app.update(Message::AddAccountSubmit);
        assert!(!app.add_account_busy);
        assert!(app.add_account_error.is_some());

        // Mixed-case name + invalid budget fails closed on budget (name is accepted and normalized).
        let _ = app.update(Message::AddAccountProvider(Provider::Claude));
        let _ = app.update(Message::AddAccountName("TokenBurner000".into()));
        let _ = app.update(Message::AddAccountBudget("0".into()));
        let _ = app.update(Message::AddAccountSubmit);
        assert!(!app.add_account_busy);
        assert!(
            app.add_account_error
                .as_deref()
                .is_some_and(|e| e.contains("budget"))
        );

        // Mixed-case name + valid budget queues creation cleanly.
        let _ = app.update(Message::AddAccountBudget("500_000".into()));
        let _ = app.update(Message::AddAccountSubmit);
        assert!(app.add_account_busy);
        assert!(app.add_account_error.is_none());

        let _ = app.update(Message::AddAccountFinished(Ok((
            Provider::Claude,
            "tokenburner000".into(),
            Ok(trogdor::onboarding::LoginLaunchOutcome::TerminalLaunched {
                terminal: "Terminal.app".into(),
                account_id: "tokenburner000".into(),
                fallback_command: "trogdor login tokenburner000".into(),
                env_preview: "CLAUDE_CONFIG_DIR=...".into(),
            }),
        ))));
        assert!(!app.add_account_busy);
        assert_eq!(
            app.add_account_created,
            Some((Provider::Claude, "tokenburner000".into()))
        );
        assert!(app.add_account_name.is_empty());
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|n| n.contains("tokenburner000"))
        );

        // Escape dismisses the inline Add Account panel cleanly.
        let _ = app.update(Message::Event(
            app.main_window,
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                physical_key: iced::keyboard::key::Physical::Code(
                    iced::keyboard::key::Code::Escape,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            }),
        ));
        assert!(!app.add_account_open);

        // Demo mode blocks opening Add Account.
        app.args.demo = true;
        let _ = app.update(Message::AddAccountToggle(true));
        assert!(!app.add_account_open);
    }

    #[test]
    fn add_account_panel_and_crew_private_detail_cover_all_five_states_and_blockers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.mode = RoutingMode::Crew;
        let c = appearance::colors(DesktopTheme::Graphite);

        // 1. Empty state: panel open with blank fields renders cleanly; submitting shows inline error instead of dead-clicking.
        let _ = app.update(Message::AddAccountToggle(true));
        assert!(app.add_account_open);
        assert!(app.add_account_blocker().is_none());
        let _ = app.account_tiles(c);
        let _ = app.update(Message::AddAccountSubmit);
        assert!(
            app.add_account_error.is_some(),
            "submitting empty name must immediately surface an inline validation error"
        );
        let _ = app.add_account_panel(c);

        // 2. Partial state: mixed-case TokenBurner000 + formatted budget preview and invalid budget warning.
        let _ = app.update(Message::AddAccountName("TokenBurner000".into()));
        let _ = app.update(Message::AddAccountBudget("500,000".into()));
        assert!(app.add_account_error.is_none());
        let _ = app.add_account_panel(c);
        let _ = app.update(Message::AddAccountBudget("1000000000001".into()));
        let _ = app.add_account_panel(c);

        // 3. Loading / blocker states: add_account_busy, routing_target, and host_mutation_busy.
        app.add_account_busy = true;
        assert!(app.add_account_blocker().is_some());
        let _ = app.account_tiles(c);
        app.add_account_busy = false;
        app.routing_target = Some(RoutingMode::Standalone);
        assert!(
            app.add_account_blocker()
                .as_deref()
                .is_some_and(|r| r.contains("Switching routing engine"))
        );
        let _ = app.add_account_panel(c);
        app.routing_target = None;

        // 4. Populated post-create state with inline status feedback (including long status > 180 chars & pending sign-in).
        app.add_account_created = Some((Provider::Claude, "tokenburner000".into()));
        app.add_account_status = Some(format!(
            "Sign-in not detected yet for tokenburner000: {}",
            "complete browser OAuth and return to terminal ".repeat(5)
        ));
        let _ = app.account_tiles(c);
        app.add_account_status =
            Some("Opened Terminal.app (CLAUDE_CONFIG_DIR=...). Complete sign-in there.".into());
        let _ = app.add_account_panel(c);

        // 5. Crew mode Detail::Routing for a private Trogdor account renders sign-in/verify/copy card across auth states.
        let _ = app.update(Message::AddAccountToggle(false));
        let private_acc = crew::Account {
            key: "claude:tokenburner000".into(),
            id: "tokenburner000".into(),
            label: "tokenburner000".into(),
            harness: "claude".into(),
            root: dir.path().join("profiles/tokenburner000"),
            ..Default::default()
        };
        app.account_tab = Detail::Routing;
        // Unknown/loading private_accounts cache
        assert!(app.private_account_auth_ready("tokenburner000").is_none());
        let _ = app.local_detail(false, &private_acc, c);

        // Unauthenticated private account in Crew mode
        app.private_accounts = vec![trogdor::model::Account {
            id: "tokenburner000".into(),
            provider: Provider::Claude,
            enabled: true,
            daily_token_limit: Some(500_000),
            authenticated: false,
        }];
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| !a.authenticated)
        );
        let _ = app.local_detail(false, &private_acc, c);

        // Authenticated private account in Crew mode + blocked state
        app.private_accounts[0].authenticated = true;
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| a.authenticated)
        );
        let _ = app.local_detail(false, &private_acc, c);

        app.shim_busy = true;
        let _ = app.private_account_auth_card(&private_acc, c);
        app.shim_busy = false;

        // 6. Tight viewport heights (e.g., 980x640 with add_account_open + limit_banner + app-footer)
        // fall back cleanly to scrollable tiles while keeping the 44px pager intact.
        let sample_accounts: Vec<crew::Account> = (0..6)
            .map(|idx| crew::Account {
                key: format!("claude:acct-{idx}"),
                id: format!("acct-{idx}"),
                label: format!("Account {idx}"),
                harness: "claude".into(),
                root: dir.path().join(format!("profiles/acct-{idx}")),
                ..Default::default()
            })
            .collect();
        let rows: Vec<Account<'_>> = sample_accounts
            .iter()
            .map(|a| Account::Local(false, a))
            .collect();
        for height in [240.0_f32, 170.0_f32, 80.0_f32] {
            let _ = app.account_grid(&rows, iced::Size::new(940.0, height), c);
        }
        let _ = app.account_grid(&rows[..1], iced::Size::new(940.0, 120.0), c);
    }

    #[test]
    fn tile_quota_headline_and_reset_availability_cover_all_provider_shapes() {
        let now = 1_800_000_000_000_i64;
        let fresh_lim = |label: &str, used_pct: f64| trogdor::usage::Limit {
            label: label.into(),
            used_pct,
            reset_at: Some(now + 3_600_000),
            observed_at: now - 1_000,
            unconfirmed: false,
            local_budget: false,
        };

        // 1. Both 5h and Weekly reported (e.g. Antigravity or Claude with both windows).
        let dual = crew::Account {
            harness: "claude".into(),
            quota_status: "fresh".into(),
            limits: vec![
                fresh_lim("5-hour · All models", 19.2),
                fresh_lim("Weekly · All models", 85.8),
            ],
            ..Default::default()
        };
        assert_eq!(tile_quota_headline(&dual, now), "5h 80.8% · Wk 14.2% left");

        // 2. Claude weekly-only + saturated model-scoped cap explicitly shows 5h —.
        let claude_weekly_only = crew::Account {
            harness: "claude".into(),
            quota_status: "fresh".into(),
            limits: vec![
                fresh_lim("Weekly · All models", 70.9),
                fresh_lim("Weekly · Fable", 100.0),
            ],
            ..Default::default()
        };
        assert_eq!(
            tile_quota_headline(&claude_weekly_only, now),
            "Wk 29.1% · Fable 0% · 5h —"
        );
        // Existing quota_summary contract remains intact.
        assert_eq!(
            quota_summary(&claude_weekly_only, now),
            "29.1% remaining · Fable 0%"
        );

        // 3. Model-scoped 5-hour window is recognized as model-scoped, unlike All models.
        assert!(is_model_scoped_window("5-hour · Fable"));
        assert!(!is_model_scoped_window("5-hour · All models"));

        // 4. Per-account API reset credits (Codex) vs active banked tracker grant (Claude) vs unsupported (Antigravity).
        let codex_with_credits = crew::Account {
            harness: "codex".into(),
            quota_status: "fresh".into(),
            reset_credits: Some(trogdor::quota::ResetCredits {
                available_count: 2,
                items: vec![trogdor::quota::ResetCreditItem {
                    title: "Promo reset".into(),
                    status: "available".into(),
                    expires_at_ms: Some(now + 86_400_000),
                    remaining_count: None,
                }],
            }),
            ..Default::default()
        };
        let codex_avail = account_reset_availability(&codex_with_credits, None, true, false, now);
        assert_eq!(codex_avail.tile_label, "2 resets");
        assert_eq!(codex_avail.detail_pill, "2 available");
        assert!(codex_avail.positive);
        assert!(codex_avail.per_account);

        let mut tracker = trogdor::resets::ResetTrackerCache {
            fetched_at_ms: now - 60_000,
            ..Default::default()
        };
        tracker.events.insert(
            "claude".into(),
            vec![
                trogdor::resets::GlobalResetEvent {
                    id: "active-banked".into(),
                    provider: trogdor::resets::ResetProvider::Claude,
                    occurred_at_ms: now - 3_600_000,
                    kind: trogdor::resets::ResetKind::Banked,
                    scope: "Max weekly banked reset".into(),
                    note: "Promo grant".into(),
                    usable_until_ms: Some(now + 72 * 3_600_000),
                    source_label: "claude-resets.com".into(),
                    url: None,
                },
                trogdor::resets::GlobalResetEvent {
                    id: "expired-banked".into(),
                    provider: trogdor::resets::ResetProvider::Claude,
                    occurred_at_ms: now - 200 * 3_600_000,
                    kind: trogdor::resets::ResetKind::Banked,
                    scope: "Old grant".into(),
                    note: "Expired".into(),
                    usable_until_ms: Some(now - 1_000),
                    source_label: "claude-resets.com".into(),
                    url: None,
                },
            ],
        );
        let claude_banked =
            account_reset_availability(&claude_weekly_only, Some(&tracker), true, false, now);
        assert_eq!(claude_banked.tile_label, "1 reset");
        assert_eq!(claude_banked.detail_pill, "1 provider banked");
        assert!(claude_banked.positive);
        assert!(!claude_banked.per_account);
        assert!(claude_banked.tooltip.contains("claude-resets.com"));

        // Without active banked events, checked Antigravity reports per-account 0 resets,
        // unchecked Antigravity reports unknown ("— resets"), Claude native fallback explains
        // Keychain/API access, and Grok reports no per-account reset-credit API.
        let agy_acc = crew::Account {
            harness: "antigravity".into(),
            quota_status: "fresh".into(),
            ..Default::default()
        };
        let agy_avail = account_reset_availability(&agy_acc, Some(&tracker), true, false, now);
        assert_eq!(agy_avail.tile_label, "0 resets");
        assert_eq!(agy_avail.detail_pill, "0 available");
        assert!(!agy_avail.positive);
        assert!(agy_avail.per_account);
        assert!(agy_avail.tooltip.contains("per-account API"));

        let agy_unchecked = account_reset_availability(&agy_acc, None, false, false, now);
        assert_eq!(agy_unchecked.tile_label, "— resets");
        assert_eq!(agy_unchecked.detail_pill, "Not checked");
        assert!(agy_unchecked.per_account);

        let claude_native = crew::Account {
            harness: "claude".into(),
            quota_status: "fresh".into(),
            vendor_source: trogdor::quota::SOURCE_NATIVE_CLAUDE.into(),
            ..Default::default()
        };
        let claude_native_avail =
            account_reset_availability(&claude_native, None, true, false, now);
        assert_eq!(claude_native_avail.tile_label, "— resets");
        assert_eq!(claude_native_avail.detail_pill, "Needs API access");
        assert!(claude_native_avail.per_account);
        assert!(claude_native_avail.tooltip.contains("Keychain"));

        let grok_acc = crew::Account {
            harness: "grok".into(),
            quota_status: "fresh".into(),
            ..Default::default()
        };
        let grok_avail = account_reset_availability(&grok_acc, None, true, false, now);
        assert_eq!(grok_avail.tile_label, "0 resets");
        assert_eq!(grok_avail.detail_pill, "0 reported");
        assert!(!grok_avail.per_account);
        assert!(grok_avail.tooltip.contains("does not expose a per-account"));

        // Weighted expiry math: expiring a grant with remaining_count=3 subtracts 3, leaving 2.
        let weighted_rc = trogdor::quota::ResetCredits {
            available_count: 5,
            items: vec![
                trogdor::quota::ResetCreditItem {
                    title: "5-hour reset".into(),
                    status: "available".into(),
                    expires_at_ms: Some(now - 1_000),
                    remaining_count: Some(3),
                },
                trogdor::quota::ResetCreditItem {
                    title: "Weekly reset".into(),
                    status: "available".into(),
                    expires_at_ms: Some(now + 86_400_000),
                    remaining_count: Some(2),
                },
            ],
        };
        let (eff_w, eff_items_w) = effective_reset_credits(&weighted_rc, now);
        assert_eq!(eff_w, 2);
        assert_eq!(eff_items_w.len(), 1);
        assert_eq!(eff_items_w[0].title, "Weekly reset");
        let claude_weighted = crew::Account {
            harness: "claude".into(),
            quota_status: "fresh".into(),
            reset_credits: Some(weighted_rc),
            ..Default::default()
        };
        let claude_w_avail = account_reset_availability(&claude_weighted, None, true, false, now);
        assert_eq!(claude_w_avail.tile_label, "2 resets");
        assert!(claude_w_avail.tooltip.contains("(×2)"));

        // Missing Crew Claude profile activates Launch CLI + Check quota now recovery, and merge_quotas propagates it.
        let missing_plan = limits_recovery_plan(
            true,
            true,
            false,
            false,
            false,
            false,
            "unavailable · Profile folder does not exist on disk. Click Launch CLI to recreate and sign in.",
        );
        assert!(missing_plan.show_launch_cli_action);
        assert!(missing_plan.show_actions_check_quota);
        assert!(!missing_plan.show_plan_row_check_quota);

        let missing_root = std::path::PathBuf::from("/tmp/nonexistent-claude-iquint");
        let mut current_missing = crew::Snapshot {
            accounts: vec![crew::Account {
                key: "claude:claude-iquint".into(),
                id: "claude-iquint".into(),
                harness: "claude".into(),
                root: missing_root.clone(),
                vendor_source: "Crew live collector".into(),
                quota_status: "auth_required".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let quotas_missing = crew::Snapshot {
            accounts: vec![crew::Account {
                key: "claude:claude-iquint".into(),
                id: "claude-iquint".into(),
                harness: "claude".into(),
                root: missing_root,
                vendor_source: trogdor::quota::SOURCE.into(),
                quota_status: "unavailable · Profile folder does not exist on disk. Click Launch CLI to recreate and sign in.".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        merge_quotas(&mut current_missing, &quotas_missing);
        assert!(
            current_missing.accounts[0]
                .quota_status
                .contains("Profile folder does not exist")
        );
    }

    #[test]
    fn private_antigravity_auth_and_quota_states_cover_all_five_ux_states() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.mode = RoutingMode::Crew;
        let c = appearance::colors(DesktopTheme::Graphite);
        let now = now_ms();

        app.private_accounts = vec![trogdor::model::Account {
            id: "tokenburner000".into(),
            provider: Provider::Antigravity,
            enabled: true,
            daily_token_limit: None,
            authenticated: false,
        }];
        let mut agy = crew::Account {
            key: "antigravity:tokenburner000".into(),
            id: "tokenburner000".into(),
            label: "tokenburner000".into(),
            harness: "antigravity".into(),
            root: dir.path().join("profiles/tokenburner000"),
            quota_status: "auth_required".into(),
            ..Default::default()
        };

        // State 1: !authenticated, not waiting
        let t1 = private_unconfirmed_tile(false, false, false, false, false, c);
        assert_eq!(t1.badge_label, "Sign-in needed");
        assert_eq!(t1.headline, "Sign-in required");
        assert_eq!(t1.gauge_label, "Open account to sign in");
        let (g1, _) = private_limits_guidance(false, false, false, false, false, c);
        assert_eq!(
            g1,
            "Sign-in needed — launch isolated sign-in before routing."
        );
        let c1 = private_auth_card_state(true, false, false, false, false, c);
        assert_eq!(c1.pill_label, "Sign-in needed");
        app.account_tab = Detail::Limits;
        let _ = app.account_tile(Account::Local(false, &agy), c);
        let _ = app.local_detail(false, &agy, c);
        let _ = app.private_account_auth_card(&agy, c);

        // State 2: !authenticated, waiting_auth armed (live auto-detection + negative detail)
        app.waiting_auth = Some(("tokenburner000".into(), std::time::Instant::now()));
        app.private_auth_details.insert(
            "tokenburner000".into(),
            trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Antigravity,
                authenticated: false,
                expired: false,
                expires_at_ms: None,
                storage: "None".into(),
                detail: "No credentials found in isolated profile yet.".into(),
            },
        );
        app.add_account_open = true;
        app.add_account_created = Some((Provider::Antigravity, "tokenburner000".into()));
        let t2 = private_unconfirmed_tile(false, true, false, false, false, c);
        assert_eq!(t2.badge_label, "Waiting");
        assert_eq!(t2.headline, "Waiting for sign-in…");
        assert_eq!(t2.gauge_label, "Complete sign-in in terminal");
        let (g2, _) = private_limits_guidance(false, true, false, false, false, c);
        assert!(g2.contains("Waiting for terminal sign-in"));
        let c2 = private_auth_card_state(true, false, true, false, false, c);
        assert_eq!(c2.pill_label, "Waiting for sign-in…");
        let _ = app.add_account_panel(c);
        let _ = app.account_tile(Account::Local(false, &agy), c);
        let _ = app.local_detail(false, &agy, c);
        let _ = app.private_account_auth_card(&agy, c);

        // State 3: authenticated + HTTP 403 quota denied (NEVER says "sign in before routing")
        app.waiting_auth = None;
        app.private_accounts[0].authenticated = true;
        app.private_auth_details.insert(
            "tokenburner000".into(),
            trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Antigravity,
                authenticated: true,
                expired: false,
                expires_at_ms: Some(now + 57 * 60_000),
                storage: "Profile file".into(),
                detail: "Signed in (Profile file) · expires in 57m".into(),
            },
        );
        agy.quota_status = "unavailable · Signed in, but provider denied quota access (HTTP 403). First-run CLI onboarding, terms, or plan eligibility may be incomplete — click Launch CLI once to finish setup.".into();
        assert!(trogdor::quota::is_quota_forbidden(&agy.quota_status));
        let q403_note = quota_state(&agy, 3600, now).unwrap();
        assert!(
            !q403_note.ends_with(".."),
            "quota_state must not produce double trailing periods: {q403_note}"
        );
        let bare_unavail = crew::Account {
            quota_status: "unavailable".into(),
            ..agy.clone()
        };
        let bare_note = quota_state(&bare_unavail, 3600, now).unwrap();
        assert!(
            !bare_note.to_lowercase().contains("sign-in")
                && !bare_note.to_lowercase().contains("sign in"),
            "bare unavailable must not suggest sign-in: {bare_note}"
        );
        let t3 = private_unconfirmed_tile(true, false, true, false, false, c);
        assert_eq!(t3.badge_label, "Signed in");
        assert_eq!(t3.headline, "Signed in · quota HTTP 403");
        assert_eq!(t3.gauge_label, "Launch CLI once to finish setup");
        let (g3, _) = private_limits_guidance(true, false, true, false, false, c);
        assert!(g3.contains("HTTP 403"));
        assert!(g3.contains("Launch CLI"));
        assert!(!g3.contains("sign in before routing"));
        let c3 = private_auth_card_state(true, true, false, true, false, c);
        assert_eq!(c3.pill_label, "Signed in");
        assert!(c3.subtitle.contains("HTTP 403"));
        assert!(c3.subtitle.contains("Launch CLI"));
        let _ = app.add_account_panel(c);
        let _ = app.account_tile(Account::Local(false, &agy), c);
        let _ = app.local_detail(false, &agy, c);
        let _ = app.private_account_auth_card(&agy, c);

        // State 4: authenticated + quota polling (and authenticated + generic unavailable)
        agy.quota_status = "pending".into();
        app.quota_polling = true;
        let t4_poll = private_unconfirmed_tile(true, false, false, false, true, c);
        assert_eq!(t4_poll.badge_label, "Signed in");
        assert_eq!(t4_poll.headline, "Signed in · checking quota…");
        assert_eq!(t4_poll.gauge_label, "Reading provider allowance…");
        let (g4_poll, _) = private_limits_guidance(true, false, false, false, true, c);
        assert_eq!(g4_poll, "Signed in — checking provider quota…");
        let _ = app.account_tile(Account::Local(false, &agy), c);
        let _ = app.local_detail(false, &agy, c);

        app.quota_polling = false;
        let t4_unavail = private_unconfirmed_tile(true, false, false, false, false, c);
        assert_eq!(t4_unavail.badge_label, "Signed in");
        assert_eq!(t4_unavail.headline, "Signed in · quota unavailable");
        assert_eq!(t4_unavail.gauge_label, "Open limits to check quota");
        let (g4_unavail, _) = private_limits_guidance(true, false, false, false, false, c);
        assert!(g4_unavail.contains("Signed in — provider quota is currently unavailable"));
        assert!(!g4_unavail.contains("sign in before routing"));
        let _ = app.account_tile(Account::Local(false, &agy), c);
        let _ = app.local_detail(false, &agy, c);

        // State 5: authenticated + fresh quota (returns to normal quota tile/limits display)
        agy.quota_status = "fresh".into();
        agy.limits = vec![
            trogdor::usage::Limit {
                label: "5-hour · All models".into(),
                used_pct: 12.0,
                reset_at: Some(now + 3_600_000),
                observed_at: now - 1_000,
                unconfirmed: false,
                local_budget: false,
            },
            trogdor::usage::Limit {
                label: "Weekly · All models".into(),
                used_pct: 25.0,
                reset_at: Some(now + 86_400_000),
                observed_at: now - 1_000,
                unconfirmed: false,
                local_budget: false,
            },
        ];
        assert!(matches!(
            classify_quota(&agy, now),
            QuotaDisplayState::Fresh(_)
        ));
        assert_eq!(tile_quota_headline(&agy, now), "5h 88.0% · Wk 75.0% left");
        let _ = app.account_tile(Account::Local(false, &agy), c);
        let _ = app.local_detail(false, &agy, c);
        let _ = app.private_account_auth_card(&agy, c);
    }

    #[test]
    fn antigravity_stale_keychain_refresh_pending_403_and_disabled_5h_surface_honestly() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.mode = RoutingMode::Crew;
        app.account_tab = Detail::Limits;
        let c = appearance::colors(DesktopTheme::Graphite);
        let now = 1_800_000_000_000_i64;

        let make_limit = |label: &str, used_pct: f64, observed_at: i64, unconfirmed: bool| {
            trogdor::usage::Limit {
                label: label.into(),
                used_pct,
                reset_at: Some(now + 3 * 86_400_000),
                observed_at,
                local_budget: false,
                unconfirmed,
            }
        };

        // 1. Near-depleted Antigravity (Gemini Weekly 99.8% used, gemini-5h disabled/omitted,
        //    untouched Claude & GPT 5h = 0% used) MUST prefer Gemini windows and NEVER show `5h 100%`.
        let near_depleted_fresh = crew::Account {
            key: "antigravity:antigravity-local".into(),
            id: "antigravity-local".into(),
            label: "Antigravity Local".into(),
            harness: "antigravity".into(),
            quota_status: "fresh".into(),
            limits: vec![
                make_limit("Gemini Models · Weekly Limit", 99.8, now - 1_000, false),
                make_limit(
                    "Claude and GPT models · Weekly Limit",
                    0.0,
                    now - 1_000,
                    false,
                ),
                make_limit(
                    "Claude and GPT models · Five Hour Limit",
                    0.0,
                    now - 1_000,
                    false,
                ),
            ],
            ..Default::default()
        };
        let primary = primary_quota_limits(&near_depleted_fresh);
        assert_eq!(primary.len(), 1);
        assert_eq!(primary[0].label, "Gemini Models · Weekly Limit");
        let headline_fresh = tile_quota_headline(&near_depleted_fresh, now);
        assert_eq!(headline_fresh, "Wk 0.2% left · 5h disabled");
        assert!(
            !headline_fresh.contains("5h 100"),
            "untouched Claude/GPT 5h bucket must never masquerade as Gemini 5h 100%: {headline_fresh}"
        );
        assert_eq!(
            classify_quota(&near_depleted_fresh, now),
            QuotaDisplayState::Fresh(99.8)
        );
        assert_eq!(quota_summary(&near_depleted_fresh, now), "0.2% remaining");

        // When both Gemini windows are present alongside Claude/GPT, primary limits keep both Gemini windows.
        let mut dual_gemini = near_depleted_fresh.clone();
        dual_gemini.limits.push(make_limit(
            "Gemini Models · Five Hour Limit",
            20.0,
            now - 1_000,
            false,
        ));
        assert_eq!(primary_quota_limits(&dual_gemini).len(), 2);
        assert_eq!(
            tile_quota_headline(&dual_gemini, now),
            "5h 80.0% · Wk 0.2% left"
        );

        // 2. Stale Antigravity limits + macOS Keychain -25293 MUST surface "Keychain access needed" on the card!
        let mut stale_keychain = near_depleted_fresh.clone();
        stale_keychain.limits[0].observed_at = now - 2 * 86_400_000;
        stale_keychain.limits[0].unconfirmed = true;
        stale_keychain.quota_status = "stale · Keychain access required (macOS -25293).".into();
        assert_eq!(
            classify_quota(&stale_keychain, now),
            QuotaDisplayState::Stale(99.8)
        );
        assert_eq!(
            tile_badge_label(classify_quota(&stale_keychain, now), false),
            "Last known"
        );
        assert_eq!(
            tile_quota_headline(&stale_keychain, now),
            "Wk 0.2% · 5h — · last known"
        );
        if cfg!(target_os = "macos") {
            assert_eq!(
                quota_reset_summary(&stale_keychain, now),
                "Keychain access needed · open Limits"
            );
        }
        let kc_note = quota_state(&stale_keychain, 3600, now).unwrap();
        assert!(
            !kc_note.contains(".)."),
            "quota_state must not produce period-before-paren: {kc_note}"
        );
        let _ = app.account_tile(Account::Local(true, &stale_keychain), c);
        let _ = app.local_detail(true, &stale_keychain, c);

        // 3. Antigravity 60m refresh-pending: unconfirmed private, stale private, and stale/unconfirmed Crew
        //    plus single non-duplicate Check quota now invariant across Detail::Limits and private_account_auth_card.
        let refresh_status = "unavailable · Antigravity 60m session token expired (refresh token saved). Click Launch CLI once to refresh session, then Check quota now.";
        assert!(trogdor::quota::is_antigravity_refresh_pending(
            refresh_status
        ));

        app.private_accounts = vec![trogdor::model::Account {
            id: "tokenburner000".into(),
            provider: Provider::Antigravity,
            enabled: true,
            daily_token_limit: None,
            authenticated: true,
        }];
        let priv_unconfirmed = crew::Account {
            key: "antigravity:tokenburner000".into(),
            id: "tokenburner000".into(),
            label: "tokenburner000".into(),
            harness: "antigravity".into(),
            root: dir.path().join("profiles/tokenburner000"),
            quota_status: refresh_status.into(),
            ..Default::default()
        };
        let pt = private_unconfirmed_tile(true, false, false, true, false, c);
        assert_eq!(pt.badge_label, "Signed in");
        assert_eq!(pt.badge_color, c.accent);
        assert_eq!(pt.headline, "Signed in · refresh session");
        assert_eq!(pt.gauge_label, "Launch CLI once to refresh");
        let (pg, pg_col) = private_limits_guidance(true, false, false, true, false, c);
        assert_eq!(pg, ANTIGRAVITY_REFRESH_PENDING_GUIDANCE);
        assert_eq!(pg_col, c.warning);
        let pc = private_auth_card_state(true, true, false, false, true, c);
        assert_eq!(pc.pill_label, "Signed in");
        assert_eq!(pc.subtitle, ANTIGRAVITY_REFRESH_PENDING_GUIDANCE);
        assert_eq!(
            tile_quota_headline(&priv_unconfirmed, now),
            "Signed in · refresh session"
        );
        assert_eq!(
            quota_reset_summary(&priv_unconfirmed, now),
            "Session expired · click Launch CLI"
        );
        let _ = app.account_tile(Account::Local(false, &priv_unconfirmed), c);
        let _ = app.local_detail(false, &priv_unconfirmed, c);
        let _ = app.private_account_auth_card(&priv_unconfirmed, c);

        // Stale limits + refresh-pending (both Crew and Private) surface gauge recovery cue.
        let mut stale_refresh = stale_keychain.clone();
        stale_refresh.quota_status = "stale · Antigravity 60m session token expired (refresh token saved). Click Launch CLI once to refresh session, then Check quota now.".into();
        assert_eq!(
            quota_reset_summary(&stale_refresh, now),
            "Session expired · click Launch CLI"
        );
        let _ = app.account_tile(Account::Local(true, &stale_refresh), c);
        let _ = app.local_detail(true, &stale_refresh, c);

        // Stale limits + HTTP 403 surfaces gauge recovery cue.
        let mut stale_403 = stale_keychain.clone();
        stale_403.quota_status =
            "stale · Signed in, but provider denied quota access (HTTP 403).".into();
        assert_eq!(
            quota_reset_summary(&stale_403, now),
            "Quota HTTP 403 · click Launch CLI"
        );
        let _ = app.account_tile(Account::Local(true, &stale_403), c);
        let _ = app.local_detail(true, &stale_403, c);

        // Verify Detail::Limits never duplicates "Check quota now" across plan_row + actions
        // for any combination of owner / auth / 403 / refresh_pending / polling.
        for owner in [false, true] {
            for unconfirmed in [false, true] {
                for auth in [false, true] {
                    for is_403 in [false, true] {
                        for is_refresh in [false, true] {
                            for polling in [false, true] {
                                let plan = limits_recovery_plan(
                                    owner,
                                    unconfirmed,
                                    auth,
                                    is_403,
                                    is_refresh,
                                    polling,
                                    if is_refresh {
                                        refresh_status
                                    } else {
                                        "unavailable"
                                    },
                                );
                                assert!(
                                    !(plan.show_plan_row_check_quota
                                        && plan.show_actions_check_quota),
                                    "Check quota now duplicated for owner={owner} unconfirmed={unconfirmed} auth={auth} 403={is_403} refresh={is_refresh} polling={polling}"
                                );
                                if unconfirmed && (is_refresh || (owner && is_403)) {
                                    assert!(!plan.show_plan_row_check_quota);
                                    assert!(plan.show_launch_cli_action);
                                    assert!(plan.show_actions_check_quota);
                                    assert!(plan.suppress_state_note);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn phase6_epoch_zero_resets_keychain_harness_gate_and_setup_demo_locks_hold() {
        let now = 1_800_000_000_000_i64;
        // F-74 & F-86: reset_at == Some(0) or negative is treated as unreported everywhere.
        assert_eq!(monitoring::reset(Some(0), now), "Reset not reported");
        assert_eq!(monitoring::reset(Some(-100), now), "Reset not reported");
        let zero_lim = trogdor::usage::Limit {
            label: "Weekly".into(),
            used_pct: 40.0,
            reset_at: Some(0),
            observed_at: now - 10_000,
            local_budget: false,
            unconfirmed: false,
        };
        let elapsed_lim = trogdor::usage::Limit {
            label: "5h".into(),
            used_pct: 15.0,
            reset_at: Some(now - 5_000),
            observed_at: now - 10_000,
            local_budget: false,
            unconfirmed: false,
        };
        let future_lim = trogdor::usage::Limit {
            label: "Weekly".into(),
            used_pct: 40.0,
            reset_at: Some(now + 7_200_000),
            observed_at: now - 10_000,
            local_budget: false,
            unconfirmed: false,
        };
        assert_eq!(earliest_reset_at(&[&zero_lim, &elapsed_lim], now), None);
        assert_eq!(
            earliest_reset_at(&[&zero_lim, &elapsed_lim, &future_lim], now),
            Some(now + 7_200_000)
        );
        let footer = format_quota_card_footer("claude", &zero_lim, None, false, now);
        assert!(footer.starts_with("Reset not reported · observed"));
        assert!(!footer.contains("1970"));
        assert!(!footer.contains("1969"));
        assert!(!footer.contains("Reset due"));

        // F-81: Keychain authorization gate excludes Gemini/Copilot/Grok and surfaces honest notice.
        let dir = tempfile::tempdir().unwrap();
        let mut app = quota_refresh_app(dir.path());
        app.crew_inventory = Some(crew::Snapshot {
            accounts: vec![
                crew::Account {
                    key: "gemini:gem-1".into(),
                    harness: "gemini".into(),
                    quota_status: "unavailable · Keychain access required (macOS -25293).".into(),
                    ..Default::default()
                },
                crew::Account {
                    key: "grok:grok-1".into(),
                    harness: "grok".into(),
                    quota_status: "unavailable · Keychain access required (macOS -25293).".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        for a in &app.crew_inventory.as_ref().unwrap().accounts {
            assert!(!App::can_authorize_account_keychain(a));
        }
        let task = app.authorize_account_quota(true, "gemini:gem-1".into());
        assert_eq!(task.units(), 0);
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|n| n.contains("local profile files"))
        );

        // F-62: active_reauth_alert returns None when Setup Wizard is open; demo/busy lock reasons populate.
        app.args.capture = None;
        app.args.demo = false;
        app.crew_inventory = Some(crew::Snapshot {
            accounts: vec![crew::Account {
                key: "claude:expired".into(),
                label: "Claude Expired".into(),
                harness: "claude".into(),
                quota_status: "auth_required · HTTP 401 unauthorized".into(),
                quota_checked_at: now - 10_000,
                ..Default::default()
            }],
            ..Default::default()
        });
        assert!(app.active_reauth_alert().is_some());
        app.setup = Some(setup::Setup::new(None));
        assert!(app.active_reauth_alert().is_none());
        app.setup = None;

        app.args.demo = true;
        assert!(app.policy_mutation_lock_reason().is_some());
        assert!(app.maestro_switch_lock_reason().is_some());
        app.args.demo = false;
        app.uninstall_busy = true;
        assert!(app.policy_mutation_lock_reason().is_some());
        assert!(app.maestro_switch_lock_reason().is_some());
    }
}
