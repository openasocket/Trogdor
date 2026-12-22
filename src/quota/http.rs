//! Read-only HTTPS adapters; fixed provider hosts, no redirects, token refresh or CLI fallback.
use super::*;

use crate::credentials::KeychainAccess;
use base64::Engine;
use zeroize::{Zeroize, Zeroizing};

pub(super) const ANTIGRAVITY_REFRESH_PENDING_MSG: &str = "Antigravity 60m session token expired (refresh token saved). Click Launch CLI then Check quota now, or enable Background session keep-alive in Settings → Refresh.";

/// Typed authentication failures allow the desktop collector's opt-in native Claude recovery
/// and distinct Antigravity refresh-pending diagnostics without mutating credentials on disk.
#[derive(Debug)]
pub(super) enum CredentialAccessError {
    KeychainLocked(String),
    TokenUnauthorized {
        status: u16,
    },
    AntigravityTokenRefreshPending,
    /// A signed-in Claude profile (verified via `.claude.json` `oauthAccount` or Keychain
    /// overflow pointer) could not be read directly via Keychain; native Claude CLI fallback
    /// should probe the exact isolated profile instead of giving up.
    ClaudeAuthNeedsNativeProbe(String),
}
impl std::fmt::Display for CredentialAccessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KeychainLocked(msg) => f.write_str(msg),
            Self::TokenUnauthorized { status: 403 } => f.write_str(
                "Signed in, but provider denied quota access (HTTP 403). First-run CLI onboarding, terms, or plan eligibility may be incomplete — click Launch CLI once to finish setup.",
            ),
            Self::TokenUnauthorized { status } => write!(
                f,
                "Provider sign-in expired or unauthorized (HTTP {status}). Open the native provider to refresh sign-in."
            ),
            Self::AntigravityTokenRefreshPending => f.write_str(ANTIGRAVITY_REFRESH_PENDING_MSG),
            Self::ClaudeAuthNeedsNativeProbe(msg) => f.write_str(msg),
        }
    }
}
impl std::error::Error for CredentialAccessError {}

#[derive(Debug)]
pub(super) struct RateLimited {
    pub retry_after_ms: Option<i64>,
}
impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Provider temporarily limited quota checks (HTTP 429).")
    }
}
impl std::error::Error for RateLimited {}

fn retry_after_ms(value: &str, now: i64) -> Option<i64> {
    let value = value.trim();
    let delay = if let Ok(seconds) = value.parse::<u64>() {
        i64::try_from(seconds).ok()?.checked_mul(1_000)?
    } else {
        chrono::DateTime::parse_from_rfc2822(value)
            .ok()?
            .timestamp_millis()
            .saturating_sub(now)
    };
    (0..=super::MAX_RETRY_DELAY_MS)
        .contains(&delay)
        .then_some(delay)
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
fn document_bounded(bytes: &[u8], limit: usize) -> Result<SecretJson> {
    ensure!(bytes.len() <= limit, "Credential exceeds its size limit.");
    // Do not return serde errors: malformed credential text can contain secrets.
    serde_json::from_slice(bytes)
        .map(SecretJson)
        .map_err(|_| anyhow::anyhow!("Saved credential is invalid."))
}
fn document(bytes: &[u8]) -> Result<SecretJson> {
    document_bounded(bytes, MAX_BYTES)
}
pub(super) fn file(path: &Path) -> Result<SecretJson> {
    file_bounded(path, MAX_BYTES)
}
pub(super) fn file_bounded(path: &Path, limit: usize) -> Result<SecretJson> {
    let bytes = Zeroizing::new(profiles::read_bounded(path, limit)?);
    document_bounded(&bytes, limit)
}
fn saved(service: &str, account: &str, access: KeychainAccess) -> Result<Option<SecretJson>> {
    crate::credentials::keychain_with_access(service, account, access)
        .map_err(|err| match err {
            crate::credentials::KeychainError::Locked(msg) => {
                anyhow::Error::new(CredentialAccessError::KeychainLocked(msg))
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
static SHARED_CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
#[cfg(test)]
static SHARED_CLIENT_INIT_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn client_builder() -> reqwest::ClientBuilder {
    crate::credentials::ensure_tls_provider();
    reqwest::Client::builder()
        .https_only(true)
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(6))
}
pub(super) fn client() -> Result<reqwest::Client> {
    if let Some(existing) = SHARED_CLIENT.get() {
        return Ok(existing.clone());
    }
    static INIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = SHARED_CLIENT.get() {
        return Ok(existing.clone());
    }
    let built = client_builder().build()?;
    #[cfg(test)]
    SHARED_CLIENT_INIT_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _ = SHARED_CLIENT.set(built.clone());
    Ok(built)
}
pub(super) async fn response(request: reqwest::RequestBuilder) -> Result<Value> {
    let mut r = request
        .send()
        .await
        .context("Provider quota request failed.")?;
    if !r.status().is_success() {
        let status = r.status().as_u16();
        if status == 429 {
            return Err(RateLimited {
                retry_after_ms: r
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|h| h.to_str().ok())
                    .and_then(|s| retry_after_ms(s, crate::now_ms())),
            }
            .into());
        }
        if matches!(status, 401 | 403) {
            return Err(anyhow::Error::new(
                CredentialAccessError::TokenUnauthorized { status },
            ));
        }
        anyhow::bail!(
            "Provider quota request failed (HTTP {status}). Trogdor will check again automatically."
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
    pub has_refresh_token: bool,
    pub expires_at_ms: Option<i64>,
}

fn has_valid_token_str(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty() && s.len() <= 16384 && s.bytes().all(|c| c.is_ascii_graphic())
    })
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

#[cfg(unix)]
fn unix_pw_username_with_buf(initial_cap: usize, max_cap: usize) -> Option<String> {
    let uid = unsafe { libc::geteuid() };
    let mut cap = initial_cap.max(1);
    while cap <= max_cap {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buf = vec![0u8; cap];
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut res,
            )
        };
        if rc == 0 {
            if res.is_null() {
                return None;
            }
            let name_ptr = unsafe { (*res).pw_name };
            if name_ptr.is_null() {
                return None;
            }
            let Ok(name) = unsafe { std::ffi::CStr::from_ptr(name_ptr) }.to_str() else {
                return None;
            };
            return (!name.is_empty()).then(|| name.to_string());
        }
        if rc == libc::ERANGE {
            let next = cap.checked_mul(2)?;
            if next > max_cap {
                return None;
            }
            cap = next;
            continue;
        }
        return None;
    }
    None
}

#[cfg(unix)]
fn cached_unix_pw_username() -> Option<String> {
    static PW_USERNAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PW_USERNAME
        .get_or_init(|| unix_pw_username_with_buf(4096, 1024 * 1024))
        .clone()
}

fn claude_keychain_user() -> String {
    let env_user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .filter(|u| !u.is_empty());
    if let Some(u) = env_user {
        return u;
    }
    #[cfg(unix)]
    {
        // Match Claude CLI's `os.userInfo().username` fallback when GUI launches omit `USER`,
        // using thread-safe `getpwuid_r` memoized process-wide.
        if let Some(name) = cached_unix_pw_username() {
            return name;
        }
    }
    "claude-code-user".into()
}

fn account_credentials_with_source(
    provider: Provider,
    config: &Path,
    native: bool,
    access: KeychainAccess,
) -> Result<(SecretJson, &'static str)> {
    match provider {
        Provider::Codex => {
            let path = config.join("auth.json");
            if std::fs::symlink_metadata(&path).is_ok() {
                return Ok((file(&path)?, "Profile file"));
            }
            let hash = config_hash(config);
            saved("Codex Auth", &format!("cli|{}", &hash[..16]), access)?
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
            let user = claude_keychain_user();
            if let Some(cred) = saved(&format!("Claude Code-credentials{suffix}"), &user, access)? {
                // Claude CLI 2.1.x may move OAuth tokens into a Keychain overflow slot;
                // hand off to native Claude CLI probe rather than failing as unsigned-out.
                if token(&cred["claudeAiOauth"]["accessToken"]).is_err()
                    && cred.get("keychainOverflow").is_some_and(Value::is_object)
                {
                    return Err(anyhow::Error::new(
                        CredentialAccessError::ClaudeAuthNeedsNativeProbe(
                            "Claude credentials use Keychain overflow storage; checking via native Claude CLI.".into(),
                        ),
                    ));
                }
                return Ok((cred, "OS Keychain"));
            }
            // If `.claude.json` proves this exact profile is signed in (`oauthAccount`),
            // allow native Claude CLI fallback to read quota for this profile.
            if super::native_claude::read_account_identity(config, native).is_some() {
                return Err(anyhow::Error::new(
                    CredentialAccessError::ClaudeAuthNeedsNativeProbe(
                        "Claude sign-in was not found directly in Keychain for this profile; checking via native Claude CLI.".into(),
                    ),
                ));
            }
            anyhow::bail!("Claude sign-in is unavailable.")
        }
        Provider::Antigravity => {
            for name in ["antigravity-oauth-token", "jetski-standalone-oauth-token"] {
                let path = config.join(name);
                if std::fs::symlink_metadata(&path).is_ok() {
                    return Ok((file(&path)?, "Profile file"));
                }
            }
            ensure!(native, "This Antigravity profile has no readable sign-in.");
            saved("gemini", "antigravity", access)?
                .map(|c| (c, "OS Keychain"))
                .context("Antigravity sign-in is unavailable to Trogdor.")
        }
    }
}

#[cfg(all(test, unix))]
fn account_credentials(provider: Provider, config: &Path, native: bool) -> Result<SecretJson> {
    account_credentials_with_source(provider, config, native, KeychainAccess::Silent)
        .map(|(c, _)| c)
}

fn antigravity_access_token(cred: &Value) -> Result<Zeroizing<String>> {
    token(&cred["token"]["access_token"])
        .or_else(|_| token(&cred["access_token"]))
        .or_else(|_| token(&cred["oauth_token"]))
}

fn antigravity_has_refresh_token(cred: &Value) -> bool {
    has_valid_token_str(&cred["token"]["refresh_token"])
        || has_valid_token_str(&cred["refresh_token"])
}

fn antigravity_expires_at_ms(cred: &Value, tok: Option<&str>) -> Option<i64> {
    parse_expiry_value(&cred["expiry_date"])
        .or_else(|| parse_expiry_value(&cred["expires_at"]))
        .or_else(|| parse_expiry_value(&cred["expiry"]))
        .or_else(|| parse_expiry_value(&cred["token"]["expiry"]))
        .or_else(|| parse_expiry_value(&cred["token"]["expiry_date"]))
        .or_else(|| parse_expiry_value(&cred["token"]["expires_at"]))
        .or_else(|| tok.and_then(jwt_exp_ms))
}

/// Read-only, zero-secret inspection of a profile's credentials (file or OS Keychain).
pub(super) fn inspect_credential_metadata(
    provider: Provider,
    config: &Path,
    native: bool,
) -> Option<CredentialMetadata> {
    let (cred, storage) =
        account_credentials_with_source(provider, config, native, KeychainAccess::Silent).ok()?;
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
                has_refresh_token: false,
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
                has_refresh_token: false,
                expires_at_ms,
            })
        }
        Provider::Antigravity => {
            let tok = antigravity_access_token(&cred).ok();
            let has_token = tok.is_some();
            let has_refresh_token = antigravity_has_refresh_token(&cred);
            let expires_at_ms =
                antigravity_expires_at_ms(&cred, tok.as_deref().map(String::as_str));
            Some(CredentialMetadata {
                storage,
                has_token,
                has_refresh_token,
                expires_at_ms,
            })
        }
    }
}
fn map_antigravity_probe_error(err: anyhow::Error, has_refresh_token: bool) -> anyhow::Error {
    if has_refresh_token
        && matches!(
            err.downcast_ref::<CredentialAccessError>(),
            Some(CredentialAccessError::TokenUnauthorized { status: 401 })
        )
    {
        anyhow::Error::new(CredentialAccessError::AntigravityTokenRefreshPending)
    } else {
        err
    }
}

pub(super) async fn probe(
    provider: Provider,
    config: &Path,
    native: bool,
    access: KeychainAccess,
) -> Result<Probe> {
    let root = config.to_path_buf();
    let credential = tokio::task::spawn_blocking(move || {
        account_credentials_with_source(provider, &root, native, access)
            .map(|(credential, _)| credential)
    })
    .await??;
    let client = client()?;
    match provider {
        Provider::Codex => {
            let access = token(&credential["tokens"]["access_token"])?;
            let account = credential["tokens"]["account_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .context("Codex account identity is unavailable.")?;
            let codex_ua = concat!(
                "codex_cli_rs/0.174.0 Trogdor/",
                env!("CARGO_PKG_VERSION"),
                " (quota monitor)"
            );
            let usage_req = response(
                client
                    .get("https://chatgpt.com/backend-api/wham/usage")
                    .bearer_auth(&*access)
                    .header("ChatGPT-Account-Id", account)
                    .header("User-Agent", codex_ua)
                    .header("x-openai-codex-luna-reserve", "1"),
            );
            // Companion read-only fetch runs concurrently with a tight 2s timeout so it never
            // doubles PROBES(4) permit hold time or breaks normal Codex quota probes.
            let credits_req = response(
                client
                    .get("https://chatgpt.com/backend-api/wham/rate-limit-reset-credits")
                    .bearer_auth(&*access)
                    .header("ChatGPT-Account-Id", account)
                    .header("User-Agent", codex_ua)
                    .header("OpenAI-Beta", "codex-1")
                    .header("x-openai-codex-luna-reserve", "1")
                    .timeout(Duration::from_secs(2)),
            );
            let (usage_res, credits_res) = tokio::join!(usage_req, credits_req);
            let data = usage_res?;
            let mut probe = parse_codex(&data)?;
            let now = crate::now_ms();
            let embedded_rc = data
                .get("rate_limit_reset_credits")
                .and_then(|v| parse_codex_reset_credits(v, now).ok());
            if let Ok(rc_data) = credits_res
                && let Ok(credits) = parse_codex_reset_credits(&rc_data, now)
            {
                if credits.available_count == 0
                    && credits.items.is_empty()
                    && let Some(emb) = embedded_rc.filter(|e| e.available_count > 0)
                {
                    probe.reset_credits = Some(emb);
                } else {
                    probe.reset_credits = Some(credits);
                }
            } else if let Some(credits) = embedded_rc {
                probe.reset_credits = Some(credits);
            }
            Ok(probe)
        }
        Provider::Claude => {
            let oauth = &credential["claudeAiOauth"];
            let access = token(&oauth["accessToken"])?;
            let data = response(
                client
                    .get("https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1")
                    .bearer_auth(&*access)
                    .header("anthropic-beta", "oauth-2025-04-20"),
            )
            .await?;
            super::parse_claude(
                &json!({"rate_limits_available":true,"rate_limits":data,"subscription_type":oauth["subscriptionType"]}),
            )
        }
        Provider::Antigravity => {
            let access = antigravity_access_token(&credential)?;
            let has_refresh_token = antigravity_has_refresh_token(&credential);
            let expires_at_ms = antigravity_expires_at_ms(&credential, Some(&access));
            if has_refresh_token && expires_at_ms.is_some_and(|exp| exp <= crate::now_ms()) {
                return Err(anyhow::Error::new(
                    CredentialAccessError::AntigravityTokenRefreshPending,
                ));
            }
            let data = response(antigravity_request(&client, &access))
                .await
                .map_err(|err| map_antigravity_probe_error(err, has_refresh_token))?;
            parse_antigravity(&data)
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
        let reset = super::parse_timestamp_ms(&w["reset_at"]);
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
    if let Some(extra) = data["additional_rate_limits"].as_array() {
        for (idx, item) in extra.iter().take(8).enumerate() {
            let Some(scope_raw) = item["limit_name"]
                .as_str()
                .or_else(|| item["metered_feature"].as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Ok(scope) = label(scope_raw) else {
                continue;
            };
            for (field, tag) in [
                ("primary_window", "primary"),
                ("secondary_window", "secondary"),
            ] {
                let w = &item["rate_limit"][field];
                if !w.is_object() {
                    continue;
                }
                let Some(seconds) = w["limit_window_seconds"]
                    .as_u64()
                    .filter(|n| (1..=31_536_000).contains(n))
                else {
                    continue;
                };
                let Some(used_pct) = w["used_percent"].as_f64() else {
                    continue;
                };
                let (key, name) = match seconds {
                    18000 => (
                        format!("five-hour-extra-{idx}-{tag}"),
                        format!("5-hour · {scope}"),
                    ),
                    604800 => (
                        format!("weekly-extra-{idx}-{tag}"),
                        format!("Weekly · {scope}"),
                    ),
                    86400 => (
                        format!("daily-extra-{idx}-{tag}"),
                        format!("Daily · {scope}"),
                    ),
                    _ => (
                        format!("extra-{idx}-{tag}-{seconds}s"),
                        format!("{scope} · {} minutes", seconds / 60),
                    ),
                };
                if windows.iter().any(|existing| existing.label == name) {
                    continue;
                }
                let _ = push(
                    &mut windows,
                    key,
                    name,
                    used_pct,
                    super::parse_timestamp_ms(&w["reset_at"]),
                );
            }
        }
    }
    ensure!(!windows.is_empty(), "Codex did not report quotas.");
    Ok(Probe {
        windows,
        plan: data["plan_type"].as_str().map(label).transpose()?,
        ..Default::default()
    })
}

/// Strictly read-only parser for Codex `GET /backend-api/wham/rate-limit-reset-credits`.
pub(super) fn parse_codex_reset_credits(data: &Value, now_ms: i64) -> Result<ResetCredits> {
    super::parse_reset_credits(data, now_ms)
}
fn antigravity_request(client: &reqwest::Client, access: &str) -> reqwest::RequestBuilder {
    // Matched against agy 1.5.25 /usage. The AICode endpoint reports a separate,
    // unused pool; the unversioned client identity omits the Gemini buckets.
    // This is a protocol compatibility version, not an installed CLI dependency.
    client
        .post("https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary")
        .bearer_auth(access)
        .header(
            "User-Agent",
            concat!(
                "antigravity/cli/1.5.25 Trogdor/",
                env!("CARGO_PKG_VERSION"),
                " (quota monitor)"
            ),
        )
        .header("Content-Type", "application/json")
        .body("{}")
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
    // A response containing only Claude/GPT must not make Gemini look unused.
    // Reject partial/duplicate/disabled Gemini windows if the upstream contract changes.
    // Exception: when gemini-weekly is near-depleted (<=5% remaining / >=95% used / omitted zero),
    // Google marks gemini-5h as `disabled: true`; preserve the weekly window instead of failing.
    let weekly_enabled: Vec<_> = buckets
        .iter()
        .filter(|(_, b)| b["bucketId"] == "gemini-weekly" && b["disabled"] != true)
        .collect();
    ensure!(
        weekly_enabled.len() == 1,
        "Antigravity did not report both Gemini quota windows."
    );
    let five_h_all: Vec<_> = buckets
        .iter()
        .filter(|(_, b)| b["bucketId"] == "gemini-5h")
        .collect();
    ensure!(
        five_h_all.len() == 1,
        "Antigravity did not report both Gemini quota windows."
    );
    if five_h_all[0].1["disabled"] == true {
        let weekly_b = weekly_enabled[0].1;
        let weekly_rem = match weekly_b.get("remainingFraction") {
            Some(v) => v.as_f64().unwrap_or(1.0),
            None if reset(weekly_b["resetTime"].as_str()).is_some() => 0.0,
            None => 1.0,
        };
        ensure!(
            (0.0..=0.05).contains(&weekly_rem),
            "Antigravity did not report both Gemini quota windows."
        );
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
        reset_credits: super::parse_antigravity_banked_resets(data, crate::now_ms()).ok(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn antigravity_moving_full_window_estimates_are_not_fixed_reset_dates() {
        let now = 1_796_108_400_000;
        let iso = |ms| {
            chrono::DateTime::from_timestamp_millis(ms)
                .unwrap()
                .to_rfc3339()
        };
        let fixture = |checked, fraction| {
            json!({"groups":[{"displayName":"Gemini Models","buckets":[
                {"bucketId":"gemini-weekly","displayName":"Weekly Limit Remaining","remainingFraction":fraction,"resetTime":iso(checked + 604_800_000)},
                {"bucketId":"gemini-5h","displayName":"Five Hour Limit Remaining","remainingFraction":fraction,"resetTime":iso(checked + 18_000_000)}
            ]}]})
        };
        let estimates = |data: Value, checked| {
            let p = parse_antigravity(&data).unwrap();
            assert!(p.windows.iter().all(|w| w.resets_at_ms.is_some()));
            p.windows
                .iter()
                .map(|w| {
                    super::super::reset_is_estimate(
                        "antigravity",
                        &crate::usage::Limit {
                            label: w.label.clone(),
                            used_pct: w.used_pct,
                            reset_at: w.resets_at_ms,
                            observed_at: checked,
                            local_budget: false,
                            unconfirmed: false,
                        },
                    )
                })
                .collect::<Vec<_>>()
        };
        // Sanitized live behavior: each new request moves both dates by the same amount.
        for checked in [now, now + 120_000] {
            assert!(
                estimates(fixture(checked, 1.0), checked + 999)
                    .iter()
                    .all(|e| *e)
            );
        }
        for fraction in [0.0, 0.75, 0.99999] {
            assert!(estimates(fixture(now, fraction), now).iter().all(|e| !*e));
        }
        // A full balance alone is insufficient to discard a real fixed date.
        assert!(
            estimates(fixture(now, 1.0), now + 60_000)
                .iter()
                .all(|e| !*e)
        );
        assert!(
            estimates(fixture(now, 1.0), now + 604_800_000)
                .iter()
                .all(|e| !*e)
        );
    }

    #[test]
    fn codex_direct_reset_units_and_sentinels_use_shared_validation() {
        for (value, expected) in [
            (json!(1796112000), Some(1796112000000)),
            (json!(1796112000000_i64), Some(1796112000000)),
            (json!("2026-12-01T03:00:00-05:00"), Some(1796112000000)),
            (json!(0), None),
            (json!(1), None),
            (json!(-1), None),
            (json!(i64::MAX), None),
            (json!(null), None),
        ] {
            let data = json!({"rate_limit":{"primary_window":{"used_percent":10,"limit_window_seconds":18000,"reset_at":value}}});
            assert_eq!(
                parse_codex(&data).unwrap().windows[0].resets_at_ms,
                expected
            );
        }
    }

    #[test]
    fn antigravity_request_and_quota_match_native_cli_contract() {
        let request = antigravity_request(&client().unwrap(), "fixture-token")
            .build()
            .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary"
        );
        assert!(
            request.headers()["user-agent"]
                .to_str()
                .unwrap()
                .starts_with("antigravity/cli/1.5.25 Trogdor/")
        );
        assert_eq!(request.body().unwrap().as_bytes().unwrap(), b"{}");

        // Sanitized live response, matched to agy /usage: weekly rounds to 0%,
        // five-hour rounds to 100%, with the weekly reset on Dec 3 at 02:01 EST.
        let data = json!({"groups":[
            {"displayName":"Gemini Models","buckets":[
                {"bucketId":"gemini-weekly","displayName":"Weekly Limit Remaining","window":"weekly","remainingFraction":0.0014952575,"resetTime":"2026-12-03T07:01:50Z"},
                {"bucketId":"gemini-5h","displayName":"Five Hour Limit Remaining","window":"5h","remainingFraction":0.9996917,"resetTime":"2026-11-30T04:05:46Z"}
            ]},
            {"displayName":"Claude and GPT models","buckets":[
                {"bucketId":"3p-weekly","displayName":"Weekly Limit Remaining","remainingFraction":1},
                {"bucketId":"3p-5h","displayName":"Five Hour Limit Remaining","remainingFraction":1}
            ]}
        ]});
        let p = parse_antigravity(&data).unwrap();
        let weekly = p
            .windows
            .iter()
            .find(|w| w.label == "Gemini Models · Weekly Limit")
            .unwrap();
        assert!((weekly.used_pct - 99.85047425).abs() < 1e-8);
        assert_eq!(weekly.resets_at_ms, reset(Some("2026-12-03T07:01:50Z")));
        assert_eq!(p.windows.len(), 4);
        assert!(p.windows[0].used_pct < 0.1);
        assert!(
            p.windows
                .iter()
                .filter(|w| w.label.starts_with("Claude"))
                .all(|w| w.resets_at_ms.is_none())
        );

        // Missing Gemini, duplicate windows, disabled windows and malformed capacity
        // must never present the untouched third-party pool as account headroom.
        let mut missing = data.clone();
        missing["groups"].as_array_mut().unwrap().remove(0);
        assert!(parse_antigravity(&missing).is_err());
        let mut duplicate = data.clone();
        duplicate["groups"][0]["buckets"]
            .as_array_mut()
            .unwrap()
            .push(data["groups"][0]["buckets"][0].clone());
        assert!(parse_antigravity(&duplicate).is_err());
        let mut disabled = data.clone();
        disabled["groups"][0]["buckets"][0]["disabled"] = json!(true);
        assert!(parse_antigravity(&disabled).is_err());
        for bad in [json!(null), json!("0"), json!(-0.1), json!(1.1)] {
            let mut invalid = data.clone();
            invalid["groups"][0]["buckets"][0]["remainingFraction"] = bad;
            assert!(parse_antigravity(&invalid).is_err());
        }
        // Proto3 default-zero omission remains exhausted, never 100% remaining.
        let mut exhausted = data.clone();
        exhausted["groups"][0]["buckets"][0]
            .as_object_mut()
            .unwrap()
            .remove("remainingFraction");
        assert_eq!(
            parse_antigravity(&exhausted).unwrap().windows[1].used_pct,
            100.0
        );
        // Live Antigravity disables gemini-5h when gemini-weekly is exhausted (0% remaining).
        let mut exhausted_disabled_5h = exhausted.clone();
        exhausted_disabled_5h["groups"][0]["buckets"][1]["disabled"] = json!(true);
        let parsed_disabled_5h = parse_antigravity(&exhausted_disabled_5h).unwrap();
        assert_eq!(
            parsed_disabled_5h.windows[0].label,
            "Gemini Models · Weekly Limit"
        );
        assert_eq!(parsed_disabled_5h.windows[0].used_pct, 100.0);
        // Disabling gemini-5h when weekly is NOT exhausted must still fail closed!
        let mut healthy_disabled_5h = data.clone();
        healthy_disabled_5h["groups"][0]["buckets"][0]["remainingFraction"] = json!(0.5);
        healthy_disabled_5h["groups"][0]["buckets"][1]["disabled"] = json!(true);
        assert!(parse_antigravity(&healthy_disabled_5h).is_err());
        // The real routing gate must honor the weekly window despite a full 5h pool.
        let now = crate::now_ms();
        let account = crate::model::Account {
            id: "fixture".into(),
            provider: Provider::Antigravity,
            enabled: true,
            daily_token_limit: None,
            authenticated: true,
        };
        let observation = crate::model::Observation {
            windows: p.windows,
            observed_at_ms: now,
            source: SOURCE_ANTIGRAVITY.into(),
            quota_complete: true,
            ..crate::model::Observation::unknown(now, "fixture")
        };
        assert_eq!(
            crate::model::readiness(&account, Some(&observation), &Default::default(), now),
            crate::model::Readiness::Limited
        );
    }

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
            {"bucketId":"gemini-5h","window":"Five Hour","remainingFraction":0.75,"resetTime":"2026-12-04T00:00:00Z"},
            {"bucketId":"gemini-weekly","window":"Weekly","resetTime":"2026-12-05T00:00:00Z"}]}]});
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

        // Codex banked quota reset credits parsing (read-only companion endpoint)
        let test_now = 1_796_000_000_000_i64; // 2026-11-30 UTC
        let rc = parse_codex_reset_credits(
            &json!({
                "available_count": 2,
                "credits": [
                    {
                        "credit_id": "RateLimitResetCredit_1",
                        "status": "available",
                        "title": "Full reset (Weekly + 5 hr)\u{0007}\u{202e}",
                        "expires_at": "2026-12-20T00:00:00Z"
                    },
                    {
                        "credit_id": "RateLimitResetCredit_2",
                        "status": "redeemed",
                        "title": "Used reset"
                    },
                    null,
                    42
                ]
            }),
            test_now,
        )
        .unwrap();
        assert_eq!(rc.available_count, 2);
        assert_eq!(rc.items.len(), 2); // non-objects skipped!
        assert_eq!(rc.items[0].title, "Full reset (Weekly + 5 hr)");
        assert!(rc.items[0].expires_at_ms.is_some());

        // Multibyte UTF-8 titles truncate cleanly on UTF-8 byte boundary <= 80 bytes
        let rc_cjk = parse_codex_reset_credits(
            &json!({
                "available_count": 1,
                "credits": [{"status": "available", "title": "リセット".repeat(15)}]
            }),
            test_now,
        )
        .unwrap();
        assert!(rc_cjk.items[0].title.len() <= 80);

        // Fallback count scans past 16 redeemed entries and prioritizes unexpired available items
        let mut many: Vec<Value> = (0..18)
            .map(|_| json!({"status": "redeemed", "title": "Old"}))
            .collect();
        many.push(json!({"status": "available", "title": "Fresh A", "expires_at": "2026-12-20T00:00:00Z"}));
        many.push(json!({"status": "available", "title": "Expired B", "expires_at": "2020-01-01T00:00:00Z"}));
        let rc_fallback = parse_codex_reset_credits(&json!({"credits": many}), test_now).unwrap();
        assert_eq!(rc_fallback.available_count, 1);
        assert_eq!(rc_fallback.items[0].title, "Fresh A");

        // Reject hostile/out-of-range reset credits payloads
        for bad_rc in [
            json!(null),
            json!({}),
            json!({"available_count": -1}),
            json!({"available_count": 5000}),
        ] {
            assert!(parse_codex_reset_credits(&bad_rc, test_now).is_err());
        }

        // Claude extra_usage parsing (zero extra HTTP calls, normalizes -0.0)
        let claude_with_extra = super::parse_claude(&json!({
            "rate_limits_available": true,
            "subscription_type": "max",
            "rate_limits": {
                "five_hour": {"utilization": 22.0, "resets_at": "2026-12-01T08:00:00Z"},
                "seven_day": {"utilization": 48.0, "resets_at": "2026-12-05T00:00:00Z"},
                "extra_usage": {
                    "is_enabled": true,
                    "monthly_limit": 200.0,
                    "used_credits": -0.0,
                    "utilization": 15.0
                }
            }
        }))
        .unwrap();
        let eu = claude_with_extra.extra_usage.unwrap();
        assert!(eu.is_enabled);
        assert_eq!(eu.utilization_pct, Some(15.0));
        assert_eq!(eu.used_credits, Some(0.0));
        assert!(!eu.used_credits.unwrap().is_sign_negative());
        assert_eq!(eu.monthly_limit, Some(200.0));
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
    async fn quota_transport_reports_auth_failures_and_rejects_unsafe_responses() {
        use std::io::{Read, Write};
        for (status, body, expected) in [
            (
                "302 Found\r\nLocation: http://127.0.0.1:1/credential-sink",
                "ignored".to_string(),
                "HTTP 302",
            ),
            (
                "401 Unauthorized",
                "a-sensitive-response-value".into(),
                "HTTP 401",
            ),
            (
                "403 Forbidden",
                "a-sensitive-response-value".into(),
                "HTTP 403",
            ),
            (
                "429 Too Many Requests\r\nRetry-After: 180",
                "a-sensitive-response-value".into(),
                "HTTP 429",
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
            .unwrap_err();
            server.join().unwrap();
            if expected == "HTTP 429" {
                assert_eq!(
                    error.downcast_ref::<RateLimited>().unwrap().retry_after_ms,
                    Some(180_000)
                );
                assert!(!error.to_string().contains("sign-in"));
            }
            let error = error.to_string();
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

    #[test]
    fn retry_after_accepts_seconds_and_http_dates_without_unbounded_delays() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-01T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(retry_after_ms("120", now), Some(120_000));
        assert_eq!(
            retry_after_ms("Tue, 01 Dec 2026 12:02:00 GMT", now),
            Some(120_000)
        );
        for bad in [
            "-1",
            "nonsense",
            "18446744073709551615",
            "86401",
            "Tue, 01 Dec 2026 11:00:00 GMT",
        ] {
            assert_eq!(retry_after_ms(bad, now), None, "{bad}");
        }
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
        assert!(
            account_credentials_with_source(
                Provider::Claude,
                &config,
                false,
                KeychainAccess::UserInitiated
            )
            .is_err()
        );
        assert!(account_credentials(Provider::Antigravity, &config, false).is_err());
    }

    #[test]
    fn codex_additional_rate_limits_and_fallback_reset_credit_keys_parse_cleanly() {
        let probe = parse_codex(&json!({
            "plan_type": "promax",
            "rate_limit": {
                "primary_window": {
                    "used_percent": 28,
                    "limit_window_seconds": 604800,
                    "reset_at": "2026-12-09T00:00:00Z"
                },
                "secondary_window": null
            },
            "additional_rate_limits": [
                {
                    "limit_name": "GPT-5.3-Codex-Spark",
                    "rate_limit": {
                        "primary_window": {
                            "used_percent": 15,
                            "limit_window_seconds": 18000,
                            "reset_at": "2026-12-06T00:00:00Z"
                        },
                        "secondary_window": {
                            "used_percent": 40,
                            "limit_window_seconds": 604800,
                            "reset_at": "2026-12-09T00:00:00Z"
                        }
                    }
                }
            ]
        }))
        .unwrap();
        assert_eq!(probe.windows.len(), 3);
        assert_eq!(probe.windows[0].label, "Weekly allowance");
        assert_eq!(probe.windows[1].label, "5-hour · GPT-5.3-Codex-Spark");
        assert_eq!(probe.windows[2].label, "Weekly · GPT-5.3-Codex-Spark");

        let now = chrono::DateTime::parse_from_rfc3339("2026-12-05T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let rc = parse_codex_reset_credits(
            &json!({
                "remaining_count": 1,
                "items": [
                    {
                        "name": "Weekly reset grant",
                        "state": "available",
                        "usableUntil": "2027-01-01T00:00:00Z"
                    }
                ]
            }),
            now,
        )
        .unwrap();
        assert_eq!(rc.available_count, 1);
        assert_eq!(rc.items.len(), 1);
        assert_eq!(rc.items[0].title, "Weekly reset grant");
    }

    #[test]
    fn http_403_and_401_report_distinct_actionable_errors() {
        let err_401 = CredentialAccessError::TokenUnauthorized { status: 401 }.to_string();
        let err_403 = CredentialAccessError::TokenUnauthorized { status: 403 }.to_string();
        assert_ne!(err_401, err_403);
        assert!(err_401.contains("HTTP 401"), "{err_401}");
        assert!(err_401.contains("refresh sign-in"), "{err_401}");
        assert!(!err_401.contains("Launch CLI"), "{err_401}");

        assert!(err_403.contains("HTTP 403"), "{err_403}");
        assert!(err_403.contains("Signed in"), "{err_403}");
        assert!(err_403.contains("Launch CLI"), "{err_403}");
        assert!(!err_403.contains("refresh sign-in"), "{err_403}");
    }

    #[test]
    fn antigravity_credential_metadata_detects_refresh_token_and_rejects_hostile_values() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path();

        // Valid nested token + refresh_token.
        std::fs::write(
            config.join("antigravity-oauth-token"),
            r#"{"token":{"access_token":"ya29.access-secret","refresh_token":"1//refresh-secret","expiry":"2026-01-01T00:00:00Z"}}"#,
        )
        .unwrap();
        let meta = inspect_credential_metadata(Provider::Antigravity, config, false).unwrap();
        assert_eq!(meta.storage, "Profile file");
        assert!(meta.has_token);
        assert!(meta.has_refresh_token);
        assert!(meta.expires_at_ms.is_some());

        // Top-level refresh_token is also recognized.
        std::fs::write(
            config.join("antigravity-oauth-token"),
            r#"{"access_token":"ya29.access-secret","refresh_token":"1//top-refresh","expiry_date":1700000000000}"#,
        )
        .unwrap();
        let top = inspect_credential_metadata(Provider::Antigravity, config, false).unwrap();
        assert!(top.has_token);
        assert!(top.has_refresh_token);

        // Hostile / empty / whitespace / control-char refresh_token values fail closed.
        for bad_refresh in ["", "   ", "bad\ntoken", "bad\rtoken", "bad token"] {
            std::fs::write(
                config.join("antigravity-oauth-token"),
                json!({
                    "token": {
                        "access_token": "ya29.access-secret",
                        "refresh_token": bad_refresh,
                        "expiry": "2026-01-01T00:00:00Z"
                    }
                })
                .to_string(),
            )
            .unwrap();
            let meta = inspect_credential_metadata(Provider::Antigravity, config, false).unwrap();
            assert!(meta.has_token);
            assert!(
                !meta.has_refresh_token,
                "hostile refresh_token {bad_refresh:?} must not count as present"
            );
        }
    }

    #[tokio::test]
    async fn antigravity_expired_access_token_with_refresh_token_short_circuits_locally() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path();
        let expired_iso = "2020-01-01T00:00:00Z";
        let payload = json!({
            "token": {
                "access_token": "ya29.expired-secret-token",
                "refresh_token": "1//valid-refresh-secret",
                "expiry": expired_iso
            }
        })
        .to_string();
        std::fs::write(config.join("antigravity-oauth-token"), &payload).unwrap();

        let err = probe(Provider::Antigravity, config, false, KeychainAccess::Silent)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err.downcast_ref::<CredentialAccessError>(),
                Some(CredentialAccessError::AntigravityTokenRefreshPending)
            ),
            "expected AntigravityTokenRefreshPending, got: {err:#}"
        );
        let msg = err.to_string();
        assert_eq!(msg, ANTIGRAVITY_REFRESH_PENDING_MSG);
        assert!(msg.len() <= 240, "message exceeds 240 chars: {}", msg.len());
        assert!(msg.contains("Launch CLI"), "{msg}");
        assert!(msg.contains("Check quota now"), "{msg}");
        assert!(!msg.contains("ya29.expired-secret"), "{msg}");
        assert!(!msg.contains("1//valid-refresh"), "{msg}");
        assert!(super::super::is_antigravity_refresh_pending(&msg));
        assert!(!super::super::is_antigravity_refresh_pending(
            &CredentialAccessError::TokenUnauthorized { status: 401 }.to_string()
        ));
        assert!(!super::super::is_antigravity_refresh_pending(
            &CredentialAccessError::TokenUnauthorized { status: 403 }.to_string()
        ));
        // Strictly read-only: token file bytes must never be mutated.
        assert_eq!(
            std::fs::read_to_string(config.join("antigravity-oauth-token")).unwrap(),
            payload
        );

        // HTTP 401 with refresh_token maps to AntigravityTokenRefreshPending;
        // HTTP 401 without refresh_token and HTTP 403 stay TokenUnauthorized.
        let mapped_401 = map_antigravity_probe_error(
            anyhow::Error::new(CredentialAccessError::TokenUnauthorized { status: 401 }),
            true,
        );
        assert!(matches!(
            mapped_401.downcast_ref::<CredentialAccessError>(),
            Some(CredentialAccessError::AntigravityTokenRefreshPending)
        ));
        let unmapped_401 = map_antigravity_probe_error(
            anyhow::Error::new(CredentialAccessError::TokenUnauthorized { status: 401 }),
            false,
        );
        assert!(matches!(
            unmapped_401.downcast_ref::<CredentialAccessError>(),
            Some(CredentialAccessError::TokenUnauthorized { status: 401 })
        ));
        let unmapped_403 = map_antigravity_probe_error(
            anyhow::Error::new(CredentialAccessError::TokenUnauthorized { status: 403 }),
            true,
        );
        assert!(matches!(
            unmapped_403.downcast_ref::<CredentialAccessError>(),
            Some(CredentialAccessError::TokenUnauthorized { status: 403 })
        ));
    }

    #[test]
    fn antigravity_disabled_5h_accepts_up_to_5pct_weekly_remaining_and_rejects_healthy() {
        let mk = |weekly_rem: f64| {
            json!({"groups":[
                {"displayName":"Gemini Models","buckets":[
                    {"bucketId":"gemini-weekly","displayName":"Weekly Limit Remaining","window":"weekly","remainingFraction":weekly_rem,"resetTime":"2026-12-03T07:01:50Z"},
                    {"bucketId":"gemini-5h","displayName":"Five Hour Limit Remaining","window":"5h","disabled":true}
                ]},
                {"displayName":"Claude and GPT models","buckets":[
                    {"bucketId":"3p-weekly","displayName":"Weekly Limit Remaining","remainingFraction":1},
                    {"bucketId":"3p-5h","displayName":"Five Hour Limit Remaining","remainingFraction":1}
                ]}
            ]})
        };
        for rem in [0.0, 0.0023, 0.03, 0.05] {
            let parsed = parse_antigravity(&mk(rem)).unwrap();
            assert_eq!(parsed.windows[0].label, "Gemini Models · Weekly Limit");
            assert!((parsed.windows[0].used_pct - 100.0 * (1.0 - rem)).abs() < 1e-6);
        }
        for healthy in [0.051, 0.10, 0.50, 1.0] {
            assert!(
                parse_antigravity(&mk(healthy)).is_err(),
                "disabled gemini-5h with weekly_rem={healthy} must fail closed"
            );
        }

        // Verified Antigravity bankedResets parsing inside parse_antigravity (both 0 and populated)
        let no_banked = parse_antigravity(&mk(0.0)).unwrap();
        assert_eq!(
            no_banked.reset_credits.as_ref().map(|r| r.available_count),
            Some(0)
        );
        let mut with_banked = mk(0.0);
        with_banked["bankedResets"] = json!([{
            "resetId": "br-1",
            "displayLabel": "Weekly banked reset",
            "claimable": true,
            "remainingCount": 2,
            "expireTime": "2099-01-01T00:00:00Z"
        }]);
        let parsed_banked = parse_antigravity(&with_banked).unwrap();
        let rc = parsed_banked.reset_credits.unwrap();
        assert_eq!(rc.available_count, 2);
        assert_eq!(rc.items[0].title, "Weekly banked reset");
        assert_eq!(rc.items[0].remaining_count, Some(2));
    }

    #[test]
    fn inactive_claude_profile_triggers_native_probe_only_when_signed_in() {
        let dir = tempfile::tempdir().unwrap();
        let signed_in = dir.path().join(".claude-signed-in-no-keychain");
        let unsigned = dir.path().join(".claude-unsigned-empty");
        std::fs::create_dir(&signed_in).unwrap();
        std::fs::create_dir(&unsigned).unwrap();

        std::fs::write(
            signed_in.join(".claude.json"),
            r#"{"oauthAccount":{"accountUuid":"inactive-uuid-1"}}"#,
        )
        .unwrap();
        std::fs::write(unsigned.join(".claude.json"), "{}").unwrap();

        let err_signed = account_credentials_with_source(
            Provider::Claude,
            &signed_in,
            false,
            KeychainAccess::Silent,
        )
        .err()
        .expect("missing keychain must error");
        assert!(
            matches!(
                err_signed.downcast_ref::<CredentialAccessError>(),
                Some(CredentialAccessError::ClaudeAuthNeedsNativeProbe(_))
                    | Some(CredentialAccessError::KeychainLocked(_))
            ),
            "signed-in inactive Claude profile must trigger native fallback, got: {err_signed:#}"
        );

        let err_unsigned = account_credentials_with_source(
            Provider::Claude,
            &unsigned,
            false,
            KeychainAccess::Silent,
        )
        .err()
        .expect("unsigned profile must error");
        assert!(
            !matches!(
                err_unsigned.downcast_ref::<CredentialAccessError>(),
                Some(CredentialAccessError::ClaudeAuthNeedsNativeProbe(_))
            ),
            "unsigned empty Claude profile must fail fast without native CLI fallback"
        );
    }

    #[test]
    fn shared_quota_http_client_is_memoized_across_concurrent_callers() {
        let handles: Vec<_> = (0..16)
            .map(|_| std::thread::spawn(|| client().expect("shared quota client must build")))
            .collect();
        for h in handles {
            let c = h.join().unwrap();
            let req = c.get("https://api.anthropic.com/api/oauth/usage").build();
            assert!(req.is_ok());
        }
        assert_eq!(
            SHARED_CLIENT_INIT_COUNT.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "quota HTTP client must initialize at most once across concurrent probes"
        );
    }

    #[cfg(unix)]
    #[test]
    fn thread_safe_claude_keychain_user_handles_erange_and_concurrent_lookups() {
        // Starting with a 1-byte buffer forces ERANGE expansion in getpwuid_r.
        let small_buf_name = unix_pw_username_with_buf(1, 1024 * 1024);
        let normal_buf_name = unix_pw_username_with_buf(4096, 1024 * 1024);
        assert_eq!(small_buf_name, normal_buf_name);
        assert!(
            small_buf_name.as_deref().is_some_and(|s| !s.is_empty()),
            "getpwuid_r must resolve current euid username even after ERANGE buffer growth"
        );
        // Tiny max_cap fails closed cleanly without UB or panic.
        assert!(unix_pw_username_with_buf(1, 2).is_none());

        let handles: Vec<_> = (0..16)
            .map(|_| {
                std::thread::spawn(|| {
                    let cached = cached_unix_pw_username();
                    let resolved = claude_keychain_user();
                    assert!(!resolved.is_empty());
                    cached
                })
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), normal_buf_name);
        }
    }
}
