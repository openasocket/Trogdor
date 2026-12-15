use crate::{model::Provider, now_ms, profiles, provider, store::Store};
use anyhow::{Context, Result};
use fs2::FileExt;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};
pub fn lock(store: &Store) -> Result<File> {
    lock_file(store, "monitor.lock").context("The Trogdor monitor is already running.")
}
fn lock_file(store: &Store, name: &str) -> Result<File> {
    let path = store.root.join(name);
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        anyhow::ensure!(
            !profiles::is_link(&m) && m.is_file(),
            "Unsafe monitor lock."
        );
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock_exclusive()?;
    Ok(file)
}
pub async fn refresh(store: &Store) -> Result<()> {
    for provider in Provider::ALL {
        refresh_provider(store, provider).await?;
    }
    Ok(())
}
async fn refresh_provider(store: &Store, provider: Provider) -> Result<()> {
    store.require_live()?;
    let _owner = lock_file(store, &format!("quota-{provider}.lock"))
        .context("A quota refresh for this provider is already running. Wait for it to finish.")?;
    let accounts = store.accounts()?;
    let mut jobs = tokio::task::JoinSet::new();
    for chunk in accounts
        .into_iter()
        .filter(|a| a.provider == provider)
        .collect::<Vec<_>>()
        .chunks(4)
    {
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
            if observation.quota_complete && observation.source == "provider_rate_limits" {
                store.mark_authenticated(&id)?;
            }
        }
    }
    store.reconcile(now_ms())?;
    Ok(())
}
pub async fn monitor(store: Store, once: bool) -> Result<()> {
    store.require_live()?;
    let owner = lock(&store)?;
    monitor_owned(store, once, owner).await
}
async fn monitor_owned(store: Store, once: bool, _owner: File) -> Result<()> {
    store.request_monitor_stop(false)?;
    store.heartbeat(now_ms())?;
    if once {
        let result = refresh(&store).await;
        store.heartbeat(0)?;
        return result;
    }
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut checked = BTreeMap::new();
    let mut active = BTreeSet::new();
    let mut tasks = tokio::task::JoinSet::<(Provider, Result<()>)>::new();
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tick.tick() => {
                if store.monitor_stop_requested()? {break;}
                store.heartbeat(now_ms())?;
                while let Some(done) = tasks.try_join_next() {
                    let (provider, result) = done.context("Quota refresh worker stopped.")?;
                    active.remove(&provider);
                    checked.insert(provider, now_ms());
                    if result.is_err() { eprintln!("A refresh failed; cached observations retain their freshness deadline."); }
                }
                let settings = store.desktop_preferences()?.refresh;
                for provider in Provider::ALL {
                    if !active.contains(&provider) && crate::refresh::due(checked.get(&provider).copied(), settings.get(provider.as_str()).quota_secs, now_ms()) {
                        active.insert(provider);
                        let copy = store.clone();
                        tasks.spawn(async move { (provider, refresh_provider(&copy, provider).await) });
                    }
                }
                store.reconcile(now_ms())?;
            }
        }
    }
    tasks.shutdown().await;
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
        .arg("--standalone")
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
        use std::os::windows::io::AsRawHandle;
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::Foundation::{
            HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
        };
        // Command duplicates the explicitly selected streams, but also inherits
        // other inheritable handles. Do not let the daemon retain the caller's
        // original pipes: `trogdor start` must close them when it exits.
        for handle in [
            std::io::stdin().as_raw_handle(),
            std::io::stdout().as_raw_handle(),
            std::io::stderr().as_raw_handle(),
        ] {
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                anyhow::ensure!(
                    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } != 0,
                    "Could not detach monitor streams: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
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
        // Heartbeats can outlive a closed/crashed desktop or lag a newly started one.
        // Only the ownership lock proves that the previous monitor has stopped.
        match lock(store) {
            Ok(_owner) => {
                store.heartbeat(0)?;
                return Ok(());
            }
            Err(error)
                if error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                    e.raw_os_error() == fs2::lock_contended_error().raw_os_error()
                }) => {}
            Err(error) => return Err(error),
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
    if !sibling.is_file()
        && executable
            .file_stem()
            .is_some_and(|s| s == "trogdor-desktop")
    {
        return Ok(executable);
    }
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
        store.is_fresh_empty()?,
        "Demo mode requires a separate, empty data directory."
    );
    let now = now_ms();
    let populate = || -> Result<()> {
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
    };
    let res = populate();
    store.mark_demo()?;
    res
}

/// Desktop-owned monitor. No sibling executable and no detached daemon.
#[derive(Debug)]
pub struct Embedded {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Embedded {
    pub fn start(store: Store) -> Result<Self> {
        store.require_live()?;
        let owner = lock(&store)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (stop, done) = tokio::sync::oneshot::channel();
        let thread=std::thread::Builder::new().name("trogdor-monitor".into()).spawn(move||{
            let copy=store.clone();
            runtime.block_on(async move {tokio::select!{_ = done=>{}, result=monitor_owned(copy,false,owner)=>{if result.is_err(){eprintln!("Integrated monitor stopped. Retry from Trogdor.");}}}});
            let _=store.heartbeat(0);
        })?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}
impl Drop for Embedded {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
/// Lock before creating a GUI window, so a second launch cannot create another Dock icon.
pub fn desktop_lock(store: &Store) -> Result<File> {
    desktop_lock_with_wait(store, Duration::ZERO)
}

/// Only update relaunches wait. Ordinary launches still reject a duplicate immediately.
pub fn desktop_lock_with_wait(store: &Store, wait: Duration) -> Result<File> {
    let deadline = std::time::Instant::now() + wait.min(Duration::from_secs(30));
    loop {
        match lock_file(store, "desktop.lock") {
            Ok(file) => return Ok(file),
            Err(error)
                if std::time::Instant::now() < deadline
                    && error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        e.raw_os_error() == fs2::lock_contended_error().raw_os_error()
                    }) =>
            {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(error) => {
                return Err(error).context("Trogdor is already open for this account store.");
            }
        }
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    #[test]
    fn desktop_relaunch_waits_for_old_owner_and_times_out_without_stealing_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let old = desktop_lock(&store).unwrap();
        assert!(desktop_lock_with_wait(&store, Duration::from_millis(20)).is_err());
        let copy = store.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let child = std::thread::spawn(move || {
            let owner = desktop_lock_with_wait(&copy, Duration::from_secs(2)).unwrap();
            sender.send(owner).unwrap();
        });
        assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err());
        drop(old);
        let new = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        child.join().unwrap();
        assert!(desktop_lock(&store).is_err());
        drop(new);
        assert!(desktop_lock(&store).is_ok());
    }
    #[tokio::test]
    async fn manual_and_background_quota_jobs_share_a_per_provider_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let lock = lock_file(&store, "quota-codex.lock").unwrap();
        assert!(
            refresh_provider(&store, Provider::Codex)
                .await
                .unwrap_err()
                .to_string()
                .contains("already running")
        );
        refresh_provider(&store, Provider::Claude).await.unwrap();
        drop(lock);
        refresh_provider(&store, Provider::Codex).await.unwrap();
    }

    #[test]
    fn seed_demo_refuses_store_with_removed_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.add(Provider::Codex, "real-acct", None).unwrap();
        store.remove_account("private:codex:real-acct").unwrap();
        assert!(store.accounts().unwrap().is_empty());
        assert!(
            seed_demo(&store).is_err(),
            "demo mode must never poison a store with removed real accounts"
        );
        assert!(!store.is_demo().unwrap());
    }
}
