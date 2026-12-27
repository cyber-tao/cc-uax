# CLAUDE.md

This file is the repository source of truth for engineering agents working on `cc-uax`.

## Project

`cc-uax` analyzes versioned, uncooked Unreal Engine 4 and 5 editor packages (`.uasset` and `.umap`) without loading Unreal Editor. It serves AI engineering tools that need evidence about serialized properties, Blueprint and plugin graph logic, asset references, gameplay structure, and project resource usage.

UE4.0–5.9 source is the serialization authority, and UE5's loader keeps the UE4 loading branches, so a UE4-format package is read by the same decoders as a UE5-format one. The `FileVersionUE4` each 4.x release writes (`ue4::LATEST_BY_RELEASE`, pinned by a test; every 5.x release writes 522): 4.0 = 342, 4.1 = 352, 4.2 = 363, 4.3 = 382, 4.4 = 385, 4.5 = 401, 4.6 = 413, 4.7 = 434, 4.8 = 451, 4.9 and 4.10 = 482, 4.11 = 498, 4.12 = 504, 4.13 = 505, 4.14 = 508, 4.15 = 510, 4.16 and 4.17 = 513, 4.18 = 514, 4.19 and 4.20 = 516, 4.21 to 4.23 = 517, 4.24 and 4.25 = 518, 4.26 and 4.27 = 522; a number between two releases is a mainline build. Real projects have exercised `FileVersionUE4` 397, 451, 482, 490, 504, 514, 517, 518, 521 and 522. The `FileVersionUE5` each release writes, computed from that release branch's `ObjectVersion.h`: 5.0 = 1004, 5.1 = 1008, 5.2 and 5.3 = 1009, 5.4 = 1012, 5.5 = 1013, 5.6 = 1017, 5.7, 5.8 and 5.9 = 1018 (`ue5::LATEST_BY_RELEASE`, pinned by a test). Values 1000–1003 and 1005–1007 come from pre-release 5.0/5.1 mainline builds and do occur in real projects. A file version does not name a release, so project reports count analysed packages per saving release in `analysis.engine_releases`; across the six reference projects every release from 5.0 to 5.8 saved real packages, but 5.2 (18), 5.4 (1) and 5.8 (22) only thinly. A separate UE5.9 acceptance project exercised 8 packages saved by 5.9; none carried a packed offset. The parser targets versioned, uncooked UE4.0–5.9 editor packages: UE4-format packages (`LegacyFileVersion` -1…-7, `FileVersionUE5` = 0) with `FileVersionUE4` 214–522, and UE5-format packages with `FileVersionUE5` 1000–1018. Accepted packages may be `status=complete` when their evidence is complete.

The range is enforced in `PackageFileSummary::parse` as `OutOfScope`, not inferred later: UE3, cooked/unversioned, big-endian, package-level compression, a `FileVersionUE4` below `ue4::VER_UE4_OLDEST_LOADABLE_PACKAGE` (214), a `FileVersionUE5` below `ue5::INITIAL_VERSION`, and a `FileVersionUE4` above `ue4::VER_UE4_AUTOMATIC_VERSION` or a `FileVersionUE5` above `ue5::AUTOMATIC_VERSION` (`IsFileVersionTooNew` checks both); a versioned package flagged `PKG_Cooked` or `PKG_UnversionedProperties` is rejected there too. UE itself stops reading a package whose file version it does not know — `PackageFileSummary.cpp` bails right after `FileVersionLicensee` when `IsFileVersionTooNew` — because every field past that point may have moved, so parsing one with the latest known layout would produce tables read from the wrong offsets. `cc-uax asset` therefore exits `1` with an error document for an out-of-scope package, while `cc-uax project` indexes it as `unsupported` evidence and exits `0`. A UE5-format package always carries `FileVersionUE4` = 522 and a UE4-format one `FileVersionUE5` = 0, so a decoder compares a UE4 enumerator with `file_version_ue4` and a UE5 enumerator with `file_version_ue5`, and both kinds of package are accepted and analysed by the same decoders; the custom-version entry layout follows `LegacyFileVersion`.

UE5.9 freezes `FileVersionUE5` at 1018. Normalize its packed `LegacyFileVersion` before the version gates, including UE's zero-offset `0xF7` fixup. The optional offset table sits between the aligned summary and the name map; the summary validates its location without reading it, and the parser still uses the declared table offsets.

Development policy: this repository is in active development. Prefer the cleanest correct API and representation; do not retain obsolete 0.8 CLI/JSON compatibility unless a task explicitly requires it.

## Commands

```pwsh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked

cargo run -p cc-uax-cli -- asset <file.uasset> --view summary
cargo run -p cc-uax-cli -- asset <file.uasset> --view logic
cargo run -p cc-uax-cli -- project <project-or-content-dir>

python -m unittest discover -s tools   # tests for the tools/ scripts

# UE-derived tables: needs a UE git clone with the origin/4.x and origin/5.x release branches (--ue or CC_UAX_UE_SOURCE)
python tools/ue_tables.py --ue <UE_GIT_REPO>           # regenerate version/generated.rs, script/expr_token.rs, property/native_structs.rs and decode/blueprint_generated_classes.rs
python tools/ue_tables.py --ue <UE_GIT_REPO> --check   # fail if they drifted from UE source
```

Real-corpus acceptance is separate from ordinary workspace tests.

## Workspace layout

The root `Cargo.toml` is a virtual workspace. Keep these responsibilities separate:

- **`crates/cc-uax-core`** (library import `cc_uax_core`) — byte-bound package parsing, typed decoded values, logic graphs, diagnostics, coverage, and capability results.
- **`crates/cc-uax-project`** (library import `cc_uax_project`) — project/Content discovery, mounts, one-pass inventory, forward/reverse adjacency, World Partition ownership closure, cache placement, the per-asset resolution evidence, dependency resolutions (redirect chains, missing packages), focused default-value provenance and saved macro closures.
- **`crates/cc-uax-cli`** — the `cc-uax` binary, `asset`/`project` commands, focus selection/full-analysis attachment, process exit policy, and JSON rendering.
- **`website/`** — VitePress documentation site (not a Cargo member). GitHub Actions builds it via `.github/workflows/pages.yml` and publishes to `https://cyber-tao.github.io/cc-uax/`.

Dependency direction is `cli -> project -> core`, with `cli -> core` allowed. Core must never depend on project or CLI concerns.

The full agent package lives under `skills/cc-uax/`. Installation and release packaging must copy the whole directory, including `agents/`, `references/`, and future supporting assets.

## Core public model

The core interface is typed. JSON is a CLI renderer concern.

Important public types:

- `PackageView<'a>` binds the parsed package to the same source byte slice for its entire lifetime. Do not reintroduce an API that parses bytes A and later accepts unrelated bytes B for decoding.
- `AssetAnalysis` is the top-level single-asset result.
- `DecodedValue` represents decoded property/native values without constructing `serde_json::Value` inside the parser.
- `LogicGraph`, `GraphNode`, and `GraphEdge` preserve graph ownership and distinguish execution from data flow.
- `ParseCoverage` records requested, decoded, opaque, unsupported, and failed evidence.

Every rendered report has:

- `schema_version` (declared by `ASSET_ANALYSIS_SCHEMA_VERSION` in [crates/cc-uax-core/src/model.rs](crates/cc-uax-core/src/model.rs) and `PROJECT_REPORT_SCHEMA_VERSION` in [crates/cc-uax-cli/src/lib.rs](crates/cc-uax-cli/src/lib.rs); [report-contract.md](skills/cc-uax/references/report-contract.md) is the field-level explanation of those numbers). A third version, `PROJECT_INDEX_SCHEMA_VERSION` in [crates/cc-uax-project/src/lib.rs](crates/cc-uax-project/src/lib.rs), stamps the scanned index and gates cache reuse: bump it whenever a cached `AssetAnalysisSummary` changes meaning, or a warm scan will replay summaries built under the old one;
- `status`: `complete`, `partial`, or `unsupported`;
- machine-readable `coverage`;
- capability evidence and limitations;
- structured diagnostics.

`known_opaque` is an explicit limitation, not a successful decode. If an opaque region blocks a requested capability, the result cannot be `complete`.

## Parsing pipeline

The byte pipeline remains strictly ordered and bounded:

1. `Reader` reads little-endian primitives, `FString`, `FName`, `FGuid`, and bounded byte ranges.
2. `PackageFileSummary` validates the package tag and reads file/custom versions plus all table locations.
3. Decode all header tables within `TotalHeaderSize`, including seeks and skipped bytes. Reject header sizes shorter than the summary or larger than the file. Validate name indices and nonnegative suffix numbers for tags, values, script and pin names, optional references, extra build dependencies and metadata. An invalid name must never become a placeholder dependency.
4. Bound each export to its `serial_offset/serial_size` window. Within a declared tagged-property range, control bytes and the `None` terminator must fit and the list must close exactly at the declared end. Keep native-only exports distinct and track UObject tails, pin ends and remaining bytes within the outer export window.
5. Tagged-property and native-struct decoders return typed values. A decoder must consume exactly its declared payload or return a structured error/opaque result. A skipped tag or a binary BoolProperty must declare zero payload bytes.
6. Graph adapters convert decoded exports into graph-specific typed models.
7. Coverage and capability aggregation determines the final status.

Never guess a cursor position after a failed parse. Never parse beyond an export or property value window. Counts, indices, recursion depth, and byte arithmetic must be checked before allocation or seeking.

## Version and native-struct policy

[crates/cc-uax-core/src/version.rs](crates/cc-uax-core/src/version.rs) owns UE file thresholds, custom-version GUIDs, and named thresholds, and none of their values is written by hand. [version/generated.rs](crates/cc-uax-core/src/version/generated.rs) is produced by `tools/ue_tables.py` from the UE release branches `origin/4.0` … `origin/5.9`, read with `git show`/`git grep` only: every enumerator of `EUnrealEngineObjectUE4Version` (module `ue4`), `EUnrealEngineObjectUE5Version` (module `ue5`) and each tracked custom version (a module named after its UE struct) under its UE name (5.9 renames the two global enums to `EUnrealEngineObjectLegacyVersion` and `EUnrealEngineObjectCurrentVersion`), each custom version's `GUID`, each release's latest value in `LATEST_BY_RELEASE`, and the newest release's as `ue4::VER_UE4_AUTOMATIC_VERSION`, `ue5::AUTOMATIC_VERSION` and `LatestVersion`. Call sites use those names directly — `ue5::LARGE_WORLD_COORDINATES`, `ue4::VER_UE4_INNER_ARRAY_TAG_INFO`, `FFrameworkObjectVersion::PinsStoreFName`, `FFrameworkObjectVersion::GUID` — and say at the call site why the gate matters. The generator rejects any enumerator whose value differs between releases, so one threshold holds for every supported release. An enum or custom version an older release does not declare is `-1` in its `LATEST_BY_RELEASE`, and a value an older release named differently carries a generated `Declared as` doc comment, so a call site must check what that value meant in the older release before gating on it. Never edit a generated file and never write a version literal; to gate on a custom version that is not tracked yet, add it to the script's `CUSTOM_VERSIONS` and regenerate. The script also writes [crates/cc-uax-core/src/property/native_structs.rs](crates/cc-uax-core/src/property/native_structs.rs), the sorted inventory of structs whose `TStructOpsTypeTraits` declares `WithSerializer` or `WithStructuredSerializer` as the literal `true` in any release; a struct that has its own serializer (on that list, or flagged native in a ≥1012 tag) and that no native decoder handles (`DECODED_NATIVE_STRUCTS` in `property/native/mod.rs`, kept honest by a test) and whose payload is not a tagged block is reported as `native_struct_undecoded` with its name. The script also writes [crates/cc-uax-core/src/decode/blueprint_generated_classes.rs](crates/cc-uax-core/src/decode/blueprint_generated_classes.rs), the transitive `UBlueprintGeneratedClass` subclasses of every release, which decides which CDOs carry the sparse-class pointer; a project-defined subclass is not in it, so its CDO tail stays class payload. Adding a release to the script's `RELEASES` raises `ue5::AUTOMATIC_VERSION`, `FFrameworkObjectVersion::LatestVersion` and `FPropertyBagCustomVersion::LatestVersion` — what the parser accepts — so it must come with decoder verification. When a decoder needs to know how a release serializes something, read that release's source from a UE git clone (`git -C <UE> show origin/5.x:<path>`) instead of working from memory. Byte-width constants belong next to the reader that consumes them ([crates/cc-uax-core/src/reader.rs](crates/cc-uax-core/src/reader.rs) has `RAW_NAME_BYTES` and `FSTRING_LENGTH_BYTES`), and every header table that declares a count and an offset (names, soft object paths, imports, exports, soft package references) goes through `seek_to_table` so a new one cannot come with a weaker guard than the rest. The package metadata table declares no count, so it seeks and checks its counts itself. Both the full parser and `package_read_extent` read tables from a slice bounded by `TotalHeaderSize`.

`SerializationPolicy` carries package custom-version decisions into native decoders. A missing custom-version GUID is `-1` and normally selects the legacy layout.

Important version-gated formats include:

- `FVector`/`FRotator`/`FQuat`/`FBox`/`FBox2D`/`FMatrix`: `float` below `LARGE_WORLD_COORDINATES` (1004), `double` from 1004. `FTransform` is *not* in this list: alone among the core math types its USTRUCT is not `immutable` and `TTransformStructOpsTypeTraits` leaves `WithSerializer` commented out in every 5.0–5.8 branch, so UE writes a tagged Rotation/Translation/Scale3D block. `FTransform3f`/`FTransform3d` are immutable and keep the binary layout;
- Legacy `FPropertyTag` `BoolVal` and `HasPropertyGuid` are uint8 (PropertyTag.h), not 4-byte UBOOL, for `FileVersionUE5` < 1012;
- Legacy container tags below `PROPERTY_TAG_COMPLETE_TYPE_NAME` (1012) record only the element's *property* type. `FArrayProperty::SerializeItem` compensates by writing a full inner `FPropertyTag` between the element count and the elements, so struct arrays are decodable and that tag must be read; `FSetProperty` and `FMapProperty` write none, so a set element or map key/value struct is named from the declaring type instead, from two sources in this order. First the package's own reflected classes: an export whose class is a `Class`/`*GeneratedClass` export of the *same* package takes the key/value struct of each Blueprint variable from that class's `ChildProperties` (and its super classes in the package), which is why class exports are decoded in a first pass before every other export (`PackageReflection`, `BlockOwner::Class`). Then the source-verified `LEGACY_CONTAINER_TYPES` table, whose entries are matched by property name and, when the entry lists owners (`FLevelSequenceBindingReferences`, `UDatasmithMaterialInstanceTemplate`, `UIKRetargeter`, `FIKRetargetPose`), only when the block being read belongs to one of them. The package's own declaration beats the table. Still opaque: an instance whose class lives in another package, a struct declared by a `UserDefinedStruct` (its fields are not decoded), and native owners the table does not list. The same tags cannot tell a `uint8` from an enum-backed byte (an 8-byte `FName`), so a container with a bare `ByteProperty` slot is decoded under each width assignment and only the one that fills the declared value window exactly, with valid name indices, is accepted; several different fits are `@opaque` `ambiguous_legacy_byte_width`. Exact fit of a declared window is what makes this probing legitimate, unlike "longest consume wins" probing, which is not allowed;
- `UMetaData::Serialize` runs `Super::Serialize` first, so the metadata maps begin after `UObject`'s `PossiblySerializeObjectGuid`, and the root map exists only from `FEditorObjectVersion::RootMetaDataSupport`;
- `FInstancedStruct`: legacy optional editor header/version versus modern payload;
- `FInstancedPropertyBag`: `FPropertyBagCustomVersion` desc layout, verified through UE5.9; version 4 (`PropertyFlags`) appends a `uint64` per desc and version 5 (`KeyTypes`) appends a map key type after it, so 5 is the highest known layout;
- `FStateTreeInstanceData`: legacy tagged instance data versus custom instance storage;
- `FPCGPoint`: legacy tagged properties versus structured field-mask serialization;
- Niagara, Sequencer, and EdGraph pin fields controlled by their owning custom versions;
- PropertyTag extensions: `OverridableInformation` (0x02, `FileVersionUE5` ≥ 1011 / UE5.4+) and `HasExternalsObjects` (0x04, UE5.8+);
- A versioned `OptionalProperty` before `PROPERTY_TAG_COMPLETE_TYPE_NAME` writes an inner property tag when set. Check the inner tag's type and size. For maps, the property-level `ExperimentalOverridableLogic` flag selects `Replaced` even without an object-level override. A replacement contains a count and pairs. A delta requiring unavailable defaults stays opaque.
- `FText` Base history `DevNotes` when FortniteMain ≥ 260 and the archive is not FilterEditorOnly (UE5.8 editor packages). For `FFormatArgumentValue::Gender`, UE4.13 through 5.2 save the type only and 5.3+ append a uint64. Use the saving release at the shared file version 1009. Keep ambiguous values opaque. A nonempty TextGenerator payload requires registry-dependent opaque evidence, including when used in EdGraph pin text.
- A CDO is written by `UClass::SerializeDefaultObject` (no UObject GUID); a BlueprintGeneratedClass CDO then writes the FPackageIndex `SparseClassDataStruct` from `FUE5MainStreamObjectVersion::SparseClassDataStructSerialization`, and the struct's tagged payload only when the editor-only `bIsSparseClassDataSerializable` was set, so a valid pointer with nothing after it is complete evidence (`not_serialized`).
- `UObjectRedirector::Serialize` is `UObject::Serialize` followed by the `DestinationObject` FPackageIndex, unchanged across UE4.0–5.9; the decoded target is `exports[].redirector_destination`.
- UE4-format packages (`FileVersionUE5` = 0) select every branch with `FileVersionUE4` and the custom versions they carry, a missing one being -1. The core types a UE4-format package stores natively are UE4's `immutable` set (the float variants of `FGuid`, `FVector`, `FVector4`, `FVector2D`, `FTwoVectors`, `FPlane`, `FRotator`, `FQuat`, `FPackedNormal`, `FPackedRGB10A2N`, `FPackedRGBA16N`, `FIntPoint`, `FIntVector`, `FColor`, `FLinearColor`, `FBox`, `FBox2D`, `FOrientedBox`, `FMatrix`, `FDateTime`, `FTimespan`; `FIntVector` and `FBox2D` became immutable in 4.5 and 4.9 without a version bump, so they follow the newest loader and are binary), `FRichCurveKey` from `VER_UE4_SERIALIZE_RICH_CURVE_KEY`, and the structs with their own serializer; every other math struct is tagged there. `FMovieSceneFloatChannel` is tagged until `FSequencerObjectVersion::SerializeFloatChannelCompletely`;
- UE4 `FText`: below `VER_UE4_FTEXT_HISTORY` it is the source string, namespace and key from `VER_UE4_ADDED_NAMESPACE_AND_KEY_DATA_TO_FTEXT`, then the flags, with no history byte; a `None` history reads the culture-invariant string only from `FEditorObjectVersion::CultureInvariantTextSerializationKeyStability`; `CurrencyCode`, `TimeZone`, `AlwaysSign` and the format-argument name and type byte each have their own gate;
- UE4 soft paths below `VER_UE4_ADDED_SOFT_OBJECT_PATH` are one `FString`, split into asset and sub path as `FSoftObjectPath::SetPath` does; `AssetObjectProperty`, `AssetClassProperty`, `MulticastDelegateProperty` and the `StringAssetReference`/`StringClassReference` structs decode as their later names do, and an `FFieldPath` owner follows `FFortniteMainBranchObjectVersion` or `FReleaseObjectVersion` `FFieldPathOwnerSerialization`;
- UE4 legacy containers: below `VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT` (509) a set or map tag names no element types, and below `VER_UE4_INNER_ARRAY_TAG_INFO` (500) a struct array has no inner tag. Both are resolved from the package's reflected classes (below `FCoreObjectVersion::FProperties` the declarations are the `UProperty` exports, ordered by `Children` and `UField::Next`), then from `LEGACY_CONTAINER_TYPES`, which carries property types and not only struct names. A struct array that stays unresolved is read as tagged elements, and only a binary-struct array fails with `property_tag_missing_inner_struct_name`;
- UE4 graph pins: `FEdGraphPinType` is tagged below `VER_UE4_EDGRAPHPINTYPE_SERIALIZATION` and its category names, container fields, member reference and const flag follow `PinsStoreFName`, `EdGraphPinContainerType`, `FBlueprintsObjectVersion::AdvancedContainerSupport`, `VER_UE4_MEMBERREFERENCE_IN_PINTYPE` and `VER_UE4_SERIALIZE_PINTYPE_CONST`. A node writes its pins inline only from `FBlueprintsObjectVersion::EdGraphPinOptimized` (and always in a UE5-format package); before it the pins are `EdGraphPin` objects listed by the node's `Pins`/`DeprecatedPins` property and identified as `export:<N>`, and a pin that does not resolve makes the node's pins incomplete. `FUserPinInfo` has its own layout below `VER_UE4_SERIALIZE_PINTYPE_CONST` (456);
- UE4 script structs: `UFunction` writes its event-graph pair from `VER_UE4_SERIALIZE_BLUEPRINT_EVENTGRAPH_FASTCALLS_IN_UFUNCTION`; `UClass` interfaces sit before `ClassGeneratedBy` below `VER_UE4_UCLASS_SERIALIZE_INTERFACES_AFTER_LINKING` and `bCooked` exists from `VER_UE4_ADD_COOKED_TO_UCLASS`; the `FField` flags word is written unconditionally in 4.25–5.7 and only for a non-filtered package from 5.8, which the saving engine version decides. Below `FProperties` a variable, parameter or local is an export of class `<X>Property` whose block is `UField::Next`, `ArrayDim`, `PropertyFlags`, `RepNotifyFunc`, a replication condition from `FReleaseObjectVersion::PropertiesSerializeRepCondition` and the class's own fields, with no `ElementSize` or `RepIndex`;
- Kismet bytecode is never version-gated by UE, so the layout comes from the era. Property pointers are object indices below `FProperties` and `FFieldPath`s from it; `EX_Let` carries its pointer from 4.9 and `EX_Context` has an r-value type byte through 4.8; names are 8 bytes in memory through 4.4; `EX_TextConst` is three sub-expressions through 4.11 and literal-typed from 4.12; `EX_SetArray` writes the inner property below `VER_UE4_CHANGE_SETARRAY_BYTECODE`. A `FileVersionUE4` between two releases (`release_era`) is ambiguous, so both layouts are walked, the newer first, and the first whose walk consumes `SerializedScriptSize` and agrees with `BytecodeBufferSize` wins: an exact fit of two declared sizes. The layout used is recorded on the decoded bytecode;
- A view that captures no properties still walks the tagged block of script-struct and `UProperty` exports, because the `UStruct`/`UProperty` block is found from where that block ends.
- `FRawAnimSequenceTrack` bulk arrays from `FUE5ReleaseStreamObjectVersion` 39 (`ScaleKeys` from `VER_UE4_ANIM_SUPPORT_NONUNIFORM_SCALE_ANIMATION`); below 39, and throughout 5.0, it is tagged. `FSmartName` writes a `uint16` UID below `FAnimPhysObjectVersion` 5 and an `FGuid` below 10.
- `FMaterialOverrideNanite`: the legacy three-field layout below `FFortniteReleaseBranchCustomObjectVersion` 11, a cooked flag plus a tagged block from it. `FFontData`: a `bIsCooked` prefix from `FEditorObjectVersion` 9, tagged before. Material inputs (`FExpressionInput` and the `FMaterialInput<T>` structs) are tagged below `FCoreObjectVersion` 1, and their `InputName` is an `FString` below `FFrameworkObjectVersion` 31.

The same `FileVersionUE5` does not guarantee the same layout: UE5.7–5.9 share `1018` despite differences such as `FObjectImport::PackageName` gating, `FInstancedPropertyBag` desc fields and the optional packed offset, so custom versions and, where needed, the engine version must gate those formats.

Only classify a struct as native when UE4.0–5.9 source actually provides binary/structured custom serialization. Two things make that true: `WithSerializer = true` in the struct's `TStructOpsTypeTraits`, or `immutable` on its `USTRUCT` (which sets `STRUCT_Immutable` and routes `UScriptStruct::SerializeItem` through `SerializeBin`). A `WithSerializer` that is commented out or returns `false`, on a struct that is not immutable, means tagged properties — and inventing a layout for a struct the engine does not declare at all is never acceptable.

At decode time, from `FileVersionUE5` 1012 the tag's `HasBinaryOrNativeSerialize` flag decides, for a struct property and for the struct elements of a container alike, since a container's flag is the OR of its elements' flags: without it the payload is tagged and no native decoder runs (`FStructProperty::UseBinaryOrNativeSerialization`, PropertyStruct.cpp). With it, a known native decoder runs. A flagged struct with no decoder is read as a tagged block, because UE sets the flag for any `WithSerializer` struct even when its `Serialize` returns false, as `FFontOutlineSettings` does; only a payload that is not a tagged block either is an unknown native struct. A whole-value struct whose native decode fails or does not fill the declared window is re-read as a strict tagged block (clean status, exact end) before it falls back, keeping the native error when that also fails.

Known native formats require exact consumption. Unknown registry-dependent or compiled payloads must retain type, byte range, size, reason, and preview as `known_opaque`; do not silently discard a tail. A value no decoder could read is a `DecodedValue::Opaque` built from `OpaqueValue` (typed reason, message, type and byte range); no other opaque shape may be introduced in decoded values. A project report aggregates those regions per (kind, type, reason) with region and byte totals rather than listing each one — the full per-region ranges stay in the `asset` and `--focus` output — so opaque bytes remain attributable at both levels.

Opaque evidence must say *why*, not just *that*. An export tail after a property block that closed where it should is the class's own serializer data and is expected; one after a block that never closed is unattributed and is the signal that a decoder is missing something. `coverage` separates the two (`class_payload_bytes` versus `unattributed_tail_bytes`) because on a real project the first runs to gigabytes of mesh and lightmap data and would otherwise bury the second.

Some classes never write a tagged block at all: `URigHierarchy`, `URigVM`, `ULandscapeHeightmapTextureEdgeFixup` and the whole `UInterchangeBaseNode` family (77 classes in 5.0–5.3, written only as a `FAttributeStorage`) do not call `Super::Serialize`. From `FileVersionUE5` 1010 the export table says so directly — `UObject::SerializeScriptProperties` is what marks `ScriptSerializationStart/EndOffset`, a written block is never shorter than its `None` terminator, so a zero range means no block (`SavePackage2.cpp` asserts it; `LinkerLoad.cpp` skips tagged loading on it) — and older packages use a source-verified class list (`is_native_only_payload_class`). Such an export is `property_status = native_only` with one `class_payload` region; running the tag loop on it fabricated properties out of whatever bytes resolved to a name. Conversely a class that writes data *before* its block (`UAssetImportData`'s JSON source-file list) needs a prefix decoder, or the tag loop starts in the middle of that data on packages without a declared range.

Byte conservation is computed from the spans each decoder claims, not from a high-water mark: bytes between two claims are a `decoder_gap` region counted as unattributed, and bytes two decoders both claim are `unclassified_bytes`. A diagnostic raised inside a nested tagged block reaches the report through `ParseCtx::nested_diagnostics`, re-rooted under the property that holds it, and any opaque property value downgrades `tagged_properties`; a value nobody could decode must never leave the asset `complete`.

## Graph adapters

Graph identity is part of correctness:

- **K2/EdGraph** — group nodes by their owning graph; preserve exec/data edges, member references, defaults, pin types, and `UserDefinedPins/FUserPinInfo`. Never join nodes solely by display name.
- **RigVM/ControlRig** — use the RigVM model as the authoritative graph and decode `URigVMLink` source/target paths. Do not double-count editor mirror graphs. Compiled VM bytecode and compressed hierarchy remain named opaque capabilities until structured support exists.
- **StateTree** — expose states, tasks, conditions, and transitions, including the fields that are easy to miss because they live elsewhere: `SingleTask` and `Considerations` on the state, and `Evaluators`, `GlobalTasks` and `RootParameterPropertyBag` on the editor data. Retain PropertyBag gaps as PCG does. Keep the raw editor-data index as evidence, including negative import indices. Only an editor-data export of the correct class and ownership contributes states and decoded graph coverage.
- **PCG** — expose nodes, pins, and edges; retain explicit PropertyBag gaps.
- **Niagara** — normalize supported editor graphs through the EdGraph model and retain unsupported VM/GPU payloads as the `niagara_compiled` capability limitation.
- **Kismet bytecode** — `UStruct::Serialize` (`SuperStruct`, `Children`, `ChildProperties`, the two script sizes), `UFunction::Serialize` and `UClass::Serialize` are decoded as structured fields, and the `Script` stream is disassembled per `UObject/ScriptSerialization.inl`. Two sizes bracket that stream and they are different numbers: `BytecodeBufferSize` is the in-memory buffer the VM executes (a pointer is 8 bytes, an `FScriptName` is 12) and `SerializedScriptSize` is the on-disk length (the same pointer is a 4-byte `FPackageIndex`, the same name an 8-byte linker `FName`). Agreeing with only one of them is not evidence the walk is right, so both are checked. An unknown opcode has an unknown payload and must fail rather than be skipped. Opcode values come from the generated [script/expr_token.rs](crates/cc-uax-core/src/script/expr_token.rs) (`EExprToken` under its UE names), which the generator checks for value changes across releases.
- **Blueprint semantics** — `blueprint_semantics` (logic and full views) is derived from decoded exports: macro instances and saved macro bodies, Timeline templates and tracks, curve channels, animation nodes and Blueprint variable declarations. A record carries identity, links, counts and scalar summaries and points at its export through `evidence` (`export_index`, `property_path`); it never copies structured settings, which stay on `exports[].properties` (the logic view still captures those export properties for the classes the semantic view uses). Animation nodes are recognized by UE class name — `AnimGraphNode_*` in any module, plugins included, and the five `AnimState*Node` classes — not by module. Ordered bytecode `operations` and the `blueprint_bytecode_operations` capability exist only in the full view (and in project `--focus` analyses, which are full); the logic view keeps the bytecode summary, histogram and references. Project scans use `analyze_for_index()` and build neither the operations nor the semantic view.
- **Remaining compiled gaps** — `niagara_compiled`, `rig_vm_bytecode` and `rig_hierarchy` are still the same shape of gap: the source-level graph decodes, the compiled form does not, and each must be a named capability rather than an anonymous export tail.

Stable node identity must include graph ownership and serialized identity. Edges must not cross graph boundaries unless the serialized format contains an explicit cross-graph reference.

## Project analysis

`cc-uax-project` discovers either a project directory/`.uproject` or a `Content` directory and scans mapped assets once. Passing an explicit `.uproject` file selects that file even when sibling platform `.uproject` files share the same Content tree. A directory or Content path with more than one `.uproject` does not fail: which Content tree to scan was never in doubt, only which descriptor supplies entry points, so the scan proceeds with `project_file` unresolved, reads the shared `Config/`, and reports the candidates as a `Config` diagnostic. Platform variants sharing one Content tree are a normal layout, and failing there made those projects unscannable by their Content path.

The default mount set is `/Game` plus every plugin content root under `Plugins/`, mounted as `/{.uplugin base name}/` the way `FPluginManager` does. The descriptor name is authoritative, not the directory name — they differ often enough in real projects that guessing produces package paths the project does not contain. An explicit `--mount` augments the discovered set and replaces only a root it names.

Configured roots come from `GameMapsSettings` *and* the `ProjectPackagingSettings` cook lists (`MapsToCook`, `DirectoriesToAlwaysCook`). Cook arrays evaluate `+`, `.`, `-`, `!` and unprefixed assignment in file order, with each platform starting from an independent copy of the default lists; roots are the union of the default and platform results. `ConfigReference.source` retains one contributing source, preferring the default and then sorted platform order. A `Config/<Platform>/` directory counts as a platform override only when its config actually changes an entry point; most hold packaging or SDK settings only.

The index contains:

- asset inventory and canonical package paths, each with its `FileVersionUE5` or `FileVersionUE4`;
- forward and reverse reference adjacency. For both package edges and game-usage bits, use the first explicit `FObjectImport::PackageName` on the import chain, falling back to its package row. On filtered 5.8+ packages clear the `ObjectName` placeholder before attribution. Keep the object's saved outer path independent of package ownership;
- configured-root reachability and resource classification summaries, with each root marked `indexed`, `referenced_only`, or `unresolved` — a resolved name alone never proved the root exists in the scan;
- read/index/parse failures with paths and stages;
- World Partition `ExternalActors`/`ExternalObjects` ownership;
- external-package ownership closure: World Partition external packages owned by their map, plus the transitive Level Instance / Packed Level Actor sub-levels whose `WorldAsset` / `PackedWorldAsset` was decoded on those actor classes, including nested external packages and terminating cycles;
- per-asset logic, capability, and coverage summaries needed by the requested focus;
- per-asset resolution evidence: a package's own export names as sorted 64-bit hashes (absolute export names stay strings), redirector destinations, Blueprint class declarations with saved CDO properties, and bounded object-reference examples;
- `dependency_resolutions`: linker-table and value references classified by redirect chain, missing package, unavailable package, cycle or unserialized object (`object_not_serialized` says only that the saved export table lacks the object; a constructor or PostLoad may create it), without rewriting `forward`/`reverse`.

Report CDO provenance in `focused_defaults`. `UClass::SerializeDefaultObject` compares a property with its super class value. For a property introduced by the declaring Blueprint, an omitted value supports the type’s empty value only when `unresolved_reason=omitted_equals_type_default`. Preserve `declared_not_serialized` for deprecated or skipped fields and `struct_value_missing` for missing struct data. Never infer an omitted default from an unclosed CDO property block. Reserve `native_default_unknown` for properties that no indexed Blueprint class in the chain declares.

`ProjectIndex::resolve_class_default_fields` returns `Result<_, DefaultFieldError>` and shares a 65,536-query budget across the supplied class list. Invalid dimensions and exhausted budgets become CLI `Focus` failures while preserving the report; strict exits `2` and `--allow-partial` exits `0`. Saved CDO identity comparisons follow UE's case-insensitive naming.

Macro closures are composed in `ProjectIndex::focused_macro_closures`: it loads dependencies only along actually called graph bodies, at most once per package for the focused request, from the supplied mounts (package names match case-insensitively, as in UE) and resolves each closure over the saved catalogs; the CLI only attaches the result. Unused catalog graphs introduce no dependencies. Engine standard macros live in `/Engine/EditorBlueprintResources/StandardMacros` and are a dependency like any other, so they need that package mounted.

Strict mode is the default. `ScanFailureStage::is_hard` covers mapped read/index/parse failures, in-scan mount errors, explicit `--cache-file` failures and focus errors. Failure of the default system cache produces a `Cache` warning and does not make the evidence partial. `Discovery`, `Ownership` and `Config` failures remain in `failures` and affect completeness without aborting the scan. Inherent partial or unsupported evidence alone also exits zero. `--allow-partial` changes the exit code for hard scan failures without changing the report.

A package rejection must stay classified. `PackageRejection::OutOfScope` covers readable formats this tool deliberately does not target (cooked/unversioned, UE3, big-endian, package-level compression, `FileVersionUE4` below 214, any file version above the newest known); the scanner indexes those as `unsupported` evidence with a reason, counts them in `analysis.unsupported_assets` and `reachability.unsupported_packages`, and keeps them out of `failures`. `PackageRejection::Malformed` covers bytes that are not a readable package and stays a `Parse` failure. Collapsing the two back into one error is the defect this split exists to prevent.

Project cache data defaults to the operating system cache directory. Never create a cache inside the analyzed project by default. Fresh cache entries may reuse validated references and compact per-asset analysis summaries, including the resolution evidence above, for unchanged packages. `--cache-file` explicitly selects a file and `--no-cache` disables caching.

Cache validity is `mtime` and `size` plus the crate version *and* the analysis/index schema versions. The crate version alone is not enough: during development it stays put across decoder fixes, so a warm scan would replay pre-fix summaries for every unchanged file. Any change to what a cached summary means must bump a schema version, and `--no-cache` is the right default while iterating on a decoder.

Verify cache ownership before any reset, migration or write. Use only new or empty files and recognized cc-uax caches. An unmarked SQLite cache with `user_version` 5 requires validation of its table structure and tool identity. Recheck ownership and identity inside write transactions and reject stale writers. Format diagnostic paths and embedded paths in messages consistently, using project-relative paths, external mount aliases and the system cache label. Only the explicit custom cache path may be echoed.

`ProjectLayout::plugin_content_roots` returns both roots and discovery failures. Mount construction and scanning must preserve those failures.

## CLI contract

The supported command shape is:

```text
cc-uax asset <FILE> [--view summary|logic|properties|references|full]
cc-uax project <PROJECT_OR_CONTENT_DIR>
  [--focus <PACKAGE_OR_GLOB>]...
  [--mount <PACKAGE_PREFIX=DIR>]...
  [--allow-partial]
  [--cache-file <FILE> | --no-cache]

Global options (apply to both commands):
  [--compact]                   # Emit compact JSON (no pretty-printing)
  [--max-output-bytes <BYTES>]  # Budget UTF-8 JSON, retaining required top-level evidence
  [-o, --output <FILE>]         # Create a new report file instead of writing to stdout
  [--overwrite]                 # With --output, permit replacement of an ordinary file
```

`--view` defaults to `full`. `--mount` accepts project-relative and absolute directories. Both `--focus` and `--mount` are repeatable. In focus patterns `?` matches one Unicode scalar other than `/`, `*` stays within a segment and `**` can cross segments. Full analyses run on up to 8 threads and include `focused_defaults` and `macro_closures` where applicable. `cc-uax --version` prints the package version, 12-hex-digit git revision (`unknown` without git metadata, no dirty flag) and the asset, project and index schema versions.

`--max-output-bytes` first removes ordered bytecode operations, property values, pins and graph elements, then shortens large sections, prioritizing focused analyses over inventory. Only the top-level evidence is protected. Mark omitted detail or a minimum report over budget with `output.truncated=true`. Count final UTF-8 bytes including `output` and excluding the trailing newline.

Keep the command surface centered on the explicit `asset` and `project` workflows; do not add alternate content-selection APIs.

Publish reports and error documents atomically. Refuse existing targets unless `--overwrite` is explicit. Always protect inputs, project source files, caches, sidecars and aliases. A refused or failed write exits `1` with stderr only. Never retry it with an error document.

For analysis commands, exit `0` with a report when no hard failure occurred or `--allow-partial` applies. A strict `project` hard failure still writes a report and exits `2`. Exit `1` means no report. Usage errors print help or usage information to stderr and leave files alone. Runtime failures, including an out-of-scope single asset, emit an error document with `schema_version`, `status="error"` and `message` on stderr and to a permitted, writable `--output`. Check the exit code before consuming any file. Keep [report-contract.md](skills/cc-uax/references/report-contract.md) in sync with field and exit semantics. Avoid duplicating its field lists in the README or SKILL.md.

The CLI must not drive parser decisions or infer graph edges from rendered text.

## Diagnostics, coverage, and capabilities

Diagnostics use stable machine-readable fields: `severity`, `code`, `path`, `message`, an optional byte `offset`, and optional typed `details`.

Coverage is evidence accounting, not a marketing counter. At minimum it must distinguish:

- requested evidence;
- structured decoded evidence;
- classified opaque evidence;
- unsupported capabilities;
- errors/failures;
- unclassified bytes, which are always a defect.

An empty diagnostics array alone does not prove completeness. Status is computed from diagnostics, coverage, capability requirements, and project scan failures.

## Validation

Real-corpus acceptance is separate from ordinary workspace tests, and is run by `tools/corpus_acceptance.py`:

```
python tools/corpus_acceptance.py <PROJECT_OR_CONTENT_DIR> [<MORE>...] [--update-baseline] [--no-warm-check] [--repeat N] [--output-dir <DIR>]
```

The harness stores `baseline.json` in `--output-dir` (default `<temp>/cc-uax-corpus`), keeps reports in separate `run-*` directories by stable corpus ID and uses temporary caches. Validate the baseline before scanning. Use `--update-baseline` only for an intentional update of the selected projects. If an older baseline cannot be matched unambiguously, retain it and use the current harness with the original checkout and inputs in a new output directory to establish a comparable baseline. Do not commit external assets, generated reports, caches, absolute local paths or secrets.

The harness checks invariants that hold for any corpus — `unclassified_bytes == 0`, `discovered == indexed + failed` (no remainder term: a remainder made it hold by construction), asset-status accounting, grouped opaque regions and bytes reconciling with `coverage` — then compares against a recorded baseline in one direction only: evidence may improve, never degrade. Run it after any decoder, classification, or report-shape change; a change that silently reclassifies packages or loses evidence shows up there and not in `cargo test`. Record the FileVersionUE5 and FileVersionUE4 distributions it reports, since it is the only statement of which version gates real assets actually exercised. The same holds for `engine_releases`, which distinguishes 5.7–5.9 where the file versions cannot, and a release falling out of the baseline is a regression. Each scan also records wall time and peak memory and compares them against the baseline as warnings only, since both depend on the machine (time only above a 5 s baseline; memory only above a 1 GiB baseline peak and a 512 MiB rise, because a smaller peak or rise is scheduling noise; `--repeat N` runs each cold scan N times and keeps the minimum time and peak, and differing cold reports are an invariant problem), and it reruns every corpus against the warm cache (skip with `--no-warm-check`) and checks that the warm report reproduces the cold one except `stats`.

## Conventions

- Keep `tools/` scripts compatible with Python 3.9+ using only the standard library. Each has a `test_*.py` beside it. Run `python -m unittest discover -s tools` and exercise platform-specific installers in isolated environments.
- Preserve little-endian behavior and checked window arithmetic.
- Prefer existing dependencies; core remains small and filesystem-independent.
- Add hand-built byte-vector regression tests for parser changes and integration tests for project/CLI behavior.
- Test version gates at threshold-1, threshold, missing GUID, and truncation.
- Keep English identifiers, log messages, diagnostic codes, API fields, and commit messages.
- Do not hide parse errors, silently count them as skipped, or convert partial evidence into success.
- Do not commit external assets, generated corpus reports, caches, absolute local paths, or secrets.
