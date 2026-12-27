---
title: Reports
description: How to read cc-uax asset and project reports without treating gaps as success.
---

# Reports

Reports are typed internally and rendered to JSON only at the CLI boundary. Asset reports expose `coverage`, `capabilities`, and `diagnostics` directly. Project reports expose the same accounting through aggregate `analysis`, compact per-inventory analyses, generated `reachability`, and optional full `focused` analyses.

The field-level contract is [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md). This page is the reading guide, not a restatement of every field.

## Status

| Status | Meaning |
|---|---|
| `complete` | All evidence required by the requested view was decoded without an unresolved gap. |
| `partial` | The report is usable, but at least one requested region failed, remained opaque, or could not be linked. |
| `unsupported` | The requested capability cannot be derived from this package/version. |

`known_opaque` is a deliberate capability result, not success. Examples include compiled RigVM bytecode and compressed RigHierarchy payloads (see [Scope and limits](./limits.md)). A report with such a requested gap must not be promoted to `complete`.

For a project report, top-level `status` is `partial` when any `failures` entry exists, any `--focus` issue exists, or any `diagnostics` entry outside the `cache` stage exists (such as a skipped symbolic link, a `Content` tree shared by several `.uproject` files, or an unlistable directory). Aggregate `analysis.status` considers indexed assets and scan failures, but not scan diagnostics or later focus failures, so a report can carry `status=partial` alongside `analysis.status=complete` — read `diagnostics` and `failures` to see why.

An empty diagnostics array alone does not prove completeness. Check `status`, `coverage`, exact byte consumption, and `capabilities` together.

## Asset report (abbreviated)

```jsonc
{
  "schema_version": /* see report-contract.md */,
  "view": "full",
  "status": "complete",
  "summary": { /* package name, file/custom versions, engine version, table counts */ },
  "references": { /* assets, scripts, soft, editor_only */ },
  "reference_evidence": { /* present in full view: cross-check of decoded values against tables */ },
  "imports": [ /* … */ ],
  "exports": [ /* tagged properties, metadata, source_files, member, script (ordered bytecode `operations` only in the full view), sparse_class_data, redirector_destination, serialization */ ],
  "graphs": [ /* K2/EdGraph; also rigvm_graphs, pcg_graphs, state_tree_graphs */ ],
  "blueprint_semantics": { /* logic and full views: macros, Timelines, curves, animation nodes, variables; records point at exports */ },
  "coverage": {
    /* non-zero requested/decoded/opaque/failed counters */
  },
  "diagnostics": [ /* … */ ],
  "capabilities": [ /* capability-specific evidence and limitations */ ],
  "known_opaque": [ /* per-region byte ranges and reasons */ ]
}
```

Some empty collections and zero counters are omitted. Check the selected view and any `@elided` markers first. An asset may explicitly store `false`, `0` or `null`. Missing fields alone do not establish a saved default.

## Project report (abbreviated)

```jsonc
{
  "schema_version": /* see report-contract.md */,
  "status": "complete",
  "layout": {},
  "mounts": [],
  "entry_points": {},
  "reachability": { /* configured roots, reachable packages, closure members, gaps */ },
  "analysis": { /* aggregate status, asset counts, summed coverage, capability histogram, FileVersionUE5, FileVersionUE4 and engine-release distributions */ },
  "stats": { /* every filesystem/index/cache counter, including zeros */ },
  "inventory": [ /* one compact per-asset analysis summary per package */ ],
  "forward": { /* linker-table outbound adjacency */ },
  "reverse": { /* linker-table inbound adjacency */ },
  "value_references": { /* value-only edges from decoded properties, pins, and bytecode */ },
  "editor_only_references": { /* forward edges UE recorded as not used in game */ },
  "ownership_closure": { /* World Partition and decoded Level Instance / PLA ownership */ },
  "dependency_resolutions": [ /* redirect chains, missing or unavailable packages, cycles, unserialized objects */ ],
  "focused_defaults": { /* per focused Blueprint class: where each default value comes from */ },
  "macro_closures": { /* per focused Blueprint that calls macros: the saved macro bodies it reaches */ },
  "failures": [ /* … */ ],
  "diagnostics": [ /* … */ ],
  "focused": { /* full AssetAnalysis for packages matching --focus */ }
}
```

## Identities

Use package path plus adapter and graph/model identity as the namespace. Display names are labels.

- Every `path` naming an export in `diagnostics[]` and `known_opaque[]` is `/exports/<index>/...` where `<index>` is the 1-based package index (`exports[].index`), not a 0-based array position.
- K2/EdGraph edges have `kind=exec|data`. Intra-graph connectivity is carried by `edges`. A pin's `linked_to` retains only cross-graph and unresolved connections. A pin stored as a separate `UEdGraphPin_Deprecated` object (UE4.0–4.12, before `EdGraphPinOptimized`) has no GUID and is identified as `export:<N>` in `pin_id` and edges.
- RigVM links store source and target pin paths. Do not double-count the editor mirror graph.
- StateTree and PCG nodes carry distilled fields plus a stable `index`. Read full tagged properties from the matching `exports[]` entry.

### Package ownership and saved values

An imported object can belong to an external package while its saved outer path names a world. For dependency edges and `editor_only`, follow the first explicit `PackageName` on the import chain, then fall back to the package row. The filtered UE5.8+ placeholder equal to `ObjectName` carries no package identity. A negative StateTree `editor_data_index` identifies an import and cannot provide local states.

When an optional has a value, UE5.3 writes an inner property tag before it. UE5.4 and later store the value directly. Overridable maps can save a complete replacement. A delta that needs unavailable defaults remains opaque, so it cannot establish an empty map.

UE5.2 and UE5.3 both write file version 1009. The saving release determines whether a `Gender` format argument has a stored value. Earlier packages can record just its type, shown as `{"type":"Gender","value_serialized":false}`. If the layout is ambiguous, the report retains opaque evidence. A text generator's nonempty custom payload also stays opaque, including in pin text.

## Derived Blueprint evidence

- **Semantic records point at exports.** For `blueprint_semantics`, find the entry where `exports[].index == evidence.export_index`, then follow `evidence.property_path` in its `properties`. Package indices start at 1. Never use them as zero-based array offsets. Retrieve elided exports or values before citing the setting.
- **`sparse_class_data`** has the storage states `absent`, `empty`, `serialized` and `not_serialized`. `not_serialized` is a saved pointer with no payload (UE writes the payload only when an editor-only flag was set) and is complete evidence, not a gap.
- **`focused_defaults`** distinguishes `explicit_serialized`, `inherited_parent_cdo`, `declared_default_omitted`, `native_default_unknown` and `unresolved`. For `declared_default_omitted`, infer the type’s empty value only when `unresolved_reason=omitted_equals_type_default`. Preserve `struct_value_missing` and `declared_not_serialized` as reasons the value remains unknown.
- **`dependency_resolutions`** lists references worth reading, each with a `resolution` status: `missing_package`, `package_unavailable`, `object_not_serialized`, `redirect_cycle`, `redirect_destination_undecoded`, `null_redirect_destination`, `invalid_reference`, `outside_indexed_mounts` after redirection, or `resolved` through a redirect chain. `object_not_serialized` only says the saved export table lacks the object; a constructor or PostLoad may create it at runtime.
- **`macro_closures`** reports `complete`, the reached `graphs`, `unresolved_targets`, `cycles` and `dependency_issues`. Dependency packages are looked up case-insensitively in the supplied mounts; a closure that needs an unmounted library (for example the engine's standard macros) is incomplete and says which package is missing.
- **Non-finite floats** render as `{"@float": "nan" | "inf" | "-inf"}`, never as `null`.

Default-field enumeration is bounded to 65,536 queries across all focused classes. `invalid_array_dimension` and `default_field_budget_exceeded` are prefixes in a `stage=focus` failure's message; they are not separate diagnostic fields. On failure, `focused_defaults` is omitted while inventory and full focused analyses remain available. Macro loading visits only called graph bodies and loads each dependency package once per request; unused graphs do not introduce dependency failures. Decoder expansion limits and their diagnostic codes are listed under [resource boundaries](./limits.md#resource-boundaries).

## Opaque regions

Every unstructured region should say *why*, not just *that*. Asset reports list per-region ranges. Project reports group by `(kind, type, reason)` with region and byte totals so opaque bytes stay attributable without listing every mesh tail.

A value no decoder could read is a typed `@opaque` value with a byte range, and its bytes are counted in `coverage.opaque_value_bytes`, separately from `opaque_bytes`, which totals the export-level regions. See [`report-contract.md`](https://github.com/cyber-tao/cc-uax/blob/master/skills/cc-uax/references/report-contract.md) for the exact shape.

Coverage separates expected class serializer tails (`class_payload_bytes`) from unattributed tails after a property block that never closed (`unattributed_tail_bytes`). The second is the signal that a decoder is missing something.

## Exit codes

Check the exit code to see whether this run produced a report. Then use `status` and coverage to judge completeness.

| Code | Meaning |
|---|---|
| `0` | Report produced, including evidence gaps, soft failures, system cache warnings and hard failures accepted with `--allow-partial`. |
| `2` | `project` wrote a report with a hard failure in mapped asset reads, indexing, parsing, mount processing, explicit `--cache-file` use or focus analysis. |
| `1` | No report. Possible causes include unreadable or out-of-scope assets, failed project discovery, invalid arguments, an existing destination or a failed write. |

Usage errors print instructions on stderr. Runtime failures emit an error document with `status="error"` on stderr and to any permitted, writable `--output`. A refused or failed write reports the error on stderr only. Ignore any previous output file.

`--allow-partial` changes only exit `2` to `0` and preserves the report status and failures. Plugin discovery errors affect completeness without increasing `stats.failed`. If the system cache is unavailable, the scan continues with a warning.
