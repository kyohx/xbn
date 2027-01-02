use crate::Result;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
};

pub struct Root {
    pub path: PathBuf,
    dir: Dir,
}

impl Root {
    pub fn new(path: &Path) -> Result<Self> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let dir = Dir::open_ambient_dir(&path, ambient_authority()).map_err(|e| e.to_string())?;
        Ok(Self { path, dir })
    }
    pub fn relative(&self, path: &Path) -> Result<PathBuf> {
        let rel = if path.is_absolute() {
            path.strip_prefix(&self.path)
                .map_err(|_| "Path outside allowed root")?
        } else {
            path
        };
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("Path must remain inside allowed root; no traversal".into());
        }
        Ok(rel.to_owned())
    }
    pub fn dir(&self, path: &Path) -> Result<Dir> {
        let mut dir = self.dir.try_clone().map_err(|e| e.to_string())?;
        for part in path.components() {
            let Component::Normal(name) = part else {
                return Err("Invalid directory path".into());
            };
            dir = dir
                .open_dir_nofollow(name)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(dir)
    }
    // Open using directory capabilities and reject symbolic links and special files.
    pub fn bytes(&self, path: &Path, limit: usize) -> Result<Vec<u8>> {
        let parent = path.parent().ok_or("Missing parent")?;
        let name = path.file_name().ok_or("Missing filename")?;
        let dir = self.dir(parent)?;
        read_regular(&dir, name, limit)
    }
    pub fn text(&self, path: &Path, limit: usize) -> Result<String> {
        String::from_utf8(self.bytes(path, limit)?)
            .map_err(|_| format!("{}: invalid UTF-8", path.display()))
    }
}

pub fn read_regular(dir: &Dir, name: &std::ffi::OsStr, limit: usize) -> Result<Vec<u8>> {
    let meta = dir
        .symlink_metadata(name)
        .map_err(|e| format!("{}: {e}", name.to_string_lossy()))?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err("Not a regular file within size limit".into());
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    // Avoid blocking on an attacker replacing a regular file with a FIFO.
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let f = dir.open_with(name, &opts).map_err(|e| e.to_string())?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err("Not a regular file within size limit".into());
    }
    let mut data = Vec::new();
    f.take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > limit {
        return Err("File size limit exceeded".into());
    }
    Ok(data)
}
