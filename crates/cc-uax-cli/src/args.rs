use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::sync::LazyLock;

/// Names the build and the three report schemas it writes, so a report can be
/// traced to the binary that produced it.
static VERSION_TEXT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} (rev {}; asset schema {}, project schema {}, index schema {})",
        env!("CARGO_PKG_VERSION"),
        env!("CC_UAX_GIT_REVISION"),
        cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION,
        crate::PROJECT_REPORT_SCHEMA_VERSION,
        cc_uax_project::PROJECT_INDEX_SCHEMA_VERSION,
    )
});

#[derive(Debug, Parser)]
#[command(
    name = "cc-uax",
    about,
    after_help = "Exit codes: 0 = report produced (check status), 2 = project report with hard failures, 1 = no usable report. Check the exit code before reading a file."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[arg(long, global = true, help = "Emit compact JSON")]
    pub compact: bool,

    #[arg(
        long,
        global = true,
        value_name = "BYTES",
        help = "Limit JSON detail to N UTF-8 bytes. Top-level evidence and the output block may exceed tiny budgets. Check output.truncated before reading details."
    )]
    pub max_output_bytes: Option<usize>,

    /// Write JSON to a new file instead of stdout.
    #[arg(short, long, global = true, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Replace an existing output file. Never replaces source assets or caches.
    #[arg(long, global = true)]
    pub overwrite: bool,
}

impl Cli {
    /// Like [`Parser::try_parse`], with the build identity as the `--version` text.
    pub fn try_parse_with_build_info() -> Result<Self, clap::Error> {
        let matches = Self::command()
            .version(VERSION_TEXT.as_str())
            .try_get_matches()?;
        // A global flag and its argument can be on opposite sides of the
        // subcommand. Check the dependency after clap has merged both scopes.
        let cli = Self::from_arg_matches(&matches)?;
        if cli.overwrite && cli.output.is_none() {
            return Err(Self::command().error(
                clap::error::ErrorKind::MissingRequiredArgument,
                "--overwrite requires --output <FILE>",
            ));
        }
        Ok(cli)
    }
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

    /// Include full evidence for matching packages. Repeatable. ? matches one character, * stays in a segment, ** crosses directories.
    #[arg(long, value_name = "PACKAGE_OR_GLOB")]
    pub focus: Vec<String>,

    #[arg(
        long,
        value_name = "PACKAGE_PREFIX=DIR",
        help = "Add or replace a mount using an absolute or project-relative directory, e.g. /Plugin=Plugins/X/Content"
    )]
    pub mount: Vec<String>,

    #[arg(
        long,
        help = "Exit 0 instead of 2 for hard scan or focus failures. Preserve failures and status. Output errors still exit 1."
    )]
    pub allow_partial: bool,

    /// Use a dedicated cc-uax cache instead of the system cache. Explicit cache failures are hard scan failures.
    #[arg(long, value_name = "FILE", conflicts_with = "no_cache")]
    pub cache_file: Option<PathBuf>,

    /// Scan without reading or updating the project cache.
    #[arg(long, conflicts_with = "cache_file")]
    pub no_cache: bool,
}
