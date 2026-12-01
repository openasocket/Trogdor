//! Provider observations adapted from Crew's registry. Credential contents stay in the native CLI.
use crate::{model::*, profiles};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};
const MAX_LINE: usize = 256 * 1024;
const MAX_SCAN: u64 = 16 * 1024 * 1024;

pub fn parse_codex_limits(result: &Value) -> Result<Vec<QuotaWindow>> {
    let limits = result
        .get("rateLimits")
        .context("Provider did not report quota.")?;
    let mut windows = vec![];
    for key in ["primary", "secondary"] {
        let Some(window) = limits.get(key).filter(|v| !v.is_null()) else {
            continue;
        };
        let used_pct = window
            .get("usedPercent")
            .and_then(Value::as_f64)
            .context("Invalid quota percentage.")?;
        ensure!(
            used_pct.is_finite() && used_pct >= 0.0,
            "Invalid quota percentage."
        );
        let used_pct = used_pct.min(100.0);
        let minutes = window
            .get("windowDurationMins")
            .and_then(Value::as_u64)
            .context("Missing quota window duration.")?;
        ensure!((1..=525600).contains(&minutes), "Invalid quota duration.");
        let reset = match window.get("resetsAt").filter(|v| !v.is_null()) {
            Some(v) if v.as_i64() == Some(0) => None,
            Some(v) => {
                Some(crate::quota::parse_timestamp_ms(v).context("Invalid quota reset time.")?)
            }
            None => None,
        };
        let (id, label) = match minutes {
            300 => ("five-hour".into(), "5-hour allowance".into()),
            10080 => ("weekly".into(), "Weekly allowance".into()),
            1440 => ("daily".into(), "Daily allowance".into()),
            _ => (
                format!("{minutes}-minute"),
                format!("{minutes}-minute allowance"),
            ),
        };
        if let Some(prior) = windows.iter_mut().find(|w: &&mut QuotaWindow| w.key == id) {
            prior.used_pct = prior.used_pct.max(used_pct);
            prior.resets_at_ms = match (prior.resets_at_ms, reset) {
                // A merged allowance is constrained by both windows. Never promise
                // recovery at the earlier reset while the other can still block it.
                (Some(a), Some(b)) => Some(a.max(b)),
                _ => None,
            };
        } else {
            windows.push(QuotaWindow {
                key: id,
                label,
                used_pct,
                resets_at_ms: reset,
            });
        }
    }
    ensure!(
        !windows.is_empty(),
        "Provider did not report quota windows."
    );
    Ok(windows)
}
#[derive(Default, Debug)]
pub struct Usage {
    pub tokens_24h: u64,
    pub tokens_5m: u64,
    pub complete: bool,
}
fn timestamp(value: &Value) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
}
fn n(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}
/// Bounded, no-symlink scan. A truncated scan never authorizes a local-budget route.
pub fn scan_usage(root: &Path, provider: Provider, now: i64) -> Result<Usage> {
    if provider == Provider::Antigravity {
        let config = profiles::config_dir(root, provider);
        let log = config.join("brain");
        if !log.exists() {
            return Ok(Usage {
                complete: true,
                ..Usage::default()
            });
        }
        let scan = crate::usage::Scanner::default().scan(
            &[crate::usage::Source {
                root: log,
                harness: "antigravity".into(),
                accounts: vec![],
            }],
            now,
        )?;
        let metrics =
            crate::analytics::Metrics::from_samples(scan.samples.iter().map(|(_, _, s)| s), now);
        return Ok(Usage {
            tokens_24h: metrics.tokens_24h,
            tokens_5m: metrics.minute_burn.iter().rev().take(5).sum(),
            complete: scan.partial.is_empty(),
        });
    }
    let mut result = Usage {
        complete: true,
        ..Usage::default()
    };
    let base = root.join(match provider {
        Provider::Codex => "sessions",
        Provider::Claude => "projects",
        Provider::Antigravity => unreachable!(),
    });
    match fs::symlink_metadata(&base) {
        Ok(m) => {
            if profiles::is_link(&m) || !m.is_dir() {
                result.complete = false;
                return Ok(result);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(e.into()),
    }
    let mut pending = vec![(base, 0)];
    let mut files: Vec<PathBuf> = vec![];
    let mut entries = 0;
    while let Some((dir, depth)) = pending.pop() {
        if profiles::is_link(&fs::symlink_metadata(&dir)?) {
            result.complete = false;
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            entries += 1;
            if entries > 2000 {
                result.complete = false;
                break;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if profiles::is_link(&meta) {
                result.complete = false;
                continue;
            }
            if meta.is_dir() {
                if depth < 6 {
                    pending.push((entry.path(), depth + 1));
                } else {
                    result.complete = false;
                }
            } else if entry.path().extension().is_some_and(|s| s == "jsonl") {
                if !meta.is_file() {
                    result.complete = false;
                    continue;
                }
                let modified_ms = meta
                    .modified()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64;
                if modified_ms >= now - 86_400_000 {
                    files.push(entry.path());
                }
            }
        }
        if entries > 2000 {
            break;
        }
    }
    files.sort();
    let mut remaining = MAX_SCAN;
    let mut claude_messages: BTreeMap<String, (i64, u64)> = BTreeMap::new();
    for path in files {
        let file = profiles::read_file(&path)?;
        let len = file.metadata()?.len();
        if len > remaining {
            result.complete = false;
            continue;
        }
        remaining -= len;
        let mut reader = BufReader::new(file.take(len));
        let mut prior = 0;
        loop {
            let mut line = vec![];
            let read = reader
                .by_ref()
                .take((MAX_LINE + 1) as u64)
                .read_until(b'\n', &mut line)?;
            if read == 0 {
                break;
            }
            if read > MAX_LINE || line.last() != Some(&b'\n') {
                result.complete = false;
                break;
            }
            let Ok(v) = serde_json::from_slice::<Value>(&line) else {
                result.complete = false;
                continue;
            };
            let relevant = v.pointer("/payload/info/total_token_usage").is_some()
                || v.pointer("/message/usage").is_some();
            let Some(ts) = timestamp(&v).filter(|ts| *ts <= now + 5000) else {
                if relevant {
                    result.complete = false;
                }
                continue;
            };
            match provider {
                Provider::Antigravity => unreachable!(),
                Provider::Codex => {
                    let Some(usage) = v.pointer("/payload/info/total_token_usage") else {
                        continue;
                    };
                    if !valid_tokens(usage, &["input_tokens", "output_tokens"], true) {
                        result.complete = false;
                        continue;
                    }
                    // Input includes cache reads; output includes reasoning. Count each once.
                    let total = n(usage, "input_tokens").saturating_add(n(usage, "output_tokens"));
                    if total < prior {
                        result.complete = false;
                    }
                    let delta = total.saturating_sub(prior);
                    prior = total;
                    if ts >= now - 86_400_000 {
                        result.tokens_24h = result.tokens_24h.saturating_add(delta);
                    }
                    if ts >= now - 300_000 {
                        result.tokens_5m = result.tokens_5m.saturating_add(delta);
                    }
                }
                Provider::Claude => {
                    let Some(usage) = v.pointer("/message/usage") else {
                        continue;
                    };
                    if !valid_tokens(
                        usage,
                        &[
                            "input_tokens",
                            "output_tokens",
                            "cache_read_input_tokens",
                            "cache_creation_input_tokens",
                        ],
                        false,
                    ) {
                        result.complete = false;
                        continue;
                    }
                    let Some(id) = v.pointer("/message/id").and_then(Value::as_str) else {
                        result.complete = false;
                        continue;
                    };
                    let total = [
                        "input_tokens",
                        "output_tokens",
                        "cache_read_input_tokens",
                        "cache_creation_input_tokens",
                    ]
                    .iter()
                    .fold(0_u64, |sum, k| sum.saturating_add(n(usage, k)));
                    let item = claude_messages.entry(id.into()).or_insert((ts, 0));
                    item.0 = item.0.max(ts);
                    item.1 = item.1.max(total);
                }
            }
        }
    }
    for (ts, total) in claude_messages.values() {
        if *ts >= now - 86_400_000 {
            result.tokens_24h = result.tokens_24h.saturating_add(*total);
        }
        if *ts >= now - 300_000 {
            result.tokens_5m = result.tokens_5m.saturating_add(*total);
        }
    }
    Ok(result)
}
fn valid_tokens(usage: &Value, fields: &[&str], required: bool) -> bool {
    usage.is_object()
        && fields.iter().all(|key| match usage.get(key) {
            Some(v) => v.as_u64().is_some(),
            None => !required,
        })
        && fields.iter().any(|key| usage.get(key).is_some())
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ImportUsage {
    pub expires_at_ms: i64,
    pub tokens: u64,
    pub complete: bool,
}

pub fn apply_import_usage(root: &Path, usage: &mut Usage, now: i64) {
    let path = root.join("imported-usage.json");
    if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return;
    }
    let baseline = profiles::read_bounded(&path, 4096)
        .ok()
        .and_then(|b| serde_json::from_slice::<ImportUsage>(&b).ok());
    match baseline {
        Some(b) if b.expires_at_ms > 0 && b.expires_at_ms <= now + 86_405_000 => {
            if now < b.expires_at_ms {
                usage.tokens_24h = usage.tokens_24h.saturating_add(b.tokens);
                usage.complete &= b.complete;
            }
        }
        _ => usage.complete = false,
    }
}
pub async fn observe(data: PathBuf, account: Account, now: i64) -> Observation {
    let root = match profiles::profile_dir(&data, &account) {
        Ok(p) => p,
        Err(_) => {
            return Observation::unknown(
                now,
                "Profile cannot be opened. Check its folder permissions.",
            );
        }
    };
    let scan_root = root.clone();
    let provider = account.provider;
    let check_creds = !account.authenticated;
    let (usage, cred_present) = tokio::task::spawn_blocking(move || {
        let mut usage = scan_usage(&scan_root, provider, now)?;
        apply_import_usage(&scan_root, &mut usage, now);
        let cred_present = if check_creds {
            let credential = match provider {
                Provider::Codex => "auth.json",
                Provider::Claude => ".credentials.json",
                Provider::Antigravity => ".gemini/antigravity-cli/antigravity-oauth-token",
            };
            let config = profiles::config_dir(&scan_root, provider);
            let file_present = fs::symlink_metadata(scan_root.join(credential)).is_ok_and(|m| {
                m.is_file() && !profiles::is_link(&m) && m.len() > 0 && m.len() <= 1024 * 1024
            });
            file_present || crate::quota::has_readable_credentials(provider, &config, false)
        } else {
            true
        };
        Ok::<_, anyhow::Error>((usage, cred_present))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();
    let mut observation = Observation {
        observed_at_ms: now,
        source: "local_session_logs".into(),
        windows: vec![],
        tokens_24h: usage.tokens_24h,
        tokens_per_minute: usage.tokens_5m as f64 / 5.0,
        usage_complete: usage.complete,
        quota_complete: false,
        note: None,
    };
    let config = profiles::config_dir(&root, provider);
    if account.authenticated || cred_present {
        match crate::quota::probe(provider, &config, false).await {
            Ok(probe) => {
                observation.windows=probe.windows;
                observation.source="provider_rate_limits".into();
                observation.quota_complete = !observation.windows.is_empty();
            }
            Err(_) => observation.note=Some("Provider quota unavailable. Check sign-in and CLI installation; automatic routing will wait.".into()),
        }
    } else {
        observation.note = Some("Sign in to read the provider allowance.".into());
    }
    if let Some(limit) = account.daily_token_limit.filter(|_| usage.complete) {
        observation.windows.push(QuotaWindow {
            key: "local-daily".into(),
            label: "Your rolling 24h token budget".into(),
            used_pct: (usage.tokens_24h as f64 / limit as f64 * 100.0).min(100.0),
            resets_at_ms: None,
        });
    }

    if !usage.complete {
        if account.daily_token_limit.is_some() {
            observation.quota_complete = false;
        }
        observation.note = Some("Local usage is incomplete. Local-budget routing is unavailable until a complete scan succeeds.".into());
    }
    observation
}
