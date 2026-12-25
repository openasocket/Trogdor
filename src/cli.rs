use crate::{conversation, discovery, model::*, now_ms, profiles, service, store::Store};
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::{
    io::{IsTerminal, Write},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};
#[derive(Parser, Clone)]
#[command(
    version,
    about = "Keep AI CLI accounts isolated, monitored, and ready to route."
)]
pub struct Cli {
    #[arg(long, global = true, help = "Use a separate account store")]
    pub data_dir: Option<PathBuf>,
    /// Explicitly use private Trogdor routing on a system with Crew.
    #[arg(long, global = true)]
    pub standalone: bool,
    #[command(subcommand)]
    pub command: Commands,
}
#[derive(Subcommand, Clone)]
pub enum Commands {
    /// Read OpenRouter key spend, balance and model catalog; never performs inference.
    OpenrouterStatus,
    /// Read Crew account and live usage metadata without invoking providers or changing Crew.
    CrewStatus {
        #[arg(long)]
        crew_dir: Option<PathBuf>,
        #[arg(long)]
        watch: bool,
    },
    /// Read native logs and probe native quotas directly. Crew is optional registry metadata.
    LocalStatus {
        #[arg(long)]
        watch: bool,
    },
    /// Remove a private account from routing, retaining credentials and history.
    Remove { account: String },
    /// Restore a removed inventory key (private:provider:id, crew:provider:id, or openrouter).
    Restore { key: String },
    /// Set an existing account's rolling 24-hour token budget.
    Budget { account: String, tokens: u64 },
    /// Discover Crew accounts and installed harnesses without reading credentials.
    Discover {
        #[arg(long)]
        crew_dir: Option<PathBuf>,
    },
    /// Import a discovery key into a private profile (source remains unchanged).
    Import {
        key: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        crew_dir: Option<PathBuf>,
        #[arg(long)]
        daily_token_limit: Option<u64>,
    },
    /// Continue a durable conversation; reroutes only before starting a turn.
    Chat {
        session: String,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        provider: Option<Provider>,
        #[arg(long)]
        prompt_file: PathBuf,
        #[arg(long, default_value = "trogdor")]
        client: ClientKind,
        /// Exact approval value printed by route; rechecked before sending context.
        #[arg(long)]
        approve_route: Option<String>,
    },
    /// Preview an origin-specific route without changing the active account or reserving it.
    Route {
        provider: Provider,
        #[arg(long, default_value = "trogdor")]
        client: ClientKind,
        #[arg(long)]
        session: Option<String>,
        /// Treat PROVIDER as the source and show its next permitted destination.
        #[arg(long, conflicts_with = "session")]
        next: bool,
    },
    /// Set destinations permitted from a source provider for a particular client.
    ClientPolicy {
        client: ClientKind,
        source: Provider,
        #[arg(long, value_delimiter = ',', conflicts_with = "block")]
        destinations: Option<Vec<Provider>>,
        #[arg(long)]
        block: bool,
        #[arg(long)]
        confirm: Option<bool>,
    },
    /// Inspect saved context, or acknowledge interrupted work with a reviewed summary.
    Context {
        session: String,
        #[arg(long)]
        recover_from: Option<PathBuf>,
        /// Explicitly approve providers for this conversation's saved context.
        #[arg(long, value_delimiter = ',', conflicts_with = "recover_from")]
        allow_providers: Option<Vec<Provider>>,
    },
    /// Create an isolated profile. Your existing CLI profile is unchanged.
    Add {
        provider: Provider,
        name: String,
        #[arg(long)]
        daily_token_limit: Option<u64>,
    },
    /// Sign in using the provider's native CLI in this account's profile.
    Login { account: String },
    /// Verify captured credentials (profile file or OS Keychain) for one or all private accounts.
    VerifyAuth { account: Option<String> },
    /// Show accounts, quota freshness, and routing status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Run the background monitor (Ctrl+C stops it without stopping sessions).
    Monitor {
        #[arg(long)]
        once: bool,
    },
    /// Start a monitor independently of this terminal or desktop window.
    Start,
    /// Stop the background monitor. Running CLI processes continue.
    Stop,
    /// Refresh observations once. Never makes an inference request.
    Refresh,
    /// Configure routing. WINDOW is five-hour, weekly, or local-daily.
    Policy {
        /// Approved provider order for managed conversations, e.g. codex,claude.
        #[arg(long, value_delimiter = ',')]
        providers: Option<Vec<Provider>>,
        #[arg(long, value_delimiter = ',')]
        exclude: Option<Vec<Provider>>,
        #[arg(long)]
        threshold: Option<f64>,
        #[arg(long)]
        window: Option<String>,
        #[arg(long)]
        strategy: Option<Strategy>,
        #[arg(long)]
        stale_after: Option<u64>,
        #[arg(long)]
        paused: Option<bool>,
    },
    /// Select an account for subsequent launches; running processes stay pinned.
    Switch { account: String },
    /// Pause or re-enable an account.
    Enable {
        account: String,
        #[arg(long, default_value="true", action=clap::ArgAction::Set)]
        enabled: bool,
    },
    /// Launch a native CLI with an isolated account. Failed commands are never replayed.
    Run {
        provider: Provider,
        #[arg(long, default_value = "native-cli")]
        client: ClientKind,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        wait: bool,
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Internal single-use trampoline invoked inside a freshly launched terminal for handoff.
    #[command(hide = true)]
    HandoffExec { token: String },
    /// Internal single-use trampoline for an explicitly selected observed account.
    #[command(hide = true)]
    AccountExec { token: String },
    /// Internal single-use trampoline invoked inside a freshly launched terminal for account login.
    #[command(hide = true)]
    LoginExec { token: String },
    /// Fast-path PATH shim dispatcher (`trogdor shim <tool> -- [args...]`); never opens SQLite.
    #[command(hide = true)]
    Shim {
        tool: String,
        #[arg(last = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Manage system-wide CLI shims and default accounts (agy, claude, codex, grok, gemini).
    Shims {
        #[command(subcommand)]
        action: ShimsAction,
    },
    /// Check or install a verified GitHub release. Never runs in a demonstration store.
    Update {
        /// Override the saved update channel for this command (stable or rc).
        #[arg(long, value_enum, global = true)]
        channel: Option<crate::updater::UpdateChannel>,
        #[command(subcommand)]
        action: UpdateAction,
    },
    /// Inspect first-run setup status, detected AI CLIs, PATH shims, and Maestro wiring.
    SetupStatus {
        #[arg(long)]
        json: bool,
    },
    /// Revert Trogdor shims, shell PATH blocks, Maestro overrides, and optionally purge Trogdor data.
    Uninstall {
        /// Preview every revert step without modifying files or stopping processes.
        #[arg(long)]
        dry_run: bool,
        /// Also clear saved active-defaults.json entries.
        #[arg(long)]
        purge_defaults: bool,
        /// Also delete Trogdor-owned state files inside the data directory (requires --yes).
        #[arg(long)]
        purge_data: bool,
        /// Confirm destructive operations such as --purge-data.
        #[arg(long)]
        yes: bool,
        /// Output the uninstall plan or result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Reset the local environment back to a clean single-account baseline as if Trogdor,
    /// PATH shims, Maestro wiring, and extra isolated multi-account profiles were never installed.
    /// Native single-account logins (~/.claude, ~/.codex, ~/.grok, ~/.gemini, default Keychain)
    /// are NEVER modified.
    ResetSystem {
        /// Preview every reset step without modifying files, Keychain, or processes.
        #[arg(long)]
        dry_run: bool,
        /// Keep extra multi-account profile folders (~/.claude-*, ~/.codex-*, ~/.crew-homes/*).
        #[arg(long)]
        keep_extra_profiles: bool,
        /// Keep non-default hashed macOS Claude Keychain entries (Claude Code-credentials-<hash>).
        #[arg(long)]
        keep_keychain: bool,
        /// Required to execute the reset (omit with --dry-run to preview safely).
        #[arg(long)]
        yes: bool,
        /// Output the reset plan or result as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Clone)]
pub enum ShimsAction {
    /// Install executable PATH shims into ~/.trogdor/shims.
    Install {
        /// Also append an idempotent PATH block to ~/.zshrc (and ~/.zprofile if present).
        #[arg(long)]
        shell_rc: bool,
    },
    /// Remove Trogdor-authored shims from ~/.trogdor/shims.
    Uninstall {
        /// Also remove the Trogdor PATH block from shell rc files.
        #[arg(long)]
        shell_rc: bool,
        /// Also clear saved active-defaults.json entries.
        #[arg(long)]
        purge_defaults: bool,
    },
    /// Inspect live PATH shim status and active system defaults for all 5 tools.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Move the Trogdor shims PATH block to the end of your shell profile so shims take precedence.
    FixPath,
    /// Set the system-wide default profile for a supported CLI tool.
    Use {
        tool: crate::shim::ShimTool,
        account_key: String,
        #[arg(long)]
        env_home: PathBuf,
        #[arg(long)]
        config_root: Option<PathBuf>,
        #[arg(long)]
        label: Option<String>,
    },
    /// Clear the system-wide default for one tool (or all tools if omitted).
    Clear { tool: Option<crate::shim::ShimTool> },
    /// Point Maestro provider binaries at Trogdor shims, or remove that pin.
    Maestro {
        #[command(subcommand)]
        action: MaestroShimsAction,
    },
}

#[derive(Subcommand, Clone)]
pub enum MaestroShimsAction {
    /// Report whether Maestro provider configs point at ~/.trogdor/shims.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Write Maestro provider customPath values to ~/.trogdor/shims/<tool>.
    Enable,
    /// Remove Trogdor shim customPath overrides from Maestro.
    Disable,
    /// Inspect discovered Maestro agents, bound accounts, and turn telemetry.
    Agents {
        #[arg(long)]
        json: bool,
    },
    /// Clear a per-agent Trogdor route override so the agent falls back to the provider default.
    ClearRoute { agent_id: String },
}

#[derive(Subcommand, Clone)]
pub enum UpdateAction {
    /// Read the latest release for this platform. Does not download or replace the app.
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Download and verify the latest release. Replaces a writable signed macOS app only after confirmation.
    Install {
        /// Install without an interactive prompt. Required when stdin is not a terminal.
        #[arg(long)]
        yes: bool,
    },
}
pub async fn run(cli: Cli) -> std::process::ExitCode {
    std::process::ExitCode::from(run_exit_code(cli).await)
}
pub async fn run_exit_code(cli: Cli) -> u8 {
    match execute(cli).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Trogdor: {error}");
            1
        }
    }
}
async fn execute(cli: Cli) -> Result<u8> {
    if let Commands::Shim { tool, args } = &cli.command {
        let data_dir = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(crate::shim::default_data_dir_from_os_home)?;
        return Ok(crate::shim::exec_shim(&data_dir, tool, args));
    }
    if let Commands::Shims { action } = &cli.command {
        let data_dir = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(crate::shim::default_data_dir_from_os_home)?;
        let home = crate::shim::os_home_dir().context("Could not locate user home directory.")?;
        match action {
            ShimsAction::Install { shell_rc } => {
                check_not_demo(&data_dir)?;
                let bin = service::cli_binary()?;
                let rcs = if *shell_rc {
                    crate::shim::default_rc_targets(&home)
                } else {
                    Vec::new()
                };
                let report =
                    crate::shim::install_shims(&home, &bin, cli.data_dir.as_deref(), &rcs)?;
                println!(
                    "Installed {} shims in {}",
                    report.shims_written.len(),
                    report.shims_dir.display()
                );
                for rc in &report.rc_updated {
                    println!("Updated shell profile: {}", rc.display());
                }
                for skipped in &report.rc_skipped_symlinks {
                    println!(
                        "Skipped symlinked shell profile {} — add manually:\n  {}",
                        skipped.display(),
                        report.path_snippet
                    );
                }
                if !shell_rc {
                    println!("Add to your shell profile:\n  {}", report.path_snippet);
                }
                return Ok(0);
            }
            ShimsAction::Uninstall {
                shell_rc,
                purge_defaults,
            } => {
                check_not_demo(&data_dir)?;
                let rcs = if *shell_rc {
                    crate::shim::default_rc_targets(&home)
                } else {
                    Vec::new()
                };
                let report = crate::shim::uninstall_shims(&home, &rcs)?;
                if *purge_defaults {
                    let _ = crate::shim::clear_default(&data_dir, None, now_ms())?;
                }
                println!("Removed {} shims.", report.shims_removed.len());
                for rc in &report.rc_updated {
                    println!("Cleaned shell profile: {}", rc.display());
                }
                return Ok(0);
            }
            ShimsAction::Status { json } => {
                let status = crate::shim::inspect_status(
                    &data_dir,
                    &home,
                    std::env::var_os("PATH").as_deref(),
                );
                if *json {
                    let rows: Vec<_> = status
                        .tools
                        .iter()
                        .map(|t| {
                            serde_json::json!({
                                "tool": t.tool.binary_name(),
                                "provider": t.tool.provider_key(),
                                "shim_installed": t.shim_installed,
                                "path_state": match &t.path_state {
                                    crate::shim::PathResolutionState::Shimmed => "shimmed".to_string(),
                                    crate::shim::PathResolutionState::Shadowed(p) => format!("shadowed:{}", p.display()),
                                    crate::shim::PathResolutionState::NotInstalled => "not_installed".to_string(),
                                },
                                "real_binary": t.real_binary,
                                "default": t.default,
                            })
                        })
                        .collect();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "master": format!("{:?}", status.master),
                            "shims_dir": status.shims_dir,
                            "path_snippet": status.path_snippet,
                            "path_diagnostic": status.path_diagnostic,
                            "tools": rows,
                        }))?
                    );
                } else {
                    println!("Shims directory: {}", status.shims_dir.display());
                    println!("Status: {:?}", status.master);
                    if let Some(diag) = &status.path_diagnostic {
                        println!("Diagnostic: {diag}");
                    }
                    for t in &status.tools {
                        let def = t
                            .default
                            .as_ref()
                            .map_or("Native default".to_string(), |d| {
                                format!("{} ({})", d.label, d.account_key)
                            });
                        println!(
                            "  {:<8}  {:<28}  {:?}",
                            t.tool.binary_name(),
                            def,
                            t.path_state
                        );
                    }
                }
                return Ok(0);
            }
            ShimsAction::FixPath => {
                check_not_demo(&data_dir)?;
                let bin = service::cli_binary()?;
                let rcs = crate::shim::default_rc_targets(&home);
                let report =
                    crate::shim::repair_shim_path(&home, &bin, cli.data_dir.as_deref(), &rcs)?;
                for rc in &report.rc_updated {
                    println!(
                        "Updated shell profile (shims moved to end): {}",
                        rc.display()
                    );
                }
                for skipped in &report.rc_skipped_symlinks {
                    println!(
                        "Skipped symlinked shell profile {} — add manually:\n  {}",
                        skipped.display(),
                        report.path_snippet
                    );
                }
                let live = crate::shim::inspect_status_live(&data_dir, &home);
                println!("Current process PATH status: {:?}", live.master);
                if let Some(diag) = &live.path_diagnostic {
                    println!("Diagnostic: {diag}");
                } else {
                    println!("Open a new terminal tab for the updated PATH to take effect.");
                }
                return Ok(0);
            }
            ShimsAction::Use {
                tool,
                account_key,
                env_home,
                config_root,
                label,
            } => {
                check_not_demo(&data_dir)?;
                let cfg = config_root.clone().unwrap_or_else(|| match tool {
                    crate::shim::ShimTool::Claude | crate::shim::ShimTool::Codex => {
                        env_home.clone()
                    }
                    _ => env_home.join(tool.native_rel()),
                });
                let entry = crate::shim::ToolDefault {
                    account_key: account_key.clone(),
                    label: label.clone().unwrap_or_else(|| account_key.clone()),
                    env_home: env_home.clone(),
                    config_root: cfg,
                    set_at_ms: now_ms(),
                };
                let now = now_ms();
                let outcome = crate::shim::set_default_reconciling_maestro_routes(
                    &data_dir, &home, *tool, entry, None, now,
                )?;
                let resumed =
                    crate::maestro::resume_limit_paused_auto_runs_for_tool(&data_dir, *tool, now);
                let shown_label = outcome
                    .defaults
                    .get(*tool)
                    .map(|d| d.label.as_str())
                    .unwrap_or(account_key.as_str());
                println!(
                    "System default for {} set to {} ({}).",
                    tool.binary_name(),
                    shown_label,
                    account_key
                );
                if outcome.maestro_auto_routes_cleared > 0 {
                    println!(
                        "Updated {} auto-switched Maestro {} agent(s) to follow the new default.",
                        outcome.maestro_auto_routes_cleared,
                        tool.display_name()
                    );
                }
                if outcome.maestro_pinned_routes_remaining > 0 {
                    println!(
                        "Note: {} manually pinned Maestro {} agent(s) keep their per-agent routes.",
                        outcome.maestro_pinned_routes_remaining,
                        tool.display_name()
                    );
                }
                if resumed > 0 {
                    println!("Resumed {resumed} limit-paused Maestro Auto Run(s).");
                }
                return Ok(0);
            }
            ShimsAction::Clear { tool } => {
                check_not_demo(&data_dir)?;
                let outcome = crate::shim::clear_default_reconciling_maestro_routes(
                    &data_dir,
                    *tool,
                    now_ms(),
                )?;
                match tool {
                    Some(t) => println!("Cleared system default for {}.", t.binary_name()),
                    None => println!("Cleared all system defaults."),
                }
                if outcome.maestro_auto_routes_cleared > 0 {
                    println!(
                        "Cleared {} auto-switched Maestro agent route(s) to follow the native default.",
                        outcome.maestro_auto_routes_cleared
                    );
                }
                return Ok(0);
            }
            ShimsAction::Maestro { action } => {
                check_not_demo(&data_dir)?;
                let maestro_dir = crate::maestro::default_maestro_dir(&home);
                match action {
                    MaestroShimsAction::Agents { json } => {
                        let active_defaults = crate::shim::read_defaults(&data_dir)?
                            .unwrap_or_else(|| crate::shim::ActiveDefaults::empty(0));
                        let fleet = crate::maestro::collect_maestro_fleet(
                            &home,
                            &data_dir,
                            &maestro_dir,
                            &active_defaults,
                            now_ms(),
                        );
                        report_maestro_agents(&fleet, *json)?;
                    }
                    MaestroShimsAction::ClearRoute { agent_id } => {
                        crate::shim::clear_maestro_agent_route(&data_dir, agent_id, now_ms())?;
                        println!("Cleared Maestro agent route for {agent_id}.");
                    }
                    _ => {
                        let status = maestro_shims_apply(&home, &maestro_dir, action)?;
                        report_maestro_shims(action, &status)?;
                    }
                }
                return Ok(0);
            }
        }
    }
    if let Commands::SetupStatus { json } = &cli.command {
        let data_dir = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(profiles::default_data_dir)?;
        let home = crate::shim::os_home_dir()
            .or_else(|| directories_next::BaseDirs::new().map(|d| d.home_dir().to_path_buf()))
            .context("Could not locate user home directory.")?;
        crate::setup_wizard::reject_protected_data_dir(&data_dir, &home)?;
        return setup_status_command(&data_dir, *json);
    }
    if let Commands::Uninstall {
        dry_run,
        purge_defaults,
        purge_data,
        yes,
        json,
    } = &cli.command
    {
        if *purge_data && !*dry_run && !*yes {
            anyhow::bail!(
                "Refusing destructive --purge-data without --yes. Preview with --dry-run or rerun with --purge-data --yes."
            );
        }
        let data_dir = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(profiles::default_data_dir)?;
        let home = crate::shim::os_home_dir()
            .or_else(|| directories_next::BaseDirs::new().map(|d| d.home_dir().to_path_buf()))
            .context("Could not locate user home directory.")?;
        crate::setup_wizard::reject_protected_data_dir(&data_dir, &home)?;
        return uninstall_command(
            &data_dir,
            *dry_run,
            *purge_defaults,
            *purge_data,
            *yes,
            *json,
        );
    }
    if let Commands::ResetSystem {
        dry_run,
        keep_extra_profiles,
        keep_keychain,
        yes,
        json,
    } = &cli.command
    {
        if !*dry_run && !*yes {
            anyhow::bail!(
                "Refusing reset-system without --yes. Preview safely with `trogdor reset-system --dry-run` or rerun with `--yes`."
            );
        }
        let data_dir = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(profiles::default_data_dir)?;
        let home = crate::shim::os_home_dir()
            .or_else(|| directories_next::BaseDirs::new().map(|d| d.home_dir().to_path_buf()))
            .context("Could not locate user home directory.")?;
        crate::setup_wizard::reject_protected_data_dir(&data_dir, &home)?;
        return reset_system_command(
            &data_dir,
            *dry_run,
            !*keep_extra_profiles,
            !*keep_keychain,
            *yes,
            *json,
        );
    }
    if let Commands::AccountExec { token } = &cli.command {
        let root = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(profiles::default_data_dir)?;
        let store = Store::open(root)?;
        crate::account_launch::exec_cli(&store, token)?;
        return Ok(0);
    }
    if let Commands::HandoffExec { token } = &cli.command {
        let root = cli
            .data_dir
            .clone()
            .map(Ok)
            .unwrap_or_else(profiles::default_data_dir)?;
        let store = Store::open(root)?;
        crate::handoff::exec_handoff_manifest(&store, token)?;
        return Ok(0);
    }
    if matches!(cli.command, Commands::OpenrouterStatus) {
        let locations = crate::crew::Locations::system()?;
        let account = crate::openrouter::refresh(locations.home.clone(), Default::default()).await;
        let activity = crate::openrouter::activity(&locations, now_ms());
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"account": account, "activity": activity})
            )?
        );
        return Ok(0);
    }
    if let Commands::LocalStatus { watch } = &cli.command {
        let locations = crate::crew::Locations::system()?;
        let mut observer = crate::crew::Observer::default();
        let mut collector = crate::quota::Collector::default();
        loop {
            let mut snapshot = observer.read_independent(&locations, now_ms())?;
            collector.refresh(&mut snapshot, &locations.home).await;
            println!("{}", serde_json::to_string_pretty(&snapshot)?);
            if !watch {
                return Ok(0);
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
    if let Commands::CrewStatus { crew_dir, watch } = &cli.command {
        let (home, config) = discovery::locations()?;
        let locations = crate::crew::Locations::new(home, crew_dir.clone().unwrap_or(config));
        let mut observer = crate::crew::Observer::default();
        loop {
            let snapshot = observer.read(&locations, now_ms())?;
            println!(
                "{}",
                if *watch {
                    serde_json::to_string(&snapshot)?
                } else {
                    serde_json::to_string_pretty(&snapshot)?
                }
            );
            if !watch {
                return Ok(0);
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
    if !cli.standalone
        && crate::crew::Locations::system()?.detected()
        && !matches!(
            cli.command,
            Commands::Discover { .. }
                | Commands::Status { .. }
                | Commands::Update { .. }
                | Commands::Context {
                    recover_from: None,
                    allow_providers: None,
                    ..
                }
        )
    {
        anyhow::bail!(
            "Crew owns routing on this system. Use crew-status to observe, or --standalone with private Trogdor profiles."
        );
    }
    let store = Store::open(match cli.data_dir {
        Some(p) => p,
        None => profiles::default_data_dir()?,
    })?;
    match cli.command {
        Commands::LocalStatus { .. } => unreachable!(),
        Commands::Remove { account } => {
            let a = store.account(&account)?;
            store.remove_account(&format!("private:{}:{}", a.provider, a.id))?;
            println!("Removed from Trogdor. Credentials and history retained.");
        }
        Commands::Restore { key } => {
            store.restore_account(&key)?;
            println!("Account restored; managed profiles remain disabled.");
        }
        Commands::CrewStatus { .. }
        | Commands::OpenrouterStatus
        | Commands::HandoffExec { .. }
        | Commands::AccountExec { .. } => {
            unreachable!()
        }
        Commands::Budget { account, tokens } => {
            store.set_budget(&account, tokens)?;
            println!("Daily budget saved. Refresh before automatic routing.");
        }
        Commands::Discover { crew_dir } => {
            let (home, default) = discovery::locations()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&discovery::scan(
                    &home,
                    &crew_dir.unwrap_or(default)
                )?)?
            );
        }
        Commands::Import {
            key,
            name,
            crew_dir,
            daily_token_limit,
        } => {
            let (home, default) = discovery::locations()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&discovery::import(
                    &store,
                    &home,
                    &crew_dir.unwrap_or(default),
                    &key,
                    name.as_deref(),
                    daily_token_limit
                )?)?
            );
        }
        Commands::Chat {
            session,
            workspace,
            provider,
            prompt_file,
            client,
            approve_route,
        } => {
            let prompt = String::from_utf8(profiles::read_bounded(&prompt_file, 64 * 1024)?)
                .context("Prompt must be UTF-8 text.")?;
            let provider = provider
                .or(store.policy()?.provider_order.first().copied())
                .unwrap_or(Provider::Codex);
            let saved = conversation::load(&store, &session)?;
            let (plan, _) =
                crate::routing::preview(&store, client, provider, saved.as_ref(), &session)?;
            eprintln!(
                "[trogdor] Proposed {} · {}. {}",
                plan.provider, plan.account, plan.explanation
            );
            if (plan.requires_approval || approve_route.is_some())
                && approve_route.as_deref() != Some(plan.approval.as_str())
            {
                println!("{}", serde_json::to_string_pretty(&plan)?);
                eprintln!(
                    "[trogdor] No provider work started. Review this plan, then rerun chat with --approve-route followed by its exact approval value."
                );
                return Ok(75);
            }
            let result = conversation::turn_with_options(
                &store,
                &session,
                &workspace,
                provider,
                &prompt,
                client,
                Some(&plan.approval),
            )
            .await?;
            if let Some(handoff) = &result.handoff {
                eprintln!(
                    "[trogdor] handoff {} · {} -> {} · {} · {} prior turns · {}",
                    handoff.from_provider,
                    handoff.from_account,
                    handoff.to_provider,
                    handoff.to_account,
                    handoff.completed_turns,
                    handoff.status
                );
            }
            eprintln!(
                "[trogdor] {} · {} · context checkpoint saved",
                result.provider, result.account
            );
            println!("{}", result.response);
        }
        Commands::Route {
            provider,
            client,
            session,
            next,
        } => {
            let saved = session
                .as_ref()
                .map(|id| conversation::load(&store, id))
                .transpose()?
                .flatten();
            let (plan, _) = if next {
                crate::routing::preview_next(&store, client, provider)?
            } else {
                crate::routing::preview(
                    &store,
                    client,
                    provider,
                    saved.as_ref(),
                    session.as_deref().unwrap_or("preview"),
                )?
            };
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        Commands::ClientPolicy {
            client,
            source,
            destinations,
            block,
            confirm,
        } => {
            let p = store.update_policy(|p| {
                let mut rule = p.client_rule(client, source);
                if let Some(targets) = destinations {
                    rule.targets = targets;
                }
                if block {
                    rule.targets.clear();
                }
                if let Some(value) = confirm {
                    rule.confirm = value;
                }
                p.clients.entry(client).or_default().insert(source, rule);
                Ok(())
            })?;
            println!(
                "{}",
                serde_json::to_string_pretty(&p.client_rule(client, source))?
            );
        }
        Commands::Context {
            session,
            recover_from,
            allow_providers,
        } => {
            if let Some(providers) = allow_providers {
                conversation::approve_providers(&store, &session, providers)?;
                println!(
                    "Conversation provider approval saved. Global routing policy still applies."
                );
            } else if let Some(path) = recover_from {
                let summary = String::from_utf8(profiles::read_bounded(&path, 64 * 1024)?)
                    .context("Recovery summary must be UTF-8 text.")?;
                conversation::recover(&store, &session, &summary)?;
                println!("Recovery recorded. The interrupted request was not replayed.");
            } else {
                let saved =
                    conversation::load(&store, &session)?.context("Conversation not found.")?;
                println!("{}", serde_json::to_string_pretty(&saved)?);
            }
        }
        Commands::Add {
            provider,
            name,
            daily_token_limit,
        } => {
            let id = crate::model::normalize_account_id(&name)?;
            store.add(provider, &id, daily_token_limit)?;
            println!(
                "Created {provider} account '{id}'. Sign in with:\n{}",
                profiles::cli_command(&std::env::current_exe()?, &store.root, &["login", &id])
            );
        }
        Commands::Login { account } => {
            store.require_live()?;
            let account = store.account(&account)?;
            return crate::onboarding::run_interactive_login(&store, &account).await;
        }
        Commands::LoginExec { token } => {
            return crate::onboarding::exec_login_manifest(&store, &token).await;
        }
        Commands::VerifyAuth { account } => {
            if let Some(id) = account {
                let res = crate::onboarding::verify_account(&store, &id)?;
                println!("{}", serde_json::to_string_pretty(&res)?);
                return Ok(if res.authenticated { 0 } else { 1 });
            }
            let results = crate::onboarding::verify_all_accounts(&store)?;
            println!("{}", serde_json::to_string_pretty(&results)?);
            let all_ok = results.iter().all(|r| r.authenticated);
            return Ok(if all_ok { 0 } else { 1 });
        }
        Commands::Status { json } => {
            let s = store.snapshot(now_ms())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                println!(
                    "Trogdor · monitor {} · switch at {:.0}% · {}",
                    if s.service_running() {
                        "running"
                    } else {
                        "stopped"
                    },
                    s.policy.threshold_pct,
                    s.policy.strategy
                );
                if s.accounts.is_empty() {
                    println!(
                        "No accounts yet. Start with:\n{}",
                        profiles::cli_command(
                            &std::env::current_exe()?,
                            &store.root,
                            &["add", "codex", "personal"]
                        )
                    );
                }
                for a in s.accounts {
                    println!(
                        "{:<20} {:<7} {:<18} peak={} age={} sessions={} {}",
                        a.account.id,
                        a.account.provider,
                        a.readiness,
                        a.observation
                            .as_ref()
                            .filter(|o| !o.windows.is_empty())
                            .map(|o| format!("{:.0}%", o.pressure()))
                            .unwrap_or_else(|| "unknown".into()),
                        a.observation
                            .as_ref()
                            .map(|o| format!(
                                "{}s",
                                s.now_ms.saturating_sub(o.observed_at_ms) / 1000
                            ))
                            .unwrap_or_else(|| "never".into()),
                        a.sessions,
                        if a.active { "selected" } else { "" }
                    );
                }
            }
        }
        Commands::Monitor { once } => service::monitor(store, once).await?,
        Commands::Start => {
            service::start(&store)?;
            println!("Monitor running. It continues after the desktop closes.");
        }
        Commands::Stop => {
            service::stop(&store)?;
            println!("Monitor stopped. Running CLI processes continue.");
        }
        Commands::Refresh => {
            service::refresh(&store).await?;
            println!("Account observations refreshed.");
        }
        Commands::Policy {
            providers,
            exclude,
            threshold,
            window,
            strategy,
            stale_after,
            paused,
        } => {
            let p = store.update_policy(|p| {
                if let Some(providers) = providers {
                    p.provider_order = providers;
                }
                if let Some(excluded) = exclude {
                    p.excluded_providers = excluded;
                }
                if let Some(key) = window {
                    let value = threshold.context("A window override requires --threshold.")?;
                    p.window_thresholds.insert(key, value);
                } else if let Some(n) = threshold {
                    p.threshold_pct = n;
                }
                if let Some(s) = strategy {
                    p.strategy = s;
                }
                if let Some(s) = stale_after {
                    p.stale_after_secs = s;
                }
                if let Some(v) = paused {
                    p.paused = v;
                }
                Ok(())
            })?;
            store.reconcile(now_ms())?;
            println!("{}", serde_json::to_string_pretty(&p)?);
        }
        Commands::Switch { account } => {
            let a = store.account(&account)?;
            store.select(a.provider, Some(&account), false, now_ms())?;
            println!(
                "Selected {account} for future launches. Running sessions keep their current account."
            );
        }
        Commands::Enable { account, enabled } => {
            store.set_enabled(&account, enabled)?;
            store.reconcile(now_ms())?;
            println!("{account}: {}", if enabled { "enabled" } else { "paused" });
        }
        Commands::Run {
            provider,
            client,
            account,
            dry_run,
            wait,
            args,
        } => {
            store.require_live()?;
            anyhow::ensure!(
                store
                    .policy()?
                    .client_rule(client, provider)
                    .targets
                    .contains(&provider),
                "This client cannot launch the requested provider. Review its routing policy."
            );
            if let Some(id) = &account {
                anyhow::ensure!(
                    store.account(id)?.provider == provider,
                    "Account belongs to another provider."
                );
            }
            let mut last_wait_error = String::new();
            if wait && !store.snapshot(now_ms())?.service_running() {
                eprintln!(
                    "[trogdor] Monitor is stopped. Start it in this store so waiting can observe fresh capacity:\n{}",
                    profiles::cli_command(&std::env::current_exe()?, &store.root, &["start"])
                );
            }
            let (chosen, lease) = loop {
                let selection =
                    store.select_client(provider, account.as_deref(), client, dry_run, now_ms());
                match selection {
                    Ok(selected) => break selected,
                    Err(e) if wait && e.is::<crate::store::RouteUnavailable>() => {
                        let message = e.to_string();
                        if message != last_wait_error {
                            eprintln!("{message} Waiting for fresh capacity; Ctrl+C cancels.");
                            last_wait_error = message;
                        }
                        tokio::select! { _=tokio::signal::ctrl_c()=>return Ok(130), _=tokio::time::sleep(Duration::from_secs(5))=>{} }
                    }
                    Err(e) => {
                        eprintln!("Trogdor: {e}");
                        return Ok(if e.is::<crate::store::RouteUnavailable>() {
                            75
                        } else {
                            1
                        });
                    }
                }
            };
            if dry_run {
                println!("Would launch {provider} with account '{}'.", chosen.id);
                return Ok(0);
            }
            let lease = lease.context("No session reservation.")?;
            eprintln!(
                "[trogdor] Starting {provider} · {} for {client}. This native process stays pinned; use chat --client for reviewed context transfers.",
                chosen.id
            );
            let result = run_child(&store, &chosen, &lease, args).await;
            if store.release(&lease).is_err() {
                eprintln!("[trogdor] Session cleanup delayed; reservation will expire.");
            }
            return result;
        }
        Commands::Shim { .. }
        | Commands::Shims { .. }
        | Commands::SetupStatus { .. }
        | Commands::Uninstall { .. }
        | Commands::ResetSystem { .. } => {}
        Commands::Update { action, channel } => {
            return update_command(&store, action, channel).await;
        }
    }
    Ok(0)
}
async fn run_child(store: &Store, account: &Account, lease: &str, args: Vec<String>) -> Result<u8> {
    let mut command = std::process::Command::new(profiles::executable(account.provider)?);
    profiles::configure(&mut command, &store.root, account)?;
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let mut command = tokio::process::Command::from(command);
    let mut child = command.spawn()?;
    eprintln!(
        "[trogdor] {} · account {} · pinned for this process",
        account.provider, account.id
    );
    let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            status=child.wait()=>return Ok(status?.code().unwrap_or(1).clamp(0,255) as u8),
            _=heartbeat.tick()=>{let (s,l,a)=(store.clone(),lease.to_owned(),account.id.clone());if !matches!(tokio::task::spawn_blocking(move||s.renew_or_restore(&l,&a,now_ms())).await,Ok(Ok(()))){eprintln!("[trogdor] Session accounting delayed. Your CLI remains running.");}}
        }
    }
}

#[derive(Debug, Serialize)]
struct UpdateCheckReport {
    current: String,
    status: &'static str,
    version: Option<String>,
    tag: Option<String>,
    html_url: Option<String>,
    notes: Option<String>,
    asset: Option<String>,
    message: Option<String>,
}

struct PresentedUpdate {
    report: UpdateCheckReport,
    info: Option<crate::updater::UpdateInfo>,
}

fn rejected_update(current: &str, message: impl Into<String>) -> PresentedUpdate {
    PresentedUpdate {
        report: UpdateCheckReport {
            current: current.to_string(),
            status: "error",
            version: None,
            tag: None,
            html_url: None,
            notes: None,
            asset: None,
            message: Some(message.into()),
        },
        info: None,
    }
}

fn one_line_update_message(text: &str) -> String {
    crate::updater::public_error(&anyhow::anyhow!("{text}"))
}

fn safe_release_tag(tag: &str) -> Option<String> {
    if tag.len() <= 128
        && !tag.is_empty()
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'v' | b'V'))
    {
        Some(tag.to_string())
    } else {
        None
    }
}

fn present_update_check(
    config: &crate::updater::UpdateConfig,
    state: crate::updater::UpdateCheckState,
) -> PresentedUpdate {
    let current = config.current().to_string();
    match state {
        crate::updater::UpdateCheckState::NoPublishedRelease => PresentedUpdate {
            report: UpdateCheckReport {
                current,
                status: "no_published_release",
                version: None,
                tag: None,
                html_url: None,
                notes: None,
                asset: None,
                message: Some(crate::updater::NO_PUBLISHED_RELEASE.into()),
            },
            info: None,
        },
        crate::updater::UpdateCheckState::UpToDate => PresentedUpdate {
            report: UpdateCheckReport {
                current,
                status: "up_to_date",
                version: None,
                tag: None,
                html_url: None,
                notes: None,
                asset: None,
                message: None,
            },
            info: None,
        },
        crate::updater::UpdateCheckState::Available(info) => {
            if !config.channel().allows(&info.version) || info.version <= *config.current() {
                return rejected_update(
                    &current,
                    "Refusing to install a release that is not newer.",
                );
            }
            let expected = crate::updater::platform_asset_name(&info.version, config.target());
            if info.asset.name != expected
                || info.sums.name != crate::updater::SUMS_NAME
                || info.sums_sig.name != crate::updater::SUMS_SIG_NAME
            {
                return rejected_update(
                    &current,
                    "Release archive name is not the expected platform asset.",
                );
            }
            let html_url = match crate::updater::validate_release_page_url(&info.html_url, config) {
                Ok(url) => url,
                Err(err) => {
                    return rejected_update(&current, crate::updater::public_error(&err));
                }
            };
            let version = info.version.to_string();
            let notes = crate::updater::sanitize_release_notes(&info.notes);
            let notes = if notes.trim().is_empty() {
                None
            } else {
                Some(notes)
            };
            PresentedUpdate {
                report: UpdateCheckReport {
                    current,
                    status: "available",
                    tag: safe_release_tag(&info.tag),
                    version: Some(version),
                    html_url: Some(html_url),
                    notes,
                    asset: Some(expected),
                    message: None,
                },
                info: Some(*info),
            }
        }
        crate::updater::UpdateCheckState::Error(message) => {
            rejected_update(&current, one_line_update_message(&message))
        }
        crate::updater::UpdateCheckState::Idle
        | crate::updater::UpdateCheckState::Checking
        | crate::updater::UpdateCheckState::Installing
        | crate::updater::UpdateCheckState::ReadyToRelaunch => {
            rejected_update(&current, "Update check failed.")
        }
    }
}

fn check_not_demo(dir: &std::path::Path) -> Result<()> {
    if dir.join("state.sqlite3").exists() {
        Store::open(dir)?.require_live()?;
    }
    Ok(())
}

fn maestro_shims_apply(
    home: &std::path::Path,
    maestro_dir: &std::path::Path,
    action: &MaestroShimsAction,
) -> Result<crate::maestro::MaestroShimStatus> {
    match action {
        MaestroShimsAction::Status { .. } => {
            crate::maestro::detect_maestro_shim_status(home, maestro_dir)
        }
        MaestroShimsAction::Enable => crate::maestro::enable_maestro_shims(home, maestro_dir),
        MaestroShimsAction::Disable => crate::maestro::disable_maestro_shims(home, maestro_dir),
        MaestroShimsAction::Agents { .. } | MaestroShimsAction::ClearRoute { .. } => {
            anyhow::bail!("Maestro fleet actions do not mutate provider customPath config.")
        }
    }
}

fn report_maestro_agents(fleet: &crate::maestro::MaestroFleetSnapshot, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(fleet)?);
        return Ok(());
    }
    println!(
        "Maestro fleet: installed={} running={} configured={} busy={} active_24h={}",
        fleet.maestro_installed,
        fleet.maestro_running,
        fleet.total_configured,
        fleet.running_count,
        fleet.active_recent_count,
    );
    for agent in &fleet.agents {
        let state = match (agent.busy, agent.in_flight_pid) {
            (true, Some(pid)) => format!("busy(pid={pid})"),
            (true, None) => "busy".to_string(),
            (false, _) => "idle".to_string(),
        };
        let route = match agent.route_source {
            crate::maestro::MaestroRouteSource::PinnedAgent => "pinned",
            crate::maestro::MaestroRouteSource::ProviderDefault => "default",
            crate::maestro::MaestroRouteSource::NativeProfile => "native",
            crate::maestro::MaestroRouteSource::Unsupported => "unsupported",
        };
        let account = agent.bound_account_label.as_deref().unwrap_or("-");
        println!(
            "  {:<24}  {:<12}  {:<14}  {:<8}  {:<20}  turns={}/{} shim={}",
            agent.name,
            agent.tool_type,
            state,
            route,
            account,
            agent.stats.turns_24h,
            agent.stats.total_turns,
            agent.shim_turns,
        );
    }
    for warning in &fleet.warnings {
        println!("Warning: {warning}");
    }
    Ok(())
}

fn maestro_rollover_detail(rollover: crate::maestro::MaestroRolloverSupport) -> String {
    match rollover {
        crate::maestro::MaestroRolloverSupport::NativeHandshake => {
            format!("{} (MAESTRO_SESSION_ROLLOVER)", rollover.label())
        }
        crate::maestro::MaestroRolloverSupport::ShimAliasingFallback => {
            format!("{} (stock Maestro — no resume warning)", rollover.label())
        }
        crate::maestro::MaestroRolloverSupport::Unknown => rollover.label().to_string(),
    }
}

fn detect_rollover_for_status(
    status: &crate::maestro::MaestroShimStatus,
) -> crate::maestro::MaestroRolloverSupport {
    if status.connection == crate::maestro::MaestroConnection::NotInstalled {
        crate::maestro::MaestroRolloverSupport::Unknown
    } else {
        crate::maestro::detect_maestro_rollover_support()
    }
}

fn maestro_status_json(
    status: &crate::maestro::MaestroShimStatus,
    rollover: crate::maestro::MaestroRolloverSupport,
) -> serde_json::Value {
    let tools: Vec<_> = status
        .tools
        .iter()
        .map(|tool| {
            let (state, custom_path) = match &tool.state {
                crate::maestro::ToolWireState::Unavailable => ("unavailable", None),
                crate::maestro::ToolWireState::Unset => ("unset", None),
                crate::maestro::ToolWireState::Shimmed => ("shimmed", None),
                crate::maestro::ToolWireState::Other(path) => ("other", Some(path.clone())),
                crate::maestro::ToolWireState::Invalid => ("invalid", None),
            };
            serde_json::json!({
                "tool": tool.tool.binary_name(),
                "tool_type": tool.tool_type,
                "state": state,
                "custom_path": custom_path,
            })
        })
        .collect();
    serde_json::json!({
        "connection": crate::maestro::connection_slug(status.connection),
        "pill": crate::maestro::connection_pill(status.connection),
        "rollover_mode": rollover.slug(),
        "rollover_label": rollover.label(),
        "maestro_dir": status.maestro_dir,
        "config_path": status.config_path,
        "shims_dir": status.shims_dir,
        "tools": tools,
    })
}

fn wire_label(state: &crate::maestro::ToolWireState) -> String {
    match state {
        crate::maestro::ToolWireState::Unavailable => "unavailable".into(),
        crate::maestro::ToolWireState::Unset => "unset".into(),
        crate::maestro::ToolWireState::Shimmed => "shim".into(),
        crate::maestro::ToolWireState::Invalid => "invalid".into(),
        crate::maestro::ToolWireState::Other(path) => {
            let flat: String = path
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            format!("other: {flat}")
        }
    }
}

fn format_maestro_shims_report(
    action: &MaestroShimsAction,
    status: &crate::maestro::MaestroShimStatus,
    rollover: crate::maestro::MaestroRolloverSupport,
) -> String {
    let mut lines = Vec::new();
    match action {
        MaestroShimsAction::Enable => {
            lines.push("Connected Maestro provider paths to ~/.trogdor/shims.".to_string());
        }
        MaestroShimsAction::Disable => {
            lines.push("Removed Trogdor shim paths from Maestro.".to_string());
        }
        MaestroShimsAction::Status { .. }
        | MaestroShimsAction::Agents { .. }
        | MaestroShimsAction::ClearRoute { .. } => {}
    }
    lines.push(format!(
        "Maestro directory: {}",
        status.maestro_dir.display()
    ));
    let pill = crate::maestro::connection_pill(status.connection);
    if status.connection == crate::maestro::MaestroConnection::Partial {
        lines.push(format!("Status: {pill} (partial)"));
    } else {
        lines.push(format!("Status: {pill}"));
    }
    if status.connection != crate::maestro::MaestroConnection::NotInstalled {
        lines.push(format!("Rollover: {}", maestro_rollover_detail(rollover)));
    }
    for tool in &status.tools {
        lines.push(format!(
            "  {:<8}  {:<12}  {}",
            tool.tool.binary_name(),
            tool.tool_type,
            wire_label(&tool.state)
        ));
    }
    lines.push(
        "New Maestro turns use Trogdor's system default. Already-running agents stay pinned."
            .to_string(),
    );
    lines.join("\n")
}

fn report_maestro_shims(
    action: &MaestroShimsAction,
    status: &crate::maestro::MaestroShimStatus,
) -> Result<()> {
    let rollover = detect_rollover_for_status(status);
    if matches!(action, MaestroShimsAction::Status { json: true }) {
        println!(
            "{}",
            serde_json::to_string_pretty(&maestro_status_json(status, rollover))?
        );
        return Ok(());
    }
    println!("{}", format_maestro_shims_report(action, status, rollover));
    Ok(())
}

fn setup_path_state_label(state: &crate::shim::PathResolutionState) -> String {
    match state {
        crate::shim::PathResolutionState::Shimmed => "shimmed".to_string(),
        crate::shim::PathResolutionState::Shadowed(path) => format!("shadowed:{}", path.display()),
        crate::shim::PathResolutionState::NotInstalled => "not_installed".to_string(),
    }
}

fn setup_status_command(data_dir: &std::path::Path, json: bool) -> Result<u8> {
    let state = crate::setup_wizard::read_setup_state_at_data_dir(data_dir)?;
    let scan = crate::setup_wizard::scan_environment_at_data_dir(data_dir);
    let auto_launch =
        crate::setup_wizard::should_auto_launch_wizard_at_data_dir(data_dir, false, false);

    if json {
        let harnesses: Vec<_> = scan
            .harnesses
            .iter()
            .map(|item| {
                serde_json::json!({
                    "tool": item.tool.provider_key(),
                    "display_name": item.display_name,
                    "binary_name": item.binary_name,
                    "detected_path": item.detected_path,
                    "state": setup_path_state_label(&item.state),
                    "active_default": item.active_default,
                })
            })
            .collect();
        let shim_status = scan.shim_status.as_ref().map(|status| {
            serde_json::json!({
                "master": format!("{:?}", status.master),
                "shims_dir": status.shims_dir,
                "path_snippet": status.path_snippet,
                "reload_snippet": status.reload_snippet,
                "path_diagnostic": status.path_diagnostic,
                "defaults_error": status.defaults_error,
            })
        });
        let maestro_status = scan
            .maestro_status
            .as_ref()
            .map(|status| maestro_status_json(status, detect_rollover_for_status(status)));
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "setup_state": state,
                "auto_launch_wizard": auto_launch,
                "posix_shims_supported": scan.posix_shims_supported,
                "home_dir": scan.home_dir,
                "crew_detected": scan.crew_detected,
                "maestro_detected": scan.maestro_detected,
                "maestro_shims_enabled": scan.maestro_shims_enabled,
                "shell_reload_hint": scan.shell_reload_hint,
                "shim_status": shim_status,
                "maestro_status": maestro_status,
                "harnesses": harnesses,
                "discovery": scan.discovery,
            }))?
        );
        return Ok(0);
    }

    let wizard_summary = match &state {
        None => "pending (first run)".to_string(),
        Some(s) if s.completed_at_ms.is_some() => format!(
            "completed (step {}, shims={}, maestro={})",
            s.last_step, s.shims_configured, s.maestro_configured
        ),
        Some(s) if s.skipped_at_ms.is_some() => format!("skipped (step {})", s.last_step),
        Some(s) => format!("in progress (step {})", s.last_step),
    };
    println!("Trogdor Setup Status");
    println!("  Wizard: {}", wizard_summary);
    println!(
        "  POSIX shims supported: {}",
        if scan.posix_shims_supported {
            "yes"
        } else {
            "no (Windows native per-launch isolation)"
        }
    );
    if let Some(home) = &scan.home_dir {
        println!("  Home directory: {}", home.display());
    }
    println!(
        "  Crew detected: {}",
        if scan.crew_detected { "yes" } else { "no" }
    );
    println!(
        "  Maestro: {}",
        if scan.maestro_shims_enabled {
            "detected (shims connected)"
        } else if scan.maestro_detected {
            "detected (not connected)"
        } else {
            "not detected"
        }
    );
    if let Some(status) = &scan.shim_status {
        println!("  Shim master state: {:?}", status.master);
        if let Some(diag) = &status.path_diagnostic {
            println!("  PATH diagnostic: {diag}");
        }
    }
    println!("  Shell reload hint: {}", scan.shell_reload_hint);
    println!("Harnesses:");
    for item in &scan.harnesses {
        let bin_display = item
            .detected_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found".to_string());
        let default_display = item.active_default.as_deref().unwrap_or("Native default");
        println!(
            "  {:<12} ({:<6})  {:<14}  default={:<18}  bin={}",
            item.display_name,
            item.binary_name,
            setup_path_state_label(&item.state),
            default_display,
            bin_display
        );
    }
    Ok(0)
}

fn uninstall_command(
    data_dir: &std::path::Path,
    dry_run: bool,
    purge_defaults: bool,
    purge_data: bool,
    yes: bool,
    json: bool,
) -> Result<u8> {
    if purge_data && !dry_run && !yes {
        anyhow::bail!(
            "Refusing destructive --purge-data without --yes. Preview with --dry-run or rerun with --purge-data --yes."
        );
    }
    let opts = crate::setup_wizard::UninstallOptions {
        dry_run,
        purge_defaults,
        purge_data,
        stop_monitor: true,
    };
    if dry_run {
        let plan = crate::setup_wizard::plan_uninstall_at_data_dir(data_dir, opts);
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "dry_run": true,
                    "steps": plan.steps,
                    "preserves_note": plan.preserves_note,
                    "manual_app_removal_hint": plan.manual_app_removal_hint,
                }))?
            );
        } else {
            println!("Trogdor Uninstall Plan (dry run — nothing modified):");
            for step in &plan.steps {
                let marker = if step.will_modify { "change" } else { "skip  " };
                println!("  [{marker}] {}: {}", step.label, step.detail);
            }
            println!("Note: {}", plan.preserves_note);
            println!("App removal: {}", plan.manual_app_removal_hint);
        }
        return Ok(0);
    }

    let outcome = crate::setup_wizard::execute_uninstall_at_data_dir(data_dir, opts)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!("Trogdor clean revert complete:");
        for item in &outcome.reverted {
            println!("  [reverted] {item}");
        }
        for item in &outcome.skipped {
            println!("  [skipped ] {item}");
        }
        for warning in &outcome.warnings {
            println!("  [warning ] {warning}");
        }
        if let Some(reload) = &outcome.shell_reload_hint {
            println!("Reload your shell: {reload}");
        }
        println!("App removal: {}", outcome.manual_app_removal_hint);
    }
    Ok(0)
}

fn reset_system_command(
    data_dir: &std::path::Path,
    dry_run: bool,
    remove_extra_profiles: bool,
    remove_extra_keychain: bool,
    yes: bool,
    json: bool,
) -> Result<u8> {
    if !dry_run && !yes {
        anyhow::bail!(
            "Refusing reset-system without --yes. Preview safely with `trogdor reset-system --dry-run` or rerun with `--yes`."
        );
    }
    let opts = crate::setup_wizard::ResetSystemOptions {
        dry_run,
        remove_extra_profiles,
        remove_extra_keychain,
        stop_monitor: true,
        allow_active_desktop: false,
    };
    if dry_run {
        let plan = crate::setup_wizard::plan_reset_system_at_data_dir(data_dir, opts);
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "dry_run": true,
                    "steps": plan.steps,
                    "extra_profiles": plan.extra_profiles,
                    "keychain_services": plan.keychain_services,
                    "preserves_note": plan.preserves_note,
                }))?
            );
        } else {
            println!("Trogdor Reset System Plan (dry run — nothing modified):");
            for step in &plan.steps {
                let marker = if step.will_modify { "change" } else { "skip  " };
                println!("  [{marker}] {}: {}", step.label, step.detail);
            }
            println!("Preserved: {}", plan.preserves_note);
        }
        return Ok(0);
    }

    let outcome = crate::setup_wizard::execute_reset_system_at_data_dir(data_dir, opts)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!("Trogdor system reset complete:");
        for item in &outcome.reverted {
            println!("  [reset  ] {item}");
        }
        for item in &outcome.skipped {
            println!("  [skipped] {item}");
        }
        for warning in &outcome.warnings {
            println!("  [warning] {warning}");
        }
        if let Some(reload) = &outcome.shell_reload_hint {
            println!("Reload your shell: {reload}");
        }
        println!("Next: {}", outcome.next_step_hint);
    }
    Ok(0)
}

fn print_update_check(report: &UpdateCheckReport) {
    match report.status {
        "up_to_date" => println!("Trogdor {} is up to date.", report.current),
        "available" => {
            println!(
                "Update {} is available.",
                report.version.as_deref().unwrap_or("unknown")
            );
            if let Some(url) = &report.html_url {
                println!("Release page: {url}");
            }
            if let Some(notes) = &report.notes {
                println!("Release notes:");
                println!("{notes}");
            }
        }
        _ => {
            if let Some(message) = &report.message {
                println!("{message}");
            } else {
                println!("Update check failed.");
            }
        }
    }
}

fn confirm_install(version: &str) -> Result<bool> {
    eprintln!(
        "Install Trogdor {version}? A signed macOS app in an approved location is replaced in place. Otherwise the verified archive is saved in this data directory. [y/N]"
    );
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let answer = line.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

async fn update_command(
    store: &Store,
    action: UpdateAction,
    channel: Option<crate::updater::UpdateChannel>,
) -> Result<u8> {
    store.require_live()?;
    if matches!(action, UpdateAction::Install { yes: false }) && !std::io::stdin().is_terminal() {
        anyhow::bail!("Pass --yes to install an update without a prompt.");
    }
    let channel = match channel {
        Some(channel) => channel,
        None => store.desktop_preferences()?.update_channel,
    };
    let config = crate::updater::UpdateConfig::builtin().with_channel(channel);
    let state = crate::updater::check_for_updates(&config).await;
    let presented = present_update_check(&config, state);
    let failed = presented.report.status == "error";
    match action {
        UpdateAction::Check { json } => {
            if json {
                println!("{}", serde_json::to_string_pretty(&presented.report)?);
            } else {
                print_update_check(&presented.report);
            }
            Ok(if failed { 1 } else { 0 })
        }
        UpdateAction::Install { yes } => {
            print_update_check(&presented.report);
            let Some(info) = presented.info else {
                return Ok(if failed { 1 } else { 0 });
            };
            let version = presented
                .report
                .version
                .as_deref()
                .unwrap_or("this release");
            if !yes && !confirm_install(version)? {
                println!("Update not installed.");
                return Ok(0);
            }
            match crate::updater::download_and_stage_update(&config, &info, &store.root).await {
                Ok(crate::updater::InstallOutcome::ReadyToRelaunch) => {
                    println!("Update installed. Relaunch Trogdor to finish.");
                    Ok(0)
                }
                Ok(crate::updater::InstallOutcome::NeedsManualInstall {
                    verified_archive,
                    release_page,
                }) => {
                    println!("Verified archive saved to:");
                    println!("{}", verified_archive.display());
                    println!("Open the release page to install it:");
                    println!("{release_page}");
                    Ok(0)
                }
                Err(err) => anyhow::bail!("{}", crate::updater::public_error(&err)),
            }
        }
    }
}

#[cfg(test)]
mod update_cli_tests {
    use super::*;

    fn info(
        html_url: &str,
        notes: &str,
        asset_name: &str,
        version: &str,
    ) -> crate::updater::UpdateInfo {
        crate::updater::UpdateInfo {
            version: crate::updater::SemVer::parse(version).unwrap(),
            tag: format!("v{version}"),
            html_url: html_url.into(),
            notes: notes.into(),
            asset: crate::updater::UpdateAsset {
                name: asset_name.into(),
                url: "https://objects.githubusercontent.com/secret-not-for-display".into(),
                size: 10,
            },
            sums: crate::updater::UpdateAsset {
                name: crate::updater::SUMS_NAME.into(),
                url: "https://github.com/not-printed".into(),
                size: 10,
            },
            sums_sig: crate::updater::UpdateAsset {
                name: crate::updater::SUMS_SIG_NAME.into(),
                url: "https://github.com/not-printed-sig".into(),
                size: 10,
            },
        }
    }

    #[test]
    fn update_report_keeps_download_urls_and_hostile_pages_out_of_the_result() {
        let config = crate::updater::UpdateConfig::builtin();
        let current = config.current().to_string();
        let up = present_update_check(&config, crate::updater::UpdateCheckState::UpToDate);
        assert_eq!(up.report.status, "up_to_date");
        assert_eq!(up.report.current, current);
        assert!(up.info.is_none());
        let absent = present_update_check(
            &config,
            crate::updater::UpdateCheckState::NoPublishedRelease,
        );
        assert_eq!(absent.report.status, "no_published_release");
        assert!(absent.info.is_none() && absent.report.version.is_none());
        assert!(absent.report.message.unwrap().contains("No public release"));

        let page = format!(
            "https://github.com/{}/{}/releases/tag/v9.9.9",
            config.owner(),
            config.repo()
        );
        let asset = crate::updater::platform_asset_name(
            &crate::updater::SemVer::parse("9.9.9").unwrap(),
            config.target(),
        );
        let good = present_update_check(
            &config,
            crate::updater::UpdateCheckState::Available(Box::new(info(
                &page,
                "hello\u{1b}[31mred",
                &asset,
                "9.9.9",
            ))),
        );
        assert_eq!(good.report.status, "available");
        assert_eq!(good.report.html_url.as_deref(), Some(page.as_str()));
        assert_eq!(good.report.notes.as_deref(), Some("hellored"));
        assert!(good.info.is_some());
        let rendered = serde_json::to_string(&good.report).unwrap();
        assert!(!rendered.contains("objects.githubusercontent"));
        assert!(!rendered.contains("secret-not-for-display"));
        assert!(!rendered.contains('\u{1b}'));

        for raw in [
            "http://evil.example/rel",
            "file:///tmp/app",
            "https://evil.example/openasocket/Trogdor/releases/v9",
            "https://github.com/other/repo/releases/tag/v9.9.9",
        ] {
            let bad = present_update_check(
                &config,
                crate::updater::UpdateCheckState::Available(Box::new(info(
                    raw, "notes", &asset, "9.9.9",
                ))),
            );
            assert_eq!(bad.report.status, "error", "{raw}");
            assert!(bad.info.is_none());
            assert!(bad.report.html_url.is_none());
            let body = serde_json::to_string(&bad.report).unwrap();
            assert!(!body.contains("evil.example"), "{raw}");
            assert!(!body.contains("file:"), "{raw}");
        }

        let stale = present_update_check(
            &config,
            crate::updater::UpdateCheckState::Available(Box::new(info(
                &page, "old", &asset, "0.0.1",
            ))),
        );
        assert_eq!(stale.report.status, "error");
        assert!(stale.info.is_none());

        let hostile = present_update_check(
            &config,
            crate::updater::UpdateCheckState::Error("\u{1b}[2Jboom\nsecond".into()),
        );
        assert_eq!(hostile.report.status, "error");
        assert_eq!(hostile.report.message.as_deref(), Some("boom second"));
    }
}

#[cfg(test)]
mod maestro_cli_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn maestro_shim_subcommands_parse() {
        let status =
            Cli::try_parse_from(["trogdor", "shims", "maestro", "status", "--json"]).unwrap();
        assert!(matches!(
            status.command,
            Commands::Shims {
                action: ShimsAction::Maestro {
                    action: MaestroShimsAction::Status { json: true }
                }
            }
        ));
        let enable = Cli::try_parse_from(["trogdor", "shims", "maestro", "enable"]).unwrap();
        assert!(matches!(
            enable.command,
            Commands::Shims {
                action: ShimsAction::Maestro {
                    action: MaestroShimsAction::Enable
                }
            }
        ));
        let disable = Cli::try_parse_from(["trogdor", "shims", "maestro", "disable"]).unwrap();
        assert!(matches!(
            disable.command,
            Commands::Shims {
                action: ShimsAction::Maestro {
                    action: MaestroShimsAction::Disable
                }
            }
        ));
        let agents =
            Cli::try_parse_from(["trogdor", "shims", "maestro", "agents", "--json"]).unwrap();
        assert!(matches!(
            agents.command,
            Commands::Shims {
                action: ShimsAction::Maestro {
                    action: MaestroShimsAction::Agents { json: true }
                }
            }
        ));
        let clear_route =
            Cli::try_parse_from(["trogdor", "shims", "maestro", "clear-route", "agent-123"])
                .unwrap();
        assert!(matches!(
            clear_route.command,
            Commands::Shims {
                action: ShimsAction::Maestro {
                    action: MaestroShimsAction::ClearRoute { agent_id }
                }
            } if agent_id == "agent-123"
        ));
    }

    #[test]
    fn demo_store_blocks_maestro_shim_commands() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert!(check_not_demo(dir.path()).is_ok());
        crate::service::seed_demo(&store).unwrap();
        let err = check_not_demo(dir.path()).unwrap_err();
        assert!(err.to_string().contains("demonstration store"), "{err}");
    }

    #[test]
    fn default_maestro_dir_matches_the_live_macos_store() {
        let home = PathBuf::from("/Users/demo");
        let dir = crate::maestro::default_maestro_dir(&home);
        #[cfg(target_os = "macos")]
        assert_eq!(
            dir,
            PathBuf::from("/Users/demo/Library/Application Support/maestro")
        );
        #[cfg(not(target_os = "macos"))]
        assert!(dir.ends_with("maestro"));
    }

    #[test]
    fn missing_maestro_status_json_names_gemini_cli() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let maestro = root.path().join("maestro");
        std::fs::create_dir_all(&home).unwrap();
        let status = crate::maestro::detect_maestro_shim_status(&home, &maestro).unwrap();
        assert_eq!(
            detect_rollover_for_status(&status),
            crate::maestro::MaestroRolloverSupport::Unknown
        );
        let json = maestro_status_json(&status, crate::maestro::MaestroRolloverSupport::Unknown);
        assert_eq!(json["connection"], "not_installed");
        assert_eq!(json["pill"], "Maestro not found");
        assert_eq!(json["rollover_mode"], "unknown");
        assert_eq!(json["rollover_label"], "Unknown (runtime-detected)");
        let tools = json["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);
        assert!(tools.iter().any(|tool| {
            tool["tool"] == "gemini"
                && tool["tool_type"] == "gemini-cli"
                && tool["state"] == "unavailable"
        }));

        for rollover in [
            crate::maestro::MaestroRolloverSupport::NativeHandshake,
            crate::maestro::MaestroRolloverSupport::ShimAliasingFallback,
            crate::maestro::MaestroRolloverSupport::Unknown,
        ] {
            let rendered = format_maestro_shims_report(
                &MaestroShimsAction::Status { json: false },
                &status,
                rollover,
            );
            assert!(rendered.contains("Status: Maestro not found"), "{rendered}");
            assert!(
                !rendered.contains("Rollover:"),
                "NotInstalled state should omit Rollover line: {rendered}"
            );
        }
    }

    #[test]
    fn maestro_status_reports_all_rollover_modes_in_text_and_json() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let maestro = root.path().join("maestro");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&maestro).unwrap();
        let status = crate::maestro::detect_maestro_shim_status(&home, &maestro).unwrap();
        assert_ne!(
            status.connection,
            crate::maestro::MaestroConnection::NotInstalled
        );

        let cases = [
            (
                crate::maestro::MaestroRolloverSupport::NativeHandshake,
                "native_handshake",
                "Native handshake",
                "Rollover: Native handshake (MAESTRO_SESSION_ROLLOVER)",
            ),
            (
                crate::maestro::MaestroRolloverSupport::ShimAliasingFallback,
                "shim_aliasing_fallback",
                "Shim aliasing fallback",
                "Rollover: Shim aliasing fallback (stock Maestro — no resume warning)",
            ),
            (
                crate::maestro::MaestroRolloverSupport::Unknown,
                "unknown",
                "Unknown (runtime-detected)",
                "Rollover: Unknown (runtime-detected)",
            ),
        ];

        for (mode, expected_slug, expected_label, expected_line) in cases {
            let json = maestro_status_json(&status, mode);
            assert_eq!(json["connection"], "disconnected");
            assert_eq!(json["pill"], "Not connected");
            assert_eq!(json["rollover_mode"], expected_slug);
            assert_eq!(json["rollover_label"], expected_label);
            assert!(json["maestro_dir"].is_string());
            assert!(json["config_path"].is_string());
            assert!(json["shims_dir"].is_string());
            assert_eq!(json["tools"].as_array().unwrap().len(), 5);

            let rendered = format_maestro_shims_report(
                &MaestroShimsAction::Status { json: false },
                &status,
                mode,
            );
            assert!(
                rendered.lines().any(|line| line == expected_line),
                "expected `{expected_line}` in:\n{rendered}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn maestro_cli_enable_and_disable_round_trip_on_a_temp_store() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let home = base.join("home");
        let maestro = base.join("maestro");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&maestro).unwrap();
        let bin = home.join("bin").join("trogdor");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        crate::shim::install_shims(&home, &bin, None, &[]).unwrap();

        let enabled = maestro_shims_apply(&home, &maestro, &MaestroShimsAction::Enable).unwrap();
        assert_eq!(
            enabled.connection,
            crate::maestro::MaestroConnection::Connected
        );
        let again = maestro_shims_apply(&home, &maestro, &MaestroShimsAction::Enable).unwrap();
        assert_eq!(
            again.connection,
            crate::maestro::MaestroConnection::Connected
        );
        let disabled = maestro_shims_apply(&home, &maestro, &MaestroShimsAction::Disable).unwrap();
        assert_eq!(
            disabled.connection,
            crate::maestro::MaestroConnection::Disconnected
        );
    }
}
#[test]
fn update_channel_flag_works_before_or_after_the_subcommand() {
    for args in [
        vec!["trogdor", "update", "--channel", "rc", "check", "--json"],
        vec!["trogdor", "update", "install", "--yes", "--channel", "rc"],
    ] {
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Update {
                channel: Some(crate::updater::UpdateChannel::Rc),
                ..
            }
        ));
    }
    assert!(Cli::try_parse_from(["trogdor", "update", "check", "--channel", "beta"]).is_err());
}

#[test]
fn setup_status_and_uninstall_subcommands_parse() {
    let status = Cli::try_parse_from(["trogdor", "setup-status", "--json"]).unwrap();
    assert!(matches!(
        status.command,
        Commands::SetupStatus { json: true }
    ));

    let uninstall = Cli::try_parse_from([
        "trogdor",
        "uninstall",
        "--dry-run",
        "--purge-defaults",
        "--purge-data",
        "--yes",
        "--json",
    ])
    .unwrap();
    assert!(matches!(
        uninstall.command,
        Commands::Uninstall {
            dry_run: true,
            purge_defaults: true,
            purge_data: true,
            yes: true,
            json: true,
        }
    ));

    let reset = Cli::try_parse_from([
        "trogdor",
        "reset-system",
        "--dry-run",
        "--keep-extra-profiles",
        "--keep-keychain",
        "--yes",
        "--json",
    ])
    .unwrap();
    assert!(matches!(
        reset.command,
        Commands::ResetSystem {
            dry_run: true,
            keep_extra_profiles: true,
            keep_keychain: true,
            yes: true,
            json: true,
        }
    ));
}
