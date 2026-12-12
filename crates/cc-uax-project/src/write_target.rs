use std::fs;
use std::io;
use std::path::Path;

/// Reports and caches must not replace Unreal inputs, even when those inputs are
/// reached through a different mount. Return whether a regular file exists.
pub fn check_write_target(path: &Path) -> io::Result<bool> {
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidInput, reason);
    let name = path
        .file_name()
        .ok_or_else(|| invalid("expected a file name"))?;
    #[cfg(windows)]
    if name.to_string_lossy().contains(':') || name.to_string_lossy().ends_with(['.', ' ']) {
        return Err(invalid("ambiguous Windows file name"));
    }
    if is_source(Path::new(name)) {
        return Err(invalid("refusing to write to an Unreal source file"));
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || multiple_links(path, &metadata)? {
        return Err(invalid("expected an ordinary file without links"));
    }
    // A Windows short name can hide the extension, e.g. a .UAS alias for
    // .uasset. Keep checking the original spelling for links above.
    #[cfg(windows)]
    if is_source(&path.canonicalize()?) {
        return Err(invalid("refusing to write through an Unreal source alias"));
    }
    Ok(true)
}

fn is_source(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        [
            "uasset", "umap", "uproject", "uplugin", "uexp", "ubulk", "uptnl", "ini",
        ]
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext))
    })
}

#[cfg(unix)]
fn multiple_links(_: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(metadata.nlink() > 1)
}

#[cfg(windows)]
fn multiple_links(path: &Path, _: &fs::Metadata) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = fs::File::open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle for this call and info is a writable output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks > 1)
}

#[cfg(all(test, windows))]
#[test]
fn short_names_cannot_hide_protected_extensions() {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let root = std::env::temp_dir().join(format!("cc-uax-short-name-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for ext in ["uasset", "uproject"] {
        let file = root.join(format!("VeryLongUnrealSourceName.{ext}"));
        fs::write(&file, b"original").unwrap();
        let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; path.len() + 256];
        // SAFETY: path is NUL terminated and buf has capacity for the supplied length.
        let n = unsafe { GetShortPathNameW(path.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
            as usize;
        // Some volumes do not generate 8.3 names.
        if n > 0 && n < buf.len() {
            let alias = OsString::from_wide(&buf[..n]);
            assert!(check_write_target(Path::new(&alias)).is_err());
        }
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir(root).unwrap();
}
