#!/usr/bin/env bash
#
# cc-uax one-line installer for Linux / macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash
#
# Uninstall (remove the binary and skills):
#   bash install.sh uninstall
#   curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash -s -- uninstall
#
# What it does:
#   1. Detects OS + arch and maps to a release target
#   2. Fetches the latest release version from GitHub
#   3. Downloads the platform archive and verifies its published SHA-256 checksum
#   4. Installs the `cc-uax` binary (default: ~/.local/bin, override with INSTALL_DIR=...)
#   5. Installs the cc-uax skill into Claude Code (~/.claude/skills),
#      Codex (~/.codex/skills), and the legacy Agents path (~/.agents/skills)
#
# Environment overrides:
#   INSTALL_DIR   binary install location        (default: ~/.local/bin)
#   VERSION       specific release tag           (default: latest)
#   NO_SKILL=1         skip skill configuration
#   UNINSTALL=1        remove cc-uax instead of installing
#   KEEP_BOTH=1        if a cargo/dev copy exists, keep it (no prompt)
#   REPLACE_OTHER=1    if a cargo/dev copy exists, remove it (no prompt)
#
set -euo pipefail

REPO="cyber-tao/cc-uax"
INSTALL_DIR="${INSTALL_DIR:-${HOME}/.local/bin}"
NO_SKILL="${NO_SKILL:-0}"
UNINSTALL="${UNINSTALL:-0}"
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

info()    { printf "${C_BLUE}›${C_NC} %s\n" "$*"; }
ok()      { printf "${C_GREEN}✓${C_NC} %s\n" "$*"; }
warn()    { printf "${C_YELLOW}!${C_NC} %s\n" "$*"; }
err()     { printf "${C_RED}✗${C_NC} %s\n" "$*" >&2; }
die()     { err "$*"; exit 1; }
step()    { printf "\n${C_BLUE}[%s/%s]${C_NC} %s\n" "$1" "$TOTAL_STEPS" "$2"; }
TOTAL_STEPS=5

# Remove a skill destination without following a link into the repository tree.
# dev-install.sh links ~/.claude/skills/cc-uax at the checkout; `rm -rf` on a
# symlink is safe, but under Git Bash a Windows junction is not a symlink to
# bash and some MSYS builds delete the *target* through it. Mirrors
# dev-install.sh's remove_skill_dest so both installers make the same promise.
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
    case "$(uname -s)" in
        MINGW*|MSYS*|CYGWIN*)
            if command -v cygpath >/dev/null 2>&1 && command -v powershell.exe >/dev/null 2>&1; then
                local win
                win="$(cygpath -w "$dest")"
                MSYS2_ARG_CONV_EXCL='*' powershell.exe -NoProfile -Command \
                    "\$p = '${win//\'/\'\'}'; if (Test-Path -LiteralPath \$p) { \$i = Get-Item -LiteralPath \$p -Force; if (\$i.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete(\$p) } else { Remove-Item -LiteralPath \$p -Recurse -Force } }"
                return "$?"
            fi
            ;;
    esac
    rm -rf "$dest"
}

other_cargo_bin() {
    if [ -n "${CC_UAX_DEV_BIN:-}" ]; then
        printf '%s' "$CC_UAX_DEV_BIN"
        return
    fi
    if [ -n "${CARGO_HOME:-}" ]; then
        printf '%s/bin' "$CARGO_HOME"
        return
    fi
    printf '%s/.cargo/bin' "$HOME"
}

collect_other_bins() {
    local ours="$1"
    local cargo
    cargo="$(other_cargo_bin)"
    [ "$cargo" != "$ours" ] && ! [ "$cargo" -ef "$ours" ] || return 0
    # Windows treats cc-uax and cc-uax.exe as the same file; list one path.
    if [ -e "${cargo}/cc-uax.exe" ]; then
        printf '%s\n' "${cargo}/cc-uax.exe"
    elif [ -e "${cargo}/cc-uax" ] || [ -L "${cargo}/cc-uax" ]; then
        printf '%s\n' "${cargo}/cc-uax"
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
INSTALL_TMP=""

test_candidate() {
    local version_text
    version_text="$("$1" --version)" || die "candidate self-check failed: $1"
    case "$version_text" in
        "cc-uax $VERSION_NUM"|"cc-uax $VERSION_NUM "*) ;;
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
    if [ -n "$INSTALL_TMP" ]; then rm -rf "$INSTALL_TMP"; fi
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

skill_digest() (
    [ -d "$1" ] && [ ! -L "$1" ] || return 1
    cd "$1" || return 1
    find . -print | LC_ALL=C sort | while IFS= read -r entry; do
        if [ -L "$entry" ]; then
            return 1
        elif [ -f "$entry" ]; then
            digest="$(sha256_file "$entry")" || return 1
            printf 'file %s %s\n' "$digest" "$entry"
        elif [ -d "$entry" ]; then
            printf 'dir %s\n' "$entry"
        else
            return 1
        fi
    done | sha256_file -
)

show_path_winner() {
    if command -v cc-uax >/dev/null 2>&1; then
        printf "${C_DIM}PATH will run:${C_NC} %s\n" "$(command -v cc-uax)"
    fi
}

# ── uninstall ───────────────────────────────────────────────────────────────
if [ "$UNINSTALL" = "1" ]; then
    printf "\n${C_BLUE}cc-uax uninstall${C_NC}\n"
    removed=0
    for name in cc-uax cc-uax.exe; do
        if [ -e "${INSTALL_DIR}/${name}" ] || [ -L "${INSTALL_DIR}/${name}" ]; then
            if ! owns_binary "${INSTALL_DIR}/${name}" release; then
                warn "keeping unowned or modified binary: ${INSTALL_DIR}/${name}"
                continue
            fi
            rm -f "${INSTALL_DIR}/${name}" "${INSTALL_DIR}/${name}.cc-uax-owner"
            ok "removed ${INSTALL_DIR}/${name}"
            removed=1
        fi
    done
    if [ "$NO_SKILL" = "1" ]; then
        warn "NO_SKILL=1 — leaving skills in place"
    else
        for dir in "${HOME}/.claude/skills/cc-uax" "${HOME}/.codex/skills/cc-uax" "${HOME}/.agents/skills/cc-uax"; do
            if [ -d "$dir" ] || [ -L "$dir" ]; then
                if ! digest="$(skill_digest "$dir")" || [ "$(owner_of "$dir")" != "release $digest" ]; then
                    warn "keeping unowned or modified skill: $dir"
                    continue
                fi
                remove_skill_dest "$dir"
                rm -f "$dir.cc-uax-owner"
                ok "removed ${dir}"
                removed=1
            fi
        done
    fi

    if [ "$removed" = "1" ]; then
        printf "\n${C_GREEN}cc-uax uninstalled.${C_NC}\n\n"
    else
        printf "\n${C_YELLOW}nothing to uninstall.${C_NC}\n\n"
    fi
    exit 0
fi

remove_other=0
other_list="$(collect_other_bins "$INSTALL_DIR" || true)"
if [ -n "$other_list" ]; then
    printf "\n${C_YELLOW}!${C_NC} Another cc-uax install is present:\n"
    printf '%s\n' "$other_list" | while IFS= read -r p; do
        printf "    %s\n" "$p"
    done
    printf "Depending on PATH order, that cargo/dev copy may still run instead of\n"
    printf "%s/cc-uax. Uninstalling removes that binary;\n" "$INSTALL_DIR"
    printf "this installer then refreshes skills.\n"
    if confirm_remove_other; then
        remove_other=1
    else
        warn "keeping both -- check PATH if \`cc-uax --version\` is not the release you just installed."
    fi
fi

# ── prerequisites ───────────────────────────────────────────────────────────
need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}
need_cmd curl
need_cmd tar
need_cmd awk
need_cmd sed
need_cmd tr

INSTALL_TMP="$(mktemp -d 2>/dev/null || die "cannot create temp dir")"
trap finish_install EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ── [1/5] detect platform ───────────────────────────────────────────────────
step 1 "Detecting platform"
os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
    Linux)
        case "$arch" in
            x86_64|amd64)  TARGET="x86_64-unknown-linux-gnu" ;;
            aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
            *) die "unsupported Linux arch: $arch" ;;
        esac ;;
    Darwin)
        case "$arch" in
            x86_64|amd64)  TARGET="x86_64-apple-darwin" ;;
            aarch64|arm64) TARGET="aarch64-apple-darwin" ;;
            *) die "unsupported macOS arch: $arch" ;;
        esac ;;
    *) die "unsupported OS: $os — Windows users should run install.ps1 in PowerShell" ;;
esac
ok "OS=$os  arch=$arch  →  target=$TARGET"

# ── [2/5] resolve version ───────────────────────────────────────────────────
step 2 "Resolving latest version"
if [ -n "${VERSION:-}" ]; then
    case "$VERSION" in
        v*) TAG="$VERSION" ;;
        *)  TAG="v${VERSION}" ;;
    esac
else
    api_url="https://api.github.com/repos/${REPO}/releases/latest"
    release_json="$(curl -fsSL "$api_url")" || die "cannot fetch latest release metadata"
    TAG="$(printf '%s\n' "$release_json" | sed -n 's/^[[:space:]]*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')"
    [ -n "$TAG" ] || die "cannot resolve latest release (network error or rate limited)"
fi
VERSION_NUM="${TAG#v}"
ok "version=${VERSION_NUM} (${TAG})"

# ── [3/5] download ──────────────────────────────────────────────────────────
step 3 "Downloading"
ARCHIVE="cc-uax-${TARGET}-${VERSION_NUM}.tar.gz"
URL="https://github.com/${REPO}/releases/download/${TAG}/${ARCHIVE}"
CHECKSUM_URL="https://github.com/${REPO}/releases/download/${TAG}/SHA256SUMS"
info "$URL"
curl -fL --progress-bar -o "${INSTALL_TMP}/${ARCHIVE}" "$URL" || die "download failed"
curl -fsSL -o "${INSTALL_TMP}/SHA256SUMS" "$CHECKSUM_URL" || die "checksum download failed"
expected_sha="$(awk -v name="$ARCHIVE" '$2 == name || $2 == "*" name { print $1; exit }' "${INSTALL_TMP}/SHA256SUMS")"
[ "${#expected_sha}" -eq 64 ] || die "invalid checksum for ${ARCHIVE}"
case "$expected_sha" in
    *[!0-9A-Fa-f]*) die "invalid checksum for ${ARCHIVE}" ;;
esac
expected_sha="$(printf '%s' "$expected_sha" | tr 'A-F' 'a-f')"
actual_sha="$(sha256_file "${INSTALL_TMP}/${ARCHIVE}")"
[ "$actual_sha" = "$expected_sha" ] || die "checksum mismatch for ${ARCHIVE}"
# validate it's actually a gzip archive, not a 404 HTML page
tar -tzf "${INSTALL_TMP}/${ARCHIVE}" >/dev/null 2>&1 || die "archive is corrupt or target asset missing: $ARCHIVE"
ok "downloaded and verified ${ARCHIVE}"

# ── [4/5] install binary ────────────────────────────────────────────────────
step 4 "Installing binary"
STAGE="cc-uax-${TARGET}-${VERSION_NUM}"
tar -xzf "${INSTALL_TMP}/${ARCHIVE}" -C "$INSTALL_TMP"
[ -f "${INSTALL_TMP}/${STAGE}/cc-uax" ] || die "cc-uax binary not found in archive"
[ -f "${INSTALL_TMP}/${STAGE}/LICENSE" ] || die "LICENSE missing in archive"

SKILL_SRC="${INSTALL_TMP}/${STAGE}/skills/cc-uax"
if [ "$NO_SKILL" != "1" ]; then
    [ -f "${SKILL_SRC}/SKILL.md" ] || die "SKILL.md missing in archive"
fi
test_candidate "${INSTALL_TMP}/${STAGE}/cc-uax"

mkdir -p "$INSTALL_DIR"
backup_install_path "${INSTALL_DIR}/cc-uax"
install -m 0755 "${INSTALL_TMP}/${STAGE}/cc-uax" "${INSTALL_DIR}/cc-uax"
ok "binary → ${INSTALL_DIR}/cc-uax"

case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
        warn "${INSTALL_DIR} is not on your PATH."
        printf "  Add this to your shell profile (~/.bashrc / ~/.zshrc):\n"
        printf "    ${C_DIM}export PATH=\"%s:\$PATH\"${C_NC}\n" "$INSTALL_DIR"
        ;;
esac

# ── [5/5] configure skills ──────────────────────────────────────────────────
step 5 "Configuring agent skills"
if [ "$NO_SKILL" = "1" ]; then
    warn "NO_SKILL=1 set — skipping skill configuration"
else
    for dest in "${HOME}/.claude/skills/cc-uax" "${HOME}/.codex/skills/cc-uax" "${HOME}/.agents/skills/cc-uax"; do
        mkdir -p "$(dirname "$dest")"
        backup_install_path "$dest"
        mkdir -p "$dest"
        cp -R "${SKILL_SRC}/." "$dest/"
        digest="$(skill_digest "$dest")" || die "cannot fingerprint skill: $dest"
        set_owner "$dest" "release $digest"
        ok "skill → ${dest}"
    done
fi

test_candidate "${INSTALL_DIR}/cc-uax"
digest="$(sha256_file "$INSTALL_DIR/cc-uax")"
set_owner "$INSTALL_DIR/cc-uax" "release $digest"
if [ "$remove_other" = "1" ]; then
    while IFS= read -r old_bin; do
        if ! owns_binary "$old_bin" dev; then
            warn "keeping unowned or modified binary: $old_bin"
            continue
        fi
        backup_install_path "$old_bin"
        backup_install_path "$old_bin.cc-uax-owner"
    done <<< "$other_list"
fi
test_candidate "${INSTALL_DIR}/cc-uax"
transaction_committed=1

# ── summary ─────────────────────────────────────────────────────────────────
printf "\n${C_GREEN}cc-uax ${VERSION_NUM} installed.${C_NC}\n"
show_path_winner
if command -v cc-uax >/dev/null 2>&1; then
    printf "${C_DIM}Verify:${C_NC} cc-uax --version\n"
else
    printf "${C_DIM}Open a new shell, then:${C_NC} cc-uax --version\n"
fi
printf "\n"
