//! Read-only OpenRouter account metadata. No inference, credential writes or shell execution.
use crate::{crew, profiles};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub context: Option<u64>,
    pub input_usd_per_million: Option<f64>,
    pub output_usd_per_million: Option<f64>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogScope {
    #[default]
    Unknown,
    Key,
    Public,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Overview {
    #[serde(skip)]
    credential_tag: Option<u64>,
    pub configured: bool,
    pub source: String,
    pub observed_at: i64,
    pub catalog_at: i64,
    pub credits_at: i64,
    pub usage: Option<f64>,
    pub daily: Option<f64>,
    pub weekly: Option<f64>,
    pub monthly: Option<f64>,
    pub byok: Option<f64>,
    pub limit: Option<f64>,
    pub limit_known: bool,
    pub remaining: Option<f64>,
    pub total_credits: Option<f64>,
    pub total_usage: Option<f64>,
    pub free_tier: Option<bool>,
    pub expires: Option<String>,
    pub models: Vec<Model>,
    pub catalog_scope: CatalogScope,
    pub api_activity: Option<Activity>,
    pub spend_samples: Vec<SpendSample>,
    pub notices: Vec<String>,
    #[serde(skip)]
    poll_interval_secs: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpendSample {
    pub at: i64,
    pub lifetime_usd: f64,
}
impl Overview {
    fn sample_gap_ms(&self) -> i64 {
        self.poll_interval_secs.clamp(60, 86_400) as i64 * 1000 + 90_000
    }
    pub fn key_has_no_cap(&self) -> bool {
        self.observed_at > 0 && self.limit_known && self.limit.is_none()
    }

    pub fn spend_deltas(&self) -> Vec<f64> {
        self.spend_samples
            .windows(2)
            .filter_map(|w| {
                let elapsed = w[1].at - w[0].at;
                let delta = w[1].lifetime_usd - w[0].lifetime_usd;
                (elapsed > 0 && elapsed <= self.sample_gap_ms() && delta >= 0.).then_some(delta)
            })
            .collect()
    }

    pub fn balance(&self) -> Option<f64> {
        Some((self.total_credits? - self.total_usage?).max(0.))
    }
    pub fn fresh(&self, now: i64) -> bool {
        self.observed_at > 0 && now.saturating_sub(self.observed_at) < 120_000
    }
}
// Deliberately no Debug, Clone or serialization on credentials.
struct Credential {
    key: Zeroizing<String>,
    source: String,
    fallback: bool,
}
fn credential(value: String, source: &str) -> Result<Credential, String> {
    let key = Zeroizing::new(value);
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| (33..=126).contains(&b)) {
        return Err(
            "OpenRouter credential is invalid. Correct it in Crew or its configured environment."
                .into(),
        );
    }
    Ok(Credential {
        key,
        source: source.into(),
        fallback: false,
    })
}
#[derive(PartialEq, Eq)]
enum Assignment {
    Literal(String),
    Keychain { service: String, account: String },
    Unsupported,
}
impl std::fmt::Debug for Assignment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential assignment [redacted]")
    }
}
// Recognize one closed, read-only Keychain idiom; never evaluate shell substitutions.
fn assignment(line: &str, user: &str) -> Option<Assignment> {
    let line = line
        .trim()
        .strip_prefix("export ")
        .unwrap_or(line.trim())
        .trim();
    let (name, value) = line.split_once('=')?;
    if name.trim() != "OPENROUTER_API_KEY" {
        return None;
    }
    let value = value.trim();
    let expr = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    if let Some(cmd) = expr.strip_prefix("$(").and_then(|v| v.strip_suffix(')')) {
        let Some(words) = shlex::split(cmd) else {
            return Some(Assignment::Unsupported);
        };
        if (words.len() == 7 || words.len() == 8)
            && matches!(words[0].as_str(), "security" | "/usr/bin/security")
            && words[1] == "find-generic-password"
            && words[2] == "-a"
            && words[4] == "-s"
            && words[6] == "-w"
            && (words.len() == 7 || words[7] == "2>/dev/null")
            && words[5].len() <= 256
            && words[5]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            let account = if matches!(words[3].as_str(), "$USER" | "${USER}") {
                user
            } else {
                &words[3]
            };
            if !account.is_empty()
                && account.len() <= 128
                && account
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
            {
                return Some(Assignment::Keychain {
                    service: words[5].clone(),
                    account: account.into(),
                });
            }
        }
        return Some(Assignment::Unsupported);
    }
    if value.contains(['$', '`', ';', '\n', '\r', '\\']) {
        return Some(Assignment::Unsupported);
    }
    match shlex::split(value) {
        Some(v) if v.len() == 1 => Some(Assignment::Literal(v[0].clone())),
        _ => Some(Assignment::Unsupported),
    }
}
#[cfg(target_os = "macos")]
fn keychain(service: &str, account: &str) -> Result<Option<String>, String> {
    use security_framework::{os::macos::keychain::SecKeychain, passwords::get_generic_password};
    // No UI on a timer and no subprocess. Only this module reads Keychain in this process.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = LOCK.lock().map_err(|_| "Credential reader stopped.")?;
    let _quiet = SecKeychain::disable_user_interaction().map_err(|_| "Keychain is unavailable.")?;
    match get_generic_password(service, account) {
        Ok(bytes) => {
            let bytes = Zeroizing::new(bytes);
            std::str::from_utf8(&bytes).map(|v| Some(v.to_string())).map_err(|_| "OpenRouter Keychain value is invalid.".into())
        }
        Err(e) if e.code() == -25300 => Ok(None),
        Err(_) => Err("OpenRouter is configured in Keychain, but access is locked or not granted to Trogdor. Unlock the login keychain and grant Trogdor access in Keychain Access, then refresh.".into()),
    }
}
#[cfg(not(target_os = "macos"))]
fn keychain(service: &str, account: &str) -> Result<Option<String>, String> {
    let entry = keyring::v1::Entry::new(service, account)
        .map_err(|_| "Credential store is unavailable.")?;
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::v1::Error::NoEntry) => Ok(None),
        Err(_) => {
            Err("OpenRouter credential store could not be read. Unlock it, then refresh.".into())
        }
    }
}
fn resolve(home: &Path) -> Result<Option<Credential>, String> {
    match std::env::var("OPENROUTER_API_KEY") {
        Ok(key) => return credential(key, "Environment · OPENROUTER_API_KEY").map(Some),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("OpenRouter environment credential is not valid text.".into());
        }
        Err(_) => (),
    }
    let user = std::env::var("USER").unwrap_or_default();
    let mut problem = None;
    if std::env::var_os("CREW_DISABLE_SHELL_ENV_FALLBACK").is_none() {
        for file in [
            ".zshenv",
            ".zprofile",
            ".zshrc",
            ".bash_profile",
            ".bashrc",
            ".profile",
            ".env",
            ".config/crew/.env",
        ] {
            let path = home.join(file);
            let Ok(bytes) = profiles::read_bounded(&path, 256 * 1024) else {
                continue;
            };
            let bytes = Zeroizing::new(bytes);
            let Ok(body) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let Some(value) = body
                .lines()
                .filter_map(|line| assignment(line, &user))
                .next_back()
            else {
                continue;
            };
            match value {
                Assignment::Literal(key) => {
                    let mut c = credential(key, &format!("Environment file · {file}"))?;
                    c.fallback = problem.is_some();
                    return Ok(Some(c));
                }
                Assignment::Keychain { service, account } => match keychain(&service, &account) {
                    Ok(Some(key)) => return credential(key, "Keychain · configured shell reference").map(Some),
                    Ok(None) => problem = Some("OpenRouter Keychain reference has no saved credential.".into()),
                    Err(e) => problem = Some(e),
                },
                Assignment::Unsupported => problem = Some("OpenRouter uses a shell expression that cannot be read without running a shell. Save the key in Crew’s provider settings or a literal environment assignment.".into()),
            }
        }
    }
    match keychain("ai.crew.inference", "openrouter")? {
        Some(key) => credential(key, "Crew · OS credential store").map(Some),
        None => problem.map_or(Ok(None), Err),
    }
}

fn usd(v: &Value) -> Option<f64> {
    let n = v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok())?;
    (n.is_finite() && (0.0..=10_000_000.).contains(&n)).then_some(n)
}
fn clean(v: &Value, limit: usize) -> Option<String> {
    let s = v.as_str()?;
    (!s.is_empty()
        && s.len() <= limit
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| s.into())
}
fn parse_key(body: &Value, out: &mut Overview, now: i64) -> Result<(), String> {
    let d = &body["data"];
    if !d.is_object() || !d.get("usage").is_some_and(|v| usd(v).is_some()) {
        return Err("OpenRouter key response was incomplete; previous values are retained.".into());
    }
    out.usage = usd(&d["usage"]);
    if let Some(usage) = out.usage {
        if out.spend_samples.last().is_some_and(|s| {
            s.at >= now || usage < s.lifetime_usd || now - s.at > out.sample_gap_ms()
        }) {
            out.spend_samples.clear();
        }
        out.spend_samples.push(SpendSample {
            at: now,
            lifetime_usd: usage,
        });
        if out.spend_samples.len() > 61 {
            out.spend_samples.remove(0);
        }
    }
    out.daily = usd(&d["usage_daily"]);
    out.weekly = usd(&d["usage_weekly"]);
    out.monthly = usd(&d["usage_monthly"]);
    out.byok = usd(&d["byok_usage"]);
    out.limit = usd(&d["limit"]);
    out.limit_known = d
        .get("limit")
        .is_some_and(|v| v.is_null() || usd(v).is_some());
    out.remaining = usd(&d["limit_remaining"]);
    out.free_tier = d["is_free_tier"].as_bool();
    out.expires = clean(&d["expires_at"], 64);
    out.observed_at = now;
    Ok(())
}
fn parse_models(body: &Value) -> Result<Vec<Model>, String> {
    let data = body["data"]
        .as_array()
        .ok_or("OpenRouter model catalog was incomplete.")?;
    if data.len() > 4096 {
        return Err("OpenRouter model catalog exceeded its safety limit.".into());
    }
    let mut models = BTreeMap::new();
    for v in data {
        let Some(id) = clean(&v["id"], 160).filter(|s| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._:-".contains(&b))
        }) else {
            continue;
        };
        models.insert(
            id.clone(),
            Model {
                name: clean(&v["name"], 160).unwrap_or_else(|| id.clone()),
                id,
                context: v["context_length"]
                    .as_u64()
                    .filter(|n| *n > 0 && *n <= 100_000_000),
                input_usd_per_million: usd(&v["pricing"]["prompt"]).map(|n| n * 1_000_000.),
                output_usd_per_million: usd(&v["pricing"]["completion"]).map(|n| n * 1_000_000.),
            },
        );
    }
    Ok(models.into_values().collect())
}
async fn get(client: &reqwest::Client, key: &str, endpoint: &'static str) -> Result<Value, String> {
    // Call sites only pass compile-time endpoint names; no user or response-controlled URL.
    let mut response = client
        .get(format!("https://openrouter.ai/api/v1/{endpoint}"))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| format!("OpenRouter {endpoint}: connection failed; refresh to retry."))?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16() {
            401 => "OpenRouter rejected this credential. Update it in Crew, then refresh.".into(),
            403 if endpoint == "activity" => "OpenRouter model history requires management-key analytics access. Crew-recorded activity remains available when published.".into(),
            403 if endpoint == "credits" => "Account balance requires an OpenRouter management key; this key’s spend and limits are shown separately.".into(),
            429 => "OpenRouter rate limited metadata reads. Retry at the next scheduled refresh or increase its interval in Settings.".into(),
            status => format!("OpenRouter {endpoint} is unavailable (HTTP {status}). Previous values are retained."),
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "OpenRouter response was interrupted.")?
    {
        if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err("OpenRouter response exceeded 8 MiB.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "OpenRouter returned invalid metadata.".into())
}
/// Preserve section timestamps on partial failure. Keys are never part of Overview or disk caches.
pub async fn refresh(home: std::path::PathBuf, previous: Overview) -> Overview {
    refresh_scheduled(home, previous, 60).await
}
pub async fn refresh_scheduled(
    home: std::path::PathBuf,
    previous: Overview,
    interval_secs: u64,
) -> Overview {
    let resolved = tokio::task::spawn_blocking(move || resolve(&home)).await;
    let mut out = previous;
    out.notices.clear();
    let cred = match resolved {
        Ok(Ok(Some(c))) => c,
        Ok(Ok(None)) => {
            return Overview {
                notices: vec!["No OpenRouter credential found in Crew or the environment.".into()],
                ..Default::default()
            };
        }
        Ok(Err(e)) => {
            out.configured = true;
            out.notices.push(e);
            return out;
        }
        Err(_) => {
            out.notices
                .push("OpenRouter credential reader could not finish.".into());
            return out;
        }
    };
    // A process-random hash detects credential changes without persisting keys or fingerprints.
    use std::hash::BuildHasher;
    static HASHER: std::sync::LazyLock<std::collections::hash_map::RandomState> =
        std::sync::LazyLock::new(Default::default);
    let tag = HASHER.hash_one(cred.key.as_str());
    if out.credential_tag != Some(tag) {
        out = Overview::default();
    }
    out.credential_tag = Some(tag);
    let interval_secs = interval_secs.clamp(60, 86_400);
    if out.poll_interval_secs != interval_secs {
        out.spend_samples.clear();
        out.poll_interval_secs = interval_secs;
    }
    out.configured = true;
    out.source = cred.source;
    if cred.fallback {
        out.notices.push("The shell Keychain reference was unavailable. Using Crew’s literal environment-file fallback; the credential source is shown in Details.".into());
    }
    let client = match reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(8))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            out.notices
                .push("OpenRouter HTTPS client could not start.".into());
            return out;
        }
    };
    let (key, credits, models, history) = tokio::join!(
        get(&client, &cred.key, "key"),
        get(&client, &cred.key, "credits"),
        get(&client, &cred.key, "models/user"),
        get(&client, &cred.key, "activity")
    );
    let now = crate::now_ms();
    match key {
        Ok(v) => {
            if let Err(e) = parse_key(&v, &mut out, now) {
                out.notices.push(e);
            }
        }
        Err(e) => out.notices.push(e),
    }
    match credits {
        Ok(v) => match (
            usd(&v["data"]["total_credits"]),
            usd(&v["data"]["total_usage"]),
        ) {
            (Some(credits), Some(usage)) => {
                out.total_credits = Some(credits);
                out.total_usage = Some(usage);
                out.credits_at = now;
            }
            _ => out
                .notices
                .push("OpenRouter account balance response was incomplete.".into()),
        },
        Err(e) => out.notices.push(e),
    }
    match history.and_then(|v| parse_activity(&v, now)) {
        Ok(a) => out.api_activity = Some(a),
        Err(e) => out.notices.push(e),
    }
    let models = match models.and_then(|v| parse_models(&v)) {
        Ok(m) => Ok((m, CatalogScope::Key)),
        _ => {
            out.notices.push("Showing the public model catalog; key-specific availability could not be confirmed.".into());
            get(&client, &cred.key, "models")
                .await
                .and_then(|v| parse_models(&v))
                .map(|m| (m, CatalogScope::Public))
        }
    };
    match models {
        Ok((m, scope)) => {
            out.models = m;
            out.catalog_scope = scope;
            out.catalog_at = now;
        }
        Err(e) => out.notices.push(e),
    }
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelUse {
    pub model: String,
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    pub usd: f64,
    pub priced_requests: u64,
    pub token_requests: u64,
    pub estimated_requests: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Activity {
    pub models: Vec<ModelUse>,
    pub daily_usd: Vec<f64>,
    pub observed_at: i64,
    pub last_activity: Option<i64>,
    pub notices: Vec<String>,
}
fn parse_activity(body: &Value, now: i64) -> Result<Activity, String> {
    let rows = body["data"]
        .as_array()
        .ok_or("OpenRouter model history was incomplete.")?;
    if rows.len() > 20_000 {
        return Err("OpenRouter model history exceeded 20,000 rows.".into());
    }
    let mut out = Activity {
        daily_usd: vec![0.; 7],
        observed_at: now,
        ..Default::default()
    };
    let mut models: BTreeMap<String, ModelUse> = BTreeMap::new();
    for row in rows {
        let Some(date) = row["date"].as_str() else {
            continue;
        };
        // OpenRouter may return a UTC ISO timestamp or YYYY-MM-DD.
        let Some(day) = date
            .get(..10)
            .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .and_then(|d| d.and_hms_opt(0, 0, 0))
        else {
            continue;
        };
        let at = day.and_utc().timestamp_millis();
        let ago = now.div_euclid(86_400_000) - at.div_euclid(86_400_000);
        if !(1..=7).contains(&ago) {
            continue;
        }
        let Some(model) = clean(&row["model"], 160) else {
            continue;
        };
        let m = models.entry(model.clone()).or_insert_with(|| ModelUse {
            model,
            ..Default::default()
        });
        let count = row["requests"]
            .as_u64()
            .filter(|n| *n <= 1_000_000_000)
            .unwrap_or(0);
        m.requests = m.requests.saturating_add(count);
        let tokens = |key: &str| row[key].as_u64().filter(|n| *n <= 1_000_000_000_000);
        if let (Some(input), Some(output)) = (tokens("prompt_tokens"), tokens("completion_tokens"))
        {
            m.input = m.input.saturating_add(input);
            m.output = m.output.saturating_add(output);
            m.token_requests = m.token_requests.saturating_add(count);
        }
        if let Some(cost) = usd(&row["usage"]) {
            m.usd += cost;
            m.priced_requests = m.priced_requests.saturating_add(count);
            out.daily_usd[7 - ago as usize] += cost;
        }
        out.last_activity = Some(out.last_activity.map_or(at, |last| last.max(at)));
    }
    out.models = models.into_values().collect();
    Ok(out)
}

/// Only published usage_attempts metadata is read. No prompts, output text or secrets leave this function.
pub fn activity(locations: &crew::Locations, now: i64) -> Activity {
    let mut out = Activity {
        daily_usd: vec![0.; 7],
        observed_at: now,
        ..Default::default()
    };
    let mut models: BTreeMap<String, ModelUse> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for path in &locations.ledgers {
        if !path.exists() {
            continue;
        }
        let result = (|| -> anyhow::Result<()> {
            let db = crew::connect(path)?;
            let exists: bool = db.connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='usage_attempts')", [], |r| r.get(0))?;
            if !exists {
                return Ok(());
            }
            let mut query = db.connection.prepare("SELECT payload, created_at_ms FROM usage_attempts WHERE created_at_ms >= ?1 AND created_at_ms <= ?2 AND length(CAST(payload AS BLOB)) <= 8192 ORDER BY created_at_ms DESC LIMIT 20001")?;
            let rows = query.query_map([now - 7 * 86_400_000, now], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for (i, row) in rows.enumerate() {
                if i == 20_000 {
                    out.notices.push(
                        "Crew usage history reached the 20,000 attempt limit; totals are partial."
                            .into(),
                    );
                    break;
                }
                let (body, at) = row?;
                let Ok(v) = serde_json::from_str::<Value>(&body) else {
                    continue;
                };
                if !matches!(
                    v["provider"].as_str(),
                    Some("open_router" | "openrouter" | "openRouter")
                ) {
                    continue;
                }
                let Some(operation) = clean(&v["operationId"], 256) else {
                    continue;
                };
                let Some(attempt) = clean(&v["providerAttemptId"], 256) else {
                    continue;
                };
                if !seen.insert((operation, attempt)) {
                    continue;
                }
                let id = clean(&v["model"], 160).unwrap_or_else(|| "Model not reported".into());
                let m = models.entry(id.clone()).or_insert_with(|| ModelUse {
                    model: id,
                    ..Default::default()
                });
                m.requests += 1;
                let u = &v["usage"];
                let tokens = |name: &str| {
                    if u[name]["quality"] != "provider_reported" {
                        return None;
                    }
                    u[name]["value"].as_u64().filter(|n| *n <= 1_000_000_000)
                };
                if let (Some(input), Some(output)) = (tokens("inputTokens"), tokens("outputTokens"))
                {
                    m.input = m.input.saturating_add(input);
                    m.output = m.output.saturating_add(output);
                    m.token_requests += 1;
                }
                if u["providerApiCost"]["quality"] == "estimated" {
                    m.estimated_requests += 1;
                }
                if u["providerApiCost"]["quality"] == "provider_reported"
                    && let Some(cost) = usd(&u["providerApiCost"]["valueUsd"])
                {
                    m.usd += cost;
                    m.priced_requests += 1;
                    // UTC calendar buckets; oldest to newest. Current day remains partial.
                    let day = now.div_euclid(86_400_000) - at.div_euclid(86_400_000);
                    if (0..7).contains(&day) {
                        out.daily_usd[6 - day as usize] += cost;
                    }
                }
                out.last_activity = Some(out.last_activity.map_or(at, |last| last.max(at)));
            }
            Ok(())
        })();
        if result.is_err() {
            out.notices.push(
                "A Crew usage ledger could not be read; recorded model totals may be incomplete."
                    .into(),
            );
        }
    }
    out.models = models.into_values().collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn key_cap_requires_valid_explicit_limit_and_never_means_account_credit() {
        let mut o = Overview::default();
        assert!(!o.key_has_no_cap());
        for value in [
            serde_json::json!({"usage":0.}),
            serde_json::json!({"usage":0.,"limit":"broken"}),
            serde_json::json!({"usage":0.,"limit":-1}),
        ] {
            parse_key(&json!({"data":value}), &mut o, 100).unwrap();
            assert!(!o.key_has_no_cap());
        }
        parse_key(
            &json!({"data":{"usage":7.,"limit":null,"limit_remaining":null}}),
            &mut o,
            200,
        )
        .unwrap();
        assert!(o.key_has_no_cap());
        assert_eq!(o.balance(), None);
        o.total_credits = Some(50.);
        o.total_usage = Some(9.);
        assert_eq!(o.balance(), Some(41.));
        parse_key(
            &json!({"data":{"usage":7.,"limit":10.,"limit_remaining":3.}}),
            &mut o,
            300,
        )
        .unwrap();
        assert!(!o.key_has_no_cap());
        assert_eq!(o.remaining, Some(3.));
        assert_eq!(o.balance(), Some(41.));
        assert!(parse_models(&json!({"data":[]})).unwrap().is_empty());
    }
    #[test]
    fn live_spend_intervals_do_not_bridge_outages_resets_or_clock_reversals() {
        let mut o = Overview::default();
        for (at, value) in [(1_000, 1.0), (61_000, 1.25), (121_000, 1.25)] {
            parse_key(&json!({"data":{"usage":value}}), &mut o, at).unwrap();
        }
        assert_eq!(o.spend_deltas(), vec![0.25, 0.]);
        parse_key(&json!({"data":{"usage":3.0}}), &mut o, 500_000).unwrap();
        assert!(o.spend_deltas().is_empty());
        parse_key(&json!({"data":{"usage":1.0}}), &mut o, 560_000).unwrap();
        assert!(o.spend_deltas().is_empty());
        parse_key(&json!({"data":{"usage":2.0}}), &mut o, 550_000).unwrap();
        assert!(o.spend_deltas().is_empty());
        for i in 0..100 {
            parse_key(&json!({"data":{"usage":2.0}}), &mut o, 600_000 + i * 60_000).unwrap();
        }
        assert_eq!(o.spend_samples.len(), 61);
    }
    #[test]
    fn slower_scheduled_cloud_reads_keep_measured_deltas_but_not_outage_bridges() {
        let mut o = Overview {
            poll_interval_secs: 600,
            ..Default::default()
        };
        parse_key(&json!({"data":{"usage":1.0}}), &mut o, 100_000).unwrap();
        parse_key(&json!({"data":{"usage":1.25}}), &mut o, 700_000).unwrap();
        assert_eq!(o.spend_deltas(), vec![0.25]);
        assert!(!o.fresh(900_000));
        parse_key(&json!({"data":{"usage":2.0}}), &mut o, 1_900_000).unwrap();
        assert!(o.spend_deltas().is_empty());
    }
    #[test]
    fn activity_uses_only_completed_days_and_keeps_unknown_costs_unknown() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-28T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let a=parse_activity(&json!({"data":[
            {"date":"2026-11-28","model":"a","requests":1,"usage":99},
            {"date":"2026-11-27","model":"a","requests":2,"usage":0.5,"prompt_tokens":100,"completion_tokens":50},
            {"date":"2026-11-27","model":"a","requests":1},
            {"date":"2026-11-01","model":"a","requests":1,"usage":99},
            {"date":"invalid","model":"a","requests":1,"usage":99}
        ]}),now).unwrap();
        assert_eq!(a.models.len(), 1);
        assert_eq!(a.models[0].requests, 3);
        assert_eq!(a.models[0].priced_requests, 2);
        assert_eq!(a.models[0].token_requests, 2);
        assert_eq!(a.daily_usd, vec![0., 0., 0., 0., 0., 0., 0.5]);
        assert!(parse_activity(&json!({"data":{}}), now).is_err());
    }
    #[test]
    fn closed_shell_parser_never_evaluates_commands() {
        assert_eq!(
            assignment(
                "export OPENROUTER_API_KEY=\"$(security find-generic-password -a \"$USER\" -s crew.openrouter -w 2>/dev/null)\"",
                "alice"
            ),
            Some(Assignment::Keychain {
                service: "crew.openrouter".into(),
                account: "alice".into()
            })
        );
        for bad in [
            "$(curl evil)",
            "$(security find-generic-password -a $USER -s x -w; touch /x)",
            "`cat /secret`",
            "${OTHER}",
            "foo;echo bar",
        ] {
            assert_eq!(
                assignment(&format!("OPENROUTER_API_KEY={bad}"), "alice"),
                Some(Assignment::Unsupported)
            );
        }
        assert_eq!(
            assignment("export OPENROUTER_API_KEY='test-key' # comment", "alice"),
            Some(Assignment::Literal("test-key".into()))
        );
        assert!(credential("key\nInjected: secret".into(), "test").is_err());
    }
    #[test]
    fn invalid_or_partial_sections_do_not_become_fresh_and_secrets_do_not_escape() {
        let mut out = Overview::default();
        parse_key(&json!({"data":{"usage":1.2,"usage_daily":0.5,"limit_remaining":-1,"label":"private-label","creator_user_id":"secret"}}), &mut out, 42).unwrap();
        assert_eq!(out.daily, Some(0.5));
        assert_eq!(out.remaining, None);
        assert!(parse_key(&json!({"data":{}}), &mut out, 99).is_err());
        assert_eq!(out.observed_at, 42);
        assert!(!serde_json::to_string(&out).unwrap().contains("secret"));
        assert!(
            !serde_json::to_string(&out)
                .unwrap()
                .contains("private-label")
        );
        let models = parse_models(&json!({"data":[{"id":"vendor/model","pricing":{"prompt":"0.000001","completion":"NaN"},"context_length":128000},{"id":"bad\nmodel"},{"id":"vendor/model","name":"Model"}]})).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "vendor/model");
        assert!(parse_models(&json!({"data":vec![json!({"id":"x"});4097]})).is_err());
        assert!(parse_activity(&json!({"data":vec![json!({});20001]}), 42).is_err());
    }
    #[test]
    fn ledger_usage_deduplicates_attempts_preserves_unknowns_and_never_writes_source() {
        let dir = tempfile::tempdir().unwrap();
        let l = crew::Locations::new(dir.path().into(), dir.path().join("config"));
        std::fs::create_dir_all(&l.config).unwrap();
        let c = rusqlite::Connection::open(&l.ledgers[0]).unwrap();
        c.execute_batch("CREATE TABLE usage_attempts(payload TEXT,created_at_ms INTEGER)")
            .unwrap();
        let now = 1_800_000_000_000;
        for (op, cost) in [("a", json!(0.25)), ("b", Value::Null), ("a", json!(0.25))] {
            let v = json!({"operationId":op,"providerAttemptId":"attempt","provider":"open_router","model":"vendor/model","usage":{"inputTokens":{"value":10,"quality":"provider_reported"},"outputTokens":{"value":5,"quality":"provider_reported"},"providerApiCost":{"valueUsd":cost,"quality":"provider_reported"}}});
            c.execute(
                "INSERT INTO usage_attempts VALUES(?1,?2)",
                rusqlite::params![v.to_string(), now - 1000],
            )
            .unwrap();
        }
        let estimated = json!({"operationId":"c","providerAttemptId":"attempt","provider":"open_router","model":"vendor/model","usage":{"inputTokens":{"value":700,"quality":"unknown"},"outputTokens":{"value":200,"quality":"estimated"},"providerApiCost":{"valueUsd":5,"quality":"estimated"}}});
        c.execute(
            "INSERT INTO usage_attempts VALUES(?1,?2)",
            rusqlite::params![estimated.to_string(), now - 500],
        )
        .unwrap();
        drop(c);
        let before = std::fs::read(&l.ledgers[0]).unwrap();
        let result = activity(&l, now);
        assert_eq!(result.models.len(), 1);
        assert_eq!(result.models[0].requests, 3);
        assert_eq!(result.models[0].estimated_requests, 1);
        assert_eq!(result.models[0].token_requests, 2);
        assert_eq!(result.models[0].input, 20);
        assert_eq!(result.models[0].priced_requests, 1);
        assert_eq!(result.daily_usd.iter().sum::<f64>(), 0.25);
        assert_eq!(before, std::fs::read(&l.ledgers[0]).unwrap());
        assert!(!Path::new(&format!("{}-shm", l.ledgers[0].display())).exists());
    }
}
