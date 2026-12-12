<div align="center">

# cc-uax

**Give Claude Code and Codex the Blueprint and asset context behind your Unreal project.**

[![Rust](https://img.shields.io/badge/Rust-2024%20edition-CE422B?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![CI](https://img.shields.io/github/actions/workflow/status/cyber-tao/cc-uax/ci.yml?branch=master&label=CI)](https://github.com/cyber-tao/cc-uax/actions/workflows/ci.yml)
[![UE](https://img.shields.io/badge/UE-4.0–5.9-0E1128?logo=unrealengine&logoColor=white)](https://www.unrealengine.com/)
[![License: MIT](https://img.shields.io/badge/license-MIT-2ea44f)](LICENSE)

[Website](https://cyber-tao.github.io/cc-uax/) · **English** · [简体中文](README.zh-CN.md)

</div>

`cc-uax` is a standalone Unreal Engine asset analyzer for AI coding agents. It reads versioned, uncooked `.uasset` and `.umap` files and turns saved Blueprint logic, variable defaults, and project references into **structured JSON**, without starting Unreal Editor.

[Why cc-uax?](#why-cc-uax) · [UE comparison](#compared-with-an-engine-export) · [Quick start](#quick-start) · [Scope](#scope-and-evidence) · [Documentation](#documentation)

## Why cc-uax?

C++ and configuration describe only part of an Unreal project. Event flow, Blueprint variables, animation structure, and asset dependencies also live in binary packages. An agent investigating a bug or preparing a code change needs that context too.

`cc-uax` brings those assets into the investigation. Follow execution and data links, trace a default through parent Blueprints, or find the assets that reference a package. Reports keep evidence attached to its graph, object, and property, with unresolved gaps explicitly identified.

## What you can investigate

| Question | Evidence cc-uax provides |
|---|---|
| What happens after this Blueprint event? | Saved nodes, execution/data edges, member references, pin defaults, macros, Timelines, and compiled Kismet bytecode. |
| Where does this Blueprint's default value come from? | Explicitly saved values, parent-CDO inheritance, omitted Blueprint-declared defaults, and unknown native defaults. |
| Which assets reference this package? | Project-wide forward/reverse references, dependency resolutions, reachability, and World Partition / Level Instance ownership. |
| How is this graph configured? | Supported PCG, StateTree, RigVM/ControlRig, and Niagara editor graphs, alongside their decoded properties and named limitations. |

Use a single-asset view for a local question, or a shared project index when following relationships across files. Ordered bytecode operations are available in the `full` view and in full analyses attached by `project --focus`.

## Compared with an engine export

For investigating **saved asset data**, cc-uax offers:

- **Lighter setup:** no UE installation, project plugin, or project C++ build required.
- **Repeated investigation:** read files directly and reuse a cached project index as the agent drills into assets.
- **Focused context:** select evidence with `--view` / `--focus` and budget JSON output with `--max-output-bytes`. Elided sections remain explicitly identified.

### About 100–130× the export speed, with 99.6% less peak memory

**The same 370 packages: about 0.83 seconds with cc-uax, versus 82–111 seconds with the UE 5.7.4 export pipeline.**

| Measurement | cc-uax | Custom UE 5.7.4 exporter |
|---|---:|---:|
| Full batch export, two-run range | **0.829–0.836 s** | 81.80–110.83 s |
| Main-process peak working set | **41.78 MiB** | 9.72–10.07 GiB |

Measured on the same Windows machine at snapshot `2bd9b96` on 2026-10-22. Paired runs gave **98.6–132.5× the export speed**. cc-uax reads saved files; the custom exporter runs inside the official engine and reads loaded objects, so the output scopes differ.

A **separate 3,992-package project-index workload** took **1.310 s** on an application-cache miss and **0.351 s** on a cache hit, as medians of three runs. The warm scan read no asset-file bytes and reproduced the cold report's content apart from cache statistics.

The same validation checked the details an agent needs to reason about logic:

- **Ordered bytecode:** 641 non-empty saved functions, 49,936 operations, and 31,525 operands, with serialized/VM offset checks and raw-package encoding checks.
- **Blueprint and animation structure:** 10 Timeline associations, 265 animation nodes, 11 sparse CDO payloads, and macro dependency closures covering 16 referenced graphs and 180 node members. Full external macro graphs are available by mounting and focusing their libraries.
- **Default-value provenance:** 457 queries traced 231 explicitly saved values and 76 inherited parent-CDO values, leaving 150 defaults unknown instead of inventing values. Explicit `false` and `0.0` remained saved values. Current reports further distinguish omitted Blueprint-declared defaults from unknown native defaults.

**Use cc-uax as your agent's fast, lightweight reader for Blueprint logic and asset relationships. Use UE when the question depends on native initialization, PostLoad, final compilation, or runtime behavior.**

<details>
<summary>Test setup and interpretation</summary>

Tested on 2026-10-22 with the implementation at `2bd9b96`. The corpus contains 368 ClashOfPets project packages and two referenced Engine macro libraries. Each backend ran in two fresh processes: cc-uax core through a single-process Full batch harness, and a custom commandlet hosted by `UnrealEditor-Cmd.exe` with NullRHI. The speed ratios are calculated per paired run: 132.5× and 98.6×.

Timing includes startup, loading/analysis, and JSON writes, and excludes builds, manifest creation, and input hashing. OS and shared engine caches were not reset. A persistent editor can amortize startup costs. The 3,992-package index figures are a separate workload, measured over three runs with a fresh SQLite cache followed by a warm scan.

Results describe this corpus and snapshot, with untested fields and loading-stage differences retained. They do not establish runtime equivalence, complete coverage, or universal performance for the current release. The experimental exporter and corpus are not included in the repository.

</details>

## Quick start

### 1. Install the binary and agent skill

Prebuilt releases are available for **Windows x64, Linux x64/ARM64, and macOS Intel/Apple Silicon**. The installers verify the release archive's SHA-256 checksum and install the binary plus the complete skill for Claude Code, Codex, and Agents-compatible clients.

**Windows PowerShell**

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.ps1')))
```

**Linux / macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/cyber-tao/cc-uax/master/install.sh | bash
```

Confirm the installed binary is on your `PATH`:

```bash
cc-uax --version
```

If the shell installer asks you to add `~/.local/bin` to `PATH`, follow that instruction before continuing. Install locations, version pinning, source builds, and uninstall steps are in the [install guide](website/docs/guide/install.md).

### 2. Scan a project

Run from your Unreal project directory—the directory containing its `.uproject` file:

```bash
cc-uax project . --output project-report.json
```

On exit `0` or `2`, open `project-report.json` for the asset inventory, bidirectional references, dependency resolutions and diagnostics. For exit `2`, check `failures` first. On exit `1`, read stderr and ignore any earlier output file.

`--output` creates a new file by default. Use a fresh name for repeat runs or add `--overwrite` to intentionally replace an ordinary report file. Source assets and caches remain protected. The project cache defaults to the operating system cache directory.

### 3. Give the agent focused evidence

Choose a real package path from the report's inventory. Replace `/Game/Blueprints/BP_Player` below with that path:

```bash
cc-uax project . --focus /Game/Blueprints/BP_Player --max-output-bytes 60000 --output player-context.json
```

The focused report adds full asset analysis, default-value provenance, and macro closures. Check `output.truncated` when using an output budget; request a narrower view or a larger budget if details were elided.

For a single asset, replace the file path below with an existing asset under your project's `Content` directory:

```bash
# Saved graphs and semantic summaries
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic

# Full report, including ordered bytecode operations
cc-uax asset Content/Blueprints/BP_Player.uasset --view full --output blueprint.json
```

Read `status`, coverage, capabilities, and diagnostics together before relying on a result. A zero exit code alone does not mean every requested detail was decoded. See [Reading reports](website/docs/guide/reports.md).

## Use it with your coding agent

With the bundled skill installed, ask Claude Code or Codex to investigate the project using cc-uax:

> Use cc-uax to trace this Blueprint event through its saved execution flow and referenced macros.
>
> Find where this child Blueprint inherits its default value, and show the source class.
>
> Find which assets reference this package and identify unresolved dependencies.

The skill directs the agent to gather project evidence before describing gameplay or asset usage. For manual installation, copy the entire [`skills/cc-uax/`](skills/cc-uax/) directory, including `agents/` and `references/`. From a checkout, `bash dev-install.sh` / `.\dev-install.ps1` install the binary and link the working-tree skill. Client locations and setup are in the [skill guide](website/docs/guide/skill.md).

## Scope and evidence

cc-uax supports **versioned, uncooked UE4.0–5.9 editor packages**. Cooked or unversioned packages, UE3 and older, unknown newer file versions, big-endian packages, and package-level compression are outside its scope. Exact version gates and exercised releases are listed in [Scope and limits](website/docs/guide/limits.md).

Reports distinguish `complete`, `partial`, and `unsupported`. `complete` means the evidence requested by that view has no unresolved gap; opaque regions remain named limitations. Saved asset data does not include every object or value an engine constructor or PostLoad can create.

External dependencies must be available to resolve them. For example, following Unreal's standard macros requires mounting the corresponding Engine macro library. The [CLI guide](website/docs/guide/cli.md) explains mounts, cache behavior, and exit codes; the [report contract](skills/cc-uax/references/report-contract.md) defines fields, output budgeting, and schema versions.

## Documentation

| Task | Guide |
|---|---|
| Install, pin a version, build from source, or uninstall | [Installation](website/docs/guide/install.md) |
| Choose views, focus packages, or configure mounts and cache | [CLI reference](website/docs/guide/cli.md) |
| Follow a project investigation step by step | [Tutorials](website/docs/guide/tutorials.md) |
| Interpret evidence, coverage, and unresolved gaps | [Reading reports](website/docs/guide/reports.md) |
| Check supported formats and capability boundaries | [Scope and limits](website/docs/guide/limits.md) |
| Configure Claude Code, Codex, or another compatible client | [Agent skill](website/docs/guide/skill.md) |
| Understand the three-crate workspace | [Architecture](website/docs/guide/architecture.md) |

The guides are also published on the [documentation website](https://cyber-tao.github.io/cc-uax/).

## Development

Building from source requires **Rust 1.88 or newer**. Follow the [source-build instructions](website/docs/guide/install.md#build-from-source) and the repository's engineering guidance in [CLAUDE.md](CLAUDE.md).

Before sending a change, run:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
python -m unittest discover -s tools
```

## License

[MIT](LICENSE)
