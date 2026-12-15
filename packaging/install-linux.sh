#!/bin/sh
# Install Trogdor (desktop app, optional CLI, desktop entry, and hicolor icons) on Linux.
#
# Usage:
#   ./install-linux.sh [--prefix DIR] [--source DIR] [--no-path]
#
# Defaults:
#   --prefix  "$HOME/.local"
#   --source  directory containing this script

set -eu
umask 022

NL='
'
CR=$(printf '\r')

MARKER_BEGIN='# >>> trogdor bin >>>'
MARKER_END='# <<< trogdor bin <<<'
DESKTOP_NAME='dev.trogdor.Trogdor.desktop'
ICON_NAME='dev.trogdor.Trogdor.png'
ICON_SIZES='64 128 256 512 1024'

ACTIVE_TMP=""
cleanup_tmp() {
    if [ -n "$ACTIVE_TMP" ] && [ -f "$ACTIVE_TMP" ] && [ ! -L "$ACTIVE_TMP" ]; then
        rm -f -- "$ACTIVE_TMP"
    fi
}
trap cleanup_tmp EXIT HUP INT TERM

usage() {
    cat <<'EOF'
Usage: install-linux.sh [OPTIONS]

Install Trogdor into a freedesktop prefix (default: ~/.local).

Options:
  --prefix DIR   Install prefix (default: $HOME/.local)
  --source DIR   Directory containing bin/ and share/ (default: script directory)
  --no-path      Do not modify shell RC files (~/.bashrc, ~/.zshrc, ~/.profile)
  -h, --help     Show this help message
EOF
}

validate_abs_path() {
    vap_path="$1"
    vap_label="$2"
    if [ -z "$vap_path" ]; then
        printf 'Error: %s must not be empty.\n' "$vap_label" >&2
        exit 2
    fi
    case "$vap_path" in
        /*) ;;
        *)
            printf 'Error: %s must be an absolute path: %s\n' "$vap_label" "$vap_path" >&2
            exit 2
            ;;
    esac
    case "$vap_path" in
        *"$NL"*|*"$CR"*)
            printf 'Error: %s must not contain newline characters.\n' "$vap_label" >&2
            exit 2
            ;;
    esac
    if printf '%s' "$vap_path" | LC_ALL=C grep -q '[[:cntrl:]]'; then
        printf 'Error: %s contains disallowed control characters.\n' "$vap_label" >&2
        exit 2
    fi
    case "/${vap_path}/" in
        */../*)
            printf 'Error: %s must not contain parent-directory traversal (..).\n' "$vap_label" >&2
            exit 2
            ;;
    esac
}

strip_trailing_slashes() {
    sts_val="$1"
    while [ "$sts_val" != "/" ]; do
        case "$sts_val" in
            */) sts_val="${sts_val%/}" ;;
            *) break ;;
        esac
    done
    printf '%s' "$sts_val"
}

link_owner_uid() {
    lou_path="$1"
    if lou_uid=$(stat -c '%u' "$lou_path" 2>/dev/null); then
        printf '%s' "$lou_uid"
        return 0
    fi
    if lou_uid=$(stat -f '%u' "$lou_path" 2>/dev/null); then
        printf '%s' "$lou_uid"
        return 0
    fi
    return 1
}

is_trusted_ostree_home_link() {
    itohl_link="${1:-/home}"
    itohl_expected_uid="${2:-0}"
    if [ ! -L "$itohl_link" ]; then
        return 1
    fi
    itohl_uid=$(link_owner_uid "$itohl_link") || return 1
    if [ "$itohl_uid" != "$itohl_expected_uid" ]; then
        return 1
    fi
    itohl_target=$(readlink "$itohl_link" 2>/dev/null) || return 1
    itohl_target=$(strip_trailing_slashes "$itohl_target")
    if [ "$itohl_target" != "/var/home" ] && [ "$itohl_target" != "var/home" ]; then
        return 1
    fi
    case "$itohl_target" in
        /*) itohl_resolved="$itohl_target" ;;
        *)
            itohl_parent=$(dirname -- "$itohl_link")
            if [ "$itohl_parent" = "/" ]; then
                itohl_resolved="/${itohl_target}"
            else
                itohl_resolved="${itohl_parent}/${itohl_target}"
            fi
            ;;
    esac
    if [ -L "$itohl_resolved" ] || [ ! -d "$itohl_resolved" ]; then
        return 1
    fi
    return 0
}

reject_symlink_chain() {
    rsc_path="$1"
    case "$rsc_path" in
        /*) ;;
        *)
            printf 'Error: expected absolute path, got %s\n' "$rsc_path" >&2
            exit 1
            ;;
    esac
    rsc_rest="${rsc_path#/}"
    rsc_cur=""
    while [ -n "$rsc_rest" ]; do
        rsc_part="${rsc_rest%%/*}"
        case "$rsc_rest" in
            */*) rsc_rest="${rsc_rest#*/}" ;;
            *) rsc_rest="" ;;
        esac
        [ -z "$rsc_part" ] && continue
        rsc_cur="${rsc_cur}/${rsc_part}"
        case "$rsc_cur" in
            /tmp|/var|/etc) continue ;;
            /home)
                if is_trusted_ostree_home_link "/home" "0"; then
                    continue
                fi
                ;;
        esac
        if [ -L "$rsc_cur" ]; then
            printf 'Error: refusing to follow symbolic link at %s\n' "$rsc_cur" >&2
            exit 1
        fi
    done
}

ensure_real_dir() {
    erd_dir="$1"
    reject_symlink_chain "$erd_dir"
    if [ -e "$erd_dir" ] && [ ! -d "$erd_dir" ]; then
        printf 'Error: expected directory at %s\n' "$erd_dir" >&2
        exit 1
    fi
    mkdir -p -- "$erd_dir"
    if [ -L "$erd_dir" ] || [ ! -d "$erd_dir" ]; then
        printf 'Error: expected real directory at %s\n' "$erd_dir" >&2
        exit 1
    fi
}

copy_file_mode() {
    cfm_src="$1"
    cfm_dst="$2"
    if cfm_mode=$(stat -c '%a' "$cfm_src" 2>/dev/null); then
        chmod "$cfm_mode" "$cfm_dst"
    elif cfm_mode=$(stat -f '%Lp' "$cfm_src" 2>/dev/null); then
        chmod "$cfm_mode" "$cfm_dst"
    fi
}

install_regular_file() {
    irf_src="$1"
    irf_dst="$2"
    irf_mode="$3"
    reject_symlink_chain "$irf_src"
    if [ -L "$irf_src" ] || [ ! -f "$irf_src" ]; then
        printf 'Error: source file must be a regular file: %s\n' "$irf_src" >&2
        exit 1
    fi
    reject_symlink_chain "$irf_dst"
    if [ -e "$irf_dst" ] && [ ! -f "$irf_dst" ]; then
        printf 'Error: refusing to overwrite non-file at %s\n' "$irf_dst" >&2
        exit 1
    fi
    irf_dir=$(dirname -- "$irf_dst")
    irf_tmp=$(mktemp "${irf_dir}/.trogdor-install.XXXXXX")
    ACTIVE_TMP="$irf_tmp"
    cp -- "$irf_src" "$irf_tmp"
    chmod "$irf_mode" "$irf_tmp"
    mv -f -- "$irf_tmp" "$irf_dst"
    ACTIVE_TMP=""
}

install_desktop_entry() {
    ide_src="$1"
    ide_dst="$2"
    ide_bin="$3"
    reject_symlink_chain "$ide_src"
    if [ -L "$ide_src" ] || [ ! -f "$ide_src" ]; then
        printf 'Error: desktop entry must be a regular file: %s\n' "$ide_src" >&2
        exit 1
    fi
    reject_symlink_chain "$ide_dst"
    if [ -e "$ide_dst" ] && [ ! -f "$ide_dst" ]; then
        printf 'Error: refusing to overwrite non-file at %s\n' "$ide_dst" >&2
        exit 1
    fi
    ide_dir=$(dirname -- "$ide_dst")
    ide_tmp=$(mktemp "${ide_dir}/.trogdor-desktop.XXXXXX")
    ACTIVE_TMP="$ide_tmp"
    if printf '%s\n' "$ide_bin" | LC_ALL=C grep -Eq '^[A-Za-z0-9_./+-]+$'; then
        while IFS= read -r ide_line || [ -n "$ide_line" ]; do
            if [ "$ide_line" = "Exec=trogdor-desktop" ]; then
                printf 'Exec=%s\n' "$ide_bin"
            else
                printf '%s\n' "$ide_line"
            fi
        done < "$ide_src" > "$ide_tmp"
    else
        cp -- "$ide_src" "$ide_tmp"
    fi
    chmod 0644 "$ide_tmp"
    mv -f -- "$ide_tmp" "$ide_dst"
    ACTIVE_TMP=""
}

shell_single_quote() {
    printf '%s' "$1" | sed "s/'/'\\\\''/g"
}

has_valid_marker_block() {
    awk -v begin="$MARKER_BEGIN" -v end="$MARKER_END" '
        $0 == begin {
            if (open_seen) { bad = 1 }
            open_seen = 1
            starts++
            next
        }
        $0 == end {
            if (!open_seen) { bad = 1 }
            open_seen = 0
            ends++
            next
        }
        END { exit (!bad && !open_seen && starts == 1 && ends == 1) ? 0 : 1 }
    ' "$1"
}

update_rc_file() {
    urf_rc="$1"
    urf_bin_dir="$2"
    urf_default_bin="$3"

    if [ -L "$urf_rc" ]; then
        printf 'Warning: skipping symbolic link shell RC file %s\n' "$urf_rc" >&2
        return 0
    fi
    reject_symlink_chain "$urf_rc"
    if [ -e "$urf_rc" ] && [ ! -f "$urf_rc" ]; then
        printf 'Warning: skipping non-regular shell RC file %s\n' "$urf_rc" >&2
        return 0
    fi
    urf_dir=$(dirname -- "$urf_rc")
    if [ ! -w "$urf_dir" ]; then
        printf 'Warning: parent directory %s is not writable; skipping %s.\n' "$urf_dir" "$urf_rc" >&2
        return 0
    fi
    if [ -f "$urf_rc" ] && [ ! -w "$urf_rc" ]; then
        printf 'Warning: shell RC file %s is not writable; skipping PATH update.\n' "$urf_rc" >&2
        return 0
    fi

    if [ -f "$urf_rc" ]; then
        if grep -Fq -- "$MARKER_BEGIN" "$urf_rc" || grep -Fq -- "$MARKER_END" "$urf_rc"; then
            if ! has_valid_marker_block "$urf_rc"; then
                printf 'Warning: malformed trogdor PATH block in %s; leaving file untouched.\n' "$urf_rc" >&2
                return 0
            fi
        fi
    fi

    urf_tmp=$(mktemp "${urf_dir}/.trogdor-rc.XXXXXX")
    ACTIVE_TMP="$urf_tmp"

    if [ -f "$urf_rc" ]; then
        copy_file_mode "$urf_rc" "$urf_tmp"
        if grep -Fq -- "$MARKER_BEGIN" "$urf_rc"; then
            awk -v begin="$MARKER_BEGIN" -v end="$MARKER_END" '
                $0 == begin { skip = 1; next }
                $0 == end && skip { skip = 0; next }
                !skip { print }
            ' "$urf_rc" > "$urf_tmp"
        else
            awk '{ print }' "$urf_rc" > "$urf_tmp"
        fi
    else
        chmod 0644 "$urf_tmp"
    fi

    if [ "$urf_bin_dir" = "$urf_default_bin" ]; then
        cat <<'EOF' >> "$urf_tmp"
# >>> trogdor bin >>>
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) export PATH="$HOME/.local/bin:$PATH" ;;
esac
# <<< trogdor bin <<<
EOF
    else
        urf_quoted=$(shell_single_quote "$urf_bin_dir")
        {
            printf '%s\n' "$MARKER_BEGIN"
            # shellcheck disable=SC2016
            printf 'case ":$PATH:" in\n'
            printf "  *:'%s':*) ;;\n" "$urf_quoted"
            printf "  *) export PATH='%s':\"\$PATH\" ;;\n" "$urf_quoted"
            printf 'esac\n'
            printf '%s\n' "$MARKER_END"
        } >> "$urf_tmp"
    fi

    mv -f -- "$urf_tmp" "$urf_rc"
    ACTIVE_TMP=""
    UPDATED_RCS="${UPDATED_RCS}${UPDATED_RCS:+ }${urf_rc}"
}

PREFIX=""
SOURCE_DIR=""
NO_PATH=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --prefix)
            if [ "$#" -lt 2 ]; then
                printf 'Error: --prefix requires a directory argument.\n' >&2
                exit 2
            fi
            PREFIX="$2"
            shift 2
            ;;
        --prefix=*)
            PREFIX="${1#--prefix=}"
            shift
            ;;
        --source)
            if [ "$#" -lt 2 ]; then
                printf 'Error: --source requires a directory argument.\n' >&2
                exit 2
            fi
            SOURCE_DIR="$2"
            shift 2
            ;;
        --source=*)
            SOURCE_DIR="${1#--source=}"
            shift
            ;;
        --no-path)
            NO_PATH=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf 'Error: unknown option: %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

SAFE_HOME=""
if [ -n "${HOME:-}" ]; then
    validate_abs_path "$HOME" "HOME"
    SAFE_HOME=$(strip_trailing_slashes "$HOME")
fi

if [ -z "$PREFIX" ]; then
    if [ -z "$SAFE_HOME" ]; then
        printf 'Error: HOME is not set; pass --prefix DIR.\n' >&2
        exit 2
    fi
    PREFIX="${SAFE_HOME}/.local"
fi

if [ -z "$SOURCE_DIR" ]; then
    SCRIPT_PARENT=$(dirname -- "$0")
    SOURCE_DIR=$(CDPATH='' cd -- "$SCRIPT_PARENT" && pwd)
fi

validate_abs_path "$PREFIX" "--prefix"
validate_abs_path "$SOURCE_DIR" "--source"
PREFIX=$(strip_trailing_slashes "$PREFIX")
SOURCE_DIR=$(strip_trailing_slashes "$SOURCE_DIR")

if [ "$PREFIX" = "/" ]; then
    printf 'Error: refusing to install directly into /.\n' >&2
    exit 2
fi

reject_symlink_chain "$SOURCE_DIR"
if [ ! -d "$SOURCE_DIR" ]; then
    printf 'Error: source directory does not exist: %s\n' "$SOURCE_DIR" >&2
    exit 1
fi

SRC_DESKTOP="${SOURCE_DIR}/bin/trogdor-desktop"
if [ -L "$SRC_DESKTOP" ] || [ ! -f "$SRC_DESKTOP" ]; then
    printf 'Error: required binary not found: %s\n' "$SRC_DESKTOP" >&2
    exit 1
fi

BIN_DIR="${PREFIX}/bin"
APPS_DIR="${PREFIX}/share/applications"
ICONS_ROOT="${PREFIX}/share/icons/hicolor"
SHARE_TROGDOR="${PREFIX}/share/trogdor"

ensure_real_dir "$PREFIX"
ensure_real_dir "$BIN_DIR"
ensure_real_dir "$APPS_DIR"
ensure_real_dir "$ICONS_ROOT"

DST_DESKTOP="${BIN_DIR}/trogdor-desktop"
install_regular_file "$SRC_DESKTOP" "$DST_DESKTOP" 0755

CLI_INSTALLED=0
SRC_CLI="${SOURCE_DIR}/bin/trogdor"
if [ -e "$SRC_CLI" ] || [ -L "$SRC_CLI" ]; then
    install_regular_file "$SRC_CLI" "${BIN_DIR}/trogdor" 0755
    CLI_INSTALLED=1
fi

SRC_DESKTOP_FILE="${SOURCE_DIR}/share/applications/${DESKTOP_NAME}"
if [ -e "$SRC_DESKTOP_FILE" ] || [ -L "$SRC_DESKTOP_FILE" ]; then
    install_desktop_entry "$SRC_DESKTOP_FILE" "${APPS_DIR}/${DESKTOP_NAME}" "$DST_DESKTOP"
fi

for size in $ICON_SIZES; do
    SRC_ICON="${SOURCE_DIR}/share/icons/hicolor/${size}x${size}/apps/${ICON_NAME}"
    if [ -e "$SRC_ICON" ] || [ -L "$SRC_ICON" ]; then
        ICON_DIR="${ICONS_ROOT}/${size}x${size}/apps"
        ensure_real_dir "$ICON_DIR"
        install_regular_file "$SRC_ICON" "${ICON_DIR}/${ICON_NAME}" 0644
    fi
done

UNINSTALLER_SRC=""
if [ -f "${SOURCE_DIR}/uninstall.sh" ] && [ ! -L "${SOURCE_DIR}/uninstall.sh" ]; then
    UNINSTALLER_SRC="${SOURCE_DIR}/uninstall.sh"
elif [ -f "${SOURCE_DIR}/uninstall-linux.sh" ] && [ ! -L "${SOURCE_DIR}/uninstall-linux.sh" ]; then
    UNINSTALLER_SRC="${SOURCE_DIR}/uninstall-linux.sh"
fi
if [ -n "$UNINSTALLER_SRC" ]; then
    ensure_real_dir "$SHARE_TROGDOR"
    install_regular_file "$UNINSTALLER_SRC" "${SHARE_TROGDOR}/uninstall.sh" 0755
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICONS_ROOT" >/dev/null 2>&1 || true
fi

UPDATED_RCS=""
if [ "$NO_PATH" -eq 0 ] && [ -n "$SAFE_HOME" ]; then
    case ":${PATH:-}:" in
        *":${BIN_DIR}:"*)
            ON_PATH=1
            ;;
        *)
            ON_PATH=0
            ;;
    esac
    if [ "$ON_PATH" -eq 0 ]; then
        DEFAULT_LOCAL_BIN="${SAFE_HOME}/.local/bin"
        RC_TOUCHED=0
        for rc_candidate in "${SAFE_HOME}/.bashrc" "${SAFE_HOME}/.zshrc" "${SAFE_HOME}/.profile"; do
            if [ -e "$rc_candidate" ] || [ -L "$rc_candidate" ]; then
                update_rc_file "$rc_candidate" "$BIN_DIR" "$DEFAULT_LOCAL_BIN"
                RC_TOUCHED=1
            fi
        done
        if [ "$RC_TOUCHED" -eq 0 ]; then
            case "${SHELL:-}" in
                */zsh) update_rc_file "${SAFE_HOME}/.zshrc" "$BIN_DIR" "$DEFAULT_LOCAL_BIN" ;;
                */bash) update_rc_file "${SAFE_HOME}/.bashrc" "$BIN_DIR" "$DEFAULT_LOCAL_BIN" ;;
                *) update_rc_file "${SAFE_HOME}/.profile" "$BIN_DIR" "$DEFAULT_LOCAL_BIN" ;;
            esac
        fi
    fi
fi

printf 'Installed Trogdor into %s\n' "$PREFIX"
printf '  Desktop app: %s\n' "$DST_DESKTOP"
if [ "$CLI_INSTALLED" -eq 1 ]; then
    printf '  CLI binary:  %s\n' "${BIN_DIR}/trogdor"
fi
if [ -n "$UPDATED_RCS" ]; then
    printf '  Updated PATH in: %s\n' "$UPDATED_RCS"
    printf '  Restart your shell (or source your shell RC) to use trogdor on PATH.\n'
fi
printf '\nNext steps:\n'
printf '  1. Launch Trogdor from your application menu or run: %s\n' "$DST_DESKTOP"
printf '  2. First launch opens the guided Setup Wizard to link your AI tools and accounts.\n'
if [ -n "$UNINSTALLER_SRC" ]; then
    printf '  3. To uninstall later, run: %s\n' "${SHARE_TROGDOR}/uninstall.sh"
fi
