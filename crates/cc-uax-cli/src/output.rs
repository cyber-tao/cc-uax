use crate::args::Cli;
use anyhow::{Context, Result, bail, ensure};
use cc_uax_project::check_write_target;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

// Resolve directory aliases even if the output or its cache directory does not
// exist yet. No directories are created during validation.
fn destination(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    for ancestor in path.ancestors() {
        match ancestor.canonicalize() {
            Ok(mut resolved) => {
                for part in path.strip_prefix(ancestor)?.components() {
                    if part == std::path::Component::ParentDir {
                        resolved.pop();
                    } else {
                        resolved.push(part);
                    }
                }
                return Ok(resolved);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    bail!("cannot resolve file location")
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

pub(super) fn validate(cli: &Cli, input: &Path, cache: Option<&Path>) -> Result<()> {
    let Some(path) = cli.output.as_deref() else {
        return Ok(());
    };
    let output = destination(path).context("cannot resolve --output")?;
    ensure!(
        !same_path(&output, &destination(input)?),
        "--output conflicts with the input"
    );
    if let Some(cache) = cache {
        let database = destination(cache).context("cannot resolve cache location")?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut reserved = database.as_os_str().to_owned();
            reserved.push(suffix);
            ensure!(
                !same_path(&output, Path::new(&reserved)),
                "--output conflicts with the project cache"
            );
        }
    }
    check_output(path, cli.overwrite)
}

fn check_output(path: &Path, overwrite: bool) -> Result<()> {
    if check_write_target(path).context("invalid --output target")? {
        ensure!(
            overwrite,
            "--output already exists. Choose a new file or pass --overwrite to replace it"
        );
        let mut header = [0; 16];
        match File::open(path)?.read_exact(&mut header) {
            Ok(()) if &header == b"SQLite format 3\0" => {
                bail!("refusing to overwrite a SQLite database")
            }
            Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn write(cli: &Cli, text: &str) -> Result<()> {
    let Some(path) = cli.output.as_deref() else {
        writeln!(io::stdout().lock(), "{text}")?;
        return Ok(());
    };
    publish(path, cli.overwrite, text)
        .with_context(|| format!("failed to write {}", path.display()))
}

fn publish(path: &Path, overwrite: bool, text: &str) -> Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(name);
    let mut file = File::create_new(&tmp)?;
    let written = writeln!(file, "{text}");
    drop(file);
    let result = (|| -> Result<()> {
        written?;
        if overwrite {
            check_output(path, true)?;
            fs::rename(&tmp, path)?;
        } else {
            // The initial existence check cannot prevent two publishers from
            // racing. A hard link publishes the complete file only if absent.
            fs::hard_link(&tmp, path)?;
        }
        Ok(())
    })();
    if !overwrite || result.is_err() {
        fs::remove_file(&tmp).context("failed to remove output temporary file")?;
    }
    result
}
