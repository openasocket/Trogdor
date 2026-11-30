//! Additional observation-only adapters. These never become managed routing providers implicitly.
use super::*;
use zeroize::{Zeroize, Zeroizing};
pub(super) async fn probe(harness: &str, config: &Path) -> Result<Probe> {
    let _permit = PROBES.acquire().await?;
    match harness {
        "gemini" => gemini(config).await,
        "copilot" => copilot(config).await,
        "grok" => grok(config).await,
        _ => anyhow::bail!("Provider has no quota protocol."),
    }
}
#[derive(serde::Deserialize)]
struct Credential {
    access_token: String,
    expiry_date: Option<i64>,
}
impl Drop for Credential {
    fn drop(&mut self) {
        self.access_token.zeroize();
    }
}
async fn gemini(config: &Path) -> Result<Probe> {
    let bytes = Zeroizing::new(profiles::read_bounded(
        &config.join("oauth_creds.json"),
        256 * 1024,
    )?);
    let credential: Credential = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Saved Gemini credential is invalid."))?;
    ensure!(
        !credential.access_token.is_empty()
            && credential.access_token.len() <= 16384
            && credential.expiry_date.is_some_and(|t| t > crate::now_ms()),
        "Gemini sign-in needs refresh."
    );
    let client = http::client()?;
    let post = async |method: &str, body: Value| -> Result<Value> {
        http::response(
            client
                .post(format!(
                    "https://cloudcode-pa.googleapis.com/v1internal:{method}"
                ))
                .bearer_auth(&credential.access_token)
                .header("Content-Type", "application/json")
                .body(body.to_string()),
        )
        .await
    };
    let account = post("loadCodeAssist", json!({})).await?;
    let project = account["cloudaicompanionProject"]
        .as_str()
        .or_else(|| account["cloudaicompanionProject"]["id"].as_str())
        .filter(|s| !s.is_empty() && s.len() < 1024)
        .context("Gemini project unavailable.")?;
    let data = post("retrieveUserQuota", json!({"project":project})).await?;
    let mut result = parse_gemini(&data)?;
    result.plan = account["currentTier"]["name"]
        .as_str()
        .map(label)
        .transpose()?;
    Ok(result)
}
pub(super) fn parse_gemini(data: &Value) -> Result<Probe> {
    let mut windows = vec![];
    for (i, b) in data["buckets"]
        .as_array()
        .context("Gemini quota unavailable.")?
        .iter()
        .enumerate()
    {
        let model = label(b["modelId"].as_str().context("Missing quota model.")?)?;
        let reset_ms = reset(b["resetTime"].as_str());
        let remaining = match b.get("remainingFraction") {
            Some(v) => v.as_f64().context("Missing remaining quota.")?,
            // Proto3 JSON omits default-zero float fields when a bucket hits 0% remaining.
            None if reset_ms.is_some() => 0.0,
            None => anyhow::bail!("Missing remaining quota."),
        };
        push(
            &mut windows,
            format!("gemini-{i}"),
            model,
            100. * (1. - remaining),
            reset_ms,
        )?;
    }
    ensure!(!windows.is_empty(), "Gemini did not report quotas.");
    Ok(Probe {
        windows,
        plan: None,
        ..Default::default()
    })
}
pub(super) fn parse_copilot(data: &Value) -> Result<Probe> {
    let q = &data["quotaSnapshots"]["premium_interactions"];
    ensure!(
        q["isUnlimitedEntitlement"] != true && q["entitlementRequests"].as_i64() != Some(-1),
        "Copilot quota is not applicable to this plan."
    );
    let mut windows = vec![];
    push(
        &mut windows,
        "premium-interactions".into(),
        "Copilot · Premium interactions".into(),
        100. - q["remainingPercentage"]
            .as_f64()
            .context("Copilot quota unavailable.")?,
        reset(q["resetDate"].as_str()),
    )?;
    Ok(Probe {
        windows,
        plan: None,
        ..Default::default()
    })
}
async fn copilot(config: &Path) -> Result<Probe> {
    let path = config.join("config.json");
    let auth = tokio::task::spawn_blocking(move || http::file(&path)).await??;
    let access = http::token(&auth["copilot_tokens"]["https://github.com"])?;
    let data = http::response(
        http::client()?
            .get("https://api.github.com/copilot_internal/user")
            .bearer_auth(&*access)
            .header("User-Agent", "Trogdor")
            .header("Accept", "application/json"),
    )
    .await?;
    let q = &data["quota_snapshots"]["premium_interactions"];
    parse_copilot(&json!({"quotaSnapshots":{"premium_interactions":{
        "isUnlimitedEntitlement":q["unlimited"], "entitlementRequests":q["entitlement"],
        "remainingPercentage":q["percent_remaining"], "resetDate":data["quota_reset_date_utc"]
    }}}))
}
pub(super) fn parse_grok(data: &Value) -> Result<Probe> {
    let config = data.get("config").unwrap_or(data);
    let used = config["creditUsagePercent"]
        .as_f64()
        .context("Grok allowance unavailable.")?;
    const RESET_KEYS: &[&str] = &[
        "resetAt",
        "reset_at",
        "nextResetAt",
        "billingCycleEnd",
        "billing_cycle_end",
        "periodEnd",
        "period_end",
        "renewsAt",
        "renews_at",
    ];
    let reset_ms = RESET_KEYS
        .iter()
        .find_map(|k| config.get(*k).and_then(super::parse_timestamp_ms))
        .or_else(|| {
            RESET_KEYS
                .iter()
                .find_map(|k| data.get(*k).and_then(super::parse_timestamp_ms))
        });
    let mut windows = Vec::new();
    push(
        &mut windows,
        "plan-allowance".into(),
        "Grok · Plan allowance".into(),
        used,
        reset_ms,
    )?;
    Ok(Probe {
        windows,
        plan: data["subscription_tier"].as_str().map(label).transpose()?,
        ..Default::default()
    })
}
async fn grok(config: &Path) -> Result<Probe> {
    let path = config.join("auth.json");
    let auth = tokio::task::spawn_blocking(move || http::file(&path)).await??;
    let entries = auth.as_object().context("Grok sign-in is unavailable.")?;
    // Never guess between two signed-in principals or trust a credential-supplied host.
    let mut supported = entries
        .iter()
        .filter(|(key, _)| key.starts_with("https://auth.x.ai::"));
    let (_, credential) = supported.next().context("Grok sign-in is unavailable.")?;
    ensure!(
        supported.next().is_none(),
        "Multiple Grok identities need an explicit profile."
    );
    let access = http::token(&credential["key"])?;
    let data = http::response(
        http::client()?
            .get("https://cli-chat-proxy.grok.com/v1/billing?format=credits")
            .bearer_auth(&*access)
            .header("x-grok-client-mode", "cli")
            .header("x-grok-client-version", "1.0.92"),
    )
    .await?;
    parse_grok(&data)
}
