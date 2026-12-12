#!/usr/bin/env bash
#
# cc-uax dev installer — rebuild from source and refresh local skills.
#
# Usage:
#   bash dev-install.sh           build + install, link skills into agent homes
#   bash dev-install.sh uninstall remove the installed binary and skill links
#
# What it does:
#   1. cargo build -p cc-uax-cli --release --locked (incremental)
#   2. Copies target/release/cc-uax into ~/.cargo/bin (override with INSTALL_DIR)
#   3. Symlinks skills/cc-uax into Claude Code (~/.claude/skills/cc-uax),
#      Codex (~/.codex/skills/cc-uax), and legacy Agents (~/.agents/skills/cc-uax)
#
# Environment overrides:
#   INSTALL_DIR        binary install location   (default: $CARGO_HOME/bin)
#   CC_UAX_HOME        skill home root           (default: $HOME / %USERPROFILE%)
#   NO_SKILL=1        leave skills unchanged (install and uninstall)
#   UNINSTALL=1        remove cc-uax instead of installing
#   KEEP_BOTH=1        if a release copy exists, keep it (no prompt)
#   REPLACE_OTHER=1    if a release copy exists, remove it (no prompt)
#
# This is a local development helper. For the end-user release installer, see install.sh.
#
set -euo pipefail

# Resolve repository paths without changing the caller's working directory.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CLI_DIR="${SCRIPT_DIR}/crates/cc-uax-cli"
SKILL_SRC="${SCRIPT_DIR}/skills/cc-uax"

is_windows_shell() {
    case "$(uname -s)" in
        MINGW*|MSYS*|CYGWIN*) return 0 ;;
        *) return 1 ;;
    esac
}

# Git Bash inherits Windows HOME=C:\Users\...; backslashes are escape characters
# unless converted. Prefer USERPROFILE via cygpath on those shells.
unix_path() {
    if is_windows_shell && command -v cygpath >/dev/null 2>&1; then
        cygpath -u "$1"
    else
        printf '%s' "$1"
    fi
}

default_home() {
    if [ -n "${CC_UAX_HOME:-}" ]; then
        unix_path "$CC_UAX_HOME"
        return
    fi
    if is_windows_shell && [ -n "${USERPROFILE:-}" ]; then
        unix_path "$USERPROFILE"
        return
    fi
    printf '%s' "$HOME"
}

default_bin_dir() {
    if [ -n "${INSTALL_DIR:-}" ]; then
        unix_path "$INSTALL_DIR"
        return
    fi
    if [ -n "${CARGO_HOME:-}" ]; then
        printf '%s/bin' "$(unix_path "$CARGO_HOME")"
        return
    fi
    printf '%s/.cargo/bin' "$(default_home)"
}

SKILL_HOME="$(default_home)"
BIN_DIR="$(default_bin_dir)"

UNINSTALL="${UNINSTALL:-0}"
NO_SKILL="${NO_SKILL:-0}"
KEEP_BOTH="${KEEP_BOTH:-0}"
REPLACE_OTHER="${REPLACE_OTHER:-0}"
case "${1:-}" in
    uninstall|--uninstall|-u) UNINSTALL=1 ;;
    --keep-both) KEEP_BOTH=1 ;;
    --replace-other) REPLACE_OTHER=1 ;;
esac

# ── output helpers ──────────────────────────────────────────────────────────
if [ -t 1 ]; then
    C_BLUE='\033[0;34m'; C_GREEN='\033[0;32m'; C_YELLOW='\033[1;33m'
    C_RED='\033[0;31m'; C_DIM='\033[2m'; C_NC='\033[0m'
else
    C_BLUE=''; C_GREEN=''; C_YELLOW=''; C_RED=''; C_DIM=''; C_NC=''
fi

info() { printf "${C_BLUE}›${C_NC} %s\n" "$*"; }
ok()   { printf "${C_GREEN}✓${C_NC} %s\n" "$*"; }
warn() { printf "${C_YELLOW}!${C_NC} %s\n" "$*"; }
die()  { printf "${C_RED}✗${C_NC} %s\n" "$*" >&2; exit 1; }

sibling_release_dir() {
    if [ -n "${CC_UAX_RELEASE_DIR:-}" ]; then
        unix_path "$CC_UAX_RELEASE_DIR"
        return
    fi
    if is_windows_shell && [ -n "${LOCALAPPDATA:-}" ]; then
        unix_path "${LOCALAPPDATA}/Programs/cc-uax"
        return
    fi
    printf '%s/.local/bin' "$(default_home)"
}

collect_other_bins() {
    local ours="$1"
    local rel
    rel="$(sibling_release_dir)"
    [ "$rel" != "$ours" ] && ! [ "$rel" -ef "$ours" ] || return 0
    # Windows treats cc-uax and cc-uax.exe as the same file; list one path.
    if [ -e "${rel}/cc-uax.exe" ]; then
        printf '%s\n' "${rel}/cc-uax.exe"
    elif [ -e "${rel}/cc-uax" ] || [ -L "${rel}/cc-uax" ]; then
        printf '%s\n' "${rel}/cc-uax"
    fi
}

confirm_remove_other() {
    if [ "$REPLACE_OTHER" = "1" ]; then
        return 0
    fi
    if [ "$KEEP_BOTH" = "1" ]; then
        return 1
    fi
    if [ ! -t 0 ]; then
        warn "stdin is not a TTY; keeping both. Re-run with REPLACE_OTHER=1 to remove the other copy."
        return 1
    fi
    printf "Uninstall the other copy? [y/N] "
    ans=""
    read -r ans || ans=""
    case "$ans" in
        y|Y|yes|YES) return 0 ;;
        *) return 1 ;;
    esac
}

# Backups stay beside the original so rename preserves symlinks and junctions.
# Channel switches own the executable files, not Cargo's shared install registry.
transaction_paths=()
transaction_backups=()
transaction_existed=()
transaction_committed=0

test_candidate() {
    local version_text
    version_text="$("$1" --version)" || die "candidate self-check failed: $1"
    case "$version_text" in
        "cc-uax "?*) ;;
        *) die "candidate returned an invalid version: $1" ;;
    esac
}

backup_install_path() {
    local dest="$1" backup existed=0
    backup="${dest}.cc-uax-backup-$$-${RANDOM}"
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        [ ! -e "$backup" ] && [ ! -L "$backup" ] || die "backup already exists: $backup"
        existed=1
    fi
    transaction_paths+=("$dest")
    transaction_backups+=("$backup")
    transaction_existed+=("$existed")
    if [ "$existed" = "1" ]; then mv "$dest" "$backup"; fi
}

finish_install() {
    local status=$? i
    trap - EXIT INT TERM
    if [ "$transaction_committed" != "1" ]; then
        for ((i=${#transaction_existed[@]}-1; i>=0; i--)); do
            if [ "${transaction_existed[$i]}" = "1" ] && [ ! -e "${transaction_backups[$i]}" ] && [ ! -L "${transaction_backups[$i]}" ]; then
                continue
            fi
            if ! remove_skill_dest "${transaction_paths[$i]}"; then
                warn "rollback could not remove ${transaction_paths[$i]}; backup: ${transaction_backups[$i]}"
                continue
            fi
            if [ "${transaction_existed[$i]}" = "1" ]; then
                mv "${transaction_backups[$i]}" "${transaction_paths[$i]}" || warn "rollback backup retained: ${transaction_backups[$i]}"
            fi
        done
    else
        for ((i=0; i<${#transaction_existed[@]}; i++)); do
            if [ "${transaction_existed[$i]}" = "1" ]; then
                remove_skill_dest "${transaction_backups[$i]}" || warn "installed successfully; backup retained: ${transaction_backups[$i]}"
            fi
        done
    fi
    exit "$status"
}

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "required command not found: sha256sum or shasum"
    fi
}

# Sidecars are part of the rename/rollback transaction. Never remove a
# different channel's files or a binary the user replaced by hand.
owner_of() {
    [ -f "$1.cc-uax-owner" ] && [ ! -L "$1.cc-uax-owner" ] || return 1
    cat "$1.cc-uax-owner"
}

set_owner() {
    local marker="$1.cc-uax-owner" owner
    if [ -e "$marker" ] || [ -L "$marker" ]; then
        owner="$(owner_of "$1")" || die "unrecognized owner file: $marker"
        [[ "$owner" =~ ^(dev|(dev|release)\ [0-9A-Fa-f]{64}(\ path\ .+)?)$ ]] ||
            die "refusing to replace unrecognized owner file: $marker"
    fi
    backup_install_path "$marker"
    printf '%s\n' "$2" > "$1.cc-uax-owner"
}

owns_binary() {
    local owner digest
    [ -f "$1" ] && [ ! -L "$1" ] || return 1
    owner="$(owner_of "$1")" || return 1
    digest="$(sha256_file "$1")" || return 1
    owner="$(printf '%s' "$owner" | tr 'A-F' 'a-f')"
    [[ "$owner" == "$2 $digest" || "$owner" == "$2 $digest path "* ]]
}

show_path_winner() {
    if command -v cc-uax >/dev/null 2>&1; then
        printf "${C_DIM}PATH will run:${C_NC} %s\n" "$(command -v cc-uax)"
    fi
}

skill_dests() {
    printf '%s\n' \
        "${SKILL_HOME}/.claude/skills/cc-uax" \
        "${SKILL_HOME}/.codex/skills/cc-uax" \
        "${SKILL_HOME}/.agents/skills/cc-uax"
}

# Remove a skill destination without following a link into the repository tree.
# `rm -rf dest/` (trailing slash) and some MSYS junctions can delete the target.
# Git Bash must not call `cmd /c` without MSYS2_ARG_CONV_EXCL -- `/c` and
# Windows paths get rewritten and mklink/rmdir fail with a syntax error.
# In a Bash 5.2 EXIT trap a bare return can reuse the original failure code
# and cause rollback to skip restoring a backup after successful removal.
remove_skill_dest() {
    local dest="$1"
    if [ -L "$dest" ]; then
        rm -f "$dest"
        return "$?"
    fi
    if [ ! -e "$dest" ]; then
        return 0
    fi
    if is_windows_shell && command -v cygpath >/dev/null 2>&1 && command -v powershell.exe >/dev/null 2>&1; then
        local win
        win="$(cygpath -w "$dest")"
        MSYS2_ARG_CONV_EXCL='*' powershell.exe -NoProfile -Command \
            "\$p = '${win//\'/\'\'}'; if (Test-Path -LiteralPath \$p) { \$i = Get-Item -LiteralPath \$p -Force; if (\$i.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete(\$p) } else { Remove-Item -LiteralPath \$p -Recurse -Force } }"
        return "$?"
    fi
    rm -rf "$dest"
}

link_skill() {
    local dest="$1"
    mkdir -p "$(dirname "$dest")"
    remove_skill_dest "$dest"
    if ln -sfn "$SKILL_SRC" "$dest" 2>/dev/null && [ -L "$dest" ]; then
        return
    fi
    remove_skill_dest "$dest"
    if is_windows_shell && command -v cygpath >/dev/null 2>&1 && command -v powershell.exe >/dev/null 2>&1; then
        local win_dest win_src
        win_dest="$(cygpath -w "$dest")"
        win_src="$(cygpath -w "$SKILL_SRC")"
        MSYS2_ARG_CONV_EXCL='*' powershell.exe -NoProfile -Command \
            "New-Item -ItemType Junction -Path '${win_dest//\'/\'\'}' -Target '${win_src//\'/\'\'}' | Out-Null"
        [ -e "$dest" ] || die "cannot create skill junction: ${dest}"
        return
    fi
    die "cannot link skill to ${dest}"
}

# Honour CARGO_TARGET_DIR (and cargo config) instead of assuming <repo>/target.
cargo_target_dir() {
    local raw
    if [ -n "${CARGO_TARGET_DIR:-}" ]; then
        unix_path "$CARGO_TARGET_DIR"
        return
    fi
    raw="$(cargo metadata --format-version 1 --no-deps --offline --manifest-path "${SCRIPT_DIR}/Cargo.toml" |
        sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
    [ -n "$raw" ] || { printf '%s/target' "$SCRIPT_DIR"; return; }
    raw="${raw//\\\\/\\}"
    unix_path "$raw"
}

built_bin() {
    local td
    td="$(cargo_target_dir)"
    if [ -f "${td}/release/cc-uax.exe" ]; then
        printf '%s' "${td}/release/cc-uax.exe"
    elif [ -f "${td}/release/cc-uax" ]; then
        printf '%s' "${td}/release/cc-uax"
    else
        return 1
    fi
}

# ── uninstall ─────────────────────────────────────────────────────────────────
if [ "$UNINSTALL" = "1" ]; then
    printf "\n${C_BLUE}cc-uax dev uninstall${C_NC}\n"
    removed=0
    for name in cc-uax cc-uax.exe; do
        if [ -e "${BIN_DIR}/${name}" ] || [ -L "${BIN_DIR}/${name}" ]; then
            if ! owns_binary "${BIN_DIR}/${name}" dev; then
                warn "keeping unowned or modified binary: ${BIN_DIR}/${name}"
                continue
            fi
            rm -f "${BIN_DIR}/${name}" "${BIN_DIR}/${name}.cc-uax-owner"
            ok "removed ${BIN_DIR}/${name}"
            removed=1
        fi
    done
    if [ "$NO_SKILL" != "1" ]; then
        while IFS= read -r dir; do
            if [ -e "$dir" ] || [ -L "$dir" ]; then
                if [ "$(owner_of "$dir")" != dev ] || ! [ "$dir" -ef "$SKILL_SRC" ]; then
                    warn "keeping unowned or modified skill: $dir"
                    continue
                fi
                remove_skill_dest "$dir"
                rm -f "$dir.cc-uax-owner"
                ok "removed ${dir}"
                removed=1
            fi
        done < <(skill_dests)
    fi
    if [ "$removed" = "1" ]; then
        printf "\n${C_GREEN}cc-uax dev uninstall complete.${C_NC}\n\n"
    else
        printf "\n${C_YELLOW}nothing to uninstall.${C_NC}\n\n"
    fi
    exit 0
fi

command -v cargo >/dev/null 2>&1 || die "cargo not found on PATH — install Rust first"
if [ "$NO_SKILL" != "1" ]; then
    [ -f "${SKILL_SRC}/SKILL.md" ] || die "skill source not found: ${SKILL_SRC}/SKILL.md"
fi
[ -f "${CLI_DIR}/Cargo.toml" ] || die "CLI package not found: ${CLI_DIR}/Cargo.toml"

remove_other=0
other_list="$(collect_other_bins "$BIN_DIR" || true)"
if [ -n "$other_list" ]; then
    printf "\n${C_YELLOW}!${C_NC} Another cc-uax install is present:\n"
    printf '%s\n' "$other_list" | while IFS= read -r p; do
        printf "    %s\n" "$p"
    done
    printf "The release copy is usually earlier on PATH than %s.\n" "$BIN_DIR"
    printf "Keeping both means \`cc-uax\` will still run the release binary.\n"
    printf "Replacing the release copy removes its binary after self-check.\n"
    printf "Existing PATH entries stay unchanged; an empty release directory is skipped.\n"
    if confirm_remove_other; then
        remove_other=1
    else
        warn "keeping both -- \`cc-uax\` will still run the release copy."
    fi
fi

# ── [1/2] build + install binary ─────────────────────────────────────────────
printf "\n${C_BLUE}[1/2]${C_NC} Build and install cc-uax\n"
info "cargo build -p cc-uax-cli --release --locked"
cargo build -p cc-uax-cli --release --locked --manifest-path "${SCRIPT_DIR}/Cargo.toml"
src_bin="$(built_bin)" || die "built binary not found under ${SCRIPT_DIR}/target/release"
name="${src_bin##*/}"
test_candidate "$src_bin"
trap finish_install EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$BIN_DIR"
backup_install_path "${BIN_DIR}/${name}"
cp "$src_bin" "${BIN_DIR}/${name}"
chmod +x "${BIN_DIR}/${name}"
ok "cc-uax → ${BIN_DIR}/${name}"

# ── [2/2] link skills ────────────────────────────────────────────────────────
printf "\n${C_BLUE}[2/2]${C_NC} Link agent skills\n"
if [ "$NO_SKILL" != "1" ]; then
    while IFS= read -r dest; do
        mkdir -p "$(dirname "$dest")"
        backup_install_path "$dest"
        link_skill "$dest"
        set_owner "$dest" dev
        ok "skill → ${dest}"
    done < <(skill_dests)
fi
test_candidate "${BIN_DIR}/${name}"
digest="$(sha256_file "$BIN_DIR/$name")"
set_owner "$BIN_DIR/$name" "dev $digest"
if [ "$remove_other" = "1" ]; then
    while IFS= read -r old_bin; do
        if ! owns_binary "$old_bin" release; then
            warn "keeping unowned or modified binary: $old_bin"
            continue
        fi
        backup_install_path "$old_bin"
        backup_install_path "$old_bin.cc-uax-owner"
    done <<< "$other_list"
fi
test_candidate "${BIN_DIR}/${name}"
transaction_committed=1

# ── summary ──────────────────────────────────────────────────────────────────
printf "\n${C_GREEN}cc-uax dev install complete.${C_NC}\n"
show_path_winner
printf "${C_DIM}Verify:${C_NC} cc-uax --version\n\n"
