//! Trogdor-owned read-only quota protocols. Native CLIs are adapters; Crew is not a runtime dependency.
//! Protocol shapes were verified against installed CLIs and Crew's native adapters.
mod other;
use crate::{
    model::{Provider, QuotaWindow},
    profiles,
    provider::parse_codex_limits,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
const MAX_BYTES: usize = 256 * 1024;
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub windows: Vec<QuotaWindow>,
    pub plan: Option<String>,
}
fn label(s: &str) -> Result<String> {
    ensure!(
        !s.is_empty() && s.len() <= 64 && !s.contains('@') && !s.chars().any(char::is_control),
        "Invalid quota label."
    );
    Ok(s.into())
}
fn reset(s: Option<&str>) -> Option<i64> {
    s.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.timestamp_millis())
        .filter(|t| *t > 86_400_000)
}
fn push(
    windows: &mut Vec<QuotaWindow>,
    key: String,
    name: String,
    used: f64,
    reset: Option<i64>,
) -> Result<()> {
    ensure!(
        used.is_finite() && (0.0..=100.0).contains(&used),
        "Invalid quota percentage."
    );
    ensure!(
        windows.len() < 16 && name.len() <= 80 && !windows.iter().any(|w| w.key == key),
        "Invalid quota windows."
    );
    crate::model::validate_id(&key)?;
    windows.push(QuotaWindow {
        key,
        label: name,
        used_pct: used,
        resets_at_ms: reset,
    });
    Ok(())
}
pub fn parse_claude(value: &Value) -> Result<Probe> {
    ensure!(
        value["rate_limits_available"] == true,
        "Claude did not report quota."
    );
    let limits = &value["rate_limits"];
    let mut probe = Probe {
        plan: value["subscription_type"].as_str().map(label).transpose()?,
        ..Default::default()
    };
    for (field, key, name) in [
        ("five_hour", "five-hour", "5-hour · All models"),
        ("seven_day", "weekly", "Weekly · All models"),
        (
            "seven_day_oauth_apps",
            "weekly-oauth",
            "Weekly · OAuth apps",
        ),
        ("seven_day_opus", "weekly-opus", "Weekly · Opus"),
        ("seven_day_sonnet", "weekly-sonnet", "Weekly · Sonnet"),
    ] {
        if let Some(v) = limits.get(field).filter(|v| !v.is_null()) {
            push(
                &mut probe.windows,
                key.into(),
                name.into(),
                v["utilization"].as_f64().context("Invalid Claude quota.")?,
                reset(v["resets_at"].as_str()),
            )?;
        }
    }
    for (i, v) in limits["model_scoped"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let name = label(v["display_name"].as_str().context("Missing model name.")?)?;
        push(
            &mut probe.windows,
            format!("weekly-model-{i}"),
            format!("Weekly · {name}"),
            v["utilization"].as_f64().context("Invalid model quota.")?,
            reset(v["resets_at"].as_str()),
        )?;
    }
    ensure!(!probe.windows.is_empty(), "Claude did not report windows.");
    Ok(probe)
}
pub fn parse_antigravity(raw: &str) -> Result<Probe> {
    let mut windows = vec![];
    for line in raw.lines() {
        let parts: Vec<_> = line.trim().split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let group = label(parts[0])?;
        let period = parts[1].to_ascii_lowercase();
        ensure!(
            period.contains("remaining") || period.contains("used"),
            "Unrecognized quota unit."
        );
        let name = parts[1]
            .strip_suffix(" Remaining")
            .or_else(|| parts[1].strip_suffix(" Used"))
            .unwrap_or(parts[1]);
        let key: String = format!("{group}-{name}")
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let percent: f64 = parts[2].trim().trim_end_matches('%').parse()?;
        let used = if period.contains("used") {
            percent
        } else {
            100. - percent
        };
        push(
            &mut windows,
            key,
            format!("{group} · {name}"),
            used,
            reset(parts.get(3).copied()),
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
async fn exchange(
    input: &mut tokio::process::ChildStdin,
    output: &mut BufReader<tokio::process::ChildStdout>,
    request: Value,
    id: Value,
    claude: bool,
    bytes: &mut usize,
) -> Result<Value> {
    input.write_all(format!("{request}\n").as_bytes()).await?;
    input.flush().await?;
    for _ in 0..64 {
        let mut line = vec![];
        (&mut *output)
            .take((128 * 1024 + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        *bytes += line.len();
        ensure!(
            !line.is_empty() && line.len() <= 128 * 1024 && *bytes <= MAX_BYTES,
            "Quota output exceeded its limit or ended."
        );
        let value: Value = serde_json::from_slice(&line)?;
        if claude {
            if value["type"] == "control_response" && value["response"]["request_id"] == id {
                ensure!(
                    value["response"]["subtype"] == "success",
                    "Quota request failed."
                );
                return Ok(value["response"]["response"].clone());
            }
        } else if value["id"] == id {
            ensure!(value.get("error").is_none(), "Quota request failed.");
            return value
                .get("result")
                .cloned()
                .context("Missing quota result.");
        }
    }
    anyhow::bail!("Quota response did not arrive.")
}
/// `config` is a concrete native config directory, never an account alias chosen at launch time.
pub async fn probe(provider: Provider, config: &Path, native: bool) -> Result<Probe> {
    let binary = profiles::executable(provider)?;
    probe_binary(provider, config, native, &binary).await
}
async fn probe_binary(
    provider: Provider,
    config: &Path,
    native: bool,
    binary: &Path,
) -> Result<Probe> {
    let _permit = PROBES.acquire().await?;
    let concrete = config.canonicalize()?;
    let mut command = std::process::Command::new(binary);
    profiles::scrub_environment(&mut command);
    command
        .current_dir(&concrete)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match provider {
        Provider::Codex => {
            command.env("CODEX_HOME", &concrete).arg("app-server");
        }
        Provider::Claude => {
            // Native macOS Claude's Keychain service name differs when this variable is present.
            if !native {
                command.env("CLAUDE_CONFIG_DIR", &concrete);
            }
            command.args([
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
            ]);
        }
        Provider::Antigravity => {
            let home = concrete
                .parent()
                .and_then(Path::parent)
                .context("Invalid Antigravity profile.")?;
            ensure!(
                concrete.ends_with(".gemini/antigravity-cli"),
                "Invalid Antigravity profile."
            );
            command
                .env("HOME", home)
                .env("USERPROFILE", home)
                .env("AGY_CONFIG_DIR", home.join(".gemini/config"));
            if !native {
                command.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
            }
            command.args(["-p", "/usage"]);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().context("Quota input unavailable.")?;
    let mut output = BufReader::new(child.stdout.take().context("Quota output unavailable.")?);
    let result=tokio::time::timeout(Duration::from_secs(10),async {
        if provider==Provider::Antigravity {
            input.shutdown().await?;
            let mut bytes=vec![];
            output.take((MAX_BYTES+1) as u64).read_to_end(&mut bytes).await?;
            ensure!(bytes.len()<=MAX_BYTES && child.wait().await?.success(),"Antigravity quota check failed.");
            return parse_antigravity(std::str::from_utf8(&bytes)?);
        }
        let mut bytes=0;
        if provider==Provider::Claude {
            exchange(&mut input,&mut output,json!({"type":"control_request","request_id":"trogdor-init","request":{"subtype":"initialize","hooks":{}}}),json!("trogdor-init"),true,&mut bytes).await?;
            return parse_claude(&exchange(&mut input,&mut output,json!({"type":"control_request","request_id":"trogdor-usage","request":{"subtype":"get_usage","skip_behaviors":true,"detached":true}}),json!("trogdor-usage"),true,&mut bytes).await?);
        }
        exchange(&mut input,&mut output,json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"trogdor","version":env!("CARGO_PKG_VERSION")}}}),json!(1),false,&mut bytes).await?;
        input.write_all(b"{\"method\":\"initialized\",\"params\":{}}\n").await?;
        let account=exchange(&mut input,&mut output,json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),json!(2),false,&mut bytes).await?;
        ensure!(account["account"]["type"]=="chatgpt","Sign in to read subscription quota.");
        let data=exchange(&mut input,&mut output,json!({"id":3,"method":"account/rateLimits/read","params":{}}),json!(3),false,&mut bytes).await?;
        Ok(Probe{windows:parse_codex_limits(&data)?,plan:data["rateLimits"]["planType"].as_str().map(label).transpose()?})
    }).await.context("Quota check timed out.");
    drop(input);
    let _ = child.kill().await;
    let _ = child.wait().await;
    ensure!(
        config.canonicalize()? == concrete,
        "Account alias changed during quota read."
    );
    result?
}
struct Cached {
    root: PathBuf,
    checked: Instant,
    limits: Vec<crate::usage::Limit>,
    plan: Option<String>,
    confirmed: bool,
}
impl Cached {
    fn update(root: PathBuf, prior: Option<Self>, result: Result<Probe>, now: i64) -> Self {
        let prior = prior.filter(|old| old.root == root);
        let (limits, plan, confirmed) = match result {
            Ok(probe) => (
                probe
                    .windows
                    .into_iter()
                    .map(|w| crate::usage::Limit {
                        label: w.label,
                        used_pct: w.used_pct,
                        reset_at: w.resets_at_ms,
                        observed_at: now,
                        local_budget: false,
                        unconfirmed: false,
                    })
                    .collect(),
                probe.plan,
                true,
            ),
            Err(_) => {
                let (mut limits, plan) =
                    prior.map(|old| (old.limits, old.plan)).unwrap_or_default();
                for l in &mut limits {
                    l.unconfirmed = true;
                }
                (limits, plan, false)
            }
        };
        Self {
            root,
            checked: Instant::now(),
            limits,
            plan,
            confirmed,
        }
    }
}
#[derive(Default)]
pub struct Collector {
    cache: BTreeMap<String, Cached>,
}
impl Collector {
    /// At most four native probes at once; failed reads never renew a prior limit's timestamp.
    pub async fn refresh(&mut self, snapshot: &mut crate::crew::Snapshot, home: &Path) {
        self.refresh_scheduled(snapshot, home, &Default::default(), false)
            .await;
    }
    pub async fn refresh_scheduled(
        &mut self,
        snapshot: &mut crate::crew::Snapshot,
        home: &Path,
        settings: &crate::refresh::Settings,
        force: bool,
    ) {
        let now = crate::now_ms();
        let mut jobs = tokio::task::JoinSet::new();
        for account in snapshot.accounts.iter().take(200) {
            let harness = account.harness.as_str();
            if ![
                "codex",
                "claude",
                "antigravity",
                "gemini",
                "copilot",
                "grok",
            ]
            .contains(&harness)
            {
                continue;
            }
            let Ok(root) = account.root.canonicalize() else {
                continue;
            };
            let relative = match harness {
                "codex" => ".codex",
                "claude" => ".claude",
                "antigravity" => ".gemini/antigravity-cli",
                "gemini" => ".gemini",
                "grok" => ".grok",
                _ => ".copilot",
            };
            let allowed = root == home.join(relative)
                || root.starts_with(home.join(".crew-homes"))
                || root.parent() == Some(home)
                    && root
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.starts_with(&format!(".{harness}-")));
            if !allowed {
                continue;
            }
            if self.cache.get(&account.key).is_some_and(|cached| {
                !force
                    && cached.root == root
                    && cached.checked.elapsed()
                        < Duration::from_secs(settings.get(harness).quota_secs)
            }) {
                continue;
            }
            let native = account.id == "local" || account.id == format!("{harness}-local");
            let key = account.key.clone();
            let requested = account.root.clone();
            let harness = harness.to_string();
            jobs.spawn(async move {
                let result = if let Ok(provider) = harness.parse::<Provider>() {
                    probe(provider, &requested, native).await
                } else {
                    other::probe(&harness, &root).await
                };
                (key, root, result)
            });
        }
        while let Some(Ok((key, root, result))) = jobs.join_next().await {
            let prior = self.cache.remove(&key);
            self.cache
                .insert(key, Cached::update(root, prior, result, now));
        }

        self.cache
            .retain(|key, _| snapshot.accounts.iter().any(|a| &a.key == key));
        for a in &mut snapshot.accounts {
            if let Some(cached) = self
                .cache
                .get(&a.key)
                .filter(|c| a.root.canonicalize().is_ok_and(|root| root == c.root))
            {
                a.limits = cached.limits.clone();
                a.plan_type = cached.plan.clone();
                a.vendor_source = "Trogdor · native quota probe".into();
                a.quota_status = if cached.confirmed {
                    "fresh"
                } else if cached.limits.is_empty() {
                    "unavailable"
                } else {
                    "stale"
                }
                .into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn configured_quota_interval_keeps_cached_age_without_starting_a_probe() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".codex");
        std::fs::create_dir(&root).unwrap();
        let at = crate::now_ms() - 65_000;
        let mut cached = Cached::update(
            root.clone(),
            None,
            Ok(Probe {
                windows: vec![QuotaWindow {
                    key: "weekly".into(),
                    label: "Weekly".into(),
                    used_pct: 34.,
                    resets_at_ms: None,
                }],
                plan: None,
            }),
            at,
        );
        cached.checked = Instant::now() - Duration::from_secs(65);
        let checked = cached.checked;
        let mut collector = Collector::default();
        collector.cache.insert("codex:fixture".into(), cached);
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:fixture".into(),
                id: "fixture".into(),
                harness: "codex".into(),
                root,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut settings = crate::refresh::Settings::default();
        settings.0.insert(
            "codex".into(),
            crate::refresh::Rate {
                usage_secs: 1,
                quota_secs: 600,
            },
        );
        collector
            .refresh_scheduled(&mut snapshot, &home, &settings, false)
            .await;
        assert_eq!(collector.cache["codex:fixture"].checked, checked);
        assert_eq!(snapshot.accounts[0].limits[0].observed_at, at);
        assert_eq!(snapshot.accounts[0].limits[0].used_pct, 34.);
        assert!(!snapshot.accounts[0].limits[0].fresh(at + 120_001));
    }
    #[test]
    fn quota_parsers_preserve_binding_windows_and_reject_unsafe_capacity() {
        let claude=parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"five_hour":null,"seven_day":{"utilization":36,"resets_at":null},"model_scoped":[{"display_name":"Fable","utilization":0}]}})).unwrap();
        assert_eq!(claude.windows.len(), 2);
        assert_eq!(claude.windows[0].used_pct, 36.);
        assert!(claude.windows[0].resets_at_ms.is_none());
        let agy=parse_antigravity("Gemini Models\tFive Hour Limit Remaining\t98%\t2026-12-01T00:00:00Z\nGemini Models\tWeekly Limit Remaining\t0%\t2026-12-04T00:00:00Z\nClaude & GPT Models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z").unwrap();
        assert_eq!(agy.windows.len(), 3);
        assert_eq!(agy.windows[0].used_pct, 2.);
        assert_eq!(agy.windows[1].used_pct, 100.);
        assert_eq!(agy.windows[2].resets_at_ms, None);
        for pct in ["NaN", "101", "-1"] {
            assert!(
                parse_antigravity(&format!("Gemini Models\tWeekly Limit Remaining\t{pct}%"))
                    .is_err()
            );
        }
        assert!(parse_antigravity("Gemini\tprice\t25%").is_err());
        assert!(parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":101}}})).is_err());
        let gemini = other::parse_gemini(
            &json!({"buckets":[{"modelId":"gemini-pro","remainingFraction":0.3}]}),
        )
        .unwrap();
        assert_eq!(gemini.windows[0].used_pct, 70.);
        assert!(
            other::parse_gemini(&json!({"buckets":[{"modelId":"bad","remainingFraction":2}]}))
                .is_err()
        );
        assert_eq!(
            other::parse_copilot(
                &json!({"quotaSnapshots":{"premium_interactions":{"remainingPercentage":75}}})
            )
            .unwrap()
            .windows[0]
                .used_pct,
            25.
        );
        let grok =
            other::parse_grok("\x1b[31mWeekly Limit (Pro)\x1b[0m\n40% used\nResets: tomorrow")
                .unwrap();
        assert_eq!(grok.windows[0].used_pct, 40.);
        assert_eq!(grok.plan.as_deref(), Some("Pro"));
    }
    #[test]
    fn failed_probe_keeps_original_age_and_alias_change_discards_old_account_quota() {
        let initial = parse_antigravity("Gemini Models\tWeekly Limit Remaining\t30%").unwrap();
        let first = Cached::update(PathBuf::from("one"), None, Ok(initial), 1000);
        let failed = Cached::update(
            PathBuf::from("one"),
            Some(first),
            Err(anyhow::anyhow!("failed")),
            2000,
        );
        assert!(!failed.confirmed);
        assert_eq!(failed.limits[0].observed_at, 1000);
        assert!(!failed.limits[0].fresh(2000));
        let switched = Cached::update(
            PathBuf::from("two"),
            Some(failed),
            Err(anyhow::anyhow!("failed")),
            3000,
        );
        assert!(switched.limits.is_empty());
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn native_quota_protocols_run_without_crew_and_never_submit_inference() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let bin = root.join("probe");
        std::fs::write(&bin,r#"#!/usr/bin/python3
import sys,json,os
args=sys.argv[1:]
def send(v): print(json.dumps(v),flush=True)
if args==['-p','/usage']:
 assert os.environ['AGY_CLI_FORCE_FILE_TOKEN_STORAGE']=='1'
 print('Gemini Models\tWeekly Limit Remaining\t30%\t2026-12-04T00:00:00Z')
 sys.exit(0)
for line in sys.stdin:
 v=json.loads(line)
 if 'app-server' in args:
  method=v['method']
  assert method in ['initialize','initialized','account/read','account/rateLimits/read']
  if method=='initialized': continue
  if method=='account/read':
   assert v['params']['refreshToken']==False
   result={'account':{'type':'chatgpt'}}
  elif method=='account/rateLimits/read': result={'rateLimits':{'primary':{'usedPercent':21,'windowDurationMins':300},'secondary':{'usedPercent':65,'windowDurationMins':10080}}}
  else: result={}
  send({'id':v['id'],'result':result})
 else:
  assert '--safe-mode' in args and '--no-session-persistence' in args
  assert v['type']=='control_request'
  subtype=v['request']['subtype']; assert subtype in ['initialize','get_usage']
  result={} if subtype=='initialize' else {'rate_limits_available':True,'rate_limits':{'five_hour':{'utilization':7},'seven_day':{'utilization':38}}}
  send({'type':'control_response','response':{'request_id':v['request_id'],'subtype':'success','response':result}})
"#).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        for provider in Provider::ALL {
            let config = profiles::config_dir(&root.join(provider.as_str()), provider);
            std::fs::create_dir_all(&config).unwrap();
            let result = probe_binary(provider, &config, false, &bin).await.unwrap();
            assert!(!result.windows.is_empty());
        }
        // A hostile native process cannot make the reader allocate an unbounded response.
        std::fs::write(
            &bin,
            "#!/usr/bin/python3\nprint('x'*(300*1024),flush=True)\n",
        )
        .unwrap();
        assert!(
            probe_binary(Provider::Codex, &root.join("codex"), false, &bin)
                .await
                .is_err()
        );
        assert!(!root.join(".config/crew").exists());
    }
}
