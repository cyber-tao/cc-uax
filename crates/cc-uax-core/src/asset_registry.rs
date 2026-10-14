//! The editor-only dependency flags UE writes after the asset registry tags.
//!
//! An editor save records, for every import and every soft package reference,
//! whether the package uses it in game. `FPackageReader` reads them back to tell
//! build-only dependencies (editor utility widgets, thumbnails' sources, ...) from
//! runtime ones; the layout is the one `WritePackageData`
//! (SavePackageUtilities.cpp) writes and `ReadPackageDataDependencies`
//! (PackageReader.cpp) reads, the same in 4.26-5.8.

use crate::reader::{Reader, validate_dynamic_count};
use crate::summary::PackageFileSummary;
use crate::version::{ue4, ue5};
use anyhow::{Result, bail};

/// One flag per import and per soft package reference, in table order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DependencyFlags {
    pub(crate) import_used_in_game: Vec<bool>,
    pub(crate) soft_package_used_in_game: Vec<bool>,
}

/// `AssetRegistryDependencyDataOffset` int64 plus nothing else is read from the
/// registry block: the flags live where that offset points.
///
/// `Ok(None)` when UE itself falls back to "everything is used in game": a package
/// with no registry block, one older than `VER_UE4_ASSETREGISTRY_DEPENDENCYFLAGS`,
/// a `PKG_FilterEditorOnly` (cooked) package, or an offset of `INDEX_NONE`.
/// Everything read must lie inside the header and the bytes at hand.
///
/// UE 5.x also treats an external actor's import of its own world as editor-only;
/// that rule is not modelled here, so such an edge reports as the flag says.
pub(crate) fn read_dependency_flags(
    bytes: &[u8],
    summary: &PackageFileSummary,
    import_count: usize,
    soft_package_reference_count: usize,
) -> Result<Option<DependencyFlags>> {
    if summary.asset_registry_data_offset <= 0
        || summary.file_version_ue4 < ue4::VER_UE4_ASSETREGISTRY_DEPENDENCYFLAGS
        || summary.filter_editor_only()
    {
        return Ok(None);
    }
    let header_end = u64::try_from(summary.total_header_size)
        .unwrap_or(0)
        .min(bytes.len() as u64);
    let mut r = Reader::new(bytes);
    let dependency_offset = r.with_limit(header_end, |r| -> Result<i64> {
        r.seek(summary.asset_registry_data_offset as u64)?;
        r.read_i64_within(header_end, "AssetRegistryDependencyDataOffset")
    })?;
    if dependency_offset <= 0 {
        return Ok(None);
    }
    let dependency_offset = u64::try_from(dependency_offset)
        .ok()
        .filter(|offset| *offset < header_end)
        .ok_or_else(|| {
            anyhow::anyhow!("dependency data offset {dependency_offset} is outside the header")
        })?;
    r.with_limit(header_end, |r| {
        r.seek(dependency_offset)?;
        let imports = read_bit_array(r, header_end, import_count, "ImportUsedInGame")?;
        let soft = read_bit_array(
            r,
            header_end,
            soft_package_reference_count,
            "SoftPackageUsedInGame",
        )?;
        if summary.file_version_ue5 >= ue5::ASSETREGISTRY_PACKAGEBUILDDEPENDENCIES {
            // `TArray<TPair<FName, uint32>>` of extra build dependencies: read for
            // validation, not exposed.
            const BUILD_DEPENDENCY_BYTES: u64 = 12;
            let count = r.read_i32_within(header_end, "build dependency count")?;
            validate_dynamic_count(
                count,
                header_end.saturating_sub(r.pos()),
                BUILD_DEPENDENCY_BYTES,
                "build dependencies",
            )?;
            r.skip(count as u64 * BUILD_DEPENDENCY_BYTES)?;
        }
        Ok(Some(DependencyFlags {
            import_used_in_game: imports,
            soft_package_used_in_game: soft,
        }))
    })
}

/// `TBitArray::Serialize`: `int32 NumBits`, then `ceil(NumBits / 32)` words.
fn read_bit_array(
    r: &mut Reader,
    end: u64,
    expected_bits: usize,
    label: &str,
) -> Result<Vec<bool>> {
    let bits = r.read_i32_within(end, label)?;
    if usize::try_from(bits).ok() != Some(expected_bits) {
        bail!("{label} has {bits} bit(s) but the package has {expected_bits} entries");
    }
    let words = (expected_bits as u64).div_ceil(32);
    validate_dynamic_count(i32::try_from(words)?, end.saturating_sub(r.pos()), 4, label)?;
    let mut flags = Vec::with_capacity(expected_bits);
    let mut word = 0u32;
    for index in 0..expected_bits {
        if index % 32 == 0 {
            word = r.read_u32_within(end, label)?;
        }
        flags.push((word >> (index % 32)) & 1 == 1);
    }
    Ok(flags)
}
