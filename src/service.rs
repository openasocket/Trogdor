use crate::{model::Provider, now_ms, profiles, provider, store::Store};
use anyhow::{Context, Result};
use fs2::FileExt;
use std::{
    fs::{File, OpenOptions},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};
pub fn lock(store: &Store) -> Result<File> {
    let path = store.root.join("monitor.lock");
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        anyhow::ensure!(!profiles::is_link(&m), "Unsafe monitor lock.");
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock_exclusive()
        .context("The Trogdor monitor is already running.")?;
    Ok(file)
}
pub async fn refresh(store: &Store) -> Result<()> {
    store.require_live()?;
    let accounts = store.accounts()?;
    let mut jobs = tokio::task::JoinSet::new();
    for chunk in accounts.chunks(4) {
        for account in chunk.iter().filter(|a| a.enabled).cloned() {
            let data = store.root.clone();
            jobs.spawn(async move {
                let id = account.id.clone();
                (id, provider::observe(data, account, now_ms()).await)
            });
        }
        while let Some(result) = jobs.join_next().await {
            let (id, observation) = result?;
            store.observe(&id, &observation)?;
        }
    }
    store.reconcile(now_ms())?;
    Ok(())
}
pub async fn monitor(store: Store, once: bool) -> Result<()> {
    store.require_live()?;
    let _lock = lock(&store)?;
    store.request_monitor_stop(false)?;
    store.heartbeat(now_ms())?;
    if once {
        let result = refresh(&store).await;
        store.heartbeat(0)?;
        return result;
    }
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_refresh = 0;
    let mut task: Option<tokio::task::JoinHandle<Result<()>>> = None;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tick.tick() => {
                if store.monitor_stop_requested()? {break;}
                store.heartbeat(now_ms())?;
                if task.as_ref().is_some_and(|t| t.is_finished()) && let Some(done) = task.take() && !matches!(done.await, Ok(Ok(()))) {
                    eprintln!("A refresh failed; cached observations retain their freshness deadline.");
                }
                if task.is_none() && now_ms() >= next_refresh { let copy = store.clone(); task = Some(tokio::spawn(async move { refresh(&copy).await })); next_refresh = now_ms()+45_000; }
                store.reconcile(now_ms())?;
            }
        }
    }
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
    store.heartbeat(0)?;
    Ok(())
}
pub fn start(store: &Store) -> Result<()> {
    store.require_live()?;
    if store.snapshot(now_ms())?.service_running() {
        return Ok(());
    }
    let binary = cli_binary()?;
    let log_path = store.root.join("monitor.log");
    if let Ok(m) = std::fs::symlink_metadata(&log_path) {
        anyhow::ensure!(!profiles::is_link(&m), "Unsafe monitor log.");
    }
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    if log.metadata()?.len() > 1_048_576 {
        log.set_len(0)?;
    }
    let mut command = std::process::Command::new(binary);
    command
        .arg("--data-dir")
        .arg(&store.root)
        .arg("monitor")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000 | 0x00000200);
    }
    let mut child = command
        .spawn()
        .context("Could not start the monitor. Build both Trogdor binaries first.")?;
    for _ in 0..30 {
        if store.snapshot(now_ms())?.service_running() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            anyhow::bail!(
                "Monitor could not start. Read monitor.log in your account data directory."
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    anyhow::bail!("Monitor startup is taking longer than expected. Check status and monitor.log.")
}
pub fn stop(store: &Store) -> Result<()> {
    store.request_monitor_stop(true)?;
    for _ in 0..40 {
        if !store.snapshot(now_ms())?.service_running() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("Stop requested. The monitor has not acknowledged yet; check status shortly.")
}
pub fn cli_binary() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let sibling = executable.with_file_name(if cfg!(windows) {
        "trogdor.exe"
    } else {
        "trogdor"
    });
    anyhow::ensure!(
        sibling.is_file(),
        "Build the CLI alongside the desktop application: cargo build --features desktop --bins"
    );
    Ok(sibling)
}
pub fn seed_demo(store: &Store) -> Result<()> {
    use crate::model::{Observation, QuotaWindow};
    if store.is_demo()? {
        return Ok(());
    }
    anyhow::ensure!(
        store.accounts()?.is_empty(),
        "Demo mode requires an empty data directory."
    );
    let now = now_ms();
    store.mark_demo()?;
    for (id, provider, pct, burn) in [
        ("personal", Provider::Codex, 34.0, 12400.0),
        ("work", Provider::Codex, 92.0, 850.0),
        ("research", Provider::Claude, 62.0, 6800.0),
    ] {
        store.add(provider, id, Some(1_000_000))?;
        store.observe(
            id,
            &Observation {
                observed_at_ms: now,
                source: "demonstration".into(),
                windows: if provider == Provider::Claude {
                    vec![QuotaWindow {
                        key: "local-daily".into(),
                        label: "Your rolling 24h token budget · sample".into(),
                        used_pct: pct,
                        resets_at_ms: None,
                    }]
                } else {
                    vec![
                        QuotaWindow {
                            key: "five-hour".into(),
                            label: "5-hour allowance · sample".into(),
                            used_pct: pct,
                            resets_at_ms: Some(now + 7_200_000),
                        },
                        QuotaWindow {
                            key: "weekly".into(),
                            label: "Weekly allowance · sample".into(),
                            used_pct: pct * 0.6,
                            resets_at_ms: Some(now + 172_800_000),
                        },
                    ]
                },
                tokens_24h: 428000,
                tokens_per_minute: burn,
                usage_complete: true,
                quota_complete: true,
                note: Some("Sample data. No provider is connected.".into()),
            },
        )?;
    }
    store.add(Provider::Claude, "studio", None)?;
    store.reconcile(now)?;
    Ok(())
}
