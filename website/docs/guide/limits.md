---
title: Scope and limits
description: What cc-uax targets, what it rejects, and current named gaps.
---

# Scope and limits

Serialization decisions are checked against UE4.0–5.9 source. `FileVersionUE4` 214–522 (UE4-format packages) and `FileVersionUE5` 1000–1018 (UE5-format packages) are the accepted windows. Both ends are enforced in `PackageFileSummary::parse` as out of scope, not inferred later.

## In scope

Versioned, uncooked UE4.0–5.9 editor packages: UE4-format packages (`FileVersionUE5` = 0) with `FileVersionUE4` 214–522, and UE5-format packages with `FileVersionUE5` 1000–1018. A package may be `status=complete` when its evidence is complete.

Real projects have exercised `FileVersionUE4` 397, 451, 482, 490, 504, 514, 517, 518, 521 and 522, and `FileVersionUE5` 1002–1004, 1006–1009 and 1012–1018. The other versions have not been seen in a real asset yet: they decode per version gates checked against source, but no real package has confirmed them.

A file version does not name a release: 5.7–5.9 all write `1018`, and 5.2 and 5.3 both write `1009`. A project report therefore also counts the packages each engine release saved (`analysis.engine_releases`). Across the reference projects every release from 5.0 to 5.8, and most 4.x releases, saved real packages, but 5.2 (18 packages), 5.4 (1) and 5.8 (22) only thinly, so evidence for those releases is less exercised. A separate UE5.9 acceptance project covered eight packages saved by 5.9; none carried a packed offset, which is covered by a source-derived test fixture.

## Out of scope

Rejected rather than guessed at:

- UE3 and older, and a UE4-format package with `FileVersionUE4` below 214
- above `FileVersionUE4` 522 or `FileVersionUE5` 1018 (a layout this parser has not seen)
- cooked packages, including anything flagged `PKG_Cooked` or `PKG_UnversionedProperties`
- unversioned packages
- big-endian and package-level compression

`cc-uax asset` exits `1` with an error document for an out-of-scope package. `cc-uax project` indexes it as `unsupported` evidence and still exits `0` (see [CLI](./cli.md) and [Reports](./reports.md)).

A UE4-format package (`FileVersionUE5` = 0, `FileVersionUE4` 214–522) is not unsupported: it is accepted and analysed by the same decoders as a UE5-format one, and carries `file_version_ue4` instead of `file_version_ue5`.

## Current limitations

- source-level reconstruction of compiled RigVM bytecode (`rig_vm_bytecode`) and compressed RigHierarchy data (`rig_hierarchy`)
- compiled Niagara VM/GPU payloads (`niagara_compiled`, a named capability, not an anonymous tail)
- set and map element structs in legacy (below 1012) property tags, which record no struct name and so stay opaque unless the property's declaration is known: from the package's own generated class (a Blueprint variable of an instance whose class is in the same package) or from the engine declarations cc-uax carries, scoped to the type that declares them. An instance whose class lives in another package, a struct declared by a `UserDefinedStruct` (its fields are not decoded), and native owners cc-uax does not list stay opaque
- payloads whose layout depends on UE's reflection or class registry
- runtime behavior not evidenced by serialized graphs, properties, configuration, or references
- engine or plugin structs with custom native serializers (`TStructOpsTypeTraits` `WithSerializer` / `WithStructuredSerializer`, or flagged native in a ≥1012 tag) that do not have a `cc-uax` native decoder yet; their payloads are reported as `@opaque: "native_serializer_undecoded"` with `type` naming the struct and a `native_struct_undecoded` warning, so a project report's opaque groups list exactly which native structs are missing
- sparse class data of a project-defined `UBlueprintGeneratedClass` subclass: only the engine and plugin subclasses generated from UE source are recognized, so the CDO tail of a class defined in a project's own C++ stays a class payload
- macro closures stop at libraries outside the supplied mounts: a macro defined in an unmounted package (for example the engine's standard macros unless `EditorBlueprintResources` is mounted) leaves the closure incomplete rather than guessed
- native C++ class defaults are not in the assets: `focused_defaults` reports `native_default_unknown` for a property no indexed Blueprint class declares, and for a Blueprint-declared property its CDO omitted it reports `declared_default_omitted` without materializing the value
- memory for a single very large asset: a package with hundreds of megabytes of tagged data (Chaos caches, long animation sequences) decodes into a value tree several times its size. A project scan keeps at most two such packages in memory at once, but `cc-uax asset --view full` on one, especially with `--max-output-bytes`, can need several gigabytes

Compiled Blueprint script is no longer on that list: `UStruct`, `UFunction` and `UClass` are decoded as structured fields and the Kismet stream is disassembled, so a Blueprint's functions, variables and the targets its compiled code reaches are reported evidence. What the linker tables still cannot hold is an asset path typed into a graph pin as a string, and `reference_evidence` measures that residue per asset instead of leaving it as an open-ended caveat.

When evidence is incomplete, consumers must retain `partial`, `unsupported`, diagnostics, and capability limitations in their conclusions.

The same `FileVersionUE5` (or `FileVersionUE4` between two releases) does not guarantee the same layout: UE5.7–5.9 share `1018` despite layout differences. UE5.9 freezes that version and can store an optional table offset in `LegacyFileVersion`. cc-uax normalizes that field and continues to use the summary's table offsets. Custom versions and, where needed, the engine version select other layout variants.

## Resource boundaries

Package table names and object indices, outer chains, and non-empty export byte ranges are validated before analysis. Invalid indices, outer cycles and overlapping export payloads are malformed input, not unsupported versions. Reflected `ArrayDim` must be positive.

- Legacy `UProperty` reconstruction expands at most 65,536 fields per package. Exhaustion emits `uproperty_expansion_limit`; an inner-reference cycle or nesting beyond 32 emits `uproperty_inner_unresolved`.
- RigVM reconstruction expands at most 65,536 nodes, pins and injections per package. Exhaustion emits `rigvm_expansion_limit`; a pin cycle or depth 128 emits `rigvm_pin_hierarchy_cycle`. Links and every other graph collection are not covered by this counter.
- Focused default enumeration has a separate 65,536-query budget across the requested classes. Invalid dimensions or exhaustion become a `stage=focus` failure; the report is retained with strict exit `2`, or exit `0` under `--allow-partial`.

These limits bound specific expansion paths. They are not a global memory cap, and `--max-output-bytes` applies only after analysis. Large valid value trees can still require substantial memory.

## Validation

Serialization decisions are checked against UE4.0–5.9 source and exercised against external, real editor assets. Real-corpus acceptance gates are defined by a harness that is maintained separately from the workspace crates and is not committed as a workspace member; it is separate from ordinary workspace tests. External assets and machine-specific paths stay local; the repository does not commit them.

## License

[MIT](https://github.com/cyber-tao/cc-uax/blob/master/LICENSE)
