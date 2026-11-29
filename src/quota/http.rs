//! Read-only HTTPS adapters; fixed provider hosts, no redirects, token refresh or CLI fallback.
use super::*;

use base64::Engine;
use zeroize::{Zeroize, Zeroizing};

/// Typed failure classes that are eligible for an isolated, zero-inference CLI fallback.
/// Never wrap rate limits (429), 5xx, timeouts, network errors, symlink rejections, or
/// missing credential files in this type.
#[derive(Debug)]
pub(super) enum FallbackEligible {
    KeychainLocked(String),
    TokenUnauthorized { status: u16 },
}
impl std::fmt::Display for FallbackEligible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KeychainLocked(msg) => f.write_str(msg),
            Self::TokenUnauthorized { status } => write!(
                f,
                "Provider quota unavailable (HTTP {status}). Open the native provider to refresh sign-in if needed."
            ),
        }
    }
}
impl std::error::Error for FallbackEligible {}

pub(super) fn is_fallback_eligible(err: &anyhow::Error) -> bool {
    err.downcast_ref::<FallbackEligible>().is_some()
}

pub(super) struct SecretJson(Value);
impl Drop for SecretJson {
    fn drop(&mut self) {
        fn clear(v: &mut Value) {
            match v {
                Value::String(s) => s.zeroize(),
                Value::Array(a) => a.iter_mut().for_each(clear),
                Value::Object(o) => o.values_mut().for_each(clear),
                _ => {}
            }
        }
        clear(&mut self.0);
    }
}
impl std::ops::Deref for SecretJson {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.0
    }
}
fn document(bytes: &[u8]) -> Result<SecretJson> {
    ensure!(
        bytes.len() <= MAX_BYTES,
        "Credential exceeds its size limit."
    );
    // Do not return serde errors: malformed credential text can contain secrets.
    serde_json::from_slice(bytes)
        .map(SecretJson)
        .map_err(|_| anyhow::anyhow!("Saved credential is invalid."))
}
pub(super) fn file(path: &Path) -> Result<SecretJson> {
    let bytes = Zeroizing::new(profiles::read_bounded(path, MAX_BYTES)?);
    document(&bytes)
}
fn saved(service: &str, account: &str) -> Result<Option<SecretJson>> {
    crate::credentials::keychain(service, account)
        .map_err(|err| match err {
            crate::credentials::KeychainError::Locked(msg) => {
                anyhow::Error::new(FallbackEligible::KeychainLocked(msg))
            }
            crate::credentials::KeychainError::Invalid(msg) => anyhow::Error::msg(msg),
        })?
        .map(|bytes| {
            if let Some(encoded) = bytes.strip_prefix("go-keyring-base64:") {
                let decoded = Zeroizing::new(
                    base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .map_err(|_| anyhow::anyhow!("Saved credential is invalid."))?,
                );
                document(&decoded)
            } else {
                document(bytes.as_bytes())
            }
        })
        .transpose()
}
pub(super) fn token(value: &Value) -> Result<Zeroizing<String>> {
    let value = value
        .as_str()
        .context("No account access token is available.")?;
    ensure!(
        !value.is_empty() && value.len() <= 16384 && value.bytes().all(|c| c.is_ascii_graphic()),
        "Invalid account access token."
    );
    Ok(Zeroizing::new(value.to_string()))
}
fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(6))
}
pub(super) fn client() -> Result<reqwest::Client> {
    Ok(client_builder().build()?)
}
pub(super) async fn response(request: reqwest::RequestBuilder) -> Result<Value> {
    let mut r = request
        .send()
        .await
        .context("Provider quota request failed.")?;
    if !r.status().is_success() {
        let status = r.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err(anyhow::Error::new(FallbackEligible::TokenUnauthorized {
                status,
            }));
        }
        anyhow::bail!(
            "Provider quota unavailable (HTTP {status}). Open the native provider to refresh sign-in if needed."
        );
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = r.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= MAX_BYTES,
            "Quota response exceeded its limit."
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Provider quota response is invalid."))
}
fn config_hash(config: &Path) -> String {
    ring::digest::digest(&ring::digest::SHA256, config.to_string_lossy().as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
/// Zero-secret summary of a profile's readable credentials (file or OS Keychain).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialMetadata {
    pub storage: &'static str,
    pub has_token: bool,
    pub expires_at_ms: Option<i64>,
}

fn parse_expiry_value(v: &Value) -> Option<i64> {
    super::parse_timestamp_ms(v)
}

fn jwt_exp_ms(raw_token: &str) -> Option<i64> {
    let mut parts = raw_token.split('.');
    let _hdr = parts.next()?;
    let payload_b64 = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() || payload_b64.len() > 16 * 1024 {
        return None;
    }
    let decoded = Zeroizing::new(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload_b64)
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
            .ok()?,
    );
    let json = document(&decoded).ok()?;
    parse_expiry_value(&json["exp"])
}

fn account_credentials_with_source(
    provider: Provider,
    config: &Path,
    native: bool,
) -> Result<(SecretJson, &'static str)> {
    match provider {
        Provider::Codex => {
            let path = config.join("auth.json");
            if std::fs::symlink_metadata(&path).is_ok() {
                return Ok((file(&path)?, "Profile file"));
            }
            let hash = config_hash(config);
            saved("Codex Auth", &format!("cli|{}", &hash[..16]))?
                .map(|c| (c, "OS Keychain"))
                .context("Codex sign-in is unavailable.")
        }
        Provider::Claude => {
            // A profile's credential file takes precedence; never fall back to another account.
            let path = config.join(".credentials.json");
            if std::fs::symlink_metadata(&path).is_ok() {
                return Ok((file(&path)?, "Profile file"));
            }
            let suffix = if native {
                String::new()
            } else {
                format!("-{}", &config_hash(config)[..8])
            };
            let user = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "claude-code-user".into());
            saved(&format!("Claude Code-credentials{suffix}"), &user)?
                .map(|c| (c, "OS Keychain"))
                .context("Claude sign-in is unavailable.")
        }
        Provider::Antigravity => {
            for name in ["antigravity-oauth-token", "jetski-standalone-oauth-token"] {
                let path = config.join(name);
                if std::fs::symlink_metadata(&path).is_ok() {
                    return Ok((file(&path)?, "Profile file"));
                }
            }
            ensure!(native, "This Antigravity profile has no readable sign-in.");
            saved("gemini", "antigravity")?
                .map(|c| (c, "OS Keychain"))
                .context("Antigravity sign-in is unavailable to Trogdor.")
        }
    }
}

fn account_credentials(provider: Provider, config: &Path, native: bool) -> Result<SecretJson> {
    account_credentials_with_source(provider, config, native).map(|(c, _)| c)
}

/// Read-only, zero-secret inspection of a profile's credentials (file or OS Keychain).
pub(super) fn inspect_credential_metadata(
    provider: Provider,
    config: &Path,
    native: bool,
) -> Option<CredentialMetadata> {
    let (cred, storage) = account_credentials_with_source(provider, config, native).ok()?;
    match provider {
        Provider::Codex => {
            let tok = token(&cred["tokens"]["access_token"]).ok();
            let has_token = tok.is_some();
            let expires_at_ms = parse_expiry_value(&cred["tokens"]["expires_at"])
                .or_else(|| parse_expiry_value(&cred["expires_at"]))
                .or_else(|| tok.as_deref().and_then(|t| jwt_exp_ms(t)));
            Some(CredentialMetadata {
                storage,
                has_token,
                expires_at_ms,
            })
        }
        Provider::Claude => {
            let oauth = &cred["claudeAiOauth"];
            let tok = token(&oauth["accessToken"]).ok();
            let has_token = tok.is_some();
            let expires_at_ms = parse_expiry_value(&oauth["expiresAt"])
                .or_else(|| parse_expiry_value(&oauth["expires_at"]))
                .or_else(|| tok.as_deref().and_then(|t| jwt_exp_ms(t)));
            Some(CredentialMetadata {
                storage,
                has_token,
                expires_at_ms,
            })
        }
        Provider::Antigravity => {
            let tok = token(&cred["access_token"])
                .or_else(|_| token(&cred["token"]["access_token"]))
                .or_else(|_| token(&cred["oauth_token"]))
                .ok();
            let has_token = tok.is_some();
            let expires_at_ms = parse_expiry_value(&cred["expiry_date"])
                .or_else(|| parse_expiry_value(&cred["expires_at"]))
                .or_else(|| parse_expiry_value(&cred["expiry"]))
                .or_else(|| parse_expiry_value(&cred["token"]["expiry"]))
                .or_else(|| tok.as_deref().and_then(|t| jwt_exp_ms(t)));
            Some(CredentialMetadata {
                storage,
                has_token,
                expires_at_ms,
            })
        }
    }
}
pub(super) async fn probe(provider: Provider, config: &Path, native: bool) -> Result<Probe> {
    let root = config.to_path_buf();
    let credential =
        tokio::task::spawn_blocking(move || account_credentials(provider, &root, native)).await??;
    let client = client()?;
    match provider {
        Provider::Codex => {
            let access = token(&credential["tokens"]["access_token"])?;
            let account = credential["tokens"]["account_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .context("Codex account identity is unavailable.")?;
            let data = response(
                client
                    .get("https://chatgpt.com/backend-api/wham/usage")
                    .bearer_auth(&*access)
                    .header("ChatGPT-Account-Id", account),
            )
            .await?;
            parse_codex(&data)
        }
        Provider::Claude => {
            let oauth = &credential["claudeAiOauth"];
            let access = token(&oauth["accessToken"])?;
            let data = response(
                client
                    .get("https://api.anthropic.com/api/oauth/usage?skip_spend=1")
                    .bearer_auth(&*access)
                    .header("anthropic-beta", "oauth-2025-04-20"),
            )
            .await?;
            super::parse_claude(
                &json!({"rate_limits_available":true,"rate_limits":data,"subscription_type":oauth["subscriptionType"]}),
            )
        }
        Provider::Antigravity => {
            let access = token(&credential.get("token").unwrap_or(&credential)["access_token"])?;
            // The current CLI's AICode quota summary includes both Gemini and third-party
            // groups. The older Cloud Code endpoint omits Gemini and must not authorize routing.
            let data = response(
                client
                    .get("https://aicode.googleapis.com/v1alpha:fetchQuotaStatus")
                    .bearer_auth(&*access)
                    .header("User-Agent", "Trogdor/0.1 (Antigravity quota monitor)"),
            )
            .await?;
            parse_antigravity(&data["quotaSummary"])
        }
    }
}
pub(super) fn parse_codex(data: &Value) -> Result<Probe> {
    let mut windows = Vec::new();
    for (field, fallback) in [
        ("primary_window", "Primary"),
        ("secondary_window", "Secondary"),
    ] {
        let w = &data["rate_limit"][field];
        if w.is_null() {
            continue;
        }
        let seconds = w["limit_window_seconds"]
            .as_u64()
            .filter(|n| (1..=31_536_000).contains(n))
            .context("Invalid Codex allowance duration.")?;
        let (key, name) = match seconds {
            18000 => ("five-hour".into(), "5-hour allowance".into()),
            604800 => ("weekly".into(), "Weekly allowance".into()),
            86400 => ("daily".into(), "Daily allowance".into()),
            _ => (
                format!("{seconds}-second"),
                format!("{fallback} · {} minutes", seconds / 60),
            ),
        };
        let reset = w["reset_at"]
            .as_i64()
            .filter(|n| (1..=32_503_680_000).contains(n))
            .and_then(|n| n.checked_mul(1000));
        push(
            &mut windows,
            key,
            name,
            w["used_percent"]
                .as_f64()
                .context("Missing Codex percentage.")?,
            reset,
        )?;
    }
    ensure!(!windows.is_empty(), "Codex did not report quotas.");
    Ok(Probe {
        windows,
        plan: data["plan_type"].as_str().map(label).transpose()?,
    })
}
pub(super) fn parse_antigravity(data: &Value) -> Result<Probe> {
    let mut windows = Vec::new();
    let mut buckets = Vec::new();
    if let Some(groups) = data["groups"].as_array() {
        ensure!(groups.len() <= 16, "Too many quota groups.");
        for group in groups {
            let title = label(
                group["displayName"]
                    .as_str()
                    .context("Missing quota group name.")?,
            )?;
            for b in group["buckets"]
                .as_array()
                .context("Missing quota buckets.")?
            {
                buckets.push((title.clone(), b));
            }
        }
    }
    if buckets.is_empty() {
        for b in data["buckets"]
            .as_array()
            .context("Antigravity quota unavailable.")?
        {
            buckets.push((String::new(), b));
        }
    }
    for (i, (group, b)) in buckets.into_iter().enumerate() {
        if b["disabled"] == true {
            continue;
        }
        let title = b["displayName"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| b["window"].as_str())
            .context("Missing quota window name.")?;
        let title = title
            .strip_suffix(" Remaining")
            .or_else(|| title.strip_suffix(" Used"))
            .unwrap_or(title);
        let name = if group.is_empty() {
            label(title)?
        } else {
            format!("{group} · {}", label(title)?)
        };
        let reset_ms = reset(b["resetTime"].as_str());
        let remaining = match b.get("remainingFraction") {
            Some(v) => v.as_f64().context("Missing remaining quota.")?,
            // Proto3 JSON omits default-zero float fields when a bucket is 100% exhausted (0% remaining).
            None if reset_ms.is_some() => 0.0,
            None => anyhow::bail!("Missing remaining quota."),
        };
        push(
            &mut windows,
            format!("antigravity-{i}"),
            name,
            100. * (1. - remaining),
            reset_ms,
        )?;
    }
    ensure!(!windows.is_empty(), "Antigravity did not report quota.");
    windows.sort_by_key(|w| {
        (
            !w.label.to_lowercase().contains("gemini"),
            !w.label.to_lowercase().contains("five hour"),
        )
    });
    Ok(Probe {
        windows,
        plan: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_windows_preserve_units_and_reject_invalid_or_missing_capacity() {
        let codex = json!({"plan_type":"plus","rate_limit":{
            "primary_window":{"used_percent":12.5,"limit_window_seconds":18000,"reset_at":1796112000},
            "secondary_window":{"used_percent":66.,"limit_window_seconds":604800,"reset_at":1796212000}}});
        let p = parse_codex(&codex).unwrap();
        assert_eq!(p.windows[0].key, "five-hour");
        assert_eq!(p.windows[1].key, "weekly");
        assert_eq!(p.windows[0].resets_at_ms, Some(1796112000000));
        let data = json!({"groups":[{"displayName":"Gemini Models","buckets":[
            {"window":"Five Hour","remainingFraction":0.75,"resetTime":"2026-12-04T00:00:00Z"},
            {"window":"Weekly","resetTime":"2026-12-05T00:00:00Z"}]}]});
        let p = parse_antigravity(&data).unwrap();
        assert_eq!(p.windows.len(), 2);
        assert_eq!(p.windows[0].used_pct, 25.);
        assert_eq!(p.windows[1].used_pct, 100.);
        for bad in [
            json!(null),
            json!({}),
            json!({"groups":[{"displayName":"Gemini","buckets":[{"window":"Weekly","remainingFraction":1.1}]}]}),
            json!({"groups":[{"displayName":"Gemini","buckets":[{"window":"Weekly","resetTime":"not-a-timestamp"}]}]}),
        ] {
            assert!(parse_antigravity(&bad).is_err());
        }
        let mut bad = codex.clone();
        bad["rate_limit"]["primary_window"]["used_percent"] = json!(-1);
        assert!(parse_codex(&bad).is_err());
        assert!(token(&json!("secret\r\nInjected: yes")).is_err());
        assert!(
            !document(b"a-sensitive-fixture-value")
                .err()
                .unwrap()
                .to_string()
                .contains("sensitive")
        );
    }
    #[tokio::test]
    async fn quota_transport_rejects_redirects_and_oversized_or_hostile_responses() {
        use std::io::{Read, Write};
        for (status, body, expected) in [
            (
                "302 Found\r\nLocation: http://127.0.0.1:1/credential-sink",
                "ignored".to_string(),
                "HTTP 302",
            ),
            ("200 OK", "x".repeat(MAX_BYTES + 1), "exceeded"),
            (
                "200 OK",
                "a-sensitive-response-value".to_string(),
                "invalid",
            ),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = [0; 4096];
                let n = socket.read(&mut request).unwrap();
                assert!(
                    std::str::from_utf8(&request[..n])
                        .unwrap()
                        .to_lowercase()
                        .contains("authorization: bearer fixture-secret")
                );
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes());
                let _ = socket.write_all(body.as_bytes());
            });
            // Only this transport test permits loopback HTTP; all production requests require HTTPS.
            let client = client_builder().https_only(false).build().unwrap();
            let error = response(
                client
                    .get(format!("http://{address}/quota"))
                    .bearer_auth("fixture-secret"),
            )
            .await
            .unwrap_err()
            .to_string();
            server.join().unwrap();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("fixture-secret") && !error.contains("sensitive-response"));
        }
        assert!(
            client()
                .unwrap()
                .get("http://127.0.0.1:1")
                .send()
                .await
                .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn credential_reads_reject_links_large_files_and_never_fall_back_from_bad_profile() {
        let d = tempfile::tempdir().unwrap();
        let config = d.path().join("account");
        std::fs::create_dir(&config).unwrap();
        let source = d.path().join("credentials");
        std::fs::write(&source, b"{}").unwrap();
        std::os::unix::fs::symlink(&source, config.join("auth.json")).unwrap();
        assert!(account_credentials(Provider::Codex, &config, false).is_err());
        std::fs::write(config.join(".credentials.json"), vec![b'x'; MAX_BYTES + 1]).unwrap();
        assert!(account_credentials(Provider::Claude, &config, true).is_err());
        assert!(account_credentials(Provider::Antigravity, &config, false).is_err());
    }
}
