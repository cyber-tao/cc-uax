---
title: CLI
description: The two cc-uax workflows — analyze one asset, or scan a project.
---

# CLI

The CLI has two explicit workflows. Global options apply to both: `--compact`, `--max-output-bytes <BYTES>`, and `-o` / `--output <FILE>`. Run `cc-uax asset --help` and `cc-uax project --help` for the full surface.

`cc-uax --version` prints the package version, the 12-hex-digit git revision the binary was built from (`unknown` for a build without git metadata; there is no dirty flag) and the asset, project and index schema versions it writes. The current contract is `asset schema 17, project schema 18, index schema 31`. Keep the actual version line with any report you save so it can be traced to its binary.

When a consumer's context window is limited, pass `--max-output-bytes <N>` to cap rendered JSON at N UTF-8 bytes. Output stays valid JSON with the top-level evidence skeleton intact and a top-level `output` block recording `truncated` and every elided section. `output.truncated=true` is a render budget, not incomplete evidence.

Field-level meaning, the two documented budget limits, and the exit-code contract live in [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md); see also [Reports](./reports.md) and [Tutorials](./tutorials.md).

## Analyze one asset

```text
cc-uax asset <FILE> [--view summary|logic|properties|references|full]
```

`--view` defaults to `full`. Pick the smallest view that answers the question.

| View | Use when you need | Typical sections |
|---|---|---|
| `summary` | Identity, versions, coverage, capabilities | `summary`, `coverage`, `capabilities`, `diagnostics` |
| `logic` | Blueprint / Niagara / RigVM / StateTree / PCG graphs, the compiled script summary (opcode histogram and references, not ordered operations) and derived `blueprint_semantics` | `graphs`, `rigvm_graphs`, `state_tree_graphs`, `pcg_graphs`, `blueprint_semantics`, `exports[].script` |
| `properties` | Tagged properties, class defaults, sparse class data, redirector targets, and metadata | `exports[].properties`, `exports[].sparse_class_data`, `exports[].redirector_destination`, `exports[].metadata`, `exports[].source_files`, `package_metadata` |
| `references` | This file's imports and soft paths | `references`, `imports` |
| `full` | One bounded asset, including export `serialization` and `reference_evidence` | all of the above + ordered bytecode `exports[].script.bytecode.operations` (and the `blueprint_bytecode_operations` capability), `exports[].serialization`, `reference_evidence` |

```powershell
# High-level identity, status, coverage, and capabilities
cc-uax asset Content/Blueprints/BP_Player.uasset --view summary

# Graphs, nodes, exec/data edges, member references, and pin defaults
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic

# Tagged properties and class defaults
cc-uax asset Content/Blueprints/BP_Player.uasset --view properties

# This file's imports and soft paths (outbound only)
cc-uax asset Content/Blueprints/BP_Player.uasset --view references

# Complete typed report
cc-uax asset Content/Blueprints/BP_Player.uasset --view full --output BP_Player.json
```

## Analyze a project

```text
cc-uax project <PROJECT_OR_CONTENT_DIR>
  [--focus <PACKAGE_OR_GLOB>]...
  [--mount <PACKAGE_PREFIX=RELATIVE_DIR>]...
  [--allow-partial]
  [--cache-file <FILE> | --no-cache]
```

```powershell
# Scan a .uproject directory or Content directory once.
# Several .uproject files sharing one Content tree still scan; pass one to use its own entry points.
cc-uax project D:/Games/MyGame --output project-report.json
cc-uax project D:/Games/MyGame/MyGame.uproject --output project-report.json

# Add full analyses for matching packages while retaining one shared project index.
# --focus also adds focused_defaults and macro_closures for the focused Blueprints.
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/**"

# Add explicit package mounts
cc-uax project D:/Games/MyGame --mount "/Plugin=Plugins/MyPlugin/Content"
```

Passing an explicit `.uproject` file selects that file even when sibling platform `.uproject` files share the same Content tree. A directory or Content path with more than one `.uproject` still scans: which Content tree to read was never in doubt, only which descriptor supplies entry points, so the scan proceeds with `layout.project_file` unset, reads the shared `Config/`, and lists the candidates in a `config` diagnostic.

### Mounts

The default mounts are `/Game` plus every plugin content root under `Plugins/`, mounted the way Unreal mounts them: `/{name}` from the `.uplugin` file's base name, which is often not the plugin's directory name. Without them, plugin packages are invisible to inventory, adjacency, and reachability.

Plugin metadata/read errors and traversal beyond 8 nested directories remain `discovery` failures with paths. Reachable content still scans, the report is partial, and these soft failures alone exit `0`. A missing `Plugins/` directory is normal.

`--mount` adds other content roots or redirects one of the discovered roots. The path after `=` is project-relative, or absolute for a directory outside the project (for example one listed in the `.uproject`'s `AdditionalPluginDirectories`); report paths under such a mount are written as `<mount /Name>/…`, never as the absolute directory. An explicit mount is added to the discovered set (naming an existing root replaces just that one). A malformed `--mount` exits `1` and produces no report.

Macro closures load their dependency packages from the mounts, so a Blueprint that uses Unreal's standard macros (`/Engine/EditorBlueprintResources/StandardMacros`) has an incomplete closure unless that package is mounted. A nested package root with an absolute disk path works, and mounting only that directory avoids scanning the whole engine:

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/**" `
  --mount "/Engine/EditorBlueprintResources=C:/UE/Engine/Content/EditorBlueprintResources"
```

### Configured roots

Configured roots come from `GameMapsSettings` and from the `ProjectPackagingSettings` cook lists (`MapsToCook`, `DirectoriesToAlwaysCook`). A cook directory is reported as one configured root with `matched_packages` (the number of indexed packages beneath it); every one of those packages seeds reachability.

Cook arrays apply `+` (append unique), `.` (append), `-` (remove), `!` (clear), and plain assignment (replace) in file order before package deduplication. Each platform evaluates from its own copy of the defaults. With no platform selector, the report unions default and platform results; this is not the manifest of one build. `ConfigReference.source` retains one contributing config path, preferring the default and then sorted platform order. Ownership follows nested Level Instance / Packed Level Actor worlds and their World Partition external packages transitively, including shared worlds and cycles.

### Strict mode and cache

Project analysis is **strict by default**. A mapped asset that cannot be read, indexed, or parsed, an in-scan mount or cache error, or a `--focus` pattern that matches nothing produces a structured failure and exit code `2`. A package this tool deliberately does not target — UE3, cooked, unversioned, a `FileVersionUE4` below 214, anything above `FileVersionUE4` 522 or `FileVersionUE5` 1018, big-endian, or package-compressed — is indexed as `unsupported` evidence and the run still exits `0` (see [Scope and limits](./limits.md)). A UE4-format package (`FileVersionUE5` = 0, `FileVersionUE4` 214–522) is analysed like any other and carries `file_version_ue4`.

`--allow-partial` downgrades a hard scan failure to a zero exit. It does not rewrite `status`, `failures`, or coverage. Exit `1` means no report could be produced at all (unreadable asset, undiscoverable project, malformed `--mount`, failed write).

Focus failures also include focused read/parse failures and default-field enumeration errors. All focused classes share a 65,536-query budget. `invalid_array_dimension` or `default_field_budget_exceeded` in a `stage=focus` failure leaves inventory and focused asset analyses available, omits `focused_defaults`, and exits `2` in strict mode or `0` with `--allow-partial`. Narrow the focus to reduce the total query count.

Project cache data defaults to the operating system's cache directory, never the analyzed project. Fresh cache entries reuse validated references and compact per-asset analysis summaries, including the resolution evidence behind `dependency_resolutions`, `focused_defaults` and `macro_closures`, for unchanged packages; schema and analysis identity changes invalidate them. Cache identity replacement is atomic, and a stale writer is rejected before it can overwrite a newer identity's rows. This is a cache-stage hard failure with the usual strict/`--allow-partial` exit policy. Use `--cache-file` for an explicit location or `--no-cache` for a cache-free run. Setting `CC_UAX_CACHE_ROOT` redirects the default location's root (for CI or sandboxed runs); the per-project subdirectory beneath it is unchanged.

Focused analyses run in parallel on up to 8 threads. Package reads start with at most 64 KiB, extend to the header/export prefix when its extent is trustworthy, and otherwise fall back to the whole file. The initial read may include later bytes. `stats.bytes_read` counts index-scan reads, excluding later focus/dependency reads; a cache hit reads nothing. Macro loading follows actual called graph bodies and loads each dependency package at most once per focused request.
