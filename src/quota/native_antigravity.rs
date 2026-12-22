//! Silent, headless Antigravity 60-minute OAuth session keep-alive (`agy --no-server usage --json`).
//!
//! Opt-in only (`RefreshOptions::auto_refresh_sessions`). Runs strictly without a terminal window,
//! browser popup, LLM prompt/inference, or persistent background daemon. Antigravity refreshes its
//! own credential file inside the canonical profile; Trogdor never touches OAuth refresh tokens or
//! mutates credential files directly, then immediately re-reads quota via its read-only HTTPS probe.
use super::*;
use std::process::Stdio;

pub(super) const ANTIGRAVITY_REFRESH_TIMEOUT: Duration = Duration::from_secs(15);
/// Refresh proactively 5 minutes before the 60-minute access token expires (~minute 55).
pub(super) const SESSION_REFRESH_LEAD_MS: i64 = 5 * 60 * 1_000;
/// Minimum cooldown between background session refresh attempts per account (15 minutes)
/// so a revoked refresh token or unchanged expiry never hammers the CLI or OAuth endpoint.
pub(super) const SESSION_REFRESH_RETRY_SECS: u64 = 900;

#[derive(Debug)]
pub(super) struct SessionRefreshError(String);
impl std::fmt::Display for SessionRefreshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Background session refresh failed: {}", self.0)
    }
}
impl std::error::Error for SessionRefreshError {}

fn ephemeral_cwd() -> Result<tempfile::TempDir> {
    #[cfg(not(test))]
    let base = profiles::default_data_dir()?.join("quota-probes");
    #[cfg(test)]
    let base = std::env::temp_dir().join("quota-probes");
    profiles::private_dir(&base)?;
    let dir = tempfile::Builder::new()
        .prefix("agy-")
        .tempdir_in(base)
        .context("Could not create isolated session refresh directory.")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Derive the canonical profile `HOME` directory from an Antigravity config root
/// (`<profile_home>/.gemini/antigravity-cli`), rejecting unexpected layouts and symlinks.
pub(super) fn profile_home_from_config(concrete: &Path) -> Result<PathBuf> {
    profiles::reject_symlink_ancestors(concrete, "Antigravity profile directory")?;
    ensure!(
        concrete.file_name().and_then(|s| s.to_str()) == Some("antigravity-cli"),
        "Unexpected Antigravity profile layout."
    );
    let gemini_dir = concrete
        .parent()
        .context("Antigravity profile parent directory unavailable.")?;
    ensure!(
        gemini_dir.file_name().and_then(|s| s.to_str()) == Some(".gemini"),
        "Unexpected Antigravity profile parent directory."
    );
    let profile_home = gemini_dir
        .parent()
        .context("Antigravity profile home unavailable.")?;
    profiles::reject_symlink_ancestors(profile_home, "Antigravity profile home")?;
    let meta = std::fs::symlink_metadata(profile_home)?;
    ensure!(
        !profiles::is_link(&meta) && meta.is_dir(),
        "Antigravity profile home must be a real directory."
    );
    Ok(profile_home.to_path_buf())
}

fn has_file_token_storage(concrete: &Path) -> bool {
    ["antigravity-oauth-token", "jetski-standalone-oauth-token"]
        .iter()
        .any(|name| {
            std::fs::symlink_metadata(concrete.join(name))
                .ok()
                .is_some_and(|m| !profiles::is_link(&m) && m.is_file())
        })
}

/// Kill the whole dedicated process group even when the async task is cancelled or times out.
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
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_group();
        let _ = self.child.start_kill();
    }
}

pub(super) async fn refresh_session_with_bin(
    bin: &Path,
    concrete: &Path,
    timeout: Duration,
) -> Result<()> {
    let concrete_owned = concrete.to_path_buf();
    let (profile_home, use_file_storage, cwd) =
        tokio::task::spawn_blocking(move || -> Result<_> {
            let home = profile_home_from_config(&concrete_owned)?;
            let file_storage = has_file_token_storage(&concrete_owned);
            let cwd = ephemeral_cwd()?;
            Ok((home, file_storage, cwd))
        })
        .await??;

    let mut cmd = native_claude::prepare_command(bin, cwd.path());
    cmd.env("HOME", &profile_home)
        .env("USERPROFILE", &profile_home)
        .env("NO_BROWSER", "1")
        .env(
            "BROWSER",
            if cfg!(windows) {
                "cmd /c exit 1"
            } else {
                "/usr/bin/false"
            },
        )
        .args(["--no-server", "usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if use_file_storage {
        // Keep background refresh completely silent on macOS (zero Keychain dialogs) when
        // the profile already stores its OAuth credentials on disk.
        cmd.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
    }

    let mut child = ChildGuard::new(cmd.spawn().context("Could not start Antigravity CLI.")?);
    let outcome = tokio::time::timeout(timeout, child.child.wait()).await;
    child.kill_group();
    let _ = child.child.kill().await;
    let _ = child.child.wait().await;

    match outcome {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => anyhow::bail!(
            "Antigravity CLI exited with status {} while refreshing session.",
            status
                .code()
                .map_or_else(|| "signal".into(), |c| c.to_string())
        ),
        Ok(Err(err)) => Err(err).context("Could not wait for Antigravity CLI."),
        Err(_) => anyhow::bail!("Antigravity background session refresh timed out."),
    }
}

pub(super) async fn refresh_session(concrete: &Path) -> Result<()> {
    let result = async {
        let bin =
            tokio::task::spawn_blocking(|| profiles::executable(Provider::Antigravity)).await??;
        refresh_session_with_bin(&bin, concrete, ANTIGRAVITY_REFRESH_TIMEOUT).await
    }
    .await;
    result.map_err(|error: anyhow::Error| SessionRefreshError(super::sanitize_error(&error)).into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_exec(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[tokio::test]
    async fn silent_refresh_invokes_no_server_usage_with_isolated_home_and_file_storage() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let profile_home = root.join("profile-a");
        let config = profile_home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("antigravity-oauth-token"),
            r#"{"token":{"access_token":"ya29.old","refresh_token":"1//rt","expiry":"2020-01-01T00:00:00Z"}}"#,
        )
        .unwrap();

        let env_log = root.join("env.log");
        let args_log = root.join("args.log");
        let fake_agy = write_exec(
            &root,
            "agy",
            &format!(
                "#!/bin/sh\n\
                 printf '%s\n' \"$*\" > '{}'\n\
                 printf 'HOME=%s\nBROWSER=%s\nNO_BROWSER=%s\nFORCE_FILE=%s\nAUTOUPDATE=%s\n' \
                   \"$HOME\" \"$BROWSER\" \"$NO_BROWSER\" \"$AGY_CLI_FORCE_FILE_TOKEN_STORAGE\" \"$DISABLE_AUTOUPDATER\" > '{}'\n\
                 printf '%s' '{{\"token\":{{\"access_token\":\"ya29.fresh\",\"refresh_token\":\"1//rt\",\"expiry\":\"2099-01-01T00:00:00Z\"}}}}' > \"$HOME/.gemini/antigravity-cli/antigravity-oauth-token\"\n\
                 exit 0\n",
                args_log.display(),
                env_log.display()
            ),
        );

        refresh_session_with_bin(&fake_agy, &config, Duration::from_secs(5))
            .await
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(&args_log).unwrap().trim(),
            "--no-server usage --json"
        );
        let env_txt = std::fs::read_to_string(&env_log).unwrap();
        assert!(env_txt.contains(&format!("HOME={}", profile_home.display())));
        assert!(env_txt.contains("BROWSER=/usr/bin/false"));
        assert!(env_txt.contains("NO_BROWSER=1"));
        assert!(env_txt.contains("FORCE_FILE=1"));
        assert!(env_txt.contains("AUTOUPDATE=1"));

        let meta =
            http::inspect_credential_metadata(Provider::Antigravity, &config, false).unwrap();
        assert!(meta.has_token);
        assert!(meta.has_refresh_token);
        assert!(meta.expires_at_ms.unwrap() > crate::now_ms());
    }

    #[tokio::test]
    async fn silent_refresh_reaps_process_group_on_timeout_and_rejects_bad_layout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bad_config = root.join("not-antigravity");
        std::fs::create_dir_all(&bad_config).unwrap();
        assert!(profile_home_from_config(&bad_config).is_err());

        let profile_home = root.join("profile-timeout");
        let config = profile_home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&config).unwrap();
        let pid_file = root.join("grandchild.pid");
        let fake_agy = write_exec(
            &root,
            "agy-hang",
            &format!(
                "#!/bin/sh\n\
                 sleep 30 &\n\
                 echo $! > '{}'\n\
                 wait\n",
                pid_file.display()
            ),
        );

        let err = refresh_session_with_bin(&fake_agy, &config, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("timed out"));

        // Verify any spawned grandchild in the process group was reaped.
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Ok(pid_str) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = pid_str.trim().parse::<i32>()
        {
            assert_ne!(
                unsafe { libc::kill(pid, 0) },
                0,
                "grandchild pid {pid} should be reaped with process group"
            );
        }
    }
}
