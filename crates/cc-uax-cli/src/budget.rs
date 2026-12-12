//! Output-size budgeting for rendered JSON reports.
//!
//! An AI tool that invokes `cc-uax` has a bounded context window. A single large
//! Blueprint or a whole project index can render into many megabytes of JSON,
//! which can overflow that window. `--max-output-bytes` lets the
//! caller cap the rendered size to whatever space it has left.
//!
//! Budgeting is a **presentation concern only**. It never alters evidence: the
//! skeleton — `schema_version`, `status`, `summary`, `coverage`, `capabilities`,
//! `diagnostics`, `known_opaque`, `stats`, `analysis`, `layout`, `mounts`,
//! `entry_points`, and the project `reachability` roots and counts — is
//! preserved. Heavy detail (property values, pins, graph elements, whole
//! sections, and large reachability package lists) is elided in a deterministic
//! priority order and an `output` block records exactly what was dropped so the
//! caller can re-query a narrower `--focus`/`--view`.

use crate::ProjectReport;
use anyhow::{Context, Result};
use cc_uax_core::AssetAnalysis;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::io;

/// Fallback headroom for the `output` block when it cannot be measured at all.
///
/// Before any elision the block is measured exactly instead: charging a reserve
/// up front made every budget behave as if it were that much smaller, so a report
/// that already fit still lost detail and was labelled truncated.
const OUTPUT_BLOCK_RESERVE: usize = 512;

/// Every label the elision tiers can report, in the order they run.
///
/// The reserve is measured from this list rather than guessed, so it stays an
/// upper bound when a tier is added. A flat guess was a compact-sized number
/// applied to pretty output too, where the same block is roughly twice as large —
/// which is how a pretty render could exceed the budget it was given.
const ELISION_TIER_LABELS: [&str; 7] = [
    "bytecode_operations",
    "property_values",
    "pins",
    "graph_elements",
    "section_truncation",
    "sections",
    "reachability_sets",
];

/// A report that can become its JSON tree without both being alive at full size.
///
/// `serde_json::to_value(&report)` holds the typed report and the whole tree at
/// once. Implementors move their heavy collections out first and convert them
/// element by element while consuming them, so each typed element is freed as soon
/// as its tree exists. The tree is the same one `to_value` would build.
pub(crate) trait BudgetSource: Serialize + Sized {
    fn into_budget_value(self) -> serde_json::Result<Value>;
}

impl<T: Serialize> BudgetSource for &T {
    fn into_budget_value(self) -> serde_json::Result<Value> {
        serde_json::to_value(self)
    }
}

/// Converts `items` into a JSON array, freeing each element once it is converted.
fn consume_into_array<T: Serialize>(items: Vec<T>) -> serde_json::Result<Value> {
    let mut converted = Vec::with_capacity(items.len());
    for item in items {
        converted.push(serde_json::to_value(&item)?);
    }
    Ok(Value::Array(converted))
}

/// Inserts a collection that was taken out before conversion, but only when the
/// original would have serialized it (the fields skip an empty collection).
fn insert_taken(root: &mut Value, key: &str, taken: Option<Value>) {
    if let (Some(value), Value::Object(map)) = (taken, root) {
        map.insert(key.to_owned(), value);
    }
}

impl BudgetSource for AssetAnalysis {
    fn into_budget_value(mut self) -> serde_json::Result<Value> {
        let exports = std::mem::take(&mut self.exports);
        let graphs = std::mem::take(&mut self.graphs);
        let mut root = serde_json::to_value(&self)?;
        drop(self);
        insert_taken(&mut root, "graphs", consume_graphs(graphs)?);
        insert_taken(&mut root, "exports", consume_exports(exports)?);
        Ok(root)
    }
}

fn consume_exports(exports: Vec<cc_uax_core::AssetExport>) -> serde_json::Result<Option<Value>> {
    if exports.is_empty() {
        return Ok(None);
    }
    consume_into_array(exports).map(Some)
}

fn consume_graphs(graphs: Vec<cc_uax_core::LogicGraph>) -> serde_json::Result<Option<Value>> {
    if graphs.is_empty() {
        return Ok(None);
    }
    consume_into_array(graphs).map(Some)
}

impl BudgetSource for ProjectReport {
    fn into_budget_value(mut self) -> serde_json::Result<Value> {
        let focused = std::mem::take(&mut self.focused);
        let mut root = serde_json::to_value(&self)?;
        drop(self);
        if !focused.is_empty() {
            let mut analyses = Map::new();
            for (package, analysis) in focused {
                analyses.insert(package, analysis.into_budget_value()?);
            }
            insert_taken(&mut root, "focused", Some(Value::Object(analyses)));
        }
        Ok(root)
    }
}

/// A named elision tier: a label plus the transform it applies to the report.
type ElisionTier = (&'static str, fn(&mut Value) -> usize);

/// Render `value` as JSON constrained to at most `budget` UTF-8 bytes.
///
/// When the full render already fits, an `output` block with `truncated=false`
/// is still added (the caller opted in by passing a budget). When it does not
/// fit, heavy detail is elided in priority order until it fits or only the
/// skeleton remains; the skeleton is always emitted as valid JSON even if it
/// alone exceeds a very small budget.
///
/// Takes the report by value and drops it as soon as its JSON tree exists, so the
/// typed report and the tree are never alive together.
pub(crate) fn render_within_budget<T: BudgetSource>(
    value: T,
    budget: usize,
    compact: bool,
) -> Result<String> {
    let mut root = value
        .into_budget_value()
        .context("failed to serialize report for budgeting")?;
    if !root.is_object() {
        // Our reports are always JSON objects; anything else is emitted as-is.
        return render(&root, compact);
    }

    let mut elided: Vec<Value> = Vec::new();
    // Count the actual document, including the comma, indentation and
    // emitted_bytes digits. A reserve would discard detail from reports that fit.
    if measure(&root, compact) <= budget {
        if size_with_output(&mut root, compact, false, budget, &elided) <= budget {
            return render(&root, compact);
        }
        if let Value::Object(map) = &mut root {
            map.remove("output");
        }
    }

    // Past this point elision is happening, so the block will carry entries whose
    // final size is not yet known. Reserve the largest block any run could write:
    // recomputing the target between tiers lets a larger budget skip an early tier
    // and then lose more to a later one, which is not monotonic in the budget,
    // while a reserve smaller than the block actually written overshoots the cap.
    let target = budget.saturating_sub(worst_case_block_size(compact));
    let detail_steps: [ElisionTier; 4] = [
        ("bytecode_operations", tier_bytecode_operations),
        ("property_values", tier_property_values),
        ("pins", tier_pins),
        ("graph_elements", tier_graph_elements),
    ];
    for (label, step) in detail_steps {
        if measure(&root, compact) <= target {
            break;
        }
        let dropped = step(&mut root);
        if dropped > 0 {
            elided.push(json!({ "section": label, "dropped_elements": dropped }));
        }
    }
    // Budget-aware: keep as many leading section elements as fit before the next
    // tier drops whole sections, so a tight budget still returns leading detail.
    if measure(&root, compact) > target {
        let dropped = tier_truncate_sections(&mut root, target, compact);
        if dropped > 0 {
            elided.push(json!({ "section": "section_truncation", "dropped_elements": dropped }));
        }
    }
    let tail_steps: [ElisionTier; 2] = [
        ("sections", tier_sections),
        ("reachability_sets", tier_reachability_sets),
    ];
    for (label, step) in tail_steps {
        if measure(&root, compact) <= target {
            break;
        }
        let dropped = step(&mut root);
        if dropped > 0 {
            elided.push(json!({ "section": label, "dropped_elements": dropped }));
        }
    }

    // We already tried the complete document. Even when nothing could be
    // elided the minimum document (including output) exceeds this budget.
    size_with_output(&mut root, compact, true, budget, &elided);
    render(&root, compact)
}

// Replacing a one-digit placeholder changes no other serialized bytes.
// A carry (e.g. 999 -> 1002) may add another digit.
fn size_with_output(
    root: &mut Value,
    compact: bool,
    truncated: bool,
    budget: usize,
    elided: &[Value],
) -> usize {
    insert_output_block(root, truncated, budget, 0, elided);
    let measured = measure(root, compact);
    let mut bytes = measured;
    loop {
        let exact = measured.saturating_add(bytes.ilog10() as usize);
        if exact == bytes {
            root["output"]["emitted_bytes"] = json!(bytes);
            return bytes;
        }
        bytes = exact;
    }
}

/// What appending the `output` block costs a real document, for a given set of
/// elided entries.
///
/// Measured rather than assumed, since it depends on how many tiers reported and
/// on whether the render is compact or pretty.
fn output_block_size(budget: usize, compact: bool, elided: &[Value]) -> usize {
    let mut probe = json!({});
    insert_output_block(&mut probe, true, budget, budget, elided);
    let measured = measure(&probe, compact);
    if measured == usize::MAX {
        OUTPUT_BLOCK_RESERVE
    } else {
        // The probe is `{ "output": … }`, so subtracting the wrapping braces
        // leaves the cost of appending the block to a real document.
        measured.saturating_sub(2)
    }
}

/// An upper bound on the `output` block: every tier reporting, with the widest
/// numbers any of its fields could hold.
///
/// Independent of the budget on purpose, so the reserve — and therefore how much
/// detail a given budget keeps — stays monotonic in the budget.
fn worst_case_block_size(compact: bool) -> usize {
    let elided: Vec<Value> = ELISION_TIER_LABELS
        .iter()
        .map(|label| json!({ "section": label, "dropped_elements": usize::MAX }))
        .collect();
    output_block_size(usize::MAX, compact, &elided).saturating_add(1) // separating comma
}

fn insert_output_block(
    root: &mut Value,
    truncated: bool,
    budget: usize,
    emitted: usize,
    elided: &[Value],
) {
    if let Value::Object(map) = root {
        map.insert(
            "output".to_string(),
            json!({
                "truncated": truncated,
                "budget_bytes": budget,
                "emitted_bytes": emitted,
                "elided": elided,
            }),
        );
    }
}

fn render(value: &Value, compact: bool) -> Result<String> {
    if compact {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    }
    .context("failed to render JSON")
}

/// An `io::Write` that only counts what it is given.
struct CountingSink {
    bytes: usize,
    newlines: usize,
}

impl io::Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes += buf.len();
        self.newlines += buf.iter().filter(|byte| **byte == b'\n').count();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The byte length `render` would produce, without building the text.
fn measure(value: &Value, compact: bool) -> usize {
    measure_nested(value, compact, 0)
}

/// What `value` adds to a document when it sits `depth` levels below the root.
///
/// Compact JSON is position independent. Pretty JSON indents each line by two
/// spaces per level and a line only starts after a newline, so a value rendered
/// on its own grows by `2 * depth` bytes per newline it contains.
fn measure_nested(value: &Value, compact: bool, depth: usize) -> usize {
    let mut sink = CountingSink {
        bytes: 0,
        newlines: 0,
    };
    let rendered = if compact {
        serde_json::to_writer(&mut sink, value)
    } else {
        serde_json::to_writer_pretty(&mut sink, value)
    };
    if rendered.is_err() {
        return usize::MAX;
    }
    if compact {
        sink.bytes
    } else {
        sink.bytes + sink.newlines * 2 * depth
    }
}

fn is_elided(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.contains_key("@elided"))
}

/// Shed ordered bytecode detail while retaining its sizes, histogram, references
/// and decoding result. Presentation elision must not manufacture a decode error.
fn tier_bytecode_operations(value: &mut Value) -> usize {
    let mut dropped = 0;
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(bytecode)) = map.get_mut("bytecode")
                && let Some(operations) = bytecode.get_mut("operations")
                && let Value::Array(items) = operations
                && !items.is_empty()
            {
                let count = items.len();
                *operations = json!({ "@elided": count });
                dropped += count;
            }
            for child in map.values_mut() {
                dropped += tier_bytecode_operations(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                dropped += tier_bytecode_operations(item);
            }
        }
        _ => {}
    }
    dropped
}

/// Replace every tagged-property `value` payload with an elision marker,
/// at any nesting depth (decoded struct values also carry nested `properties`).
fn tier_property_values(value: &mut Value) -> usize {
    let mut dropped = 0;
    if let Value::Object(map) = value
        && let Some(Value::Array(properties)) = map.get_mut("properties")
    {
        for property in properties.iter_mut() {
            if let Value::Object(entry) = property
                && let Some(payload) = entry.get_mut("value")
                && !is_elided(payload)
            {
                *payload = json!({ "@elided": "property value" });
                dropped += 1;
            }
        }
    }
    match value {
        Value::Array(items) => {
            for item in items.iter_mut() {
                dropped += tier_property_values(item);
            }
        }
        Value::Object(map) => {
            for child in map.values_mut() {
                dropped += tier_property_values(child);
            }
        }
        _ => {}
    }
    dropped
}

/// Drop pin arrays (types, defaults, sub-pins), keeping their counts.
fn tier_pins(value: &mut Value) -> usize {
    elide_keyed_collections(
        value,
        &["pins", "user_defined_pins", "orphaned_pins", "sub_pins"],
        false,
    )
}

/// Drop graph-internal element arrays (nodes/states/edges/links).
fn tier_graph_elements(value: &mut Value) -> usize {
    elide_keyed_collections(value, &["nodes", "states", "edges", "links"], false)
}

/// Top-level detail sections, in priority order, that the truncation and
/// wholesale-elision tiers operate on. The evidence skeleton
/// (status/coverage/capabilities/diagnostics/known_opaque/reachability) is not
/// listed here and is therefore always preserved. Explicitly requested focused
/// analyses take precedence over unrelated inventory entries. `imports`/`references` rank
/// below the decoded exports and graphs: reference metadata is shed before core
/// evidence when the budget is tight. `editor_only_references` repeats a subset of
/// `forward`, so it goes right after the adjacency it annotates. `value_references`
/// ranks last because it is both the smallest map and the one an "unreferenced"
/// claim depends on.
const DETAIL_SECTION_KEYS: [&str; 18] = [
    "exports",
    "graphs",
    "blueprint_semantics",
    "rigvm_graphs",
    "pcg_graphs",
    "state_tree_graphs",
    "imports",
    "references",
    "focused",
    "focused_defaults",
    "macro_closures",
    "inventory",
    "dependency_resolutions",
    "forward",
    "reverse",
    "editor_only_references",
    "ownership_closure",
    "value_references",
];

/// Drop whole top-level detail sections, keeping the evidence
/// skeleton (status/coverage/capabilities/diagnostics/known_opaque/reachability).
fn tier_sections(value: &mut Value) -> usize {
    elide_keyed_collections(value, &DETAIL_SECTION_KEYS, true)
}

/// A truncatable section taken out of the report, as ordered elements that can be
/// split and rejoined by moving them. An object section keeps its entries in the
/// order the map iterates them (sorted by key), which is the order the truncated
/// object is rebuilt in.
enum SectionParts {
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl SectionParts {
    fn len(&self) -> usize {
        match self {
            Self::Array(items) => items.len(),
            Self::Object(entries) => entries.len(),
        }
    }
}

/// What a probe moved out of the section to leave only its first `cap` elements.
enum SectionTail {
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl SectionTail {
    fn is_empty(&self) -> bool {
        match self {
            Self::Array(items) => items.is_empty(),
            Self::Object(entries) => entries.is_empty(),
        }
    }
}

/// The truncatable sections, in priority order: top-level detail sections first,
/// then the nested project reachability lists. The second slot is empty for a
/// top-level section, or the nested key under `reachability`.
fn truncatable_paths() -> Vec<[&'static str; 2]> {
    let mut paths: Vec<[&'static str; 2]> = DETAIL_SECTION_KEYS.map(|key| [key, ""]).to_vec();
    for key in REACHABILITY_KEYS {
        paths.push(["reachability", key]);
    }
    paths
}

fn section_slot<'a>(root: &'a mut Value, path: &[&str; 2]) -> Option<&'a mut Value> {
    let top = root.as_object_mut()?.get_mut(path[0])?;
    if path[1].is_empty() {
        Some(top)
    } else {
        top.as_object_mut()?.get_mut(path[1])
    }
}

fn set_section(root: &mut Value, path: &[&str; 2], value: Value) {
    let Some(root_map) = root.as_object_mut() else {
        return;
    };
    if path[1].is_empty() {
        root_map.insert(path[0].to_string(), value);
    } else if let Some(nested) = root_map.get_mut(path[0]).and_then(Value::as_object_mut) {
        nested.insert(path[1].to_string(), value);
    }
}

/// Moves the section at `path` out of the report when it is worth truncating
/// (more than one element and not already elided), leaving `Null` behind.
fn take_section(root: &mut Value, path: &[&str; 2]) -> Option<SectionParts> {
    let slot = section_slot(root, path)?;
    let worth_truncating = match &*slot {
        Value::Array(items) => items.len() > 1,
        Value::Object(entries) => entries.len() > 1 && !is_elided(slot),
        _ => false,
    };
    if !worth_truncating {
        return None;
    }
    match std::mem::take(slot) {
        Value::Array(items) => Some(SectionParts::Array(items)),
        Value::Object(entries) => Some(SectionParts::Object(entries.into_iter().collect())),
        _ => None,
    }
}

/// Splits `parts` to its first `cap` elements as a section value, plus an
/// `{"@elided": n}` marker (a trailing array element, or an `@elided` key for an
/// object) when anything was cut. The cut elements are returned for
/// [`join_section`]; a `cap` at or above the length keeps the whole section with
/// no marker.
fn split_section(parts: &mut SectionParts, cap: usize) -> (Value, SectionTail) {
    let len = parts.len();
    match parts {
        SectionParts::Array(items) => {
            let tail = items.split_off(cap.min(len));
            let mut kept = std::mem::take(items);
            if !tail.is_empty() {
                kept.push(json!({ "@elided": tail.len() }));
            }
            (Value::Array(kept), SectionTail::Array(tail))
        }
        SectionParts::Object(entries) => {
            let tail = entries.split_off(cap.min(len));
            let mut kept: serde_json::Map<String, Value> =
                std::mem::take(entries).into_iter().collect();
            if !tail.is_empty() {
                kept.insert("@elided".to_string(), json!(tail.len()));
            }
            (Value::Object(kept), SectionTail::Object(tail))
        }
    }
}

/// Rejoins a value made by [`split_section`] with its cut elements, so `parts`
/// holds the whole section again.
fn join_section(parts: &mut SectionParts, installed: Value, tail: SectionTail) {
    let cut = !tail.is_empty();
    match (parts, installed, tail) {
        (SectionParts::Array(items), Value::Array(mut kept), SectionTail::Array(mut tail)) => {
            if cut {
                kept.pop();
            }
            *items = kept;
            items.append(&mut tail);
        }
        (SectionParts::Object(entries), Value::Object(mut kept), SectionTail::Object(mut tail)) => {
            if cut {
                kept.remove("@elided");
            }
            *entries = kept.into_iter().collect();
            entries.append(&mut tail);
        }
        _ => unreachable!("a split section keeps its kind"),
    }
}

/// Puts the section back in the report truncated to `cap` elements.
fn install_section(
    root: &mut Value,
    path: &[&str; 2],
    parts: &mut SectionParts,
    cap: usize,
) -> SectionTail {
    let (value, tail) = split_section(parts, cap);
    set_section(root, path, value);
    tail
}

/// Moves the section installed by [`install_section`] back out of the report and
/// rejoins its cut elements.
fn restore_section(
    root: &mut Value,
    path: &[&str; 2],
    parts: &mut SectionParts,
    tail: SectionTail,
) {
    let installed = section_slot(root, path).map(std::mem::take);
    join_section(parts, installed.unwrap_or_default(), tail);
}

/// How many levels below the report root the section at `path` sits.
fn section_depth(path: &[&str; 2]) -> usize {
    if path[1].is_empty() { 1 } else { 2 }
}

/// Budget-aware truncation tier: keep as many leading elements of the large
/// sections (top-level detail plus the nested reachability lists) as fit within
/// `target`, appending `{"@elided": n}` markers. Each section is grown in
/// priority order by its own binary search, so sections whose element sizes
/// differ by orders of magnitude fill the budget instead of a single uniform cap
/// collapsing to nothing. Returns the number of dropped elements.
///
/// Sections are moved out of the report and probed by splitting and rejoining
/// their elements, never by cloning them.
fn tier_truncate_sections(root: &mut Value, target: usize, compact: bool) -> usize {
    let mut sections: Vec<([&'static str; 2], SectionParts)> = truncatable_paths()
        .into_iter()
        .filter_map(|path| Some((path, take_section(root, &path)?)))
        .collect();
    if sections.is_empty() {
        return 0;
    }

    // Floor: reduce every section to a single `@elided` marker.
    let mut tails: Vec<SectionTail> = sections
        .iter_mut()
        .map(|(path, parts)| install_section(root, path, parts, 0))
        .collect();
    if measure(root, compact) > target {
        // The markers alone overrun the budget (below the skeleton floor); leave
        // the wholesale `sections`/`reachability_sets` tiers to shed them.
        for ((path, parts), tail) in sections.iter_mut().zip(tails) {
            restore_section(root, path, parts, tail);
            let whole = install_section(root, path, parts, usize::MAX);
            debug_assert!(whole.is_empty());
        }
        return 0;
    }

    // Grow each section, in priority order, to the largest cap that still fits.
    let mut dropped = 0;
    for ((path, parts), floor_tail) in sections.iter_mut().zip(tails.drain(..)) {
        // Everything but this section is fixed while it is searched, so its own
        // size is the only part a probe has to measure again.
        let depth = section_depth(path);
        let floor_size =
            section_slot(root, path).map_or(0, |floor| measure_nested(floor, compact, depth));
        let rest = measure(root, compact).saturating_sub(floor_size);
        restore_section(root, path, parts, floor_tail);
        let len = parts.len();
        let mut lo = 0usize;
        let mut hi = len;
        let mut best = 0usize;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let (probe, tail) = split_section(parts, mid);
            let fits = rest.saturating_add(measure_nested(&probe, compact, depth)) <= target;
            join_section(parts, probe, tail);
            if fits {
                best = mid;
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }
        install_section(root, path, parts, best);
        dropped += len - best;
    }
    dropped
}

/// Finally drop the large project `reachability` package lists, keeping
/// `configured_roots` and the numeric `failed_assets` count. These are the last
/// to go because they summarize resource reachability.
fn tier_reachability_sets(value: &mut Value) -> usize {
    elide_keyed_collections(value, &REACHABILITY_KEYS, false)
}

/// The large project `reachability` package lists, nested under `reachability`.
/// They are truncatable like the top-level detail sections; `configured_roots`
/// and the numeric counts are skeleton and never listed here.
const REACHABILITY_KEYS: [&str; 8] = [
    "reachable_runtime_packages",
    "ownership_closure_members",
    "unreachable_project_assets",
    "isolated_project_assets",
    "partial_packages",
    "unsupported_packages",
    "value_reference_only_reachable",
    "editor_only_reachable",
];

/// Replace arrays/objects stored under any of `keys` with an `{"@elided": count}`
/// marker, returning the number of elements dropped. When `top_only` is set only
/// the root object's direct children are considered (the skeleton tier).
fn elide_keyed_collections(value: &mut Value, keys: &[&str], top_only: bool) -> usize {
    let mut dropped = 0;
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if keys.contains(&key.as_str()) {
                    let count = match child {
                        Value::Array(items) => items.len(),
                        Value::Object(entries) => entries.len(),
                        _ => 0,
                    };
                    if count > 0 && !is_elided(child) {
                        *child = json!({ "@elided": count });
                        dropped += count;
                    }
                } else if !top_only {
                    dropped += elide_keyed_collections(child, keys, top_only);
                }
            }
        }
        Value::Array(items) if !top_only => {
            for item in items.iter_mut() {
                dropped += elide_keyed_collections(item, keys, top_only);
            }
        }
        _ => {}
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> Value {
        json!({
            "schema_version": 1,
            "status": "partial",
            "summary": { "package_name": "BigBlueprint" },
            "coverage": { "exports_total": 2, "properties_decoded": 3 },
            "capabilities": [ { "kind": "tagged_properties", "status": "partial" } ],
            "diagnostics": [],
            "known_opaque": [ { "path": "/x", "kind": "capability" } ],
            "exports": [
                {
                    "index": 1,
                    "name": "Node",
                    "properties": [
                        { "name": "Big", "type_name": "StructProperty", "value": { "blob": "x".repeat(4000) } }
                    ],
                    "pins": [ { "name": "Exec", "default": "y".repeat(2000) } ]
                }
            ],
            "graphs": [ { "name": "EventGraph", "nodes": [ {"id": 1}, {"id": 2} ], "edges": [ {"a": 1} ] } ]
        })
    }

    #[test]
    fn small_budget_stays_valid_json_and_preserves_skeleton() {
        let report = sample_report();
        let text = render_within_budget(&report, 512, true).unwrap();
        assert!(text.len() <= 512 || text.contains("\"truncated\":true"));
        let parsed: Value = serde_json::from_str(&text).unwrap();
        // Skeleton evidence is never elided.
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["status"], "partial");
        assert_eq!(parsed["coverage"]["exports_total"], 2);
        assert_eq!(parsed["capabilities"][0]["kind"], "tagged_properties");
        assert_eq!(parsed["known_opaque"][0]["kind"], "capability");
        // Truncation is recorded and heavy detail is gone.
        assert_eq!(parsed["output"]["truncated"], true);
        assert!(
            parsed["output"]["elided"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["section"] == "property_values")
        );
    }

    // A report that fits must be emitted whole. Reserving a flat 512 bytes for the
    // `output` block made every budget behave as if it were 512 smaller, so a
    // caller asking for a budget the report already met still lost its property
    // values and pins and was told the output was truncated.
    #[test]
    fn a_report_that_fits_is_not_elided() {
        let report = json!({
            "schema_version": 1,
            "status": "complete",
            "summary": { "package_name": "Small" },
            "coverage": { "exports_total": 1 },
            "exports": [
                {
                    "index": 1,
                    "name": "Node",
                    "properties": [
                        { "name": "Health", "type_name": "IntProperty", "value": 42 }
                    ],
                    "pins": [ { "name": "Exec" } ]
                }
            ],
        });
        let full = serde_json::to_string(&report).unwrap().len();
        // Inside the old 512-byte hole: comfortably under budget, yet the flat
        // reserve would have pushed it over the elision target.
        let budget = full + 200;
        let text = render_within_budget(&report, budget, true).unwrap();

        assert!(text.len() <= budget, "emitted {} of {budget}", text.len());
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["output"]["truncated"], false);
        assert!(parsed["output"]["elided"].as_array().unwrap().is_empty());
        assert_eq!(parsed["exports"][0]["properties"][0]["value"], 42);
        assert_eq!(parsed["exports"][0]["pins"][0]["name"], "Exec");
    }

    #[test]
    fn below_skeleton_budget_still_preserves_all_evidence() {
        // A budget far smaller than the skeleton must still emit valid JSON that
        // keeps every evidence field; only heavy detail is shed.
        let report = sample_report();
        let text = render_within_budget(&report, 10, true).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["output"]["truncated"], true);
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["status"], "partial");
        assert_eq!(parsed["coverage"]["exports_total"], 2);
        assert_eq!(parsed["capabilities"][0]["kind"], "tagged_properties");
        assert_eq!(parsed["known_opaque"][0]["kind"], "capability");
    }

    /// `--max-output-bytes N` must actually cap the render at N in both modes.
    ///
    /// Pretty is the default, and its `output` block is roughly twice the size of
    /// the compact one, so a reserve sized for compact let the elision path
    /// overshoot the cap by a margin that grew with the budget. The only budgets
    /// allowed to exceed N are those below the irreducible skeleton.
    #[test]
    fn budget_caps_the_render_in_both_compact_and_pretty() {
        let report = sample_report();
        for compact in [true, false] {
            // The cap can only bind once the budget holds the irreducible skeleton
            // *and* the largest `output` block that could be appended to it; below
            // that the contract deliberately emits valid JSON over budget instead
            // of stripping evidence.
            let floor = render_within_budget(&report, 1, compact).unwrap().len()
                + worst_case_block_size(compact);
            for budget in [
                floor,
                floor + 1,
                floor + 64,
                floor + 512,
                floor * 2,
                floor * 3,
                floor * 4,
                7_000,
                9_000,
                10_000,
                12_000,
                14_000,
                18_000,
            ] {
                if budget < floor {
                    continue;
                }
                let text = render_within_budget(&report, budget, compact).unwrap();
                assert!(
                    text.len() <= budget,
                    "compact={compact} budget={budget} rendered {} bytes ({} over)",
                    text.len(),
                    text.len() - budget
                );
                serde_json::from_str::<Value>(&text).expect("budgeted output must stay valid JSON");
            }
        }
    }

    // The fits-path estimated the `output` block from a `{"output":…}` probe with
    // `truncated:true`, which is a byte or two short of what appending the real
    // block costs, so a report whose size landed exactly there rendered over the
    // cap. Sweep every budget across the boundary in both modes.
    #[test]
    fn a_report_at_the_fits_boundary_never_exceeds_the_budget() {
        let report = sample_report();
        for compact in [true, false] {
            let full = render(&report, compact).unwrap().len();
            let block = output_block_size(usize::MAX, compact, &[]);
            for budget in (full + block).saturating_sub(4)..=full + block + 4 {
                let text = render_within_budget(&report, budget, compact).unwrap();
                assert!(
                    text.len() <= budget,
                    "compact={compact} budget={budget} rendered {} bytes",
                    text.len()
                );
                serde_json::from_str::<Value>(&text).unwrap();
            }
        }
    }

    #[test]
    fn generous_budget_keeps_all_detail_but_marks_not_truncated() {
        let report = sample_report();
        let text = render_within_budget(&report, 100_000, false).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["output"]["truncated"], false);
        assert_eq!(parsed["output"]["elided"].as_array().unwrap().len(), 0);
        // Full detail is retained.
        assert!(parsed["exports"][0]["properties"][0]["value"]["blob"].is_string());
        assert_eq!(parsed["graphs"][0]["nodes"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn property_values_are_elided_before_graph_nodes() {
        // A budget that only requires shedding property values must keep graph
        // nodes intact (deterministic priority order).
        let report = sample_report();
        let full = serde_json::to_string(&report).unwrap().len();
        // Target just under the full size so the first tier alone suffices.
        let text = render_within_budget(&report, full - 100, true).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            parsed["exports"][0]["properties"][0]["value"]["@elided"],
            "property value"
        );
        // Graph nodes survive because earlier tiers freed enough room.
        assert!(parsed["graphs"][0]["nodes"].is_array());
        let sections: Vec<&str> = parsed["output"]["elided"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["section"].as_str().unwrap())
            .collect();
        assert_eq!(sections, vec!["property_values"]);
    }

    #[test]
    fn keeps_map_type_sections_like_forward_reverse() {
        let report = json!({
            "schema_version": 2,
            "status": "complete",
            "stats": { "indexed": 3 },
            "forward": { "a": ["b"], "b": ["c"], "c": [] },
            "reverse": { "b": ["a"], "c": ["b"] },
            "inventory": [ {"package": "a"}, {"package": "b"}, {"package": "c"} ]
        });
        let text = render_within_budget(&report, 200, true).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["stats"]["indexed"], 3);
        // Skeleton preserved; large sections elided with counts.
        assert!(parsed["output"]["truncated"].as_bool().unwrap());
    }

    #[test]
    fn moderate_budget_truncates_sections_keeping_leading_elements() {
        let exports: Vec<Value> = (0..500)
            .map(|i| json!({ "index": i, "name": format!("Export_{i}"), "class": "SomeClass" }))
            .collect();
        let report = json!({
            "schema_version": 3,
            "status": "complete",
            "summary": { "package_name": "Big" },
            "coverage": { "exports_total": 500 },
            "exports": exports,
        });
        let budget = 3000;
        let text = render_within_budget(&report, budget, true).unwrap();
        assert!(
            text.len() <= budget,
            "emitted {} exceeds budget {budget}",
            text.len()
        );
        let parsed: Value = serde_json::from_str(&text).unwrap();
        // Skeleton is preserved.
        assert_eq!(parsed["status"], "complete");
        assert_eq!(parsed["coverage"]["exports_total"], 500);
        // Exports remain an array of leading elements plus a trailing marker,
        // rather than being dropped wholesale.
        let kept = parsed["exports"].as_array().unwrap();
        assert!(
            kept.len() >= 3,
            "expected leading exports retained, got {}",
            kept.len()
        );
        assert_eq!(kept[0]["index"], 0);
        assert_eq!(kept[1]["index"], 1);
        assert!(
            kept.last().unwrap()["@elided"].is_number(),
            "expected a trailing @elided marker"
        );
        assert_eq!(parsed["output"]["truncated"], true);
        assert!(
            parsed["output"]["elided"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["section"] == "section_truncation")
        );
        // The budget is used well rather than collapsing to the skeleton floor.
        assert!(
            text.len() >= budget / 2,
            "truncation under-filled the budget: {} of {budget}",
            text.len()
        );
    }

    #[test]
    fn imports_and_references_are_budget_managed() {
        // A large import table must be shed like any other detail section. Before
        // `imports`/`references` were registered as detail sections they were emitted
        // unconditionally, so `--view full`/`references` on an import-heavy package
        // could blow past `--max-output-bytes`.
        let imports: Vec<Value> = (0..2000)
            .map(|i| {
                json!({
                    "index": i,
                    "class_package": "/Script/Engine",
                    "class": "BlueprintGeneratedClass",
                    "name": format!("Import_{i}"),
                    "outer_index": 0,
                    "full_name": format!("/Game/Thing/Import_{i}"),
                })
            })
            .collect();
        let report = json!({
            "schema_version": 5,
            "status": "complete",
            "summary": { "package_name": "Big" },
            "coverage": { "exports_total": 0 },
            "imports": imports,
            "references": {
                "assets": (0..500).map(|i| format!("/Game/Ref/Asset_{i}")).collect::<Vec<_>>(),
                "soft": (0..500).map(|i| format!("/Game/Ref/Soft_{i}")).collect::<Vec<_>>(),
            },
        });
        let budget = 4000;
        let text = render_within_budget(&report, budget, true).unwrap();
        assert!(
            text.len() <= budget,
            "emitted {} exceeds budget {budget}",
            text.len()
        );
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["status"], "complete");
        assert_eq!(parsed["output"]["truncated"], true);
        // The import table is truncated to leading elements with a trailing marker,
        // not emitted in full.
        let kept = parsed["imports"].as_array().unwrap();
        assert!(
            kept.len() < 2000,
            "imports was not budget-managed ({} elements kept)",
            kept.len()
        );
        assert!(kept.last().unwrap()["@elided"].is_number());
    }

    #[test]
    fn budget_fills_and_is_monotonic_with_reachability_sets() {
        // A large nested reachability list plus a large inventory: the historical
        // uniform-cap logic dropped everything once the reachability list did not
        // fit cap 0, collapsing a moderate budget to the skeleton floor.
        let inventory: Vec<Value> = (0..3000)
            .map(|i| {
                json!({
                    "package": format!("/Game/Assets/Path/Asset_{i}"),
                    "references": [format!("/Game/Other_{i}"), "/Game/Shared"],
                })
            })
            .collect();
        let reachable: Vec<Value> = (0..4000)
            .map(|i| json!(format!("/Game/Runtime/Package_{i}")))
            .collect();
        let report = json!({
            "schema_version": 4,
            "status": "partial",
            "stats": { "indexed": 2000 },
            "reachability": {
                "configured_roots": ["/Game/Main"],
                "reachable_runtime_packages": reachable,
            },
            "inventory": inventory,
        });
        let full = serde_json::to_string(&report).unwrap().len();
        assert!(full > 350_000, "fixture should be large: {full}");

        let mut last = 0usize;
        for budget in [2_000usize, 20_000, 50_000, 100_000, 200_000, 300_000] {
            let text = render_within_budget(&report, budget, true).unwrap();
            assert!(
                text.len() <= budget,
                "over budget: {} of {budget}",
                text.len()
            );
            assert!(
                text.len() >= last,
                "output shrank as budget grew: {last} then {}",
                text.len()
            );
            last = text.len();
            let parsed: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed["status"], "partial");
            assert_eq!(parsed["stats"]["indexed"], 2000);
            assert_eq!(parsed["reachability"]["configured_roots"][0], "/Game/Main");
        }

        // The moderate budgets that used to collapse now fill at least 90%.
        for budget in [100_000usize, 200_000, 300_000] {
            let text = render_within_budget(&report, budget, true).unwrap();
            assert!(
                text.len() >= budget * 9 / 10,
                "under-filled at {budget}: got {}",
                text.len()
            );
        }
    }

    #[test]
    fn bytecode_operations_are_elided_before_summaries_and_source_evidence() {
        let operations: Vec<_> = (0..80)
            .map(|offset| {
                json!({
                    "serialized_offset": offset * 5,
                    "vm_offset": offset * 5,
                    "opcode": "EX_IntConst",
                    "complete": true,
                    "operands": [{ "kind": "integer", "value": "x".repeat(300) }]
                })
            })
            .collect();
        let report = json!({
            "schema_version": 1,
            "status": "complete",
            "coverage": { "exports_total": 1 },
            "capabilities": [{ "kind": "blueprint_bytecode", "status": "complete" }],
            "exports": [{ "name": "ReceiveBeginPlay", "properties": [{"name": "Important", "value": 42}],
                "script": { "bytecode": {
                    "buffer_size": 400, "serialized_size": 400, "expressions": 80,
                    "opcodes": {"EX_IntConst": 80},
                    "references": [{"kind": "function", "target": "ExecuteUbergraph_BP"}],
                    "operations": operations
                }}
            }],
            "graphs": [{"name": "EventGraph", "nodes": [{"id": 1}]}]
        });
        for compact in [true, false] {
            let mut reduced = report.clone();
            assert_eq!(tier_bytecode_operations(&mut reduced), 80);
            assert_eq!(tier_bytecode_operations(&mut reduced), 0);
            let budget = measure(&reduced, compact) + worst_case_block_size(compact) + 64;
            let rendered = render_within_budget(&report, budget, compact).unwrap();
            assert!(rendered.len() <= budget);
            let parsed: Value = serde_json::from_str(&rendered).unwrap();
            let code = &parsed["exports"][0]["script"]["bytecode"];
            assert_eq!(code["operations"], json!({"@elided": 80}));
            for field in [
                "buffer_size",
                "serialized_size",
                "expressions",
                "opcodes",
                "references",
            ] {
                assert_eq!(
                    code[field],
                    report["exports"][0]["script"]["bytecode"][field]
                );
            }
            assert!(code.get("undecoded_reason").is_none());
            assert_eq!(parsed["status"], "complete");
            assert_eq!(parsed["capabilities"], report["capabilities"]);
            assert_eq!(parsed["graphs"], report["graphs"]);
            assert_eq!(
                parsed["exports"][0]["properties"],
                report["exports"][0]["properties"]
            );
            assert_eq!(
                parsed["output"]["elided"],
                json!([{"section": "bytecode_operations", "dropped_elements": 80}])
            );
        }
    }

    #[test]
    fn bytecode_elision_is_scoped_and_counts_all_nested_function_operations() {
        let mut report = json!({
            "operations": [{"unrelated": true}],
            "focused": [{"exports": [
                {"script": {"bytecode": {"operations": [1,2,3], "expressions": 3}}},
                {"script": {"bytecode": {"operations": [4,5], "expressions": 2}}},
                {"script": {"bytecode": {"operations": [], "expressions": 0}}}
            ]}]
        });
        assert_eq!(tier_bytecode_operations(&mut report), 5);
        assert_eq!(report["operations"], json!([{"unrelated": true}]));
        assert_eq!(
            report["focused"][0]["exports"][0]["script"]["bytecode"]["operations"],
            json!({"@elided": 3})
        );
        assert_eq!(
            report["focused"][0]["exports"][2]["script"]["bytecode"]["operations"],
            json!([])
        );
    }

    #[test]
    fn blueprint_semantics_are_budget_managed_without_eliding_capabilities() {
        let report = json!({
            "schema_version": 1, "status": "complete",
            "coverage": {"exports_total": 1},
            "capabilities": [{"kind": "blueprint_logic", "status": "complete", "reason": "source evidence retained in full output"}],
            "diagnostics": [{"code": "saved_evidence"}],
            "blueprint_semantics": {
                "macros": [{"name": "Macro", "details": "x".repeat(20_000)}],
                "timelines": [{"name": "Timeline", "details": "y".repeat(20_000)}]
            }
        });
        for compact in [true, false] {
            let mut skeleton = report.clone();
            assert_eq!(tier_sections(&mut skeleton), 2);
            let budget = measure(&skeleton, compact) + worst_case_block_size(compact) + 64;
            let text = render_within_budget(&report, budget, compact).unwrap();
            assert!(text.len() <= budget);
            let parsed: Value = serde_json::from_str(&text).unwrap();
            assert!(parsed["blueprint_semantics"]["@elided"].is_number());
            assert_eq!(parsed["capabilities"], report["capabilities"]);
            assert_eq!(parsed["coverage"], report["coverage"]);
            assert_eq!(parsed["diagnostics"], report["diagnostics"]);
            assert_eq!(parsed["status"], "complete");
            assert_eq!(parsed["output"]["truncated"], true);
        }
    }

    #[test]
    fn project_blueprint_details_honor_the_budget_and_record_elision() {
        let report = json!({
            "schema_version": 1, "status": "partial",
            "analysis": {"status": "partial", "assets": 3},
            "focused_defaults": {"/Game/Child.Child_C": [{"property":"Count", "value":"x".repeat(10000)}]},
            "macro_closures": {"/Game/BP": {"complete":false,"unresolved_targets":["y".repeat(10000)]}},
            "dependency_resolutions": [{"source_package":"/Game/Source","resolution":{"status":"missing_package","serialized_target":"z".repeat(10000)}}]
        });
        for compact in [true, false] {
            let text = render_within_budget(&report, 3000, compact).unwrap();
            assert!(text.len() <= 3000);
            let parsed: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(parsed["status"], report["status"]);
            assert_eq!(parsed["analysis"], report["analysis"]);
            assert_eq!(parsed["output"]["truncated"], true);
            for key in [
                "focused_defaults",
                "macro_closures",
                "dependency_resolutions",
            ] {
                assert!(parsed[key]["@elided"].is_number(), "{key}: {parsed}");
            }
        }
    }

    #[test]
    fn output_block_counts_towards_the_minimum_document() {
        for compact in [true, false] {
            for width in [32, 910, 990, 9_906] {
                let report = json!({"status":"complete","summary":"猫".repeat(width / 3)});
                let bare = measure(&report, compact);
                for budget in [bare, bare + 1, bare + 60, bare + 120, bare + 150] {
                    let text = render_within_budget(&report, budget, compact).unwrap();
                    let doc: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(doc["output"]["emitted_bytes"], text.len());
                    assert_eq!(doc["output"]["truncated"], text.len() > budget);
                    assert_eq!(doc["output"]["elided"], json!([]));
                }
            }
        }
    }

    #[test]
    fn focused_packages_take_precedence_over_the_inventory_prefix() {
        let report = json!({
            "inventory": (0..100).map(|i|json!({"package":i,"detail":"x".repeat(400)})).collect::<Vec<_>>(),
            "focused": {"/Game/One":{"status":"complete"},"/Game/Two":{"status":"partial"}},
        });
        for compact in [true, false] {
            let text = render_within_budget(&report, 3000, compact).unwrap();
            let doc: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(doc["focused"], report["focused"]);
            assert!(doc["inventory"].as_array().unwrap().len() < 100);
            assert_eq!(doc["output"]["emitted_bytes"], text.len());
            assert!(text.len() <= 3000);
        }
    }
}
