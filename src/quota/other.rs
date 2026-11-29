//! Additional observation-only adapters. These never become managed routing providers implicitly.
use super::*;
use zeroize::{Zeroize, Zeroizing};
pub(super) async fn probe(harness: &str, config: &Path) -> Result<Probe> {
    let _permit = PROBES.acquire().await?;
    match harness {
        "gemini" => gemini(config).await,
        "copilot" => copilot(config).await,
        "grok" => {
            let root = config.to_path_buf();
            tokio::task::spawn_blocking(move || grok(&root)).await?
        }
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
    let bytes = Zeroizing::new(profiles::read_bounded(
        &config.join("oauth_creds.json"),
        256 * 1024,
    )?);
    let credential: Credential = serde_json::from_slice(&bytes)?;
    ensure!(
        !credential.access_token.is_empty()
            && credential.access_token.len() <= 16384
            && credential.expiry_date.is_some_and(|t| t > crate::now_ms()),
        "Gemini sign-in needs refresh."
    );
    let client = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()?;
    let post = async |method: &str, body: Value| -> Result<Value> {
        let mut response = client
            .post(format!(
                "https://cloudcode-pa.googleapis.com/v1internal/{method}"
            ))
            .bearer_auth(&credential.access_token)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "Gemini quota is unavailable."
        );
        let mut bytes = vec![];
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= 128 * 1024,
                "Quota response exceeded its limit."
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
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
        push(
            &mut windows,
            format!("gemini-{i}"),
            model,
            100. * (1.
                - b["remainingFraction"]
                    .as_f64()
                    .context("Missing remaining quota.")?),
            reset(b["resetTime"].as_str()),
        )?;
    }
    ensure!(!windows.is_empty(), "Gemini did not report quotas.");
    Ok(Probe {
        windows,
        plan: None,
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
    })
}
async fn copilot(config: &Path) -> Result<Probe> {
    let home = config.parent().context("Invalid Copilot profile.")?;
    let mut cmd = std::process::Command::new(profiles::executable_named("copilot")?);
    profiles::scrub_environment(&mut cmd);
    cmd.args(["--headless", "--no-auto-update", "--stdio"])
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("GH_CONFIG_DIR", home.join(".config/gh"))
        .current_dir(config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().context("Copilot input unavailable.")?;
    let mut output = BufReader::new(child.stdout.take().context("Copilot output unavailable.")?);
    let result=tokio::time::timeout(Duration::from_secs(8),async {
        let mut bytes=0;
        for (id,method,params) in [(1,"connect",json!({"clientInfo":{"editorName":"trogdor","editorVersion":env!("CARGO_PKG_VERSION")}})),(2,"account.getQuota",json!({}))] {
            let body=json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string();input.write_all(format!("Content-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await?;input.flush().await?;
            let mut received=false;
            for _ in 0..64 {
                let mut length=None;
                for _ in 0..8 {
                    let mut header=vec![];(&mut output).take(1025).read_until(b'\n',&mut header).await?;bytes+=header.len();ensure!(!header.is_empty() && header.len()<=1024 && bytes<=MAX_BYTES,"Invalid quota frame.");
                    if header==b"\r\n" || header==b"\n" {break;}
                    if let Some(s)=std::str::from_utf8(&header)?.strip_prefix("Content-Length:") {ensure!(length.is_none(),"Duplicate frame length.");length=Some(s.trim().parse::<usize>()?);}
                }
                let length=length.filter(|n|*n>0 && *n<=128*1024 && bytes+*n<=MAX_BYTES).context("Invalid quota frame length.")?;
                let mut body=vec![0;length];output.read_exact(&mut body).await?;bytes+=length;let value:Value=serde_json::from_slice(&body)?;
                if value["id"]!=id {continue;}ensure!(value.get("error").is_none(),"Copilot quota request failed.");received=true;
                if id==1 {ensure!(value["result"]["protocolVersion"]==4,"Unsupported Copilot protocol.");break;}
                return parse_copilot(&value["result"]);
            }
            ensure!(received,"Copilot quota response did not arrive.");
        }
        anyhow::bail!("Copilot quota unavailable.")
    }).await.context("Copilot quota timed out.");
    drop(input);
    let _ = child.kill().await;
    let _ = child.wait().await;
    result?
}
fn strip_ansi(raw: &str) -> String {
    let mut result = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}
pub(super) fn parse_grok(raw: &str) -> Result<Probe> {
    let clean = strip_ansi(raw);
    let mut windows = vec![];
    let mut heading = None;
    let mut plan = None;
    for line in clean
        .lines()
        .map(|s| s.trim().trim_matches(|c| "│╭╮╰╯─┌┐└┘".contains(c)).trim())
    {
        let lower = line.to_ascii_lowercase();
        if [
            "weekly limit",
            "daily limit",
            "monthly limit",
            "5-hour limit",
            "hourly limit",
            "session limit",
        ]
        .iter()
        .any(|s| lower.starts_with(s))
        {
            let title = line.split('(').next().unwrap().trim();
            if let Some(p) = line.split_once('(').and_then(|(_, s)| s.strip_suffix(')')) {
                plan = Some(label(p)?);
            }
            heading = Some(title.to_string());
            continue;
        }
        if let Some((left, _)) = line.split_once('%')
            && let Some(title) = heading.take()
        {
            let number = left
                .rsplit(|c: char| !c.is_ascii_digit() && c != '.')
                .next()
                .context("Missing Grok percentage.")?;
            let key = title.to_ascii_lowercase().replace(' ', "-");
            if windows.iter().any(|w: &QuotaWindow| w.key == key) {
                continue;
            }
            push(&mut windows, key, title, number.parse()?, None)?;
        }
    }
    ensure!(!windows.is_empty(), "Grok quota unavailable.");
    Ok(Probe { windows, plan })
}
#[cfg(unix)]
fn grok(config: &Path) -> Result<Probe> {
    use std::{
        fs::File,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd},
    };
    let mut master = -1;
    let mut slave = -1;
    let mut size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    ensure!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        } == 0,
        "Could not open quota terminal."
    );
    let mut master = unsafe { File::from_raw_fd(master) };
    let slave = unsafe { File::from_raw_fd(slave) };
    let fd = master.as_raw_fd();
    ensure!(
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } >= 0
            && unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } >= 0,
        "Could not configure quota terminal."
    );
    let home = config.parent().context("Invalid Grok profile.")?;
    let mut cmd = std::process::Command::new(profiles::executable_named("grok")?);
    profiles::scrub_environment(&mut cmd);
    cmd.env("HOME", home)
        .env("USERPROFILE", home)
        .env("TERM", "xterm-256color")
        .current_dir(config)
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _child = Child(cmd.spawn()?);
    let start = Instant::now();
    let mut data = vec![];
    let mut sent = false;
    while start.elapsed() < Duration::from_secs(8) && data.len() < 192 * 1024 {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe { libc::poll(&mut pfd, 1, 80) };
        let mut chunk = [0; 8192];
        if let Ok(n) = master.read(&mut chunk) {
            if n == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..n]);
            if chunk[..n].windows(4).any(|w| w == b"\x1b[6n") {
                let _ = master.write_all(b"\x1b[20;1R");
            }
        }
        let text = strip_ansi(&String::from_utf8_lossy(&data));
        if !sent
            && text.contains('❯')
            && text.contains("Grok Build")
            && !text.to_ascii_lowercase().contains("trust this")
        {
            master.write_all(b"/usage\r")?;
            master.flush()?;
            sent = true;
        }
        if sent && text.contains("Resets:") && text.contains('%') {
            return parse_grok(&text);
        }
    }
    anyhow::bail!("Grok quota unavailable; open its native CLI to complete sign-in or trust setup.")
}
#[cfg(not(unix))]
fn grok(_config: &Path) -> Result<Probe> {
    anyhow::bail!("Grok quota requires its native terminal interface on this platform.")
}
