---
title: CLI
description: The two cc-uax workflows — analyze one asset, or scan a project.
---

# CLI

Use `asset` for a single file or `project` to scan a project. Both accept `--compact`, `--max-output-bytes <BYTES>`, `-o` / `--output <FILE>` and `--overwrite`. See `cc-uax asset --help` and `cc-uax project --help` for all options.

`cc-uax --version` prints the package version, the 12-hex-digit git revision the binary was built from (`unknown` for a build without git metadata; there is no dirty flag) and the asset, project and index schema versions it writes. The current contract is `asset schema 18, project schema 19, index schema 33`. Keep the actual version line with any report you save so it can be traced to its binary.

## Writing reports safely

Output goes to stdout by default. `-o report.json` creates a new file. If it exists, choose a new name or use `-o report.json --overwrite` to intentionally replace an ordinary file. Linked targets, Unreal source files, SQLite databases and the active cache and its sidecars remain protected.

Check the exit code before opening the file. `0` and `2` produce reports. Exit `1` means there is no new report to use. Invalid arguments print usage information to stderr. Analysis failures write error JSON to stderr and any permitted, writable output file. A refused or failed write reports the error on stderr only. An old file may still be present.

## Output budget

`--max-output-bytes <N>` budgets UTF-8 bytes including `output` and excluding the trailing newline. The renderer drops ordered bytecode operations first, then property values, pins and graph elements. When shortening large sections, it prioritizes analyses selected by `--focus` over inventory.

Only top-level evidence is protected. Eliding an `inventory` or `focused` entry also removes its nested evidence. `output.truncated=true` means detail was removed or the minimum report exceeded the budget. The output remains valid JSON. Check `status` and coverage to judge completeness. See the [report contract](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md), [Reports](./reports.md) and [Tutorials](./tutorials.md).

## Analyze one asset

```text
cc-uax asset <FILE> [--view summary|logic|properties|references|full]
```

`--view` defaults to `full`. Pick the smallest view that answers the question.

| View | Use when you need | Typical sections |
|---|---|---|
| `summary` | Identity, versions, coverage, capabilities | `summary`, `coverage`, `capabilities`, `diagnostics` |
| `logic` | Blueprint / Niagara / RigVM / StateTree / PCG graphs, the compiled script summary (opcode histogram and references, not ordered operations) and derived `blueprint_semantics` | `graphs`, `rigvm_graphs`, `state_tree_graphs`, `pcg_graphs`, `blueprint_semantics`, `exports[].script`, `exports[].redirector_destination` |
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
  [--mount <PACKAGE_PREFIX=DIR>]...
  [--allow-partial]
  [--cache-file <FILE> | --no-cache]
```

```powershell
# Scan a .uproject directory or Content directory once.
# Several .uproject files sharing one Content tree still scan; pass one to use its own entry points.
cc-uax project D:/Games/MyGame --output project-report.json
cc-uax project D:/Games/MyGame/MyGame.uproject --output descriptor-report.json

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

Project analysis is **strict by default**. A mapped asset read, index or parse failure, an in-scan mount error, a failed explicit `--cache-file` or a `--focus` pattern that matches nothing produces a report with `failures` and exits `2`. An unavailable system cache only raises a `cache` warning and scanning continues. Packages [outside the supported scope](./limits.md) appear in `inventory` as `unsupported` and do not cause a nonzero exit on their own.

`--allow-partial` changes only exit `2` to `0`. It preserves `status`, `failures` and coverage. It cannot bypass output protection or change exit `1`.

Focus failures also include focused read/parse failures and default-field enumeration errors. All focused classes share a 65,536-query budget. `invalid_array_dimension` or `default_field_budget_exceeded` in a `stage=focus` failure leaves inventory and focused asset analyses available, omits `focused_defaults`, and exits `2` in strict mode or `0` with `--allow-partial`. Narrow the focus to reduce the total query count.

Project data is cached under the operating system cache directory. Set `CC_UAX_CACHE_ROOT` to redirect that root, or use `--no-cache` to disable caching. Point `--cache-file` at a dedicated new file, an empty file or a recognized cc-uax cache. Choose a fresh path if the existing database cannot be identified.

Unchanged packages can reuse references and summaries, including evidence for dependencies, defaults and macros. Changes to the tool version or analysis and index schemas invalidate old summaries. Cache identity changes are atomic and a stale writer cannot overwrite newer data.

Focused analyses run in parallel on up to 8 threads. Package reads start with at most 64 KiB, extend to the header/export prefix when its extent is trustworthy, and otherwise fall back to the whole file. The initial read may include later bytes. `stats.bytes_read` counts index-scan reads, excluding later focus/dependency reads; a cache hit reads nothing. Macro loading follows actual called graph bodies and loads each dependency package at most once per focused request.
