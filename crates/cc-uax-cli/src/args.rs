use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "cc-uax", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[arg(long, global = true, help = "Emit compact JSON")]
    pub compact: bool,

    #[arg(
        long,
        global = true,
        value_name = "BYTES",
        help = "Cap rendered JSON at N UTF-8 bytes by eliding heavy detail; adds a top-level `output` truncation block. Evidence fields (status, coverage, capabilities, diagnostics, known_opaque) are never elided."
    )]
    pub max_output_bytes: Option<usize>,

    #[arg(short, long, global = true, value_name = "FILE")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Analyze one versioned, uncooked UE4 or UE5 package.
    Asset(AssetArgs),
    /// Index and analyze an Unreal project or Content directory.
    Project(ProjectArgs),
}

#[derive(Debug, Args)]
pub struct AssetArgs {
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    #[arg(
        long,
        value_enum,
        default_value_t = AssetViewArg::Full,
        help = "Analysis view to render"
    )]
    pub view: AssetViewArg,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AssetViewArg {
    Summary,
    Logic,
    Properties,
    References,
    Full,
}

#[derive(Debug, Args)]
pub struct ProjectArgs {
    #[arg(value_name = "PROJECT_OR_CONTENT_DIR")]
    pub root: PathBuf,

    #[arg(long, value_name = "PACKAGE_OR_GLOB")]
    pub focus: Vec<String>,

    #[arg(
        long,
        value_name = "PACKAGE_PREFIX=RELATIVE_DIR",
        help = "Add a project-relative mount, for example /Plugin=Plugins/X/Content"
    )]
    pub mount: Vec<String>,

    #[arg(
        long,
        help = "Return a partial report with exit code 0 when a mapped asset fails to read, index or parse, or when --focus matches nothing"
    )]
    pub allow_partial: bool,

    #[arg(long, value_name = "FILE", conflicts_with = "no_cache")]
    pub cache_file: Option<PathBuf>,

    #[arg(long, conflicts_with = "cache_file")]
    pub no_cache: bool,
}
