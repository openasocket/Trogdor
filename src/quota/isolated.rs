//! Ephemeral, zero-inference, isolated provider CLI quota probes.
//!
//! Invoked ONLY in Phase 2 (`CLI_PROBES(2) -> PROBES(4)`) when `allow_cli_fallback` is enabled
//! (never during `--capture`) and in-process HTTPS fails with a typed `FallbackEligible` error
//! (`KeychainLocked` or HTTP `401`/`403` on an expired OAuth access token), gated by a 15-minute
//! non-forced retry backoff (`CLI_RETRY_BACKOFF_SECS`). Uses an explicit minimal environment
//! allowlist, process-group termination on Unix, bounded stdout, hard timeouts, and an ephemeral
//! `0o700` empty working directory deleted on drop.
use super::*;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const CLAUDE_TIMEOUT: Duration = Duration::from_secs(10);
const ANTIGRAVITY_TIMEOUT: Duration = Duration::from_secs(12);
const CODEX_TIMEOUT: Duration = Duration::from_secs(10);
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
    let dir = tempfile::Builder::new()
        .prefix("trogdor-quota-")
        .tempdir()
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
fn prepare_command(bin: &Path, cwd: &Path) -> tokio::process::Command {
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

async fn kill_process_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id()
        && let Ok(pgid) = i32::try_from(pid)
        && pgid > 1
    {
        // SAFETY: Sending SIGKILL to the child's own dedicated process group (`process_group(0)`).
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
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
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            ensure!(
                buf.len() + pos < max_bytes,
                "Quota probe line exceeded its size limit."
            );
            buf.extend_from_slice(&chunk[..=pos]);
            reader.consume(pos + 1);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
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

async fn read_bounded_all<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        ensure!(
            out.len() + n <= max_bytes,
            "Quota probe output exceeded its size limit."
        );
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(out)
}

/// Derive the isolated virtual `$HOME` for a non-native Antigravity config root
/// (`<virtual-home>/.gemini/antigravity-cli`), rejecting `/` or the user's real `$HOME`.
fn antigravity_virtual_home(concrete: &Path) -> Result<PathBuf> {
    let is_cli_dir = concrete
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "antigravity-cli");
    let gemini_dir = concrete.parent().filter(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == ".gemini")
    });
    ensure!(
        is_cli_dir && gemini_dir.is_some(),
        "Antigravity profile path is not a valid isolated home."
    );
    let vhome = gemini_dir
        .and_then(Path::parent)
        .context("Antigravity profile has no parent home directory.")?;
    ensure!(
        vhome.parent().is_some(),
        "Antigravity profile home cannot be the filesystem root."
    );
    if let Some(dirs) = directories_next::BaseDirs::new()
        && let Ok(real_home) = dirs.home_dir().canonicalize()
    {
        ensure!(
            vhome != real_home,
            "Non-native Antigravity profile cannot target the real user home."
        );
    }
    Ok(vhome.to_path_buf())
}

async fn probe_claude_with_bin(
    bin: &Path,
    concrete: &Path,
    native: bool,
    timeout: Duration,
) -> Result<Probe> {
    let cwd = ephemeral_cwd()?;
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

    let mut child = cmd.spawn().context("Could not start Claude CLI.")?;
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
            } else if req_id == "trogdor-usage" {
                ensure!(
                    resp["subtype"] == "success",
                    "Claude CLI could not read account quota."
                );
                let data = &resp["response"];
                if data["rate_limits_available"] == true && data["rate_limits"].is_null() {
                    anyhow::bail!(
                        "Claude usage endpoint returned no active rate limits right now; retry shortly."
                    );
                }
                return super::parse_claude(data);
            }
        }
        anyhow::bail!("Claude CLI did not return a quota response.")
    })
    .await;

    drop(stdin);
    kill_process_tree(&mut child).await;
    drop(cwd);

    match outcome {
        Ok(res) => res,
        Err(_) => anyhow::bail!("Claude quota probe timed out."),
    }
}

async fn probe_antigravity_with_bin(
    bin: &Path,
    concrete: &Path,
    native: bool,
    timeout: Duration,
) -> Result<Probe> {
    let cwd = ephemeral_cwd()?;
    let mut cmd = prepare_command(bin, cwd.path());
    cmd.args(["-p", "/usage"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    if !native {
        let vhome = antigravity_virtual_home(concrete)?;
        cmd.env("HOME", &vhome)
            .env("USERPROFILE", &vhome)
            .env("XDG_CONFIG_HOME", vhome.join(".config"))
            .env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")
            .env("AGY_CONFIG_DIR", vhome.join(".gemini/config"))
            .env(
                "ANTIGRAVITY_APP_DATA_DIR",
                vhome.join(".gemini/antigravity-cli"),
            );
    }

    let mut child = cmd.spawn().context("Could not start Antigravity CLI.")?;
    let mut stdout = child
        .stdout
        .take()
        .context("Antigravity CLI stdout unavailable.")?;

    let outcome = tokio::time::timeout(timeout, async {
        let bytes = read_bounded_all(&mut stdout, MAX_BYTES).await?;
        let status = child.wait().await?;
        let text = String::from_utf8_lossy(&bytes);
        let parsed = super::parse_antigravity(&text);
        if parsed.is_ok() {
            return parsed;
        }
        ensure!(
            status.success(),
            "Antigravity CLI sign-in or quota check failed."
        );
        parsed
    })
    .await;

    kill_process_tree(&mut child).await;
    drop(cwd);

    match outcome {
        Ok(res) => res,
        Err(_) => anyhow::bail!("Antigravity quota probe timed out."),
    }
}

async fn probe_codex_with_bin(
    bin: &Path,
    concrete: &Path,
    native: bool,
    timeout: Duration,
) -> Result<Probe> {
    let cwd = ephemeral_cwd()?;
    let mut cmd = prepare_command(bin, cwd.path());
    cmd.arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if !native {
        cmd.env("CODEX_HOME", concrete);
    }

    let mut child = cmd.spawn().context("Could not start Codex CLI.")?;
    let mut stdin = child.stdin.take().context("Codex CLI stdin unavailable.")?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .context("Codex CLI stdout unavailable.")?,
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
                "id": 1,
                "method": "initialize",
                "params": { "clientInfo": { "name": "trogdor", "version": env!("CARGO_PKG_VERSION") } }
            }),
        )
        .await?;

        let mut step = 1u64;
        for _ in 0..MAX_RPC_LINES {
            let Some(line) = read_bounded_line(&mut stdout, MAX_LINE_BYTES).await? else {
                break;
            };
            total_bytes += line.len();
            ensure!(
                total_bytes <= MAX_BYTES,
                "Codex quota probe output exceeded its size limit."
            );
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["id"].as_u64() != Some(step) {
                continue;
            }
            let Some(result) = value.get("result") else {
                anyhow::bail!("Codex CLI could not read account quota.");
            };
            match step {
                1 => {
                    send(&mut stdin, json!({ "method": "initialized", "params": {} })).await?;
                    step = 2;
                    send(
                        &mut stdin,
                        json!({ "id": 2, "method": "account/read", "params": { "refreshToken": false } }),
                    )
                    .await?;
                }
                2 => {
                    match result["account"]["type"].as_str() {
                        Some("chatgpt") => {}
                        Some("apiKey") => {
                            anyhow::bail!("Codex API-key account has no subscription quota.");
                        }
                        _ => anyhow::bail!("Codex sign-in is required for this account."),
                    }
                    step = 3;
                    send(
                        &mut stdin,
                        json!({ "id": 3, "method": "account/rateLimits/read", "params": {} }),
                    )
                    .await?;
                }
                3 => {
                    let windows = crate::provider::parse_codex_limits(result)?;
                    let plan = result["rateLimits"]["planType"]
                        .as_str()
                        .map(label)
                        .transpose()?;
                    return Ok(Probe {
                        windows,
                        plan,
                        ..Default::default()
                    });
                }
                _ => break,
            }
        }
        anyhow::bail!("Codex CLI did not return a quota response.")
    })
    .await;

    drop(stdin);
    kill_process_tree(&mut child).await;
    drop(cwd);

    match outcome {
        Ok(res) => res,
        Err(_) => anyhow::bail!("Codex quota probe timed out."),
    }
}

pub(super) async fn probe(provider: Provider, concrete: &Path, native: bool) -> Result<Probe> {
    let bin = profiles::executable(provider)
        .with_context(|| format!("{} CLI is not installed.", provider.as_str()))?;
    match provider {
        Provider::Claude => probe_claude_with_bin(&bin, concrete, native, CLAUDE_TIMEOUT).await,
        Provider::Antigravity => {
            probe_antigravity_with_bin(&bin, concrete, native, ANTIGRAVITY_TIMEOUT).await
        }
        Provider::Codex => probe_codex_with_bin(&bin, concrete, native, CODEX_TIMEOUT).await,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        p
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
        let probe = probe_claude_with_bin(&script, &cfg, false, CLAUDE_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(probe.plan.as_deref(), Some("max"));
        assert_eq!(probe.windows.len(), 2);
        assert_eq!(probe.windows[0].used_pct, 14.5);
        assert_eq!(probe.windows[1].used_pct, 82.0);
    }

    #[tokio::test]
    async fn antigravity_isolated_cli_probe_uses_virtual_home_and_force_file_storage() {
        let dir = tempfile::tempdir().unwrap();
        let vhome = dir.path().join("antigravity-slot");
        let cfg = vhome.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&cfg).unwrap();
        let expected_home = vhome.to_string_lossy().into_owned();
        let expected_app_data = cfg.to_string_lossy().into_owned();
        let script = write_script(
            dir.path(),
            "fake-agy",
            &format!(
                r#"#!/bin/sh
if [ "$HOME" != "{expected_home}" ] || [ "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" != "1" ] || [ "$ANTIGRAVITY_APP_DATA_DIR" != "{expected_app_data}" ]; then
  exit 2
fi
printf 'Gemini Models\tWeekly Limit Remaining\t0%%\t2026-12-03T07:01:50Z\n'
printf 'Gemini Models\tFive Hour Limit Remaining\t66%%\t2026-11-29T12:17:21Z\n'
"#
            ),
        );
        let probe = probe_antigravity_with_bin(&script, &cfg, false, ANTIGRAVITY_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(probe.windows.len(), 2);
        assert_eq!(probe.windows[0].used_pct, 34.0);
        assert_eq!(probe.windows[1].used_pct, 100.0);
    }

    #[tokio::test]
    async fn isolated_probe_timeout_kills_process_group_and_removes_ephemeral_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let vhome = dir.path().join("antigravity-hang");
        let cfg = vhome.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&cfg).unwrap();
        let cwd_marker = dir.path().join("cwd.txt");
        let child_pid_file = dir.path().join("grandchild.pid");
        let script = write_script(
            dir.path(),
            "hang-agy",
            &format!(
                r#"#!/bin/sh
pwd > "{}"
sleep 30 &
echo $! > "{}"
wait
"#,
                cwd_marker.display(),
                child_pid_file.display(),
            ),
        );
        let err = probe_antigravity_with_bin(&script, &cfg, false, Duration::from_millis(350))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("timed out"), "{err}");
        let observed_cwd = std::fs::read_to_string(&cwd_marker).unwrap();
        assert!(
            !Path::new(observed_cwd.trim()).exists(),
            "ephemeral cwd was not removed on timeout"
        );
        if let Ok(raw_pid) = std::fs::read_to_string(&child_pid_file)
            && let Ok(pid) = raw_pid.trim().parse::<i32>()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
            // SAFETY: kill(pid, 0) checks liveness only.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            assert!(
                !alive,
                "grandchild process {pid} survived process-group kill"
            );
        }
    }

    #[tokio::test]
    async fn antigravity_isolated_probe_rejects_invalid_and_root_paths() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("not-antigravity");
        std::fs::create_dir(&bad).unwrap();
        assert!(antigravity_virtual_home(&bad).is_err());
        assert!(antigravity_virtual_home(Path::new("/.gemini/antigravity-cli")).is_err());
    }
}
