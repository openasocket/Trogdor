//! Crew-parity account onboarding, isolated terminal sign-in launcher,
//! and live zero-secret credential verification (profile file + OS Keychain).
use crate::{
    model::{Account, Provider},
    profiles, quota, service,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::UNIX_EPOCH,
};

const LOGIN_MANIFEST_TTL_MS: i64 = 5 * 60 * 1000;
const MAX_STORED_LOGIN_FILES: usize = 24;

/// Zero-secret authentication verification result mirroring Crew's `verify_slot_auth`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthVerification {
    pub account_id: String,
    pub provider: Provider,
    pub authenticated: bool,
    pub expired: bool,
    pub storage: String,
    pub expires_at_ms: Option<i64>,
    pub detail: String,
}

/// Result of attempting to open an isolated terminal window for interactive provider login.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LoginLaunchOutcome {
    TerminalLaunched {
        terminal: String,
        account_id: String,
        fallback_command: String,
        env_preview: String,
    },
    ClipboardOnly {
        reason: String,
        account_id: String,
        fallback_command: String,
        env_preview: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LoginManifest {
    token: String,
    account_id: String,
    provider: Provider,
    created_at_ms: i64,
    expires_at_ms: i64,
}

pub(crate) fn validate_token(token: &str) -> Result<()> {
    ensure!(
        token.len() == 36
            && token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            && uuid::Uuid::parse_str(token).is_ok(),
        "Invalid sign-in token."
    );
    Ok(())
}

fn login_dir(store: &Store) -> Result<PathBuf> {
    let dir = store.root.join("handoffs");
    profiles::private_dir(&dir)?;
    Ok(dir)
}

pub(crate) fn prune_login_files(dir: &Path, now_ms: i64) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, i64)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if !name.starts_with("login-") && !name.starts_with("launch-") {
                return None;
            }
            let m = fs::symlink_metadata(&p).ok()?;
            if profiles::is_link(&m) || !m.is_file() {
                return None;
            }
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            Some((p, modified))
        })
        .collect();
    files.sort_by_key(|a| std::cmp::Reverse(a.1));
    let cutoff = now_ms.saturating_sub(LOGIN_MANIFEST_TTL_MS * 2);
    for (idx, (path, modified)) in files.into_iter().enumerate() {
        if idx >= MAX_STORED_LOGIN_FILES || modified < cutoff {
            let _ = fs::remove_file(path);
        }
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Human-readable isolation preview mirroring Crew's Step-1/Step-2 command preview.
pub fn native_login_preview(provider: Provider, profile_root: &Path) -> String {
    let root = shell_quote(&profile_root.to_string_lossy());
    match provider {
        Provider::Claude => format!("CLAUDE_CONFIG_DIR={root} claude auth login"),
        Provider::Codex => format!("CODEX_HOME={root} codex login"),
        Provider::Antigravity => {
            format!("HOME={root} AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 agy acp --login")
        }
    }
}

/// Explicit recovery for observed Claude profiles, using the same isolated environment as
/// silent quota reads. It starts Claude itself, never another Trogdor application.
pub fn open_native_claude(
    store: &Store,
    account: &crate::crew::Account,
    crew_owner: bool,
) -> Result<LoginLaunchOutcome> {
    store.require_live()?;
    let (root, native) =
        quota::native_claude_target(account, (!crew_owner).then_some(store.root.as_path()))?;
    let bin = profiles::executable(Provider::Claude)?;
    let cwd = store.root.join("native-sign-in");
    profiles::private_dir(&cwd)?;
    let mut command = quota::native_claude::prepare_command(&bin, &cwd);
    command.args([
        "--safe-mode",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        "{\"mcpServers\":{}}",
    ]);
    if !native {
        command.env("CLAUDE_CONFIG_DIR", &root);
    }
    let std_command = command.as_std();
    // All values come from the minimal environment allowlist, never from native stdout.
    #[cfg(not(windows))]
    let parts = {
        let mut parts = vec!["env".to_string(), "-i".to_string()];
        for (key, value) in std_command.get_envs() {
            if let Some(value) = value {
                parts.push(shell_quote(&format!(
                    "{}={}",
                    key.to_string_lossy(),
                    value.to_string_lossy()
                )));
            }
        }
        parts.push(shell_quote(&bin.to_string_lossy()));
        parts.extend(
            std_command
                .get_args()
                .map(|arg| shell_quote(&arg.to_string_lossy())),
        );
        parts
    };
    #[cfg(not(windows))]
    let fallback_command = format!(
        "cd {} && {}",
        shell_quote(&cwd.to_string_lossy()),
        parts.join(" ")
    );
    #[cfg(windows)]
    let fallback_command = {
        let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let mut script = format!(
            r#"& {{ $claudeStart = New-Object System.Diagnostics.ProcessStartInfo; $claudeStart.UseShellExecute = $false; $claudeStart.FileName = {}; $claudeStart.WorkingDirectory = {}; $claudeStart.Arguments = '--safe-mode --setting-sources "" --strict-mcp-config --mcp-config {{\"mcpServers\":{{}}}}'; $claudeStart.EnvironmentVariables.Clear(); "#,
            quote(&bin.to_string_lossy()),
            quote(&cwd.to_string_lossy())
        );
        for (key, value) in std_command.get_envs() {
            if let Some(value) = value {
                script.push_str(&format!(
                    "$claudeStart.EnvironmentVariables[{}] = {}; ",
                    quote(&key.to_string_lossy()),
                    quote(&value.to_string_lossy())
                ));
            }
        }
        script.push_str("$claudeChild = [System.Diagnostics.Process]::Start($claudeStart); $claudeChild.WaitForExit() }");
        script
    };
    let env_preview = if native {
        "Native Claude profile".into()
    } else {
        format!("CLAUDE_CONFIG_DIR={}", root.display())
    };
    #[cfg(target_os = "macos")]
    {
        let dir = login_dir(store)?;
        prune_login_files(&dir, crate::now_ms());
        let script = dir.join(format!("login-{}.command", uuid::Uuid::new_v4()));
        let contents = format!(
            "#!/bin/sh\nrm -f -- {}\ncd {} || exit 1\nexec {}\n",
            shell_quote(&script.to_string_lossy()),
            shell_quote(&cwd.to_string_lossy()),
            parts.join(" ")
        );
        profiles::write_private_new_exec(&script, contents.as_bytes())?;
        let mut open_cmd = Command::new("/usr/bin/open");
        profiles::scrub_environment(&mut open_cmd);
        if open_cmd
            .args(["-a", "Terminal"])
            .arg(&script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(LoginLaunchOutcome::TerminalLaunched {
                terminal: "Claude".into(),
                account_id: account.label.clone(),
                fallback_command,
                env_preview,
            });
        }
        let _ = fs::remove_file(script);
    }
    Ok(LoginLaunchOutcome::ClipboardOnly {
        reason: "Open the copied command in a terminal to continue with this Claude account."
            .into(),
        account_id: account.label.clone(),
        fallback_command,
        env_preview,
    })
}

fn format_remaining_expiry(expires_at_ms: i64, now_ms: i64) -> String {
    let delta_s = expires_at_ms.saturating_sub(now_ms) / 1_000;
    if delta_s < 3_600 {
        format!("expires in {}m", (delta_s / 60).max(1))
    } else if delta_s < 86_400 {
        format!("expires in {}h", delta_s / 3_600)
    } else {
        format!("expires in {}d", delta_s / 86_400)
    }
}

/// Inspect a concrete profile directory (file + OS Keychain) without exposing any token bytes.
pub fn inspect_profile_auth(
    account_id: &str,
    provider: Provider,
    profile_root: &Path,
    native: bool,
    now_ms: i64,
) -> AuthVerification {
    let config = profiles::config_dir(profile_root, provider);
    match quota::inspect_credential_metadata(provider, &config, native) {
        Some(meta) if meta.has_token => {
            let expired = meta.expires_at_ms.is_some_and(|exp| exp <= now_ms);
            let refreshable = expired && meta.has_refresh_token;
            let authenticated = !expired || refreshable;
            let detail = if refreshable {
                format!(
                    "Signed in ({} · session refresh pending on next CLI run)",
                    meta.storage
                )
            } else if expired {
                format!(
                    "Token expired ({}) — launch sign-in to refresh.",
                    meta.storage
                )
            } else if let Some(exp) = meta.expires_at_ms {
                format!(
                    "Signed in ({}) · {}",
                    meta.storage,
                    format_remaining_expiry(exp, now_ms)
                )
            } else {
                format!("Signed in ({})", meta.storage)
            };
            AuthVerification {
                account_id: account_id.to_string(),
                provider,
                authenticated,
                expired,
                storage: meta.storage.to_string(),
                expires_at_ms: meta.expires_at_ms,
                detail,
            }
        }
        _ => AuthVerification {
            account_id: account_id.to_string(),
            provider,
            authenticated: false,
            expired: false,
            storage: "None".into(),
            expires_at_ms: None,
            detail: "Sign-in needed — launch isolated terminal sign-in.".into(),
        },
    }
}

/// Verify credentials for one private Trogdor account and sync its persisted authenticated flag.
pub fn verify_account(store: &Store, account_id: &str) -> Result<AuthVerification> {
    store.require_live()?;
    let account = store.account(account_id)?;
    let root = profiles::profile_dir(&store.root, &account)?;
    let result = inspect_profile_auth(&account.id, account.provider, &root, false, crate::now_ms());
    if result.authenticated != account.authenticated {
        store.set_authenticated(&account.id, result.authenticated)?;
    }
    Ok(result)
}

/// Bulk-verify credentials across all private Trogdor accounts (mirrors Crew's `verify_all_slots_auth`).
pub fn verify_all_accounts(store: &Store) -> Result<Vec<AuthVerification>> {
    store.require_live()?;
    let accounts = store.accounts()?;
    let mut results = Vec::with_capacity(accounts.len());
    for account in accounts {
        let root = profiles::profile_dir(&store.root, &account)?;
        let res =
            inspect_profile_auth(&account.id, account.provider, &root, false, crate::now_ms());
        if res.authenticated != account.authenticated {
            store.set_authenticated(&account.id, res.authenticated)?;
        }
        results.push(res);
    }
    Ok(results)
}

/// Create a single-use `0600` login manifest and open an interactive terminal running
/// `trogdor --standalone --data-dir <root> login-exec <uuid>` (zero shell interpolation
/// of account IDs across macOS, Linux, and Windows).
pub fn launch_login_terminal(store: &Store, account_id: &str) -> Result<LoginLaunchOutcome> {
    store.require_live()?;
    let account = store.account(account_id)?;
    // Verify the provider CLI exists before opening a terminal window.
    profiles::executable(account.provider)?;
    let profile_root = profiles::profile_dir(&store.root, &account)?;
    if account.provider == Provider::Antigravity {
        profiles::ensure_isolated_keychain(&profile_root, None)?;
    }
    let binary = service::cli_binary()?;
    let fallback_command = profiles::cli_command(&binary, &store.root, &["login", &account.id]);
    let env_preview = native_login_preview(account.provider, &profile_root);

    let now = crate::now_ms();
    let dir = login_dir(store)?;
    prune_login_files(&dir, now);

    let token = uuid::Uuid::new_v4().to_string();
    let manifest = LoginManifest {
        token: token.clone(),
        account_id: account.id.clone(),
        provider: account.provider,
        created_at_ms: now,
        expires_at_ms: now.saturating_add(LOGIN_MANIFEST_TTL_MS),
    };
    let manifest_path = dir.join(format!("login-{token}.json"));
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    profiles::write_private_new(&manifest_path, &manifest_bytes)?;

    let args = [
        "--standalone",
        "--data-dir",
        &store.root.to_string_lossy(),
        "login-exec",
        &token,
    ]
    .map(std::ffi::OsString::from);
    match open_terminal_command(store, &binary, &args) {
        Ok(terminal) => Ok(LoginLaunchOutcome::TerminalLaunched {
            terminal,
            account_id: account.id,
            fallback_command,
            env_preview,
        }),
        Err(error) => {
            let _ = fs::remove_file(&manifest_path);
            Ok(LoginLaunchOutcome::ClipboardOnly {
                reason: format!("{error} Sign-in command copied to clipboard."),
                account_id: account.id,
                fallback_command,
                env_preview,
            })
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn render_macos_terminal_script(
    script_path: &Path,
    binary: &Path,
    args: &[std::ffi::OsString],
) -> String {
    let words = std::iter::once(binary.as_os_str())
        .chain(args.iter().map(|a| a.as_os_str()))
        .map(|s| shell_quote(&s.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let unset_vars = profiles::SHELL_UNSET_PROXY_AND_CA_VARS.join(" ");
    format!(
        "#!/bin/sh\nrm -f -- {}\nunset {unset_vars}\nexec {words}\n",
        shell_quote(&script_path.to_string_lossy())
    )
}

/// Open a terminal with argument-vector execution (or a privately quoted macOS script).
/// Callers provide a single-use trampoline; no credentials or provider prompts enter the shell.
pub(crate) fn open_terminal_command(
    store: &Store,
    binary: &Path,
    args: &[std::ffi::OsString],
) -> Result<String> {
    store.require_live()?;
    #[cfg(target_os = "macos")]
    {
        let dir = login_dir(store)?;
        prune_login_files(&dir, crate::now_ms());
        let script_path = dir.join(format!("login-{}.command", uuid::Uuid::new_v4()));
        let script = render_macos_terminal_script(&script_path, binary, args);
        profiles::write_private_new_exec(&script_path, script.as_bytes())?;
        let mut open_cmd = Command::new("/usr/bin/open");
        profiles::scrub_environment(&mut open_cmd);
        if open_cmd
            .args(["-a", "Terminal"])
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok("Terminal.app".into());
        }
        let _ = fs::remove_file(script_path);
        anyhow::bail!("Could not open Terminal.app.");
    }
    #[cfg(target_os = "linux")]
    {
        for (term, sep) in [
            ("gnome-terminal", "--"),
            ("konsole", "-e"),
            ("xfce4-terminal", "-x"),
            ("kitty", "--"),
            ("alacritty", "-e"),
            ("x-terminal-emulator", "-e"),
        ] {
            if let Ok(term_bin) = profiles::executable_named(term) {
                let mut cmd = Command::new(term_bin);
                profiles::scrub_environment(&mut cmd);
                if let Ok(mut child) = cmd
                    .arg(sep)
                    .arg(binary)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    return Ok(term.into());
                }
            }
        }
        anyhow::bail!("No supported terminal emulator was found.");
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let wt_safe = !binary.to_string_lossy().contains(';')
            && args.iter().all(|a| !a.to_string_lossy().contains(';'));
        if wt_safe && let Ok(wt) = profiles::executable_named("wt") {
            let mut cmd = Command::new(wt);
            profiles::scrub_environment(&mut cmd);
            if let Ok(mut child) = cmd
                .args(["new-tab", "--"])
                .arg(binary)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok("Windows Terminal".into());
            }
        }
        let mut cmd = Command::new(binary);
        profiles::scrub_environment(&mut cmd);
        let mut child = cmd
            .args(args)
            .creation_flags(0x0000_0010)
            .spawn()
            .context("Could not open a console window.")?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok("Console".into())
    }
}

/// Shared interactive login execution called by both `trogdor login` and `trogdor login-exec`.
pub async fn run_interactive_login(store: &Store, account: &Account) -> Result<u8> {
    store.require_live()?;
    let profile_root = profiles::profile_dir(&store.root, account)?;
    let exe = profiles::executable(account.provider)?;
    let mut command = Command::new(&exe);
    profiles::configure(&mut command, &store.root, account)?;
    match account.provider {
        Provider::Codex => {
            command.arg("login");
        }
        Provider::Claude => {
            command.args(["auth", "login"]);
        }
        Provider::Antigravity => {
            command.args(["acp", "--login"]);
        }
    }
    eprintln!(
        "\nTROGDOR ACCOUNT SIGN-IN · {} · {}\n  Isolated profile: {}\n  Native CLI:       {}\n  Your existing default CLI profile is untouched.\n",
        account.provider,
        account.id,
        profile_root.display(),
        exe.display(),
    );
    let status = tokio::process::Command::from(command).status().await?;
    if status.success() {
        let verify = inspect_profile_auth(
            &account.id,
            account.provider,
            &profile_root,
            false,
            crate::now_ms(),
        );
        if verify.authenticated {
            store.mark_authenticated(&account.id)?;
            let _ = service::refresh(store).await;
        }
        if account.provider == Provider::Antigravity && verify.authenticated {
            eprintln!(
                "\n[trogdor] {} — You can close this terminal and return to Trogdor.\n  Note: If Trogdor reports HTTP 403 for Antigravity quota, click Launch CLI once in Trogdor to complete first-run setup.\n",
                verify.detail
            );
        } else {
            eprintln!(
                "\n[trogdor] {} — You can close this terminal and return to Trogdor.\n",
                verify.detail
            );
        }
    }
    Ok(status.code().unwrap_or(1).clamp(0, 255) as u8)
}

/// Atomic single-use claim & execution of a `LoginManifest` inside the launched terminal.
pub async fn exec_login_manifest(store: &Store, token: &str) -> Result<u8> {
    store.require_live()?;
    validate_token(token)?;
    let dir = login_dir(store)?;
    let manifest_path = dir.join(format!("login-{token}.json"));

    let claim_nonce = format!(
        "{}-{:08x}",
        std::process::id(),
        uuid::Uuid::new_v4().as_u128() as u32
    );
    let claim_path = dir.join(format!("login-{token}.{claim_nonce}.claimed"));
    fs::rename(&manifest_path, &claim_path)
        .context("Sign-in link was already used or expired. Launch sign-in again from Trogdor.")?;
    let raw = profiles::read_bounded(&claim_path, 16 * 1024);
    let _ = fs::remove_file(&claim_path);
    let raw = raw.context("Sign-in manifest could not be read.")?;

    let manifest: LoginManifest =
        serde_json::from_slice(&raw).context("Invalid sign-in manifest.")?;
    ensure!(manifest.token == token, "Sign-in token mismatch.");

    let now = crate::now_ms();
    ensure!(
        manifest.created_at_ms > 0
            && manifest.created_at_ms <= now.saturating_add(5_000)
            && manifest.expires_at_ms
                <= manifest.created_at_ms.saturating_add(LOGIN_MANIFEST_TTL_MS)
            && manifest.expires_at_ms >= now,
        "Sign-in link expired. Launch sign-in again from Trogdor."
    );

    let account = store.account(&manifest.account_id)?;
    ensure!(
        account.provider == manifest.provider,
        "Account provider mismatch."
    );
    run_interactive_login(store, &account).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn inspect_profile_auth_detects_valid_and_expired_credentials_without_leaking_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_800_000_000_000i64;

        // 1. Missing credential -> unauthenticated
        let empty = inspect_profile_auth("work", Provider::Claude, dir.path(), false, now);
        assert!(!empty.authenticated);
        assert!(!empty.expired);
        assert_eq!(empty.storage, "None");

        // 2. Valid future Claude credential file -> authenticated
        let future_ms = now + 7_200_000;
        fs::write(
            dir.path().join(".credentials.json"),
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"sk-ant-secret-token-123","expiresAt":{future_ms}}}}}"#
            ),
        )
        .unwrap();
        let valid = inspect_profile_auth("work", Provider::Claude, dir.path(), false, now);
        assert!(valid.authenticated);
        assert!(!valid.expired);
        assert_eq!(valid.storage, "Profile file");
        assert_eq!(valid.expires_at_ms, Some(future_ms));
        assert!(!valid.detail.contains("sk-ant-secret"));

        // 3. Expired Claude credential file -> expired, NOT authenticated
        let past_ms = now - 60_000;
        fs::write(
            dir.path().join(".credentials.json"),
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"sk-ant-expired-token","expiresAt":{past_ms}}}}}"#
            ),
        )
        .unwrap();
        let expired = inspect_profile_auth("work", Provider::Claude, dir.path(), false, now);
        assert!(!expired.authenticated);
        assert!(expired.expired);
        assert!(!expired.detail.contains("sk-ant-expired"));

        // 4. Codex JWT exp claim decoding
        let codex_dir = tempfile::tempdir().unwrap();
        let exp_sec = (now + 10_800_000) / 1_000;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(format!(r#"{{"exp":{exp_sec}}}"#));
        let fake_jwt = format!("eyJhbGciOiJub25lIn0.{payload}.sig");
        fs::write(
            codex_dir.path().join("auth.json"),
            format!(r#"{{"tokens":{{"access_token":"{fake_jwt}","account_id":"acct_1"}}}}"#),
        )
        .unwrap();
        let codex_auth =
            inspect_profile_auth("personal", Provider::Codex, codex_dir.path(), false, now);
        assert!(codex_auth.authenticated);
        assert!(!codex_auth.expired);
        assert_eq!(codex_auth.expires_at_ms, Some(exp_sec * 1_000));
        assert!(!codex_auth.detail.contains(&fake_jwt));
    }

    #[test]
    fn verify_account_marks_authenticated_when_credentials_land() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let acct = store.add(Provider::Codex, "alpha", None).unwrap();
        assert!(!acct.authenticated);

        let before = verify_account(&store, "alpha").unwrap();
        assert!(!before.authenticated);

        let profile_root = profiles::profile_dir(&store.root, &acct).unwrap();
        fs::write(
            profile_root.join("auth.json"),
            r#"{"tokens":{"access_token":"valid-token-abc","account_id":"acct_alpha"}}"#,
        )
        .unwrap();

        let after = verify_account(&store, "alpha").unwrap();
        assert!(after.authenticated);
        assert!(!after.expired);
        assert!(store.account("alpha").unwrap().authenticated);
    }

    #[tokio::test]
    async fn login_manifest_rejects_bad_token_expired_and_replay() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.add(Provider::Claude, "beta", None).unwrap();

        // Reject traversal / non-UUID tokens
        assert!(exec_login_manifest(&store, "../etc/passwd").await.is_err());

        // Reject expired manifest and remove it atomically on claim
        let token = uuid::Uuid::new_v4().to_string();
        let expired = LoginManifest {
            token: token.clone(),
            account_id: "beta".into(),
            provider: Provider::Claude,
            created_at_ms: 1_000,
            expires_at_ms: 2_000,
        };
        let path = login_dir(&store)
            .unwrap()
            .join(format!("login-{token}.json"));
        profiles::write_private_new(&path, &serde_json::to_vec(&expired).unwrap()).unwrap();
        assert!(exec_login_manifest(&store, &token).await.is_err());
        assert!(
            !path.exists(),
            "claimed manifest must be removed even when expired"
        );
        // Second replay fails immediately
        assert!(exec_login_manifest(&store, &token).await.is_err());
    }

    #[test]
    fn native_login_preview_shows_isolated_env_for_every_provider() {
        let root = Path::new("/tmp/trogdor/profiles/work");
        assert!(native_login_preview(Provider::Claude, root).contains("CLAUDE_CONFIG_DIR="));
        assert!(native_login_preview(Provider::Codex, root).contains("CODEX_HOME="));
        assert!(
            native_login_preview(Provider::Antigravity, root)
                .contains("AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1")
        );
    }

    #[test]
    fn antigravity_oauth_token_handles_valid_refreshable_and_unrefreshable_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let acct = store
            .add(Provider::Antigravity, "tokenburner000", None)
            .unwrap();
        let profile_root = profiles::profile_dir(&store.root, &acct).unwrap();
        let agy_config = profiles::config_dir(&profile_root, Provider::Antigravity);
        fs::create_dir_all(&agy_config).unwrap();

        let now = 1_800_000_000_000i64;
        let future_iso = chrono::DateTime::from_timestamp_millis(now + 3_420_000)
            .unwrap()
            .to_rfc3339();
        let past_iso = chrono::DateTime::from_timestamp_millis(now - 300_000)
            .unwrap()
            .to_rfc3339();

        // 1. Valid unexpired access_token -> authenticated=true, expired=false
        fs::write(
            agy_config.join("antigravity-oauth-token"),
            format!(
                r#"{{"token":{{"access_token":"ya29.valid-secret","refresh_token":"1//ref-secret","expiry":"{future_iso}"}}}}"#
            ),
        )
        .unwrap();
        let valid = inspect_profile_auth(
            "tokenburner000",
            Provider::Antigravity,
            &profile_root,
            false,
            now,
        );
        assert!(valid.authenticated);
        assert!(!valid.expired);
        assert_eq!(valid.storage, "Profile file");
        assert!(valid.detail.contains("Signed in (Profile file)"));
        assert!(valid.detail.contains("expires in"));
        assert!(!valid.detail.contains("ya29.valid-secret"));
        assert!(!valid.detail.contains("1//ref-secret"));

        // 2. Expired 60m access_token WITH refresh_token -> authenticated=true (session refresh pending)
        fs::write(
            agy_config.join("antigravity-oauth-token"),
            format!(
                r#"{{"token":{{"access_token":"ya29.expired-secret","refresh_token":"1//ref-secret","expiry":"{past_iso}"}}}}"#
            ),
        )
        .unwrap();
        let refreshable = inspect_profile_auth(
            "tokenburner000",
            Provider::Antigravity,
            &profile_root,
            false,
            now,
        );
        assert!(refreshable.authenticated);
        assert!(refreshable.expired);
        assert_eq!(
            refreshable.detail,
            "Signed in (Profile file · session refresh pending on next CLI run)"
        );
        assert!(!refreshable.detail.contains("ya29.expired-secret"));
        assert!(!refreshable.detail.contains("1//ref-secret"));

        // verify_account marks SQLite authenticated=true for refreshable Antigravity profile
        let verified = verify_account(&store, "tokenburner000").unwrap();
        assert!(verified.authenticated);
        assert!(store.account("tokenburner000").unwrap().authenticated);

        // 3. Expired access_token WITHOUT refresh_token -> fail closed (authenticated=false, expired=true)
        fs::write(
            agy_config.join("antigravity-oauth-token"),
            format!(
                r#"{{"token":{{"access_token":"ya29.expired-secret","expiry":"{past_iso}"}}}}"#
            ),
        )
        .unwrap();
        let expired_no_refresh = inspect_profile_auth(
            "tokenburner000",
            Provider::Antigravity,
            &profile_root,
            false,
            now,
        );
        assert!(!expired_no_refresh.authenticated);
        assert!(expired_no_refresh.expired);
        assert!(expired_no_refresh.detail.contains("Token expired"));

        // verify_account compares against real wall-clock `crate::now_ms()`: write a wall-clock-expired
        // token (without refresh_token) and verify SQLite `authenticated` clears from true back to false!
        let wall_now = crate::now_ms();
        let wall_past_iso = chrono::DateTime::from_timestamp_millis(wall_now - 300_000)
            .unwrap()
            .to_rfc3339();
        let wall_future_iso = chrono::DateTime::from_timestamp_millis(wall_now + 3_420_000)
            .unwrap()
            .to_rfc3339();
        fs::write(
            agy_config.join("antigravity-oauth-token"),
            format!(
                r#"{{"token":{{"access_token":"ya29.expired-secret","expiry":"{wall_past_iso}"}}}}"#
            ),
        )
        .unwrap();
        let cleared = verify_account(&store, "tokenburner000").unwrap();
        assert!(!cleared.authenticated);
        assert!(
            !store.account("tokenburner000").unwrap().authenticated,
            "verify_account must persist authenticated=false when credentials expire"
        );

        // Re-authenticate, delete credential file, and verify verify_all_accounts also clears authenticated=false!
        fs::write(
            agy_config.join("antigravity-oauth-token"),
            format!(
                r#"{{"token":{{"access_token":"ya29.valid-secret","refresh_token":"1//ref-secret","expiry":"{wall_future_iso}"}}}}"#
            ),
        )
        .unwrap();
        assert!(
            verify_account(&store, "tokenburner000")
                .unwrap()
                .authenticated
        );
        assert!(store.account("tokenburner000").unwrap().authenticated);

        fs::remove_file(agy_config.join("antigravity-oauth-token")).unwrap();
        let bulk = verify_all_accounts(&store).unwrap();
        assert_eq!(bulk.len(), 1);
        assert!(!bulk[0].authenticated);
        assert!(
            !store.account("tokenburner000").unwrap().authenticated,
            "verify_all_accounts must clear stale authenticated=true when credentials are deleted"
        );
        #[cfg(target_os = "macos")]
        profiles::delete_isolated_keychain_passphrase(&profile_root);
    }

    #[test]
    fn macos_terminal_launch_script_unsets_all_proxy_and_ca_vars_before_exec() {
        let script = render_macos_terminal_script(
            Path::new("/tmp/handoffs/login-123.command"),
            Path::new("/usr/local/bin/trogdor"),
            &[
                std::ffi::OsString::from("--standalone"),
                std::ffi::OsString::from("--data-dir"),
                std::ffi::OsString::from("/tmp/trogdor's data"),
                std::ffi::OsString::from("login-exec"),
                std::ffi::OsString::from("00000000-0000-0000-0000-000000000000"),
            ],
        );
        let lines: Vec<&str> = script.lines().collect();
        assert_eq!(lines[0], "#!/bin/sh");
        assert!(lines[1].starts_with("rm -f -- "));
        assert!(lines[2].starts_with("unset "));
        for var in profiles::SHELL_UNSET_PROXY_AND_CA_VARS {
            assert!(
                lines[2].split_whitespace().any(|tok| tok == *var),
                "terminal script unset line missing {var}: {}",
                lines[2]
            );
        }
        assert!(lines[3].starts_with("exec '/usr/local/bin/trogdor'"));
        assert!(lines[3].contains("'/tmp/trogdor'\\''s data'"));
    }
}
