//! Every UE-defined version value comes from [`generated`] under its UE name,
//! extracted from the release branches by `tools/ue_tables.py`; this module only
//! adds the parser's own policy. Never write a version number here or at a call site.

mod generated;

pub use generated::*;

/// Whether an `FFieldPath` carries its owner `UStruct` after the path names
/// (`operator<<(FArchive&, FFieldPath&)`, FieldPath.cpp): either the FortniteMain
/// or the Release stream reached `FFieldPathOwnerSerialization`. A missing version
/// is `-1`, which selects the path-only layout.
pub fn field_path_has_owner(fortnite_main_version: i32, release_object_version: i32) -> bool {
    fortnite_main_version >= FFortniteMainBranchObjectVersion::FFieldPathOwnerSerialization
        || release_object_version >= FReleaseObjectVersion::FFieldPathOwnerSerialization
}

/// Custom-version values that select native struct serialization layouts.
///
/// Unreal returns `-1` when a package does not contain a requested custom
/// version. Keeping that value is important: for all policies below, a missing
/// GUID selects the legacy layout rather than the first versioned layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerializationPolicy {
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
    pub fn field_path_has_owner(&self) -> bool {
        field_path_has_owner(self.fortnite_main_version, self.release_object_version)
    }
}

impl Default for SerializationPolicy {
    fn default() -> Self {
        Self {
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

pub const PACKAGE_FILE_TAG: u32 = 0x9E2A_83C1;

pub const PACKAGE_FILE_TAG_SWAPPED: u32 = 0xC183_2A9E;
