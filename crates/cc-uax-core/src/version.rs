//! Every UE-defined version value comes from [`generated`] under its UE name,
//! extracted from the release branches by `tools/ue_tables.py`; this module only
//! adds the parser's own policy. Never write a version number here or at a call site.

mod generated;

use crate::summary::PackageFileSummary;

pub use generated::*;

/// Which side of a release boundary the package versions establish, for a
/// layout change that shipped in `first_after` and was absent from `last_before`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseEra {
    /// Serialized with the earlier layout.
    Before,
    /// Serialized with the later layout.
    After,
    /// The file version alone cannot decide, e.g. two releases share it.
    Ambiguous,
}

/// Places `file_version_ue4` against the latest `FileVersionUE4` each of the two
/// releases wrote (`ue4::LATEST_BY_RELEASE`), for layout changes UE made without a
/// version bump.
pub fn release_era(
    file_version_ue4: i32,
    last_before: (u16, u16),
    first_after: (u16, u16),
) -> ReleaseEra {
    let latest = |release: (u16, u16)| {
        RELEASES
            .iter()
            .position(|candidate| *candidate == release)
            .map(|position| ue4::LATEST_BY_RELEASE[position])
            .expect("release is tracked in RELEASES")
    };
    if file_version_ue4 <= latest(last_before) {
        ReleaseEra::Before
    } else if file_version_ue4 > latest(first_after) {
        ReleaseEra::After
    } else {
        ReleaseEra::Ambiguous
    }
}

/// Whether an `FFieldPath` carries its owner `UStruct` after the path names
/// (`operator<<(FArchive&, FFieldPath&)`, FieldPath.cpp): either the FortniteMain
/// or the Release stream reached `FFieldPathOwnerSerialization`. A missing version
/// is `-1`, which selects the path-only layout.
pub fn field_path_has_owner(fortnite_main_version: i32, release_object_version: i32) -> bool {
    fortnite_main_version >= FFortniteMainBranchObjectVersion::FFieldPathOwnerSerialization
        || release_object_version >= FReleaseObjectVersion::FFieldPathOwnerSerialization
}

/// Saving release and custom versions that select serialization layouts.
///
/// Unreal returns `-1` when a package does not contain a requested custom
/// version. Keeping that value is important: for all policies below, a missing
/// GUID selects the legacy layout rather than the first versioned layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerializationPolicy {
    pub saving_engine: (u16, u16),
    pub niagara_version: i32,
    pub fortnite_main_version: i32,
    pub instanced_struct_version: i32,
    pub state_tree_instance_storage_version: i32,
    pub fortnite_release_version: i32,
    pub property_bag_version: i32,
    pub ue5_release_stream_version: i32,
    pub editor_version: i32,
    pub release_object_version: i32,
    pub sequencer_version: i32,
    pub anim_phys_version: i32,
    pub core_object_version: i32,
    pub framework_object_version: i32,
}

impl SerializationPolicy {
    /// Text.cpp only started writing Gender's uint64 in 5.3. Both 5.2 and
    /// 5.3 wrote DATA_RESOURCES, so that file version needs SavedByEngineVersion.
    pub fn format_argument_gender_era(&self, file_version_ue5: i32) -> ReleaseEra {
        match file_version_ue5.cmp(&ue5::DATA_RESOURCES) {
            std::cmp::Ordering::Less => ReleaseEra::Before,
            std::cmp::Ordering::Greater => ReleaseEra::After,
            std::cmp::Ordering::Equal => match self.saving_engine {
                (5, 2) => ReleaseEra::Before,
                (5, 3) => ReleaseEra::After,
                _ => ReleaseEra::Ambiguous,
            },
        }
    }

    pub fn field_path_has_owner(&self) -> bool {
        field_path_has_owner(self.fortnite_main_version, self.release_object_version)
    }
}

impl Default for SerializationPolicy {
    fn default() -> Self {
        Self {
            saving_engine: (0, 0),
            niagara_version: -1,
            fortnite_main_version: -1,
            instanced_struct_version: -1,
            state_tree_instance_storage_version: -1,
            fortnite_release_version: -1,
            property_bag_version: -1,
            ue5_release_stream_version: -1,
            editor_version: -1,
            release_object_version: -1,
            sequencer_version: -1,
            anim_phys_version: -1,
            core_object_version: -1,
            framework_object_version: -1,
        }
    }
}

/// Every version a decoder reads from one package, resolved once from its summary.
/// A custom version the package does not record is `-1`, which selects the legacy
/// layout; `framework_object_version_recorded` keeps the one place that tells a
/// missing GUID from a recorded `-1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VersionContext {
    pub file_version_ue4: i32,
    pub file_version_ue5: i32,
    pub filter_editor_only: bool,
    pub engine_major: u16,
    pub engine_minor: u16,
    pub niagara: i32,
    pub fortnite_main: i32,
    pub instanced_struct: i32,
    pub state_tree_instance_storage: i32,
    pub fortnite_release: i32,
    pub property_bag: i32,
    pub ue5_release_stream: i32,
    pub ue5_main_stream: i32,
    pub editor: i32,
    pub release_object: i32,
    pub sequencer: i32,
    pub anim_phys: i32,
    pub core_object: i32,
    pub framework_object: i32,
    pub blueprints: i32,
    framework_object_version_recorded: bool,
}

impl VersionContext {
    pub(crate) fn from_summary(summary: &PackageFileSummary) -> Self {
        let version = |key| summary.custom_version(key).unwrap_or(-1);
        Self {
            file_version_ue4: summary.file_version_ue4,
            file_version_ue5: summary.file_version_ue5,
            filter_editor_only: summary.filter_editor_only(),
            engine_major: summary.engine_version.major,
            engine_minor: summary.engine_version.minor,
            niagara: version(FNiagaraCustomVersion::GUID),
            fortnite_main: version(FFortniteMainBranchObjectVersion::GUID),
            instanced_struct: version(FInstancedStructCustomVersion::GUID),
            state_tree_instance_storage: version(FStateTreeInstanceStorageCustomVersion::GUID),
            fortnite_release: version(FFortniteReleaseBranchCustomObjectVersion::GUID),
            property_bag: version(FPropertyBagCustomVersion::GUID),
            ue5_release_stream: version(FUE5ReleaseStreamObjectVersion::GUID),
            ue5_main_stream: version(FUE5MainStreamObjectVersion::GUID),
            editor: version(FEditorObjectVersion::GUID),
            release_object: version(FReleaseObjectVersion::GUID),
            sequencer: version(FSequencerObjectVersion::GUID),
            anim_phys: version(FAnimPhysObjectVersion::GUID),
            core_object: version(FCoreObjectVersion::GUID),
            framework_object: version(FFrameworkObjectVersion::GUID),
            blueprints: version(FBlueprintsObjectVersion::GUID),
            framework_object_version_recorded: summary
                .custom_version(FFrameworkObjectVersion::GUID)
                .is_some(),
        }
    }

    /// `FFrameworkObjectVersion` when the package records it, `None` when it does not.
    pub(crate) fn framework_object_if_recorded(&self) -> Option<i32> {
        self.framework_object_version_recorded
            .then_some(self.framework_object)
    }

    pub(crate) fn serialization_policy(&self) -> SerializationPolicy {
        SerializationPolicy {
            saving_engine: (self.engine_major, self.engine_minor),
            niagara_version: self.niagara,
            fortnite_main_version: self.fortnite_main,
            instanced_struct_version: self.instanced_struct,
            state_tree_instance_storage_version: self.state_tree_instance_storage,
            fortnite_release_version: self.fortnite_release,
            property_bag_version: self.property_bag,
            ue5_release_stream_version: self.ue5_release_stream,
            editor_version: self.editor,
            release_object_version: self.release_object,
            sequencer_version: self.sequencer,
            anim_phys_version: self.anim_phys,
            core_object_version: self.core_object,
            framework_object_version: self.framework_object,
        }
    }
}

pub const PACKAGE_FILE_TAG: u32 = 0x9E2A_83C1;

pub const PACKAGE_FILE_TAG_SWAPPED: u32 = 0xC183_2A9E;
