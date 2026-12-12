---
title: 安装
description: 安装预编译的 cc-uax，或从源码构建 workspace。
---

# 安装

预编译 Release 会校验归档包的 SHA-256 校验和，安装 `cc-uax` 二进制（Linux / macOS 默认在 `~/.local/bin`，Windows 默认在 `~\AppData\Local\Programs\cc-uax`），并把完整的 [Agent Skill](./skill.md) 目录复制到 `~/.claude/skills/cc-uax`、`~/.codex/skills/cc-uax` 和 `~/.agents/skills/cc-uax`。

## Linux / macOS

```bash
curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash
```

## Windows PowerShell

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1')))
```

安装后运行 `cc-uax --version`，确认实际调用的版本。环境变量 `INSTALL_DIR` 指定二进制安装目录，`VERSION` 固定发行标签。设置 `NO_SKILL=1` 可在安装或卸载时保留现有 Skill。

## 卸载预编译版本

```bash
curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash -s -- uninstall
```

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1'))) -Uninstall
```

如果安装时自定义了目录，请使用相同的 `INSTALL_DIR`。卸载只清理本渠道能确认归属、且未被修改的内容。已有的 Windows 用户 `PATH` 条目、无法确认归属的旧安装项和手动修改过的内容会保留。

## 从源码构建

需要 Rust 1.88 或更高版本。

```bash
git clone https://github.com/cyber-tao/cc-uax.git
cd cc-uax
cargo build -p cc-uax-cli --release --locked
```

二进制位于 `target/release/cc-uax`（Windows 上为 `.exe`）。在 checkout 里安装二进制**并**刷新 Agent Skill：

```bash
bash dev-install.sh
```

```powershell
.\dev-install.ps1
```

`dev-install` 会增量 `cargo build` 出 release 二进制并拷到 `~/.cargo/bin`，再把 `skills/cc-uax/` 链接到 Claude Code、Codex 和 Agents 的 skill 目录。`cargo install --path crates/cc-uax-cli --locked` 只装二进制，不会安装 skill。

## 同时使用两个版本

检测到另一个渠道的程序时，可用 `-KeepBoth` / `KEEP_BOTH=1` 保留两者，或用 `-ReplaceOther` / `REPLACE_OTHER=1` 请求替换另一份。无法交互时默认保留两者。请用 `cc-uax --version` 核对 `PATH` 实际选中的版本。

两个渠道共用 Skill 目录，最后一次成功更新 Skill 的渠道拥有这些文件或链接。卸载它之后，若仍要使用另一渠道的 Skill，请重新运行另一渠道的安装命令。

## 卸载源码安装的版本

```bash
bash dev-install.sh uninstall
```

```powershell
.\dev-install.ps1 -Uninstall
```

## 直接运行源码版本

要确保分析使用当前仓库的实现，可以直接运行下方命令。重复运行时，请为 `--output` 选择新文件名，或在确认替换原报告时加 `--overwrite`。

```powershell
cargo run -p cc-uax-cli --release --locked -- project D:/Games/MyGame --output project-report.json
```

也可以直接调用 `target/release/cc-uax`。

## 贡献者检查

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
python -m unittest discover -s tools
```
