#!/bin/sh
# Uninstall Trogdor binaries, desktop entry, icons, and shell PATH block on Linux.
# User data and credentials are preserved unless --purge-data is explicitly passed.
#
# Usage:
#   ./uninstall-linux.sh [--prefix DIR] [--no-path] [--purge-data]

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
Usage: uninstall-linux.sh [OPTIONS]

Remove Trogdor from a freedesktop prefix (default: ~/.local).
Preserves user data and credentials unless --purge-data is passed.

Options:
  --prefix DIR   Install prefix (default: $HOME/.local)
  --no-path      Do not modify shell RC files (~/.bashrc, ~/.zshrc, ~/.profile)
  --purge-data   Also delete Trogdor user data, config, and cache directories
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

copy_file_mode() {
    cfm_src="$1"
    cfm_dst="$2"
    if cfm_mode=$(stat -c '%a' "$cfm_src" 2>/dev/null); then
        chmod "$cfm_mode" "$cfm_dst"
    elif cfm_mode=$(stat -f '%Lp' "$cfm_src" 2>/dev/null); then
        chmod "$cfm_mode" "$cfm_dst"
    fi
}

remove_regular_file() {
    rrf_path="$1"
    if [ ! -e "$rrf_path" ] && [ ! -L "$rrf_path" ]; then
        return 0
    fi
    reject_symlink_chain "$rrf_path"
    if [ -L "$rrf_path" ] || [ ! -f "$rrf_path" ]; then
        printf 'Error: refusing to remove non-regular file at %s\n' "$rrf_path" >&2
        exit 1
    fi
    rm -f -- "$rrf_path"
}

remove_data_dir() {
    rdd_dir="$1"
    if [ ! -e "$rdd_dir" ] && [ ! -L "$rdd_dir" ]; then
        return 0
    fi
    validate_abs_path "$rdd_dir" "data directory"
    rdd_dir=$(strip_trailing_slashes "$rdd_dir")
    if [ "$rdd_dir" = "/" ] || { [ -n "$SAFE_HOME" ] && [ "$rdd_dir" = "$SAFE_HOME" ]; }; then
        printf 'Error: refusing to purge unsafe directory %s\n' "$rdd_dir" >&2
        exit 1
    fi
    reject_symlink_chain "$rdd_dir"
    if [ -L "$rdd_dir" ] || [ ! -d "$rdd_dir" ]; then
        printf 'Error: refusing to purge non-directory at %s\n' "$rdd_dir" >&2
        exit 1
    fi
    rm -rf -- "$rdd_dir"
    printf '  Purged data directory: %s\n' "$rdd_dir"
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

strip_rc_block() {
    srb_rc="$1"
    if [ ! -e "$srb_rc" ] && [ ! -L "$srb_rc" ]; then
        return 0
    fi
    if [ -L "$srb_rc" ]; then
        printf 'Warning: skipping symbolic link shell RC file %s\n' "$srb_rc" >&2
        return 0
    fi
    reject_symlink_chain "$srb_rc"
    if [ ! -f "$srb_rc" ]; then
        printf 'Warning: skipping non-regular shell RC file %s\n' "$srb_rc" >&2
        return 0
    fi
    if ! grep -Fq -- "$MARKER_BEGIN" "$srb_rc" && ! grep -Fq -- "$MARKER_END" "$srb_rc"; then
        return 0
    fi
    if ! has_valid_marker_block "$srb_rc"; then
        printf 'Warning: malformed trogdor PATH block in %s; leaving file untouched.\n' "$srb_rc" >&2
        return 0
    fi
    srb_dir=$(dirname -- "$srb_rc")
    if [ ! -w "$srb_dir" ] || [ ! -w "$srb_rc" ]; then
        printf 'Warning: shell RC file %s is not writable; skipping PATH cleanup.\n' "$srb_rc" >&2
        return 0
    fi
    srb_tmp=$(mktemp "${srb_dir}/.trogdor-rc.XXXXXX")
    ACTIVE_TMP="$srb_tmp"
    copy_file_mode "$srb_rc" "$srb_tmp"
    awk -v begin="$MARKER_BEGIN" -v end="$MARKER_END" '
        $0 == begin { skip = 1; next }
        $0 == end && skip { skip = 0; next }
        !skip { print }
    ' "$srb_rc" > "$srb_tmp"
    mv -f -- "$srb_tmp" "$srb_rc"
    ACTIVE_TMP=""
    CLEANED_RCS="${CLEANED_RCS}${CLEANED_RCS:+ }${srb_rc}"
}

PREFIX=""
NO_PATH=0
PURGE_DATA=0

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
        --no-path)
            NO_PATH=1
            shift
            ;;
        --purge-data)
            PURGE_DATA=1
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

validate_abs_path "$PREFIX" "--prefix"
PREFIX=$(strip_trailing_slashes "$PREFIX")

if [ "$PREFIX" = "/" ]; then
    printf 'Error: refusing to uninstall from /.\n' >&2
    exit 2
fi

reject_symlink_chain "$PREFIX"

BIN_DIR="${PREFIX}/bin"
APPS_DIR="${PREFIX}/share/applications"
ICONS_ROOT="${PREFIX}/share/icons/hicolor"
SHARE_TROGDOR="${PREFIX}/share/trogdor"

# Step 1: Ask the installed trogdor binary strictly inside the validated --prefix to cleanly
# revert shims, Maestro hooks, and monitor (non-fatal). Never fall back to ambient PATH.
TROGDOR_CLI=""
if [ -f "${BIN_DIR}/trogdor" ] && [ ! -L "${BIN_DIR}/trogdor" ] && [ -x "${BIN_DIR}/trogdor" ]; then
    reject_symlink_chain "${BIN_DIR}/trogdor"
    TROGDOR_CLI="${BIN_DIR}/trogdor"
elif [ -f "${BIN_DIR}/trogdor-desktop" ] && [ ! -L "${BIN_DIR}/trogdor-desktop" ] && [ -x "${BIN_DIR}/trogdor-desktop" ]; then
    reject_symlink_chain "${BIN_DIR}/trogdor-desktop"
    TROGDOR_CLI="${BIN_DIR}/trogdor-desktop"
fi

if [ -n "$TROGDOR_CLI" ]; then
    if "$TROGDOR_CLI" uninstall --help >/dev/null 2>&1; then
        printf 'Running clean-revert via %s uninstall --yes...\n' "$TROGDOR_CLI"
        "$TROGDOR_CLI" uninstall --yes || printf 'Warning: trogdor uninstall exited non-zero; continuing file removal.\n' >&2
    fi
fi

# Step 2: Remove installed Trogdor files.
remove_regular_file "${BIN_DIR}/trogdor-desktop"
remove_regular_file "${BIN_DIR}/trogdor"
remove_regular_file "${APPS_DIR}/${DESKTOP_NAME}"

for size in $ICON_SIZES; do
    remove_regular_file "${ICONS_ROOT}/${size}x${size}/apps/${ICON_NAME}"
done

remove_regular_file "${SHARE_TROGDOR}/uninstall.sh"
if [ -d "$SHARE_TROGDOR" ] && [ ! -L "$SHARE_TROGDOR" ]; then
    rmdir -- "$SHARE_TROGDOR" 2>/dev/null || true
fi

if [ -d "$APPS_DIR" ] && command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
fi
if [ -d "$ICONS_ROOT" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICONS_ROOT" >/dev/null 2>&1 || true
fi

# Step 3: Strip the managed PATH block from shell RC files.
CLEANED_RCS=""
if [ "$NO_PATH" -eq 0 ] && [ -n "$SAFE_HOME" ]; then
    for rc_candidate in "${SAFE_HOME}/.bashrc" "${SAFE_HOME}/.zshrc" "${SAFE_HOME}/.profile"; do
        strip_rc_block "$rc_candidate"
    done
fi

# Step 4: Preserve user data unless --purge-data was explicitly requested.
DATA_HOME="${XDG_DATA_HOME:-${SAFE_HOME:+${SAFE_HOME}/.local/share}}"
CONFIG_HOME="${XDG_CONFIG_HOME:-${SAFE_HOME:+${SAFE_HOME}/.config}}"
CACHE_HOME="${XDG_CACHE_HOME:-${SAFE_HOME:+${SAFE_HOME}/.cache}}"

if [ "$PURGE_DATA" -eq 1 ]; then
    if [ -n "$DATA_HOME" ]; then
        remove_data_dir "${DATA_HOME}/trogdor"
    fi
    if [ -n "$CONFIG_HOME" ]; then
        remove_data_dir "${CONFIG_HOME}/trogdor"
    fi
    if [ -n "$CACHE_HOME" ]; then
        remove_data_dir "${CACHE_HOME}/trogdor"
    fi
fi

printf 'Uninstalled Trogdor from %s\n' "$PREFIX"
if [ -n "$CLEANED_RCS" ]; then
    printf '  Removed Trogdor PATH block from: %s\n' "$CLEANED_RCS"
fi
if [ "$PURGE_DATA" -eq 1 ]; then
    printf '  Purged local Trogdor data, config, and cache directories.\n'
else
    printf '  User data and credentials were preserved'
    if [ -n "$DATA_HOME" ]; then
        printf ' (%s/trogdor)' "$DATA_HOME"
    fi
    printf '.\n'
    printf '  Re-run with --purge-data to delete local Trogdor data directories.\n'
fi
