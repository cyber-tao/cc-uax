mod analysis;
mod asset_registry;
mod blueprint_models;
mod decode;
mod diagnostic;
mod extent;
mod graph_models;
mod limits;
mod model;
mod name;
mod object;
mod package;
mod pin;
mod property;
mod reader;
mod references;
mod rejection;
mod script;
mod structured_value;
mod summary;
mod version;

pub use analysis::PackageView;
pub use blueprint_models::*;
pub use decode::is_object_redirector_class;
pub use extent::{ReadExtent, package_read_extent};
pub use graph_models::*;
pub use model::*;
pub use references::{collect_package_paths_from_value, package_path_from_object_path};
pub use rejection::{PackageParseError, PackageRejection};

#[cfg(test)]
pub(crate) use diagnostic::{ByteRangePreview, Diagnostic, Severity};
#[cfg(test)]
pub(crate) use package::Package;
#[cfg(test)]
pub(crate) use references::collect_package_references;

#[cfg(test)]
mod tests;
