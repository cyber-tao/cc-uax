---
title: Architecture
description: The three-crate workspace and the one-way dependency rule.
---

# Architecture

The repository is a virtual Cargo workspace with three responsibilities:

```text
cc-uax/
├── crates/
│   ├── cc-uax-core/       # byte-bound package parsing, typed values, graphs, coverage
│   ├── cc-uax-project/    # discovery, inventory, adjacency, ownership, resolutions, cache
│   └── cc-uax-cli/        # asset/project commands and JSON rendering
├── skills/
│   └── cc-uax/            # full Claude Code / Codex skill package
├── tools/                 # UE version/opcode/native-struct/BPGC table generator and corpus harness
└── website/               # VitePress documentation site
```

Dependency direction is one-way:

```text
cc-uax-cli ──> cc-uax-project ──> cc-uax-core
      └────────────────────────> cc-uax-core
```

- `cc-uax-core` does not own filesystem scanning, SQLite, CLI arguments, or JSON presentation policy.
- `cc-uax-project` owns mounts, project discovery, the shared inventory scan, reference adjacency, World Partition and Level Instance / PLA ownership closure, reachability/resource summaries, per-asset resolution evidence, `dependency_resolutions` (redirect chains and missing packages), focused default-value provenance (`focused_defaults`), saved macro closures (`macro_closures`), and cache placement.
- `cc-uax-cli` selects views/focuses, attaches requested full asset analyses, enforces exit behavior, and renders typed reports.

Stable public core types include `PackageView<'a>`, `AssetAnalysis`, `DecodedValue`, `LogicGraph`, `GraphNode`, `GraphEdge`, and `ParseCoverage`. `PackageView<'a>` binds parsing and decoding to the same byte slice so callers cannot accidentally parse one file and decode another.

## API migration from earlier schemas

Asset schema 18 and project schema 19 describe the current report semantics. The index schema 33 invalidates older analysis summaries. SQLite `user_version` remains 5. The scanner verifies ownership before writing and checks the table layout and tool identity of unmarked older caches.

`ProjectIndex::resolve_class_default_fields(&[String])` returns `Result<BTreeMap<String, Vec<DefaultValueResolution>>, DefaultFieldError>`. Propagate or handle `InvalidArrayDimension` and `BudgetExceeded`; a failed query must not become successful empty defaults. The 65,536-query budget covers the whole supplied class list. The CLI records these errors as `stage=focus`, retains the report, and applies strict exit `2` or `--allow-partial` exit `0`.

`ProjectLayout::plugin_content_roots()` returns `(Vec<PluginContentRoot>, Vec<ScanFailure>)`. Direct callers must keep the discovery failures alongside the roots. `MountTable::default_for` and `MountTable::resolve` preserve them automatically; `discovery_failures()` exposes them when using mounts without `ProjectScanner`.

Update scripts to pass a fresh `--output` path or add `--overwrite` to replace an existing ordinary file intentionally. Only read a report from this run on exit `0` or `2`. See [CLI](./cli.md) and [Reports](./reports.md).

The public site in `website/` is not a Cargo workspace member. It is built by GitHub Actions (`.github/workflows/pages.yml`) and published to GitHub Pages. To work on it locally:

```bash
bun install --cwd website
bun run --cwd website dev
bun run --cwd website build
```

Contributor-level parsing rules live in [`CLAUDE.md`](https://github.com/cyber-tao/cc-uax/blob/master/CLAUDE.md).
