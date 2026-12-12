---
title: Install
description: Install prebuilt cc-uax releases or build the workspace from source.
---

# Install

Prebuilt releases verify the archive's SHA-256 checksum, install the `cc-uax` binary (`~/.local/bin` on Linux/macOS, `~\AppData\Local\Programs\cc-uax` on Windows), and copy the complete [agent-skill](./skill.md) directory into `~/.claude/skills/cc-uax`, `~/.codex/skills/cc-uax`, and `~/.agents/skills/cc-uax`.

## Linux / macOS

```bash
curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash
```

## Windows PowerShell

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1')))
```

Run `cc-uax --version` to check which build your shell uses. Set `INSTALL_DIR` to change the binary directory or `VERSION` to pin a release tag. Set `NO_SKILL=1` to leave skills untouched during installation or removal.

## Uninstall a prebuilt release

```bash
curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash -s -- uninstall
```

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1'))) -Uninstall
```

Use the same `INSTALL_DIR` if you customized it. Uninstall removes only unchanged items owned by that channel. Pre-existing Windows user `PATH` entries, unrecognized older installations and manually changed content are preserved.

## Build from source

Rust 1.88 or newer is required.

```bash
git clone https://github.com/cyber-tao/cc-uax.git
cd cc-uax
cargo build -p cc-uax-cli --release --locked
```

The binary is written to `target/release/cc-uax` (`.exe` on Windows). From a checkout, install the binary **and** refresh agent skills with:

```bash
bash dev-install.sh
```

```powershell
.\dev-install.ps1
```

`dev-install` incrementally `cargo build`s the release binary into `~/.cargo/bin` and links `skills/cc-uax/` into the Claude Code, Codex, and Agents skill directories. `cargo install --path crates/cc-uax-cli --locked` installs only the binary; it does not install the skill.

## Using both channels

When another installation is present, choose `-KeepBoth` / `KEEP_BOTH=1` to keep both binaries or `-ReplaceOther` / `REPLACE_OTHER=1` to request replacement. Without an interactive prompt, the default is to keep both. Check which binary wins on `PATH` with `cc-uax --version`.

The channels share skill directories. The last installer to update the skills owns those files or links. If you uninstall that channel, rerun the other installer to restore its skills.

## Uninstall a checkout build

```bash
bash dev-install.sh uninstall
```

```powershell
.\dev-install.ps1 -Uninstall
```

## Run from the checkout

Use the command below to analyze a project with the code in this checkout. Choose a fresh `--output` name for repeat runs or add `--overwrite` to replace a previous report intentionally.

```powershell
cargo run -p cc-uax-cli --release --locked -- project D:/Games/MyGame --output project-report.json
```

You can also call `target/release/cc-uax` directly.

## Contributor checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
python -m unittest discover -s tools
```
