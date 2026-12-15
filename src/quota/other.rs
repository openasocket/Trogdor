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
    let cred_path = config.join("oauth_creds.json");
    let read_res =
        tokio::task::spawn_blocking(move || profiles::read_bounded(&cred_path, 256 * 1024)).await?;
    let raw = match read_res {
        Ok(b) => b,
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
        {
            anyhow::bail!("Gemini CLI sign-in not found. Click Launch CLI to sign in.");
        }
        Err(err) => return Err(err),
    };
    let bytes = Zeroizing::new(raw);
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
        reset_credits: super::parse_embedded_reset_credits(data, crate::now_ms()),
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
        reset_credits: super::parse_embedded_reset_credits(data, crate::now_ms()),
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
        reset_credits: super::parse_embedded_reset_credits(config, crate::now_ms())
            .or_else(|| super::parse_embedded_reset_credits(data, crate::now_ms())),
        ..Default::default()
    })
}

/// Parser for Grok 2.0+ unified Cursor-backed `DashboardService/GetCurrentPeriodUsage`.
pub(super) fn parse_grok_cursor(data: &Value) -> Result<Probe> {
    ensure!(data.is_object(), "Grok allowance unavailable.");
    let plan_usage = data
        .get("planUsage")
        .filter(|v| v.is_object())
        .context("Grok allowance unavailable.")?;
    let start_ms = data
        .get("billingCycleStart")
        .and_then(super::parse_timestamp_ms);
    let reset_ms = data
        .get("billingCycleEnd")
        .and_then(super::parse_timestamp_ms);
    let used = match plan_usage
        .get("totalPercentUsed")
        .or_else(|| plan_usage.get("autoPercentUsed"))
    {
        Some(v) => v.as_f64().context("Grok allowance unavailable.")?,
        // Proto3 JSON omits default-zero float fields when 0% of an active cycle is used.
        None if data["enabled"] == true && reset_ms.is_some() => 0.0,
        None => anyhow::bail!("Grok allowance unavailable."),
    };
    let (key, name) = match (start_ms, reset_ms) {
        (Some(start), Some(end)) if end > start => {
            let days = (end - start) as f64 / 86_400_000.0;
            if (5.5..=8.5).contains(&days) {
                ("weekly", "Grok · Weekly allowance")
            } else if (27.0..=33.0).contains(&days) {
                ("monthly", "Grok · Monthly allowance")
            } else {
                ("plan-allowance", "Grok · Plan allowance")
            }
        }
        _ => ("plan-allowance", "Grok · Plan allowance"),
    };
    let mut windows = Vec::new();
    for short_key in ["fiveHourUsage", "five_hour", "shortWindow", "short_window"] {
        if let Some(short) = plan_usage
            .get(short_key)
            .or_else(|| data.get(short_key))
            .filter(|v| v.is_object())
            && let Some(short_used) = short
                .get("usedPercent")
                .or_else(|| short.get("percentUsed"))
                .or_else(|| short.get("totalPercentUsed"))
                .or_else(|| short.get("utilization"))
                .and_then(Value::as_f64)
        {
            let short_reset = ["resetAt", "reset_at", "resetsAt", "resets_at"]
                .iter()
                .find_map(|k| short.get(*k).and_then(super::parse_timestamp_ms));
            let _ = push(
                &mut windows,
                "five-hour".into(),
                "Grok · 5-hour allowance".into(),
                short_used,
                short_reset,
            );
            break;
        }
    }
    push(&mut windows, key.into(), name.into(), used, reset_ms)?;
    Ok(Probe {
        windows,
        plan: data["plan"].as_str().map(label).transpose()?,
        reset_credits: super::parse_embedded_reset_credits(plan_usage, crate::now_ms())
            .or_else(|| super::parse_embedded_reset_credits(data, crate::now_ms())),
        ..Default::default()
    })
}

enum GrokAuth<'a> {
    Cursor(&'a Value),
    Xai(&'a Value),
}

fn select_grok_auth<'a>(
    entries: &'a serde_json::Map<String, Value>,
    now_ms: i64,
) -> Result<GrokAuth<'a>> {
    let is_unexpired = |entry: &Value| match entry.get("expires_at") {
        None | Some(Value::Null) => true,
        Some(v) => super::parse_timestamp_ms(v).is_some_and(|exp| exp > now_ms),
    };
    let cursor = entries
        .get("cursor::session")
        .filter(|v| v.is_object() && http::token(&v["key"]).is_ok());
    if let Some(c) = cursor
        && is_unexpired(c)
    {
        return Ok(GrokAuth::Cursor(c));
    }
    // Never guess between two signed-in xAI principals or trust a credential-supplied host.
    let mut supported = entries
        .iter()
        .filter(|(key, _)| key.starts_with("https://auth.x.ai::"));
    if let Some((_, first)) = supported.next() {
        let multiple = supported.next().is_some();
        if !multiple && (cursor.is_none() || is_unexpired(first)) {
            return Ok(GrokAuth::Xai(first));
        }
        if cursor.is_none() {
            anyhow::bail!("Multiple Grok identities need an explicit profile.");
        }
    }
    if let Some(c) = cursor {
        return Ok(GrokAuth::Cursor(c));
    }
    anyhow::bail!("Grok sign-in is unavailable.")
}

async fn grok(config: &Path) -> Result<Probe> {
    let path = config.join("auth.json");
    let auth = tokio::task::spawn_blocking(move || http::file(&path)).await??;
    let entries = auth.as_object().context("Grok sign-in is unavailable.")?;
    match select_grok_auth(entries, crate::now_ms())? {
        GrokAuth::Cursor(credential) => {
            let access = http::token(&credential["key"])?;
            let data = http::response(
                http::client()?
                    .post(
                        "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage",
                    )
                    .bearer_auth(&*access)
                    .header("Content-Type", "application/json")
                    .header("Connect-Protocol-Version", "1")
                    .body("{}"),
            )
            .await?;
            parse_grok_cursor(&data)
        }
        GrokAuth::Xai(credential) => {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_grok_auth_prefers_unexpired_cursor_and_rejects_ambiguous_legacy() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-02T07:00:00Z")
            .unwrap()
            .timestamp_millis();

        // Live Grok 2.0.7 upgraded state: valid cursor::session + expired xAI entry.
        let both = json!({
            "cursor::session": {"key": "cursor-tok", "expires_at": "2027-01-29T17:42:29Z"},
            "https://auth.x.ai::id-1": {"key": "old-xai-tok", "expires_at": "2026-11-30T21:36:38Z"}
        });
        assert!(matches!(
            select_grok_auth(both.as_object().unwrap(), now).unwrap(),
            GrokAuth::Cursor(_)
        ));

        // Expired cursor::session + unexpired legacy xAI entry falls back to xAI.
        let legacy_fresh = json!({
            "cursor::session": {"key": "expired-cursor", "expires_at": "2026-11-01T00:00:00Z"},
            "https://auth.x.ai::id-1": {"key": "fresh-xai-tok", "expires_at": "2027-01-01T00:00:00Z"}
        });
        assert!(matches!(
            select_grok_auth(legacy_fresh.as_object().unwrap(), now).unwrap(),
            GrokAuth::Xai(_)
        ));

        // Pure legacy single xAI identity works as before.
        let single_legacy = json!({
            "https://auth.x.ai::id-1": {"key": "xai-tok"}
        });
        assert!(matches!(
            select_grok_auth(single_legacy.as_object().unwrap(), now).unwrap(),
            GrokAuth::Xai(_)
        ));

        // Multiple legacy identities without cursor::session must fail closed.
        let ambiguous = json!({
            "https://auth.x.ai::id-1": {"key": "xai-tok-1"},
            "https://auth.x.ai::id-2": {"key": "xai-tok-2"}
        });
        assert!(select_grok_auth(ambiguous.as_object().unwrap(), now).is_err());

        // Epoch-0 or corrupt expires_at on cursor::session must NOT beat a fresh legacy xAI entry.
        for bad_exp in [json!(0), json!("1970-01-01T00:00:00Z"), json!("corrupt")] {
            let bad_cursor = json!({
                "cursor::session": {"key": "revoked-tok", "expires_at": bad_exp},
                "https://auth.x.ai::id-1": {"key": "fresh-xai-tok", "expires_at": "2027-01-01T00:00:00Z"}
            });
            assert!(matches!(
                select_grok_auth(bad_cursor.as_object().unwrap(), now).unwrap(),
                GrokAuth::Xai(_)
            ));
        }

        // Untrusted host key must be ignored (never matched as https://auth.x.ai::).
        let evil_host = json!({
            "https://auth.x.ai.evil.com::id-1": {"key": "evil-tok"}
        });
        assert!(select_grok_auth(evil_host.as_object().unwrap(), now).is_err());

        // Empty auth.json fails closed.
        let empty = json!({});
        assert!(select_grok_auth(empty.as_object().unwrap(), now).is_err());
    }

    #[tokio::test]
    async fn gemini_missing_oauth_creds_returns_actionable_sign_in_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = gemini(dir.path()).await.unwrap_err().to_string();
        assert!(
            err.contains("Gemini CLI sign-in not found"),
            "unexpected error: {err}"
        );
        assert!(!err.contains("os error 2"), "raw OS error leaked: {err}");
    }

    #[test]
    fn grok_cursor_captures_optional_five_hour_window_and_reset_credits() {
        let probe = parse_grok_cursor(&json!({
            "enabled": true,
            "plan": "SuperGrok",
            "billingCycleStart": "2026-12-01T00:00:00Z",
            "billingCycleEnd": "2026-12-08T00:00:00Z",
            "planUsage": {
                "totalPercentUsed": 12.5,
                "fiveHourUsage": {
                    "usedPercent": 4.0,
                    "resetAt": "2026-12-05T08:00:00Z"
                }
            },
            "resetCredits": {
                "availableCount": 1
            }
        }))
        .unwrap();
        assert_eq!(probe.windows.len(), 2);
        assert_eq!(probe.windows[0].label, "Grok · 5-hour allowance");
        assert_eq!(probe.windows[0].used_pct, 4.0);
        assert_eq!(probe.windows[1].label, "Grok · Weekly allowance");
        assert_eq!(probe.windows[1].used_pct, 12.5);
        assert_eq!(probe.reset_credits.unwrap().available_count, 1);
    }
}
