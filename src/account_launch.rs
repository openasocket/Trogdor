//! Explicit account launches. Selection is captured once; global defaults are never written.
use crate::{
    onboarding, profiles, service,
    shim::{self, ShimTool, ToolDefault},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const LAUNCH_TTL_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchKind {
    Cli,
    Desktop,
}

#[derive(Debug, Clone)]
pub enum LaunchOutcome {
    Opened { label: String, kind: LaunchKind },
    CopyCommand { command: String, reason: String },
}

#[derive(Debug, Serialize, Deserialize)]
struct LaunchManifest {
    token: String,
    tool: ShimTool,
    target: ToolDefault,
    created_at_ms: i64,
    expires_at_ms: i64,
}

/// CLI profile and desktop browser sign-in are distinct. Desktop adapters are
/// limited to macOS apps with a separate user-data directory launch path.
pub fn desktop_unavailable_reason(tool: ShimTool) -> Option<&'static str> {
    if !cfg!(target_os = "macos") {
        Some("Isolated desktop launching is currently supported on macOS. Use Launch CLI here.")
    } else if matches!(
        tool,
        ShimTool::Claude | ShimTool::Codex | ShimTool::Antigravity
    ) {
        None
    } else {
        Some("This provider has no supported isolated desktop app. Use Launch CLI.")
    }
}

fn canonical_target(
    store: &Store,
    home: &Path,
    tool: ShimTool,
    target: &ToolDefault,
) -> Result<ToolDefault> {
    store.require_live()?;
    let (env_home, config_root) =
        shim::ensure_and_validate_launch_target(&store.root, home, tool, target)?;
    Ok(ToolDefault {
        env_home,
        config_root,
        ..target.clone()
    })
}

fn prepare_cli_manifest(
    store: &Store,
    home: &Path,
    tool: ShimTool,
    target: &ToolDefault,
    now: i64,
) -> Result<String> {
    let target = canonical_target(store, home, tool, target)?;
    let dir = store.root.join("handoffs");
    profiles::private_dir(&dir)?;
    onboarding::prune_login_files(&dir, now);
    let token = uuid::Uuid::new_v4().to_string();
    let manifest = LaunchManifest {
        token: token.clone(),
        tool,
        target,
        created_at_ms: now,
        expires_at_ms: now.saturating_add(LAUNCH_TTL_MS),
    };
    profiles::write_private_new(
        &dir.join(format!("launch-{token}.json")),
        &serde_json::to_vec(&manifest)?,
    )?;
    Ok(token)
}

fn claim_cli_manifest(store: &Store, home: &Path, token: &str, now: i64) -> Result<LaunchManifest> {
    store.require_live()?;
    onboarding::validate_token(token)?;
    let dir = store.root.join("handoffs");
    profiles::reject_symlink_ancestors(&dir, "Launch storage")?;
    let path = dir.join(format!("launch-{token}.json"));
    let claim = dir.join(format!("launch-{token}-{}.claimed", uuid::Uuid::new_v4()));
    fs::rename(path, &claim)
        .context("Launch command was already used or expired. Click Launch CLI again.")?;
    let raw = profiles::read_bounded(&claim, 16 * 1024);
    let _ = fs::remove_file(claim);
    let manifest: LaunchManifest =
        serde_json::from_slice(&raw?).context("Invalid account launch.")?;
    ensure!(manifest.token == token, "Launch token mismatch.");
    ensure!(
        manifest.created_at_ms > 0
            && manifest.created_at_ms <= now.saturating_add(5_000)
            && manifest.expires_at_ms >= now
            && manifest.expires_at_ms <= manifest.created_at_ms.saturating_add(LAUNCH_TTL_MS),
        "Launch command expired. Click Launch CLI again."
    );
    let target = canonical_target(store, home, manifest.tool, &manifest.target)?;
    // A moved profile must fail instead of silently selecting a different account.
    ensure!(
        target.env_home == manifest.target.env_home
            && target.config_root == manifest.target.config_root,
        "Account profile moved. Refresh Accounts and launch again."
    );
    Ok(manifest)
}

fn cli_command(
    store: &Store,
    home: &Path,
    tool: ShimTool,
    target: &ToolDefault,
    executable: &Path,
) -> Result<Command> {
    let target = canonical_target(store, home, tool, target)?;
    let home = home.canonicalize()?;
    let mut cmd = Command::new(executable);
    profiles::scrub_environment(&mut cmd);
    cmd.env("HOME", &home).env("USERPROFILE", &home);
    shim::configure_profile_environment(&mut cmd, tool, &target.env_home, &home, &|key| {
        std::env::var_os(key)
    })?;
    cmd.env("TROGDOR_SHIM_PINNED_TOOL", tool.provider_key())
        .env("TROGDOR_SHIM_ACCOUNT", &target.account_key)
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .current_dir(&home);
    Ok(cmd)
}

fn resolve_cli(home: &Path, tool: ShimTool) -> Result<PathBuf> {
    shim::resolve_real_binary(tool, home, std::env::var_os("PATH").as_deref()).with_context(|| {
        format!(
            "{} CLI is not installed. Install it, then click Launch CLI again.",
            tool.display_name()
        )
    })
}

pub fn launch(
    store: &Store,
    tool: ShimTool,
    target: &ToolDefault,
    kind: LaunchKind,
) -> Result<LaunchOutcome> {
    let home = shim::os_home_dir().context("Could not locate your home directory.")?;
    let target = canonical_target(store, &home, tool, target)?;
    match kind {
        LaunchKind::Cli => {
            resolve_cli(&home, tool)?;
            let binary = service::cli_binary()?;
            let token = prepare_cli_manifest(store, &home, tool, &target, crate::now_ms())?;
            let args = [
                "--standalone",
                "--data-dir",
                &store.root.to_string_lossy(),
                "account-exec",
                &token,
            ]
            .map(OsString::from);
            if let Err(error) = onboarding::open_terminal_command(store, &binary, &args) {
                return Ok(LaunchOutcome::CopyCommand {
                    command: profiles::cli_command(&binary, &store.root, &["account-exec", &token]),
                    reason: format!(
                        "{error} A one-use launch command was copied; run it within five minutes."
                    ),
                });
            }
        }
        LaunchKind::Desktop => {
            if let Some(reason) = desktop_unavailable_reason(tool) {
                anyhow::bail!(reason);
            }
            let executable = desktop_executable(&home, tool)?;
            let cmd = desktop_command(store, &home, tool, &target, &executable)?;
            start_desktop(cmd)?;
        }
    }
    Ok(LaunchOutcome::Opened {
        label: target.label,
        kind,
    })
}

fn start_desktop(mut cmd: Command) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start the isolated desktop app.")?;
    // This runs on the launch worker, not the UI thread. Surface immediate startup
    // failures rather than reporting success for an app that never opened.
    std::thread::sleep(std::time::Duration::from_millis(200));
    match child.try_wait() {
        Ok(Some(status)) => ensure!(
            status.success(),
            "Desktop app could not open ({status}). Try Launch CLI, or check the installed desktop app."
        ),
        _ => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
    Ok(())
}

/// Executed by the terminal trampoline, before opening any monitor or routing service.
pub fn exec_cli(store: &Store, token: &str) -> Result<()> {
    let home = shim::os_home_dir().context("Could not locate your home directory.")?;
    let manifest = claim_cli_manifest(store, &home, token, crate::now_ms())?;
    let executable = resolve_cli(&home, manifest.tool)?;
    let mut cmd = cli_command(store, &home, manifest.tool, &manifest.target, &executable)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = cmd.exec();
        anyhow::bail!("Could not start {}: {error}", manifest.tool.display_name());
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status()?;
        ensure!(status.success(), "Provider CLI exited with {status}.");
        Ok(())
    }
}

fn desktop_executable(home: &Path, tool: ShimTool) -> Result<PathBuf> {
    let name = tool.display_name();
    for apps in [home.join("Applications"), PathBuf::from("/Applications")] {
        let executable = apps.join(format!("{name}.app/Contents/MacOS/{name}"));
        if executable.is_file() {
            return Ok(executable);
        }
    }
    anyhow::bail!(
        "{name} desktop is not installed in Applications. Install it first, or use Launch CLI."
    );
}

fn desktop_command(
    store: &Store,
    home: &Path,
    tool: ShimTool,
    target: &ToolDefault,
    executable: &Path,
) -> Result<Command> {
    let target = canonical_target(store, home, tool, target)?;
    // Bind storage to the concrete profile, not a mutable label or selected default.
    let key = serde_json::to_vec(&(tool, &target.config_root))?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &key);
    let name: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let root = store.root.join("desktop-profiles").join(name);
    let desktop_home = root.join("home");
    let user_data = root.join("user-data");
    for dir in [
        &desktop_home,
        &user_data,
        &root.join("config"),
        &root.join("cache"),
    ] {
        profiles::private_dir(dir)?;
    }
    profiles::ensure_isolated_keychain(&desktop_home, Some(home))?;
    let mut cmd = cli_command(store, home, tool, &target, executable)?;
    // Launch the app executable directly. OS application openers can reuse a running
    // default instance and discard the selected environment.
    let mut user_data_arg = OsString::from("--user-data-dir=");
    user_data_arg.push(&user_data);
    cmd.arg(user_data_arg)
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env_remove("ELECTRON_NO_ASAR")
        .env_remove("CLAUDE_AI_URL")
        .env("HOME", &desktop_home)
        .env("USERPROFILE", &desktop_home)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("APPDATA", root.join("config"))
        .env("LOCALAPPDATA", root.join("cache"));
    // A desktop browser login is independent of CLI OAuth. Never let desktop sign-in
    // overwrite the selected CLI credentials (including the native ~/.claude profile).
    if tool == ShimTool::Claude {
        let config = desktop_home.join(".claude");
        profiles::private_dir(&config)?;
        cmd.env("CLAUDE_CONFIG_DIR", config)
            .env_remove("CLAUDE_USER_DATA_DIR");
    } else if tool == ShimTool::Codex {
        let config = desktop_home.join(".codex");
        profiles::private_dir(&config)?;
        cmd.env("CODEX_HOME", config);
    } else if tool == ShimTool::Antigravity {
        shim::configure_profile_environment(
            &mut cmd,
            tool,
            &desktop_home,
            &home.canonicalize()?,
            &|key| std::env::var_os(key),
        )?;
    }
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn desktop_startup_failure_is_reported() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exit 9"]);
        assert!(
            start_desktop(cmd)
                .unwrap_err()
                .to_string()
                .contains("could not open")
        );
    }

    fn fixture(tool: ShimTool) -> (tempfile::TempDir, Store, PathBuf, ToolDefault) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        let env_home = store.root.join("profiles/one");
        let config_root = match tool {
            ShimTool::Claude | ShimTool::Codex => env_home.clone(),
            _ => env_home.join(tool.native_rel()),
        };
        fs::create_dir_all(&config_root).unwrap();
        let target = ToolDefault {
            account_key: format!("private:{}:one", tool.provider_key()),
            label: "Work account".into(),
            env_home,
            config_root,
            set_at_ms: 1,
        };
        (dir, store, home, target)
    }

    #[test]
    fn manifest_pins_selected_profile_and_is_single_use_and_expiring() {
        let (_dir, store, home, target) = fixture(ShimTool::Codex);
        let token = prepare_cli_manifest(&store, &home, ShimTool::Codex, &target, 1000).unwrap();
        let manifest = claim_cli_manifest(&store, &home, &token, 1001).unwrap();
        assert_eq!(
            manifest.target.config_root,
            target.config_root.canonicalize().unwrap()
        );
        assert!(claim_cli_manifest(&store, &home, &token, 1001).is_err());
        let expired = prepare_cli_manifest(&store, &home, ShimTool::Codex, &target, 1000).unwrap();
        assert!(claim_cli_manifest(&store, &home, &expired, 1001 + LAUNCH_TTL_MS).is_err());
        assert!(claim_cli_manifest(&store, &home, "../escape", 1001).is_err());
        assert!(!shim::defaults_path(&store.root).exists());
    }

    #[test]
    fn desktop_profiles_are_stable_per_account_and_separate_from_cli_and_native_storage() {
        for tool in [ShimTool::Claude, ShimTool::Codex, ShimTool::Antigravity] {
            let (_dir, store, home, first) = fixture(tool);
            let mut second = first.clone();
            second.env_home = store.root.join("profiles/two");
            second.config_root = if tool == ShimTool::Antigravity {
                second.env_home.join(tool.native_rel())
            } else {
                second.env_home.clone()
            };
            fs::create_dir_all(&second.config_root).unwrap();
            let executable = home.join("Fake Desktop");
            let cmd = desktop_command(&store, &home, tool, &first, &executable).unwrap();
            let repeated = desktop_command(&store, &home, tool, &first, &executable).unwrap();
            let other = desktop_command(&store, &home, tool, &second, &executable).unwrap();
            let env = |cmd: &Command, key: &str| {
                cmd.get_envs()
                    .find(|(k, _)| *k == key)
                    .unwrap()
                    .1
                    .unwrap()
                    .to_os_string()
            };
            assert_eq!(
                cmd.get_args().collect::<Vec<_>>(),
                repeated.get_args().collect::<Vec<_>>()
            );
            assert_ne!(
                cmd.get_args().collect::<Vec<_>>(),
                other.get_args().collect::<Vec<_>>()
            );
            assert_ne!(env(&cmd, "HOME"), home.as_os_str());
            assert_ne!(env(&cmd, "HOME"), env(&other, "HOME"));
            #[cfg(target_os = "macos")]
            {
                let desktop_home = PathBuf::from(env(&cmd, "HOME"));
                let kc_path = desktop_home.join("Library/Keychains/login.keychain-db");
                let kc_meta = fs::symlink_metadata(&kc_path)
                    .expect("isolated desktop launch must bootstrap macOS keychain");
                assert!(!profiles::is_link(&kc_meta) && kc_meta.is_file() && kc_meta.len() > 0);
                assert!(!home.join("Library/Keychains").exists());
            }
            if tool == ShimTool::Claude {
                assert_ne!(
                    env(&cmd, "CLAUDE_CONFIG_DIR"),
                    first.config_root.as_os_str()
                );
            } else if tool == ShimTool::Codex {
                let desktop_home = PathBuf::from(env(&cmd, "HOME"));
                let codex_home = PathBuf::from(env(&cmd, "CODEX_HOME"));
                assert_eq!(codex_home, desktop_home.join(".codex"));
                assert!(codex_home.is_dir());
                assert_ne!(
                    env(&cmd, "CODEX_HOME"),
                    first.config_root.as_os_str(),
                    "Codex Desktop must never share write access to the CLI profile's CODEX_HOME"
                );
                assert_ne!(env(&cmd, "CODEX_HOME"), env(&other, "CODEX_HOME"));
            }
            assert!(!shim::defaults_path(&store.root).exists());
            #[cfg(target_os = "macos")]
            {
                profiles::delete_isolated_keychain_passphrase(&PathBuf::from(env(&cmd, "HOME")));
                profiles::delete_isolated_keychain_passphrase(&PathBuf::from(env(&other, "HOME")));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn launches_reject_symlinked_profiles_and_desktop_storage() {
        use std::os::unix::fs::symlink;
        let (dir, store, home, target) = fixture(ShimTool::Claude);
        let token = prepare_cli_manifest(&store, &home, ShimTool::Claude, &target, 1000).unwrap();
        let other = dir.path().join("wrong-account");
        fs::rename(&target.env_home, &other).unwrap();
        symlink(&other, &target.env_home).unwrap();
        assert!(claim_cli_manifest(&store, &home, &token, 1001).is_err());
        assert!(prepare_cli_manifest(&store, &home, ShimTool::Claude, &target, 1000).is_err());
        fs::remove_file(&target.env_home).unwrap();
        fs::rename(other, &target.env_home).unwrap();
        symlink(&home, store.root.join("desktop-profiles")).unwrap();
        assert!(
            desktop_command(
                &store,
                &home,
                ShimTool::Claude,
                &target,
                Path::new("/bin/false")
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    }

    #[test]
    fn cli_launch_and_terminal_script_scrub_proxy_and_ca_overrides() {
        let (_dir, store, home, target) = fixture(ShimTool::Antigravity);
        let executable = home.join("fake-agy");
        let cmd = cli_command(&store, &home, ShimTool::Antigravity, &target, &executable).unwrap();
        let removed: std::collections::HashSet<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
            "FTP_PROXY",
            "ftp_proxy",
            "GRPC_PROXY_EXP",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "CURL_CA_BUNDLE",
            "REQUESTS_CA_BUNDLE",
            "AWS_CA_BUNDLE",
            "GIT_SSL_CAINFO",
            "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
            "NODE_EXTRA_CA_CERTS",
            "PIP_CERT",
            "NPM_CONFIG_CAFILE",
            "npm_config_cafile",
        ] {
            assert!(
                removed.contains(key),
                "cli_command must scrub {key} from launched Antigravity CLI"
            );
        }

        let token =
            prepare_cli_manifest(&store, &home, ShimTool::Antigravity, &target, 1_000).unwrap();
        let script = onboarding::render_macos_terminal_script(
            &store.root.join("handoffs/login-test.command"),
            Path::new("/Applications/Trogdor.app/Contents/MacOS/trogdor"),
            &[
                OsString::from("--standalone"),
                OsString::from("--data-dir"),
                store.root.as_os_str().to_os_string(),
                OsString::from("account-exec"),
                OsString::from(&token),
            ],
        );
        let unset_line = script
            .lines()
            .find(|line| line.starts_with("unset "))
            .expect("macOS terminal wrapper must unset proxy/CA vars");
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "SSL_CERT_FILE",
            "NODE_EXTRA_CA_CERTS",
            "GRPC_PROXY_EXP",
            "npm_config_cafile",
        ] {
            assert!(
                unset_line.split_whitespace().any(|tok| tok == key),
                "launch terminal script must unset {key}: {unset_line}"
            );
        }
        assert!(script.contains("'account-exec'"));
    }
}
