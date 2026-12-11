# Installing, Setting Up, and Uninstalling Trogdor

Trogdor ships a native desktop app (`trogdor-desktop`) and CLI (`trogdor`) for macOS, Linux, and Windows. Release artifacts and `SHA256SUMS` are published on [GitHub Releases](https://github.com/openasocket/Trogdor/releases). When a prebuilt release archive is not published for your target version or platform, build and package locally from source using the commands in [README.md](../README.md#installation).

> **Installer archive vs. in-app updater archive:** On every platform, Trogdor's in-app updater downloads `trogdor-<version>-<os>-<arch>.tar.gz` and verifies it against `SHA256SUMS`. For manual first-time installation, use the platform package below (`.dmg` on macOS, `.tar.gz` on Linux, `.zip` on Windows).

---

## macOS

### Install from the DMG

1. Download `Trogdor-<version>-macos-<arch>.dmg` from GitHub Releases (`arm64` for Apple Silicon; `x86_64` for Intel when available).
2. Double-click the `.dmg` to mount it.
3. Drag **`Trogdor.app`** onto the **`Applications`** shortcut inside the disk image.
4. Launch **Trogdor** from Applications. On first launch in Trogdor standalone mode, Trogdor automatically opens the [4-step Setup Wizard](#first-run-4-step-setup-wizard) (if Crew is detected on the machine, **Crew mode** starts **ON**; switch **Crew mode OFF** to open the Setup Wizard).

### Using the bundled CLI

`Trogdor.app` ships the `trogdor` CLI inside the bundle at:

```sh
/Applications/Trogdor.app/Contents/MacOS/trogdor
```

`trogdor-desktop` accepts the same CLI subcommands. To put `trogdor` directly on your terminal `PATH`, link it into `~/.local/bin` (or another directory on your `PATH`):

```sh
mkdir -p ~/.local/bin
ln -sf /Applications/Trogdor.app/Contents/MacOS/trogdor ~/.local/bin/trogdor
```

> Building from source with `python3 scripts/bundle-macos.py ... --install` installs `Trogdor.app` into `~/Applications` and creates the `~/.local/bin/trogdor` symlink automatically. A Homebrew Cask template is also provided at [`packaging/homebrew/trogdor.rb`](../packaging/homebrew/trogdor.rb) (not a live tap).

### Uninstall on macOS

1. Revert shims, shell `PATH` blocks, Maestro provider overrides, and the background monitor:
   - **CLI:** run `trogdor uninstall` (preview first with `trogdor uninstall --dry-run`), or
   - **In-app:** open **Settings → System shims** → **Clean uninstall (revert system changes)** → **Preview clean uninstall** → optional **Also clear saved default accounts** → **Confirm clean revert** (preserves Trogdor's data store; `--purge-data --yes` is CLI-only).
2. Quit Trogdor and move `Trogdor.app` from `/Applications` (or `~/Applications`) to the Trash.
3. If you created a CLI symlink, remove `~/.local/bin/trogdor`.
4. Reload any open terminal tabs (for example, `source ~/.zshrc`).

---

## Linux

### Install from the release archive

1. Download `trogdor-<version>-linux-x86_64.tar.gz` from GitHub Releases.
2. Extract it and run the bundled installer:

```sh
mkdir -p trogdor-release
tar -xzf trogdor-<version>-linux-x86_64.tar.gz -C trogdor-release
cd trogdor-release
./install.sh
```

By default, `./install.sh` installs into `~/.local`:

- `bin/trogdor-desktop` and `bin/trogdor`
- `share/applications/dev.trogdor.Trogdor.desktop`
- Hicolor application icons (`64x64`, `128x128`, `256x256`, `512x512`, `1024x1024`) under `share/icons/hicolor/`
- Uninstaller copy at `~/.local/share/trogdor/uninstall.sh`
- Refreshes the desktop and icon caches when `update-desktop-database` / `gtk-update-icon-cache` are present
- If `~/.local/bin` is not already on `PATH`, appends an idempotent `# >>> trogdor bin >>>` / `# <<< trogdor bin <<<` block to existing shell RC files (`~/.bashrc`, `~/.zshrc`, `~/.profile`)

Supported flags for `./install.sh`:

| Flag | Purpose |
| --- | --- |
| `--prefix DIR` | Install into a custom absolute prefix instead of `~/.local` |
| `--source DIR` | Directory containing `bin/` and `share/` (defaults to the script directory) |
| `--no-path` | Skip modifying `~/.bashrc`, `~/.zshrc`, and `~/.profile` |

Open a new terminal (or `source` your shell RC) to use `trogdor` on `PATH`, then launch **Trogdor** from your application menu or by running `trogdor-desktop`. On first launch in Trogdor standalone mode, Trogdor automatically opens the [4-step Setup Wizard](#first-run-4-step-setup-wizard) (if Crew is detected, **Crew mode** starts **ON**; switch **Crew mode OFF** to open the wizard).

### Uninstall on Linux

Run the installed uninstaller (or `packaging/uninstall-linux.sh` from a source checkout):

```sh
~/.local/share/trogdor/uninstall.sh
```

What `uninstall.sh` does:

1. Runs `trogdor uninstall --yes` (if `trogdor` is present) to stop the background monitor and cleanly revert PATH shims and Maestro overrides.
2. Removes `trogdor-desktop`, `trogdor`, `dev.trogdor.Trogdor.desktop`, the hicolor icons, and `~/.local/share/trogdor/uninstall.sh`.
3. Strips the `# >>> trogdor bin >>>` PATH block from `~/.bashrc`, `~/.zshrc`, and `~/.profile` (unless `--no-path` is passed).
4. **Preserves Trogdor user data and credentials** (`$XDG_DATA_HOME/trogdor`, `$XDG_CONFIG_HOME/trogdor`, `$XDG_CACHE_HOME/trogdor`) by default. Pass `--purge-data` to delete those Trogdor directories as well. Native provider profiles are never touched.

Supported flags: `--prefix DIR`, `--no-path`, `--purge-data`.

---

## Windows

### Install from the release zip

1. Download `trogdor-<version>-windows-x86_64.zip` from GitHub Releases.
2. Extract the archive to a folder, open PowerShell in that folder, and run:

```powershell
.\install.ps1
```

If PowerShell's execution policy blocks local scripts, run:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1
```

By default, `install.ps1` performs a per-user install (no administrator elevation required):

- Copies `trogdor-desktop.exe`, `trogdor.exe`, `Trogdor.ico`, and `uninstall.ps1` into `%LOCALAPPDATA%\Trogdor`
- Adds `%LOCALAPPDATA%\Trogdor` to your User `PATH` (open a new terminal to use `trogdor`)
- Creates a Start Menu shortcut (`Trogdor.lnk`)
- Registers an uninstall entry at `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Trogdor` so Trogdor appears in **Windows Settings → Apps → Installed Apps**

Supported parameters for `install.ps1`:

| Parameter | Purpose |
| --- | --- |
| `-InstallDir <path>` | Install into a custom absolute directory instead of `%LOCALAPPDATA%\Trogdor` |
| `-SourceDir <path>` | Directory containing the extracted binaries (defaults to the script folder) |
| `-DisplayVersion <version>` | Override the version string recorded in Windows Installed Apps metadata |
| `-NoPath` | Skip modifying the User `PATH` |
| `-NoStartMenu` | Skip creating the Start Menu shortcut |

Launch **Trogdor** from the Start Menu or run `trogdor-desktop.exe`. On first launch in Trogdor standalone mode, Trogdor automatically opens the [4-step Setup Wizard](#first-run-4-step-setup-wizard) (if Crew is detected, **Crew mode** starts **ON**; switch **Crew mode OFF** to open the wizard).

> **Windows isolation model:** Windows uses **native per-launch profile isolation** rather than POSIX `PATH` shims (`trogdor shims install` is intentionally unsupported on Windows). Provider launches on Windows require native `.exe` binaries (for example, `codex.exe` or `claude.exe`) on `PATH`; npm `.cmd` shims are not executed through a shell.

### Uninstall on Windows

Either:

- Open **Windows Settings → Apps → Installed Apps**, find **Trogdor**, and click **Uninstall**, or
- Run the installed script directly in PowerShell:

```powershell
& "$env:LOCALAPPDATA\Trogdor\uninstall.ps1"
```

What `uninstall.ps1` does:

1. Runs `trogdor.exe uninstall --yes` (if present) to stop the background monitor and revert any Maestro overrides.
2. Removes the Start Menu shortcut (`Trogdor.lnk`), removes the install directory from User `PATH` (unless `-NoPath` is passed), deletes the `HKCU\...\Uninstall\Trogdor` registry key, and removes the installed binaries and scripts.
3. **Preserves Trogdor user data** (`%LOCALAPPDATA%\Trogdor\Trogdor` and `%APPDATA%\Trogdor\Trogdor`) by default. Pass `-PurgeData` to remove those Trogdor data directories as well. Native provider profiles are never touched.

Supported parameters: `-InstallDir <path>`, `-NoPath`, `-PurgeData`.

---

## First-Run 4-Step Setup Wizard

On the first launch in **Trogdor standalone mode** against a live data store, Trogdor opens a guided 4-step Setup Wizard automatically and records progress in `setup-state.json` inside Trogdor's data directory. When Crew is auto-detected on first launch, **Crew mode** starts **ON** and the wizard does not auto-launch—switch **Crew mode OFF** (or launch with `--standalone`) to run or re-run the Setup Wizard. Demonstration and capture modes (`--demo`, `--capture`) never auto-launch or write wizard state.

The wizard walks through four stepper pills (**`1 Harnesses`**, **`2 Discover`**, **`3 Accounts`**, **`4 Routing`**):

1. **`1 Harnesses` — Harnesses & CLI PATH**
   - Scans your machine for `agy` (Antigravity), `claude` (Claude), `codex` (Codex), `grok` (Grok), `gemini` (Gemini), Maestro, and shell `PATH` resolution.
   - On macOS and Linux, offers guided installation of `~/.trogdor/shims` via **Configure harnesses**, automatic shell `PATH` precedence repair when another directory shadows the shims, and optional Maestro provider wiring, then shows the exact shell reload command for already-open terminals (or advance via **Continue without shims**).
   - On Windows, explains native per-launch isolation and leaves POSIX shim files untouched.
2. **`2 Discover` — Find your accounts / Choose accounts to import**
   - Scans local Crew registries (if present) and native account locations using metadata only, then lets you select which accounts to import into isolated Trogdor profiles (**Import N & continue**) without altering source configs.
3. **`3 Accounts` — Connect accounts**
   - Create isolated profiles, launch native sign-in inside the selected profile, and verify credentials without copying or exposing secrets (equivalent to `trogdor verify-auth`).
4. **`4 Routing` — Choose your routing → Save & start monitoring**
   - Choose your starting routing policy, review the ready checklist, and click **Save & start monitoring** to enter the main workspace.

### Re-running or inspecting setup status

- **In-app (Trogdor standalone mode):** Re-open the wizard anytime from **Setup / import** in the header or from **Settings → About → Re-run setup wizard** (if **Crew mode** is ON, switch **Crew mode OFF** first).
- **CLI:** Inspect wizard completion, detected binaries, shim resolution, Crew detection, and Maestro status without changing anything:

```sh
trogdor setup-status
trogdor setup-status --json
```

`trogdor setup-status` works even when Crew owns routing on the machine (no `--standalone` flag required).

---

## Clean-Revert Uninstall

Whenever you want to revert Trogdor's system integration cleanly—before removing the app or while troubleshooting—use `trogdor uninstall` or the in-app **Settings → System shims** → **Clean uninstall (revert system changes)** flow:

1. Click **Preview clean uninstall** to inspect every planned revert step.
2. Optionally check **Also clear saved default accounts**.
3. Click **Confirm clean revert** to execute.

> The in-app Clean Uninstall flow always preserves Trogdor's data store (`state.sqlite3` and managed profiles). Deleting Trogdor-owned store data (`--purge-data --yes`) is CLI-only.

### Preview before changing anything

```sh
trogdor uninstall --dry-run
trogdor uninstall --dry-run --json
```

### Execute clean revert

```sh
trogdor uninstall
```

`trogdor uninstall` runs in a strict, idempotent order:

1. **Stop the Trogdor background monitor** (running AI CLI processes are never terminated).
2. **Revert Maestro provider overrides** before touching shim files, so Maestro is never left pointing at missing binaries.
3. **Remove Trogdor PATH shims** from `~/.trogdor/shims` and strip Trogdor's marked `PATH` block from shell profiles (`~/.zshrc`, `~/.zprofile`, `~/.bashrc`, `~/.bash_profile`) while preserving all unrelated lines.
4. **Clear `setup-state.json`** (and optionally clear defaults or Trogdor-owned store data when requested).

### Flags for `trogdor uninstall`

| Flag | Effect |
| --- | --- |
| `--dry-run` | Print every planned step without modifying files or stopping processes |
| `--purge-defaults` | Also clear saved entries in `active-defaults.json` |
| `--purge-data --yes` | Also delete Trogdor-owned state files and managed profiles inside Trogdor's data directory (`--purge-data` refuses to run without `--yes`) |
| `--yes` | Confirm destructive actions such as `--purge-data` |
| `--json` | Emit the uninstall plan (`--dry-run`) or execution outcome as JSON |

`trogdor uninstall` does not require `--standalone` on systems where Crew is detected.

### What is always preserved

- **Native provider profiles and credentials are never modified or deleted:** `~/.claude`, `~/.codex`, `~/.gemini`, `~/.grok`, `~/.antigravity` (and Crew directories) are explicitly protected and never touched, even with `--purge-data --yes`.
- **Running AI CLI sessions continue untouched:** stopping Trogdor's monitor and removing shims never kills or re-homes active processes.

---

## Reset System (Fresh Single-Account Baseline)

When you want to return the machine to a clean single-account baseline — removing Trogdor's shims, Maestro wiring, shell `PATH` blocks, extra isolated multi-account profiles, and hashed macOS Claude Keychain entries — use `trogdor reset-system` or **Settings → System shims → Reset system (fresh single-account baseline)**:

```sh
trogdor reset-system --dry-run
trogdor reset-system --yes
```

Supported flags for `trogdor reset-system`:

| Flag | Effect |
| --- | --- |
| `--dry-run` | Print the full reset plan without modifying files or stopping processes |
| `--keep-extra-profiles` | Keep isolated multi-account profile directories on disk |
| `--keep-keychain` | Keep hashed macOS Claude Keychain entries |
| `--yes` | Required to execute destructive reset steps |
| `--json` | Emit the reset plan or execution report as JSON |

`trogdor reset-system` does not require `--standalone` on systems where Crew is detected. Native single-account provider profiles (`~/.claude`, `~/.codex`, `~/.grok`, `~/.gemini`, `~/.antigravity`) and default Keychain logins are **never** modified or deleted.
