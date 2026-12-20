//! Quiet Claude quota-only control session in the exact selected profile.
//! No prompt, inference, tools, user hooks, MCP servers or session persistence.
//! Native credentials stay with Claude; only quota metadata crosses back into Trogdor.
use super::*;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const CLAUDE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LINE_BYTES: usize = 128 * 1024;
const MAX_RPC_LINES: usize = 64;

/// Ensures macOS/Linux GUI launches (where LaunchServices PATH omits Homebrew/local)
/// can resolve helper runtimes like `node`, while strictly dropping relative PATH entries.
fn augmented_path(bin: &Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = bin.parent()
        && parent.is_absolute()
    {
        dirs.push(parent.to_path_buf());
    }
    if let Some(existing) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&existing) {
            if dir.is_absolute() && !dirs.iter().any(|d| d == &dir) {
                dirs.push(dir);
            }
        }
    }
    #[cfg(unix)]
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let p = PathBuf::from(extra);
        if !dirs.iter().any(|d| d == &p) {
            dirs.push(p);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn ephemeral_cwd() -> Result<tempfile::TempDir> {
    #[cfg(not(test))]
    let base = profiles::default_data_dir()?.join("quota-probes");
    #[cfg(test)]
    let base = std::env::temp_dir().join("quota-probes");
    profiles::private_dir(&base)?;
    let dir = tempfile::Builder::new()
        .prefix("claude-")
        .tempdir_in(base)
        .context("Could not create isolated quota directory.")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Build an isolated command using `env_clear()` + a minimal explicit allowlist
/// (blocking inherited proxy/CA/shell-hook/provider/secret variables) and a dedicated
/// Unix process group so grandchildren are killed cleanly on timeout/drop.
pub(crate) fn prepare_command(bin: &Path, cwd: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.env_clear();
    const ALLOW_UNIX: &[&str] = &[
        "HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE", "TERM",
    ];
    #[cfg(windows)]
    const ALLOW_WIN: &[&str] = &[
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "TEMP",
        "TMP",
    ];
    for key in ALLOW_UNIX {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    #[cfg(windows)]
    for key in ALLOW_WIN {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("PATH", augmented_path(bin))
        .current_dir(cwd)
        .env("DISABLE_AUTOUPDATER", "1")
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        // Put the CLI and any helper grandchildren in their own process group so
        // `kill_process_tree` can reap the entire tree on exit or timeout.
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

async fn kill_process_tree(child: &mut ChildGuard) {
    child.kill_group();
    let _ = child.kill().await;
    let _ = child.wait().await;
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return String::from_utf8(buf)
                .map(Some)
                .map_err(|_| anyhow::anyhow!("Claude quota output is not valid UTF-8."));
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            ensure!(
                buf.len() + pos < max_bytes,
                "Quota probe line exceeded its size limit."
            );
            buf.extend_from_slice(&chunk[..=pos]);
            reader.consume(pos + 1);
            return String::from_utf8(buf)
                .map(Some)
                .map_err(|_| anyhow::anyhow!("Claude quota output is not valid UTF-8."));
        }
        ensure!(
            buf.len() + chunk.len() <= max_bytes,
            "Quota probe line exceeded its size limit."
        );
        let len = chunk.len();
        buf.extend_from_slice(chunk);
        reader.consume(len);
    }
}

async fn probe_with_bin(
    bin: &Path,
    concrete: &Path,
    native: bool,
    timeout: Duration,
) -> Result<Probe> {
    let probe_started_ms = crate::now_ms();
    let cwd = tokio::task::spawn_blocking(ephemeral_cwd).await??;
    let mut cmd = prepare_command(bin, cwd.path());
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--safe-mode",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        "{\"mcpServers\":{}}",
        "--tools",
        "",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped());
    // Native Claude omits CLAUDE_CONFIG_DIR so macOS Keychain resolves the default namespace;
    // isolated profiles pin CLAUDE_CONFIG_DIR to their exact canonical directory.
    if !native {
        cmd.env("CLAUDE_CONFIG_DIR", concrete);
    }

    let mut child = ChildGuard::new(cmd.spawn().context("Could not start Claude CLI.")?);
    let mut stdin = child
        .stdin
        .take()
        .context("Claude CLI stdin unavailable.")?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .context("Claude CLI stdout unavailable.")?,
    );

    let outcome = tokio::time::timeout(timeout, async {
        let mut total_bytes = 0usize;
        let send = async |stdin: &mut tokio::process::ChildStdin, payload: Value| -> Result<()> {
            let line = format!("{payload}\n");
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await?;
            Ok(())
        };

        send(
            &mut stdin,
            json!({
                "type": "control_request",
                "request_id": "trogdor-init",
                "request": { "subtype": "initialize", "hooks": {} }
            }),
        )
        .await?;

        let mut sent_usage = false;
        for _ in 0..MAX_RPC_LINES {
            let Some(line) = read_bounded_line(&mut stdout, MAX_LINE_BYTES).await? else {
                break;
            };
            total_bytes += line.len();
            ensure!(
                total_bytes <= MAX_BYTES,
                "Claude quota probe output exceeded its size limit."
            );
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["type"] == "auth_status" && value["error"].is_string() {
                anyhow::bail!("Claude sign-in is required. Open Claude to continue.");
            }
            if value["type"] != "control_response" {
                continue;
            }
            let resp = &value["response"];
            let req_id = resp["request_id"].as_str().unwrap_or("");
            if req_id == "trogdor-init" && !sent_usage {
                ensure!(
                    resp["subtype"] == "success",
                    "Claude CLI rejected quota control initialization."
                );
                sent_usage = true;
                send(
                    &mut stdin,
                    json!({
                        "type": "control_request",
                        "request_id": "trogdor-usage",
                        "request": {
                            "subtype": "get_usage",
                            "skip_behaviors": true,
                            "detached": true
                        }
                    }),
                )
                .await?;
            } else if req_id == "trogdor-usage" && sent_usage {
                ensure!(
                    resp["subtype"] == "success",
                    "Claude CLI could not read account quota."
                );
                let data = &resp["response"];
                ensure!(data["rate_limits_available"] == true,
                    "Claude sign-in is required, or this account has no subscription quota. Open Claude to continue.");
                if data["rate_limits_available"] == true && data["rate_limits"].is_null() {
                    anyhow::bail!(
                        "Claude returned no quota for this account. Open Claude to check sign-in; Trogdor will retry automatically."
                    );
                }
                let mut probe = super::parse_claude(data)?;
                // Claude may serve persisted quota after a failed API read, without its age.
                // Display the figures but never treat this as freshly verified routing capacity.
                probe.unconfirmed = true;
                return Ok(probe);
            }
        }
        anyhow::bail!("Claude CLI did not return a quota response.")
    })
    .await;

    if outcome.is_ok() {
        // Let the native client finish its own credential/cache writes before hard cleanup.
        // This is a lifecycle control message, never a prompt or an inference request.
        let _ = tokio::time::timeout(Duration::from_millis(800), async {
            let _ = stdin.write_all(b"{\"type\":\"control_request\",\"request_id\":\"trogdor-end\",\"request\":{\"subtype\":\"end_session\"}}\n").await;
            let _ = stdin.shutdown().await;
            let _ = child.wait().await;
        }).await;
    }
    drop(stdin);
    kill_process_tree(&mut child).await;

    match outcome {
        Ok(Ok(mut probe)) => {
            // Read after shutdown off the async worker so the client's final cache write is visible.
            let concrete_owned = concrete.to_path_buf();
            let now = crate::now_ms();
            let probe = tokio::task::spawn_blocking(move || {
                attach_observed_time(&mut probe, &concrete_owned, native, probe_started_ms, now);
                probe
            })
            .await?;
            Ok(probe)
        }
        Ok(Err(err)) => Err(err),
        Err(_) => anyhow::bail!("Claude quota probe timed out."),
    }
}

/// Kill the whole dedicated process group even when the async task is cancelled.
struct ChildGuard {
    child: tokio::process::Child,
    #[cfg(unix)]
    pgid: Option<i32>,
}
impl ChildGuard {
    fn new(child: tokio::process::Child) -> Self {
        Self {
            #[cfg(unix)]
            pgid: child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .filter(|id| *id > 1),
            child,
        }
    }
    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pgid.take() {
            // Created exclusively for this native child; also reap helpers after parent exit.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}
impl std::ops::Deref for ChildGuard {
    type Target = tokio::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}
impl std::ops::DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_group();
        let _ = self.child.start_kill();
    }
}

#[derive(Debug)]
pub(super) struct NativeQuotaError(String);
impl std::fmt::Display for NativeQuotaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Native Claude quota check failed: {}", self.0)
    }
}
impl std::error::Error for NativeQuotaError {}

pub(super) async fn probe(concrete: &Path, native: bool) -> Result<Probe> {
    let result = async {
        let bin = tokio::task::spawn_blocking(|| profiles::executable(Provider::Claude)).await??;
        probe_with_bin(&bin, concrete, native, CLAUDE_TIMEOUT).await
    }
    .await;
    result.map_err(|error: anyhow::Error| NativeQuotaError(super::sanitize_error(&error)).into())
}

const MAX_STATE_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Zero-secret Claude account identity extracted from `.claude.json`'s `oauthAccount`.
/// Never contains tokens, credentials, or unrelated profile fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClaudeAccountIdentity {
    pub account_uuid: String,
    pub org_name: Option<String>,
    pub display_name: Option<String>,
}

fn clean_identity_field(raw: &str, max_bytes: usize) -> Option<String> {
    let mut cleaned = String::new();
    for c in raw.chars() {
        if super::is_unsafe_quota_char(c) {
            continue;
        }
        if cleaned.len() + c.len_utf8() > max_bytes {
            break;
        }
        cleaned.push(c);
    }
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Native Claude Code stores `.claude.json` at `$HOME/.claude.json` (sibling of `$HOME/.claude`),
/// while isolated profiles with `CLAUDE_CONFIG_DIR` store it inside `concrete/.claude.json`.
pub(crate) fn claude_state_path(concrete: &Path, native: bool) -> PathBuf {
    if native
        && concrete.file_name().and_then(|s| s.to_str()) == Some(".claude")
        && let Some(parent) = concrete.parent()
    {
        let home_json = parent.join(".claude.json");
        if std::fs::symlink_metadata(&home_json).is_ok() {
            return home_json;
        }
    }
    concrete.join(".claude.json")
}

/// Read-only, zero-secret extraction of `oauthAccount` identity metadata from `.claude.json`.
pub fn read_account_identity(concrete: &Path, native: bool) -> Option<ClaudeAccountIdentity> {
    let path = claude_state_path(concrete, native);
    profiles::reject_symlink_ancestors(&path, "Claude state file").ok()?;
    let document = super::http::file_bounded(&path, MAX_STATE_JSON_BYTES).ok()?;
    let oauth = document.get("oauthAccount")?.as_object()?;
    let account_uuid = oauth
        .get("accountUuid")
        .and_then(Value::as_str)
        .and_then(|s| clean_identity_field(s, 80))?;
    let org_name = oauth
        .get("organizationName")
        .and_then(Value::as_str)
        .and_then(|s| clean_identity_field(s, 120));
    let display_name = oauth
        .get("displayName")
        .and_then(Value::as_str)
        .and_then(|s| clean_identity_field(s, 80));
    Some(ClaudeAccountIdentity {
        account_uuid,
        org_name,
        display_name,
    })
}

const UNUSED_RESET_CACHE_TTL_MS: i64 = 259_200_000;

/// Read-only extraction of UUID-bound Claude reset-credit cache from `.claude.json`
/// (`cachedUsageUtilization.utilization.cedar_ember` or `unusedLimitResetStatusCache`).
fn cached_reset_credits_from_doc(document: &Value, now: i64) -> Option<super::ResetCredits> {
    let account = document["oauthAccount"]["accountUuid"].as_str()?;
    if account.is_empty() {
        return None;
    }
    let snapshot = &document["cachedUsageUtilization"];
    if snapshot["accountUuid"].as_str() == Some(account)
        && let Some(observed) = snapshot["fetchedAtMs"].as_i64()
        && observed > 0
        && observed <= now
        && let Some(rc) = super::parse_claude_cedar_ember(&snapshot["utilization"], now)
    {
        return Some(rc);
    }
    let cache = document.get("unusedLimitResetStatusCache")?.as_object()?;
    if cache.get("accountUuid").and_then(Value::as_str) != Some(account) {
        return None;
    }
    let checked_at = cache.get("checkedAt").and_then(Value::as_i64)?;
    let valid_until = cache.get("validUntil").and_then(Value::as_i64)?;
    if checked_at <= 0
        || checked_at > now
        || now.saturating_sub(checked_at) >= UNUSED_RESET_CACHE_TTL_MS
        || valid_until <= now
    {
        return None;
    }
    let holds = cache.get("holdsUnusedReset").and_then(Value::as_bool)?;
    if !holds {
        return Some(super::ResetCredits {
            available_count: 0,
            items: Vec::new(),
        });
    }
    let expires_at_ms = (valid_until > 86_400_000
        && valid_until <= super::MAX_REASONABLE_TIMESTAMP_MS)
        .then_some(valid_until);
    Some(super::ResetCredits {
        available_count: 1,
        items: vec![super::ResetCreditItem {
            title: "Claude reset (grant API access for exact count)".into(),
            status: "available".into(),
            expires_at_ms,
            remaining_count: None,
        }],
    })
}

/// Recover display-only values without a process or request while the provider is unavailable.
/// Claude binds this snapshot to its account UUID; reject stale identity bindings and future ages.
pub(super) fn cached(concrete: &Path, native: bool, now: i64) -> Option<(Probe, i64)> {
    let path = claude_state_path(concrete, native);
    profiles::reject_symlink_ancestors(&path, "Claude state file").ok()?;
    let document = super::http::file_bounded(&path, MAX_STATE_JSON_BYTES).ok()?;
    let account = document["oauthAccount"]["accountUuid"].as_str()?;
    let snapshot = &document["cachedUsageUtilization"];
    if account.is_empty() || snapshot["accountUuid"].as_str()? != account {
        return None;
    }
    let observed = snapshot["fetchedAtMs"].as_i64()?;
    if observed <= 0 || observed > now {
        return None;
    }
    let mut probe = super::parse_claude(&json!({
        "rate_limits_available": true,
        "rate_limits": snapshot["utilization"]
    }))
    .ok()?;
    if probe.reset_credits.is_none() {
        probe.reset_credits = cached_reset_credits_from_doc(&document, now);
    }
    probe.unconfirmed = true;
    probe.observed_at_ms = Some(observed);
    Some((probe, observed))
}

const FRESH_NATIVE_CONFIRM_WINDOW_MS: i64 = 120_000;
const WINDOW_PCT_MATCH_TOLERANCE: f64 = 0.6;
const RESET_JITTER_TOLERANCE_MS: u64 = 5_000;

fn resets_match_with_jitter(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.abs_diff(y) <= RESET_JITTER_TOLERANCE_MS,
        _ => false,
    }
}

fn attach_observed_time(
    probe: &mut Probe,
    concrete: &Path,
    native: bool,
    probe_started_ms: i64,
    now: i64,
) {
    if let Some((snapshot, observed)) = cached(concrete, native, now)
        && !probe.windows.is_empty()
        && probe.windows.iter().all(|window| {
            snapshot.windows.iter().any(|saved| {
                saved.label == window.label
                    && (saved.used_pct - window.used_pct).abs() <= WINDOW_PCT_MATCH_TOLERANCE
                    && resets_match_with_jitter(saved.resets_at_ms, window.resets_at_ms)
            })
        })
    {
        probe.observed_at_ms = Some(observed);
        if probe.reset_credits.is_none() {
            probe.reset_credits = snapshot.reset_credits;
        }
        // Only promote to confirmed when the UUID-bound cache timestamp proves Claude CLI
        // fetched fresh quota from Anthropic within the live probe freshness window
        // (stale persisted cache after a failed API read stays unconfirmed).
        if observed <= now
            && observed >= probe_started_ms.saturating_sub(FRESH_NATIVE_CONFIRM_WINDOW_MS)
            && now.saturating_sub(observed) <= FRESH_NATIVE_CONFIRM_WINDOW_MS
        {
            probe.unconfirmed = false;
        }
    } else if probe.reset_credits.is_none() {
        let path = claude_state_path(concrete, native);
        if profiles::reject_symlink_ancestors(&path, "Claude state file").is_ok()
            && let Ok(document) = super::http::file_bounded(&path, MAX_STATE_JSON_BYTES)
        {
            probe.reset_credits = cached_reset_credits_from_doc(&document, now);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn native_cache_rejects_wrong_identity_future_age_and_invalid_quota() {
        let dir = tempfile::tempdir().unwrap();
        let now = crate::now_ms();
        for (account, observed, used, valid) in [
            ("account", now - 1_000, 82, true),
            ("other", now - 1_000, 82, false),
            ("account", now + 1_000, 82, false),
            ("account", 0, 82, false),
            ("account", now - 1_000, 101, false),
        ] {
            let value = json!({"oauthAccount":{"accountUuid":"account"},"cachedUsageUtilization":{"accountUuid":account,"fetchedAtMs":observed,"utilization":{"seven_day":{"utilization":used}}}});
            std::fs::write(dir.path().join(".claude.json"), value.to_string()).unwrap();
            assert_eq!(cached(dir.path(), false, now).is_some(), valid);
        }
    }

    #[test]
    fn native_claude_reads_home_dot_claude_json_and_isolated_never_crosses_to_parent() {
        let home = tempfile::tempdir().unwrap();
        let dot_claude = home.path().join(".claude");
        std::fs::create_dir(&dot_claude).unwrap();
        let now = crate::now_ms();
        let observed = now - 30_000;
        let native_val = json!({
            "oauthAccount": {"accountUuid": "native-uuid"},
            "cachedUsageUtilization": {
                "accountUuid": "native-uuid",
                "fetchedAtMs": observed,
                "utilization": {"seven_day": {"utilization": 16, "resets_at": "2026-12-07T14:00:00Z"}}
            }
        });
        // Real native Claude writes $HOME/.claude.json while $HOME/.claude/.claude.json may be an empty stub.
        std::fs::write(home.path().join(".claude.json"), native_val.to_string()).unwrap();
        std::fs::write(dot_claude.join(".claude.json"), "{}").unwrap();

        let (probe, at) = cached(&dot_claude, true, now).expect("native ~/.claude.json must load");
        assert_eq!(at, observed);
        assert_eq!(probe.windows[0].used_pct, 16.0);
        // Non-native profile must never read parent $HOME/.claude.json.
        assert!(cached(&dot_claude, false, now).is_none());
    }

    #[test]
    fn native_response_uses_only_matching_account_cache_age_and_scoped_windows() {
        let dir = tempfile::tempdir().unwrap();
        let now = crate::now_ms();
        let observed = now - 60_000;
        let value = json!({"oauthAccount":{"accountUuid":"fyc"},"cachedUsageUtilization":{"accountUuid":"fyc","fetchedAtMs":observed,"utilization":{"seven_day":{"utilization":82},"limits":[{"kind":"weekly_scoped","percent":37,"scope":{"model":{"display_name":"Fable"}}}]}}});
        std::fs::write(dir.path().join(".claude.json"), value.to_string()).unwrap();
        let mut probe = super::super::parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":82},"model_scoped":[{"display_name":"Fable","utilization":37}]}})).unwrap();
        attach_observed_time(&mut probe, dir.path(), false, now - 500, now);
        assert_eq!(probe.observed_at_ms, Some(observed));
        assert!(!probe.unconfirmed);
        probe.observed_at_ms = None;
        probe.unconfirmed = true;
        probe.windows[0].used_pct = 12.;
        attach_observed_time(&mut probe, dir.path(), false, now - 500, now);
        assert_eq!(probe.observed_at_ms, None);
        assert!(probe.unconfirmed);
    }

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        p
    }

    #[test]
    fn child_environment_is_an_allowlist_and_drops_other_accounts_and_shell_hooks() {
        let command = prepare_command(Path::new("/usr/bin/claude"), Path::new("/private/work"));
        let env: BTreeMap<_, _> = command.as_std().get_envs().collect();
        for blocked in [
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "HTTPS_PROXY",
            "NODE_OPTIONS",
            "NODE_EXTRA_CA_CERTS",
            "BASH_ENV",
        ] {
            assert!(!env.contains_key(std::ffi::OsStr::new(blocked)));
        }
        assert!(
            std::env::split_paths(env[std::ffi::OsStr::new("PATH")].unwrap())
                .all(|p| p.is_absolute())
        );
    }

    #[tokio::test]
    async fn native_protocol_rejects_unsolicited_quota_auth_and_large_output() {
        let d = tempfile::tempdir().unwrap();
        let config = d.path().join("profile");
        std::fs::create_dir(&config).unwrap();
        for (name, body, expected) in [
            (
                "unsolicited",
                "printf '%s\\n' '{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"trogdor-usage\",\"response\":{\"rate_limits_available\":true,\"rate_limits\":{\"seven_day\":{\"utilization\":0}}}}}'",
                "did not return",
            ),
            (
                "auth",
                "printf '%s\\n' '{\"type\":\"auth_status\",\"error\":\"sensitive-fixture-token\"}'",
                "sign-in is required",
            ),
            (
                "oversized",
                "head -c 140000 /dev/zero | tr '\\000' x",
                "size limit",
            ),
        ] {
            let script = write_script(
                d.path(),
                name,
                &format!("#!/bin/sh\nIFS= read -r request\n{body}\n"),
            );
            let error = probe_with_bin(&script, &config, false, Duration::from_secs(10))
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{name}: {error}");
            assert!(!error.contains("sensitive-fixture-token"));
        }
    }

    #[tokio::test]
    async fn native_unavailable_and_invalid_quota_never_fabricate_capacity() {
        let d = tempfile::tempdir().unwrap();
        for data in [
            json!({"rate_limits_available":true,"rate_limits":null}),
            json!({"rate_limits_available":false}),
            json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":101}}}),
        ] {
            let init = json!({"type":"control_response","response":{"subtype":"success","request_id":"trogdor-init","response":{}}});
            let usage = json!({"type":"control_response","response":{"subtype":"success","request_id":"trogdor-usage","response":data}});
            let script = write_script(
                d.path(),
                "unavailable",
                &format!(
                    "#!/bin/sh\nread -r first\nprintf '%s\\n' '{init}'\nread -r second\nprintf '%s\\n' '{usage}'\n"
                ),
            );
            assert!(
                probe_with_bin(&script, d.path(), false, Duration::from_secs(10))
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    #[ignore = "Explicit live account check; reads native credentials and calls the provider, never inference"]
    async fn live_native_claude_account() {
        let root = PathBuf::from(
            std::env::var_os("TROGDOR_LIVE_CLAUDE_CONFIG_DIR")
                .expect("Set TROGDOR_LIVE_CLAUDE_CONFIG_DIR"),
        );
        let root = root.canonicalize().unwrap();
        let result = probe(&root, false).await;
        match &result {
            Ok(probe) => println!(
                "Native quota: {}",
                json!({"windows":probe.windows,"plan":probe.plan,"unconfirmed":probe.unconfirmed,"observed_at_ms":probe.observed_at_ms})
            ),
            Err(error) => println!("Native quota: {error}"),
        }
        assert!(
            result.is_ok(),
            "Native quota unavailable; see the sanitized diagnostic above"
        );
    }

    #[tokio::test]
    async fn timeout_and_cancellation_kill_native_descendants_and_remove_temporary_directory() {
        for cancel in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let config = d.path().join("profile");
            std::fs::create_dir(&config).unwrap();
            let marker = d.path().join("cwd");
            let pidfile = d.path().join("pid");
            let script = write_script(
                d.path(),
                "hang",
                &format!(
                    "#!/bin/sh\npwd > '{}'\nsleep 30 &\necho $! > '{}'\nwait\n",
                    marker.display(),
                    pidfile.display()
                ),
            );
            let task = tokio::spawn(async move {
                probe_with_bin(&script, &config, false, Duration::from_secs(30)).await
            });
            // Wait for a complete PID, not merely file creation. Real child startup can
            // exceed a second on CI; start the synthetic timeout only after it is ready.
            let ready = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Ok(raw) = std::fs::read_to_string(&pidfile)
                        && let Ok(pid) = raw.trim().parse::<i32>()
                        && pid > 1
                    {
                        break pid;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            let pid = match ready {
                Ok(pid) => pid,
                Err(error) => {
                    task.abort();
                    let _ = task.await;
                    panic!("Native cleanup fixture did not start: {error}");
                }
            };
            if cancel {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(31)).await;
                tokio::time::resume();
                assert!(
                    task.await
                        .unwrap()
                        .unwrap_err()
                        .to_string()
                        .contains("timed out")
                );
            }
            let cwd = std::fs::read_to_string(marker).unwrap();
            assert!(!Path::new(cwd.trim()).exists());
            let mut alive = true;
            for _ in 0..100 {
                alive = unsafe { libc::kill(pid, 0) } == 0;
                #[cfg(target_os = "linux")]
                if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    && stat
                        .split_once(") ")
                        .is_some_and(|(_, rest)| rest.starts_with('Z'))
                {
                    alive = false;
                }
                if !alive {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!alive, "native grandchild survived cleanup");
        }
    }

    #[tokio::test]
    async fn claude_isolated_cli_probe_pins_config_dir_and_clears_proxy_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude-claude-claude-fyc");
        std::fs::create_dir(&cfg).unwrap();
        let expected_cfg = cfg.to_string_lossy().into_owned();
        let script = write_script(
            dir.path(),
            "fake-claude",
            &format!(
                r#"#!/bin/sh
if [ "$CLAUDE_CONFIG_DIR" != "{expected_cfg}" ]; then
  exit 2
fi
if [ -n "$ANTHROPIC_API_KEY" ] || [ -n "$HTTPS_PROXY" ] || [ -n "$NODE_EXTRA_CA_CERTS" ] || [ -n "$BASH_ENV" ]; then
  exit 3
fi
while IFS= read -r line; do
  case "$line" in
    *trogdor-init*)
      printf '%s\n' '{{"type":"control_response","response":{{"subtype":"success","request_id":"trogdor-init","response":{{}}}}}}'
      ;;
    *trogdor-usage*)
      printf '%s\n' '{{"type":"control_response","response":{{"subtype":"success","request_id":"trogdor-usage","response":{{"subscription_type":"max","rate_limits_available":true,"rate_limits":{{"five_hour":{{"utilization":14.5,"resets_at":"2026-12-01T08:00:00Z"}},"seven_day":{{"utilization":82.0,"resets_at":"2026-12-05T00:00:00Z"}}}}}}}}}}'
      exit 0
      ;;
  esac
done
"#
            ),
        );
        let probe = probe_with_bin(&script, &cfg, false, CLAUDE_TIMEOUT)
            .await
            .unwrap();
        assert!(probe.unconfirmed);
        assert_eq!(probe.plan.as_deref(), Some("max"));
        assert_eq!(probe.windows.len(), 2);
        assert_eq!(probe.windows[0].used_pct, 14.5);
        assert_eq!(probe.windows[1].used_pct, 82.0);
    }

    #[test]
    fn attach_observed_time_confirms_only_fresh_uuid_bound_matching_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude-work");
        std::fs::create_dir(&cfg).unwrap();
        let now = crate::now_ms();
        let started = now - 500;
        let reset = "2026-12-07T14:00:00Z";
        let reset_ms = crate::quota::parse_timestamp_ms(&json!(reset));

        let make_probe = || Probe {
            windows: vec![crate::model::QuotaWindow {
                key: "weekly".into(),
                label: "Weekly · All models".into(),
                used_pct: 100.0,
                resets_at_ms: reset_ms,
            }],
            plan: Some("max".into()),
            unconfirmed: true,
            observed_at_ms: None,
            reset_credits: None,
            extra_usage: None,
        };

        // 1. Fresh UUID-bound cache written during this probe confirms the live reading.
        let fresh_ts = now - 300;
        std::fs::write(
            cfg.join(".claude.json"),
            json!({
                "oauthAccount": {"accountUuid": "acct-1"},
                "cachedUsageUtilization": {
                    "accountUuid": "acct-1",
                    "fetchedAtMs": fresh_ts,
                    "utilization": {"seven_day": {"utilization": 100, "resets_at": reset}}
                }
            })
            .to_string(),
        )
        .unwrap();
        let mut fresh_probe = make_probe();
        attach_observed_time(&mut fresh_probe, &cfg, false, started, now);
        assert!(!fresh_probe.unconfirmed);
        assert_eq!(fresh_probe.observed_at_ms, Some(fresh_ts));

        // 2. Stale (>120s old) cache attaches its historical timestamp but stays unconfirmed.
        let stale_ts = now - 300_000;
        std::fs::write(
            cfg.join(".claude.json"),
            json!({
                "oauthAccount": {"accountUuid": "acct-1"},
                "cachedUsageUtilization": {
                    "accountUuid": "acct-1",
                    "fetchedAtMs": stale_ts,
                    "utilization": {"seven_day": {"utilization": 100, "resets_at": reset}}
                }
            })
            .to_string(),
        )
        .unwrap();
        let mut stale_probe = make_probe();
        attach_observed_time(&mut stale_probe, &cfg, false, started, now);
        assert!(stale_probe.unconfirmed);
        assert_eq!(stale_probe.observed_at_ms, Some(stale_ts));

        // 3. Mismatched accountUuid refuses to confirm.
        std::fs::write(
            cfg.join(".claude.json"),
            json!({
                "oauthAccount": {"accountUuid": "acct-1"},
                "cachedUsageUtilization": {
                    "accountUuid": "acct-other",
                    "fetchedAtMs": fresh_ts,
                    "utilization": {"seven_day": {"utilization": 100, "resets_at": reset}}
                }
            })
            .to_string(),
        )
        .unwrap();
        let mut wrong_uuid = make_probe();
        attach_observed_time(&mut wrong_uuid, &cfg, false, started, now);
        assert!(wrong_uuid.unconfirmed);
        assert_eq!(wrong_uuid.observed_at_ms, None);
    }

    #[test]
    fn attach_observed_time_tolerates_jitter_and_rounding_but_rejects_divergence() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude-work");
        std::fs::create_dir(&cfg).unwrap();
        let now = crate::now_ms();
        let started = now - 500;
        let fresh_ts = now - 200;

        // Cached snapshot has precise 21.6% and reset 1796677199824ms (2026-12-07T20:59:59.824Z).
        let cached_reset_ms = 1_796_677_199_824_i64;
        let live_reset_ms = 1_796_677_200_203_i64; // +379ms server jitter
        std::fs::write(
            cfg.join(".claude.json"),
            json!({
                "oauthAccount": {"accountUuid": "acct-jitter"},
                "cachedUsageUtilization": {
                    "accountUuid": "acct-jitter",
                    "fetchedAtMs": fresh_ts,
                    "utilization": {
                        "five_hour": {"utilization": 22, "resets_at": "2026-12-07T20:59:59.824Z"},
                        "limits": [
                            {
                                "kind": "five_hour",
                                "percent": 22,
                                "percent_precise": 21.6,
                                "resets_at": "2026-12-07T20:59:59.824Z"
                            },
                            {
                                "kind": "weekly_scoped",
                                "percent": 37,
                                "percent_precise": 36.6,
                                "resets_at": "2026-12-10T14:00:00.000Z",
                                "scope": {"model": {"display_name": "Fable"}}
                            }
                        ]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        // Verify cached() picks up percent_precise for both five_hour and weekly_scoped.
        let (snap, at) = cached(&cfg, false, now).unwrap();
        assert_eq!(at, fresh_ts);
        assert_eq!(snap.windows[0].used_pct, 21.6);
        assert_eq!(snap.windows[0].resets_at_ms, Some(cached_reset_ms));
        assert_eq!(snap.windows[1].label, "Weekly · Fable");
        assert_eq!(snap.windows[1].used_pct, 36.6);

        // 1. Live probe has rounded integer 22.0% and +379ms reset jitter -> MUST confirm!
        let mut jitter_probe = Probe {
            windows: vec![crate::model::QuotaWindow {
                key: "five-hour".into(),
                label: "5-hour · All models".into(),
                used_pct: 22.0,
                resets_at_ms: Some(live_reset_ms),
            }],
            unconfirmed: true,
            ..Default::default()
        };
        attach_observed_time(&mut jitter_probe, &cfg, false, started, now);
        assert!(!jitter_probe.unconfirmed);
        assert_eq!(jitter_probe.observed_at_ms, Some(fresh_ts));

        // 2. >0.6% divergence (21.6 vs 22.3 -> 0.7) -> MUST NOT confirm!
        let mut pct_diverged = Probe {
            windows: vec![crate::model::QuotaWindow {
                key: "five-hour".into(),
                label: "5-hour · All models".into(),
                used_pct: 22.3,
                resets_at_ms: Some(live_reset_ms),
            }],
            unconfirmed: true,
            ..Default::default()
        };
        attach_observed_time(&mut pct_diverged, &cfg, false, started, now);
        assert!(pct_diverged.unconfirmed);
        assert_eq!(pct_diverged.observed_at_ms, None);

        // 3. >5000ms reset divergence -> MUST NOT confirm!
        let mut reset_diverged = Probe {
            windows: vec![crate::model::QuotaWindow {
                key: "five-hour".into(),
                label: "5-hour · All models".into(),
                used_pct: 22.0,
                resets_at_ms: Some(cached_reset_ms + 6_000),
            }],
            unconfirmed: true,
            ..Default::default()
        };
        attach_observed_time(&mut reset_diverged, &cfg, false, started, now);
        assert!(reset_diverged.unconfirmed);
        assert_eq!(reset_diverged.observed_at_ms, None);

        // 4. Some vs None reset mismatch -> MUST NOT confirm!
        let mut reset_missing = Probe {
            windows: vec![crate::model::QuotaWindow {
                key: "five-hour".into(),
                label: "5-hour · All models".into(),
                used_pct: 21.6,
                resets_at_ms: None,
            }],
            unconfirmed: true,
            ..Default::default()
        };
        attach_observed_time(&mut reset_missing, &cfg, false, started, now);
        assert!(reset_missing.unconfirmed);
        assert_eq!(reset_missing.observed_at_ms, None);
    }

    #[test]
    fn read_account_identity_extracts_sanitized_zero_secret_metadata_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let native_root = home.join(".claude");
        let isolated_root = home.join(".claude-work");
        std::fs::create_dir(&native_root).unwrap();
        std::fs::create_dir(&isolated_root).unwrap();

        // Native reads $HOME/.claude.json while ignoring tokens/emails and sanitizing control/bidi chars.
        let long_org = format!("Acme\n\t\u{202E} {}", "X".repeat(200));
        let long_display = format!("Dre\x07 {}", "Y".repeat(120));
        let long_uuid = format!("uuid-\x001234-{}", "a".repeat(100));
        std::fs::write(
            home.join(".claude.json"),
            json!({
                "oauthAccount": {
                    "accountUuid": long_uuid,
                    "organizationName": long_org,
                    "displayName": long_display,
                    "emailAddress": "secret@example.com",
                    "accessToken": "fixture-oauth-token"
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(native_root.join(".claude.json"), "{}").unwrap();

        let id = read_account_identity(&native_root, true).expect("native identity must load");
        assert!(id.account_uuid.starts_with("uuid-1234-"));
        assert!(id.account_uuid.len() <= 80);
        assert!(
            !id.account_uuid
                .chars()
                .any(super::super::is_unsafe_quota_char)
        );
        let org = id.org_name.as_deref().unwrap();
        assert!(org.starts_with("Acme "));
        assert!(org.len() <= 120);
        assert!(!org.chars().any(super::super::is_unsafe_quota_char));
        let disp = id.display_name.as_deref().unwrap();
        assert!(disp.starts_with("Dre "));
        assert!(disp.len() <= 80);
        assert!(!disp.chars().any(super::super::is_unsafe_quota_char));

        // Non-native must not cross to $HOME/.claude.json.
        assert!(read_account_identity(&native_root, false).is_none());

        // Missing or whitespace-only accountUuid returns None.
        std::fs::write(
            isolated_root.join(".claude.json"),
            json!({"oauthAccount": {"accountUuid": "  \n\t  "}}).to_string(),
        )
        .unwrap();
        assert!(read_account_identity(&isolated_root, false).is_none());

        // Symlinked .claude.json fails closed.
        let real_outside = home.join("outside.json");
        std::fs::write(
            &real_outside,
            json!({"oauthAccount": {"accountUuid": "escaped-uuid"}}).to_string(),
        )
        .unwrap();
        let sym_root = home.join(".claude-sym");
        std::fs::create_dir(&sym_root).unwrap();
        std::os::unix::fs::symlink(&real_outside, sym_root.join(".claude.json")).unwrap();
        assert!(read_account_identity(&sym_root, false).is_none());

        // Symlinked ancestor directory fails closed for both read_account_identity and cached.
        let now = crate::now_ms();
        let real_parent = home.join("real-parent");
        let real_profile = real_parent.join("profile");
        std::fs::create_dir_all(&real_profile).unwrap();
        std::fs::write(
            real_profile.join(".claude.json"),
            json!({
                "oauthAccount": {"accountUuid": "ancestor-uuid"},
                "cachedUsageUtilization": {
                    "accountUuid": "ancestor-uuid",
                    "fetchedAtMs": now - 1_000,
                    "utilization": {"seven_day": {"utilization": 25}}
                }
            })
            .to_string(),
        )
        .unwrap();
        let sym_parent = home.join("sym-parent");
        std::os::unix::fs::symlink(&real_parent, &sym_parent).unwrap();
        let via_sym_ancestor = sym_parent.join("profile");
        assert!(read_account_identity(&real_profile, false).is_some());
        assert!(cached(&real_profile, false, now).is_some());
        assert!(read_account_identity(&via_sym_ancestor, false).is_none());
        assert!(cached(&via_sym_ancestor, false, now).is_none());
    }

    #[test]
    fn native_claude_reset_cache_honors_uuid_ttl_and_cedar_ember() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_796_000_000_000_i64; // 2026-11-30 UTC

        // 1. unusedLimitResetStatusCache holdsUnusedReset: true -> surfaces available reset with expiry
        let doc_holds = json!({
            "oauthAccount": {"accountUuid": "acct-1"},
            "unusedLimitResetStatusCache": {
                "accountUuid": "acct-1",
                "holdsUnusedReset": true,
                "checkedAt": now - 60_000,
                "validUntil": now + 86_400_000
            }
        });
        let rc = cached_reset_credits_from_doc(&doc_holds, now).unwrap();
        assert_eq!(rc.available_count, 1);
        assert_eq!(rc.items[0].status, "available");
        assert_eq!(rc.items[0].expires_at_ms, Some(now + 86_400_000));

        // 2. holdsUnusedReset: false -> verified 0
        let doc_none = json!({
            "oauthAccount": {"accountUuid": "acct-1"},
            "unusedLimitResetStatusCache": {
                "accountUuid": "acct-1",
                "holdsUnusedReset": false,
                "checkedAt": now - 60_000,
                "validUntil": now + 86_400_000
            }
        });
        let rc0 = cached_reset_credits_from_doc(&doc_none, now).unwrap();
        assert_eq!(rc0.available_count, 0);

        // 3. Mismatched accountUuid, expired validUntil, stale checkedAt (>= 3d), or future checkedAt -> None
        for bad in [
            json!({"oauthAccount":{"accountUuid":"acct-1"},"unusedLimitResetStatusCache":{"accountUuid":"acct-2","holdsUnusedReset":true,"checkedAt":now-1000,"validUntil":now+10000}}),
            json!({"oauthAccount":{"accountUuid":"acct-1"},"unusedLimitResetStatusCache":{"accountUuid":"acct-1","holdsUnusedReset":true,"checkedAt":now-1000,"validUntil":now-1}}),
            json!({"oauthAccount":{"accountUuid":"acct-1"},"unusedLimitResetStatusCache":{"accountUuid":"acct-1","holdsUnusedReset":true,"checkedAt":now-UNUSED_RESET_CACHE_TTL_MS,"validUntil":now+10000}}),
            json!({"oauthAccount":{"accountUuid":"acct-1"},"unusedLimitResetStatusCache":{"accountUuid":"acct-1","holdsUnusedReset":true,"checkedAt":now+1000,"validUntil":now+10000}}),
        ] {
            assert!(cached_reset_credits_from_doc(&bad, now).is_none());
        }

        // 4. Cached cedar_ember inside cachedUsageUtilization takes precedence when present
        std::fs::write(
            dir.path().join(".claude.json"),
            json!({
                "oauthAccount": {"accountUuid": "acct-1"},
                "cachedUsageUtilization": {
                    "accountUuid": "acct-1",
                    "fetchedAtMs": now - 10_000,
                    "utilization": {
                        "seven_day": {"utilization": 20},
                        "cedar_ember": {
                            "eligible": true,
                            "grants": [{"resets_left": 3, "paused": false, "type": "session", "ends_at": "2099-12-31T00:00:00Z"}]
                        }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let (probe, _) = cached(dir.path(), false, now).unwrap();
        assert_eq!(probe.reset_credits.unwrap().available_count, 3);
    }
}
