---
title: Tutorials
description: Step-by-step walkthroughs for common cc-uax jobs.
---

# Tutorials

The same options work on Windows, macOS and Linux. These PowerShell examples use `D:/Games/MyGame` as a placeholder for your project.

`--output` creates a new file. For a repeat run, use a fresh name or add `--overwrite` to intentionally replace an ordinary report file. Always check `$LASTEXITCODE` first. Only `0` and `2` mean this run produced a report.

## 1. Start with one project scan

Do not run `cc-uax asset` once per Blueprint when you need references or reachability. Scan the project once, then drill in.

```powershell
cc-uax project D:/Games/MyGame --output project-report.json
```

Read these fields first, in this order:

1. `status`, `stats`, `failures`, and `diagnostics` — did the scan hold together, and did any non-cache scan diagnostic mark top-level `status` as `partial`?
2. `entry_points` — `GameDefaultMap`, `GameInstanceClass`, `GlobalDefaultGameMode`, and the other config-derived roots.
3. `reachability.configured_roots` and `reachability.reachable_runtime_packages` — what those roots actually reach.
4. `analysis` — complete / partial / unsupported / failed counts, capability histogram, and file-version / engine-release distributions.
5. `forward` / `reverse` (plus `value_references` and `editor_only_references`) — cross-package adjacency for the whole scan.

Before interpreting an omitted field, confirm that the selected view requested it and that no `@elided` marker covers it. See the [report contract](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md) and [Reports](./reports.md).

If several `.uproject` files share one Content tree, the scan still runs: entry points then come from the shared `Config/`, and a `config` diagnostic lists the candidates. Pass one file explicitly when you need that descriptor's own entry points:

```powershell
cc-uax project D:/Games/MyGame/MyGame.uproject --output descriptor-report.json
```

## 2. Choose an asset view

`--view` defaults to `full`, which is large. Pick the smallest view that answers the question.

```powershell
cc-uax asset Content/Blueprints/BP_Player.uasset --view summary
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic
cc-uax asset Content/Blueprints/BP_Player.uasset --view properties --output BP_Player.props.json
cc-uax asset Content/Blueprints/BP_Player.uasset --view references
```

## 3. Read a Blueprint's execution flow

```powershell
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic --output BP_Player.logic.json
```

Then:

1. Confirm `status` and `coverage` (`graph_nodes_decoded`, `graph_edges_decoded`, `pins_decoded`). A `partial` report is still usable; do not invent missing edges.
2. Treat each entry in `graphs` as a separate graph. Identity is `full_name` / the owning export, not the display `name`. Never join two `BeginPlay` nodes across EventGraph and a function graph because the labels match.
3. Follow `edges` where `kind` is `exec` for control flow, and `kind` is `data` (or a pin `default_value` / `default_object`) for values, call targets, and spawn classes.
4. Use `edges` for in-graph connectivity. A pin's `linked_to` is only for cross-graph or unresolved links.
5. Read `nodes[].member` for the function, event, or variable the node calls. Read `user_defined_pins` on custom events and functions. Read `exports[].script` on function and class exports for reflected parameter/local/variable declarations and disassembled Kismet `bytecode` (including per-function `bytecode.references`).
6. For Control Rig, use `rigvm_graphs` and `links` (`source_pin_path` → `target_pin_path`). Do not also count the editor mirror in `graphs`. Compiled VM bytecode stays `known_opaque`.
7. For StateTree / PCG, use `state_tree_graphs` / `pcg_graphs`. A node's full tagged properties live on the matching `exports[]` entry by `index`.

Need class defaults or a variable's serialized value as well? Run `--view properties` on the same file. Use `--view full` only when one asset is small enough.

## 4. Find who references an asset

Outbound references of one file:

```powershell
cc-uax asset Content/Blueprints/BP_Player.uasset --view references
```

Inbound ("what uses this?") needs the project index. After one `project` scan, look up the canonical package path in `reverse`:

```text
reverse["/Game/Blueprints/BP_Player"]  →  packages that reference it
forward["/Game/Blueprints/BP_Player"] →  packages it references
```

`reachability.isolated_project_assets` and `reachability.unreachable_project_assets` are graph facts under the scanned mounts, not proof that deletion is safe. Soft loads, primary asset rules, localization, and runtime-generated names sit outside that graph. `value_references` and `reachability.value_reference_only_reachable` measure paths named only in decoded values (such as string pin defaults) rather than linker tables, and `reachability.editor_only_reachable` lists the packages reachable from the configured roots only through dependencies UE recorded as editor-only.

A UE4-format package that was never resaved in UE5 (`FileVersionUE5` = 0) is analysed like any other: its properties, graphs and linker reference tables all contribute, so what it references is reachable through it and is not reported as unreachable merely because only a UE4-format package points to it.

## 5. Trace gameplay from the startup map

```powershell
cc-uax project D:/Games/MyGame --output startup-report.json --focus "/Game/Maps/L_Startup" --focus "/Game/Blueprints/BP_GameMode"
```

1. Resolve `entry_points.defaults` (`GameDefaultMap`, `GameInstanceClass`, `GlobalDefaultGameMode`, and the other keys). Platform overrides live under `entry_points.platforms`.
2. Walk `reachability.configured_roots` → `reachable_runtime_packages`.
3. Include World Partition members from `ownership_closure` / `reachability.ownership_closure_members` (ExternalActors, ExternalObjects, and Level Instance / Packed Level Actor sub-levels whose `WorldAsset` / `PackedWorldAsset` was decoded).
4. Attach full analyses with `--focus` for the map, GameMode, and any Blueprint you need to walk. `--focus` is repeatable.

## 6. Select packages with `--focus`

`--focus` matches canonical package paths, ignoring ASCII case and stripping a trailing asset extension or object suffix. `?` matches one Unicode character other than `/`, so `/Game/BP_?` matches `/Game/BP_猫`. `*` stays within a path segment and `**` can cross `/`.

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/*"
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/**"
cc-uax project D:/Games/MyGame --focus "/Game/Maps/L_Startup" --focus "/Game/Characters/**"
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/BP_Player.uasset"
```

A pattern that matches nothing is a hard failure (exit `2`) and is recorded under `failures` with `stage=focus`. Focused read/parse failures and invalid or over-budget default-field queries use the same stage and exit policy; all focused classes share a 65,536-query budget. The report is still written, and `--allow-partial` changes the exit to `0` while retaining the failure. Out-of-scope packages that match stay `unsupported` in `inventory` and are not focus failures.

## 7. Include plugin or extra content

Plugin content under `Plugins/` is mounted for you, as `/{name}` taken from each `.uplugin` file's base name. That name is often not the directory name — a `MetaXR` folder shipping `OculusXR.uplugin` mounts as `/OculusXR` — so check `mounts` in the report rather than guessing.

Add `--mount` for content roots outside `Plugins/`, or to redirect one of the discovered roots:

```powershell
cc-uax project D:/Games/MyGame `
  --mount "/Extra=ExtraContent" `
  --output mounts-report.json
```

The path after `=` is project-relative, or absolute for a directory outside the project (for example one listed in the `.uproject`'s `AdditionalPluginDirectories`); report paths under such a mount are written as `<mount /Name>/…`, never as the absolute directory. An explicit mount is added to the discovered set (naming an existing root replaces just that one). A malformed `--mount` exits `1` and produces no report.

## 8. Keep a report inside a context window

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/BP_Player" --compact --max-output-bytes 200000 --output bp.json
cc-uax asset Content/Blueprints/BP_Player.uasset --view logic --max-output-bytes 80000
```

`--compact` removes formatting whitespace. `--max-output-bytes` removes ordered bytecode operations first, then property values, pins and graph elements. Focused analyses take priority over inventory when large sections must shrink. Only top-level evidence is protected. `output.truncated=true` means detail was removed or the minimum report exceeded the budget. Inspect `@elided` markers, then narrow `--view` or `--focus` or increase the budget to recover missing detail. Use `status` and coverage to judge the analysis.

## 9. Read status, coverage, and exit codes together

| You see | Meaning | Typical next step |
|---|---|---|
| `status=complete`, exit `0` | Requested evidence decoded | Use the graphs / references as-is |
| `status=partial`, exit `0` | Usable report with a named gap (`known_opaque`, a failed region, …) | Keep the gap; do not invent the missing path |
| `status=unsupported`, exit `0` (`project`) | Every scanned package is out of scope | Treat as a limitation, not a crash |
| exit `1` (`asset`) on a cooked / UE3 / out-of-range package | No report: the parser does not target it | Scan the project instead: the same package is indexed as `unsupported` evidence |
| Exit `2` (`project`) | Report with a mapped asset read, parse or index failure, in-scan mount error, explicit `--cache-file` failure or focus failure | Inspect `failures` and correct the affected input |
| Exit `1` | No report from this run | Read usage information or error JSON on stderr. Check input, mount and output paths. Ignore stale files. |

An out-of-scope package is not a `status=unsupported` asset report: `cc-uax asset` cannot produce a report for one and exits `1` with an error document, while `cc-uax project` records it in `inventory` as `unsupported` with a reason and still exits `0`.

`--allow-partial` only changes exit `2` to `0`, preserving `status`, `failures` and coverage. A refused or failed write still exits `1` and reports the error on stderr only.

## 10. Control the project cache

```powershell
# Default: OS cache directory, never inside the Unreal project
cc-uax project D:/Games/MyGame --output system-cache-report.json

# Explicit cache file
cc-uax project D:/Games/MyGame --cache-file D:/caches/mygame-uax.sqlite --output custom-cache-report.json

# No cache (CI, or after a decoder change)
cc-uax project D:/Games/MyGame --no-cache --output uncached-report.json
```

An unavailable system cache raises a `cache` warning and scanning continues. Failure of an explicit `--cache-file` is a hard failure. Choose a dedicated new path or a recognized cc-uax cache.

Fresh cache entries reuse validated references and compact per-asset summaries for unchanged packages. A package read starts with at most 64 KiB, extends to a trusted header/export prefix, or falls back to the whole file. `stats.bytes_read` counts index-scan reads, excluding later focus/dependency reads; a cache hit reads nothing. An obsolete cache writer cannot overwrite rows after another process changes the cache's analysis identity.

## 11. Run from a source checkout

```powershell
cargo run -p cc-uax-cli --release --locked -- project D:/Games/MyGame --output checkout-report.json
cargo run -p cc-uax-cli --release --locked -- asset Content/Blueprints/BP_Player.uasset --view logic
```

## 12. Use it from Claude Code or Codex

Install the whole [`skills/cc-uax/`](https://github.com/cyber-tao/cc-uax/tree/master/skills/cc-uax) directory. Ask the agent to scan the project first, then to cite `graphs[].edges`, package paths, and `coverage` / `diagnostics` rather than guessing from node display names.

## 13. Explain where a Blueprint default comes from

```powershell
cc-uax project D:/Games/MyGame --focus "/Game/Blueprints/BP_Player" --compact --output bp-defaults.json
```

`focused_defaults` has one list per focused Blueprint class (key `/Game/Blueprints/BP_Player.BP_Player_C`), one result per property. Read each result's `source`:

- `explicit_serialized`: this class's own CDO saved the value (`value` is the saved value, including an explicit zero or false).
- `inherited_parent_cdo`: a Blueprint parent's CDO saved it; `source_class` names that parent and `inheritance_chain` shows the walk.
- `declared_default_omitted` means the declaring class omitted the value. Check `unresolved_reason`. Only `omitted_equals_type_default` justifies inferring the type’s empty value. Preserve `struct_value_missing` for missing struct data and `declared_not_serialized` for deprecated or skipped properties. Leave those values unknown.
- `native_default_unknown`: no indexed Blueprint class in the chain declares the property, so the value is the C++ class default, which is not in the assets. Treat any claim built on it as partial.
- `unresolved`: read `unresolved_reason` (for example an incomplete CDO or a missing parent package).

If a Blueprint calls macros, its `macro_closures` entry says whether every macro body was found; mount the engine's `EditorBlueprintResources` (see [CLI](./cli.md#mounts)) to complete closures that use the standard macros.

## 14. Find broken redirectors and missing packages

```powershell
$cli = (Get-Command cc-uax -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
& $cli project D:/Games/MyGame --compact --output dependencies.json
if ($LASTEXITCODE -notin 0, 2) { throw "No report from this run. Check stderr." }
$report = Get-Content -LiteralPath dependencies.json -Raw -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json
if ($LASTEXITCODE -eq 2) { $report.failures }
$report.dependency_resolutions |
  Where-Object { $_.resolution.status -ne 'resolved' } |
  Select-Object source_package, @{n='target';e={$_.resolution.serialized_target}}, @{n='status';e={$_.resolution.status}}
```

`dependency_resolutions` lists only references worth reading: redirect chains (`resolution.redirect_chain`) and unresolved references. `missing_package` means the package belongs to a mounted root but is not indexed; `redirect_cycle`, `null_redirect_destination` and `redirect_destination_undecoded` are broken redirectors; `package_unavailable` means the target failed to parse or is unsupported. `object_not_serialized` only says the saved export table lacks the object (a constructor or PostLoad may create it at runtime), so do not report it as proof of breakage. A source path of `/redirectors` marks a redirector export, `/references` a linker-table reference, and an `/exports/...` path a value inside an export. `forward` and `reverse` are not rewritten by redirects.
