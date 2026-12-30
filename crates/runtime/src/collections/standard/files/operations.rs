use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

fn regular(meta: fs::Metadata) -> io::Result<fs::Metadata> {
    if meta.is_file() {
        Ok(meta)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

pub(super) fn size(path: &Path) -> io::Result<i64> {
    i64::try_from(regular(fs::metadata(path)?)?.len())
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

pub(super) fn copy(source: &Path, dest: &Path) -> io::Result<()> {
    // Do not open a named pipe as a regular file and wait for a writer.
    regular(fs::metadata(source)?)?;
    let mut input = File::open(source)?;
    let _meta = regular(input.metadata()?)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(_meta.permissions().mode() & 0o777);
    }
    let mut output = options.open(dest)?;
    io::copy(&mut input, &mut output)?;
    Ok(())
}

pub(super) fn rename(source: &Path, dest: &Path) -> io::Result<()> {
    let ty = fs::symlink_metadata(source)?.file_type();
    if !(ty.is_file() || ty.is_symlink()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // An exclusive rename can still change the spelling of the same entry
    // on a case-insensitive filesystem. Check the destination without following links.
    match fs::symlink_metadata(dest) {
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // A destination created after the check must still never be replaced.
    rename_exclusive(source, dest)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_exclusive(source: &Path, dest: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, source, CWD, dest, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn rename_exclusive(source: &Path, dest: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        name.push(0);
        Ok(name)
    }
    let (src, dst) = (wide(source)?, wide(dest)?);
    // Both strings are NUL-terminated. With flags zero, Windows does not replace.
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(windows))]
pub(super) fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

#[cfg(windows)]
pub(super) fn remove(path: &Path) -> io::Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    // Inspect and delete the SAME directory entry. A check-then-remove_dir
    // fallback could delete a real directory substituted for a directory link.
    let f = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let ty = f.metadata()?.file_type();
    if !(ty.is_file() || ty.is_symlink()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // The handle and the correctly sized disposition record outlive the call.
    if unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
