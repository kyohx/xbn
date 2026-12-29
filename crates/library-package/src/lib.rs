//! Version 1 of the XBN external-library container. Never extract names supplied by the archive.
mod archive;
mod coff_identity;
mod config;
mod elf_identity;
mod manifest;
mod package;
mod system;
pub use archive::{StrongDefinitions, archive_symbols, check_compatible};
pub use config::{ProjectConfig, discover};
pub use manifest::Manifest;
pub use package::{Package, load, write_package, write_package_checked};
pub use system::SystemImport;

pub const MAX_API_BYTES: u64 = 8 << 20;
const MAX_MANIFEST: u64 = 64 << 10;
const MAX_ARCHIVE: u64 = 256 << 20;
const MAX_PACKAGE: u64 = 1 << 30;
const MAX_ENTRIES: usize = 64;

fn valid_module(name: &str) -> bool {
    name.len() <= 255
        && name
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn regular_file(path: &std::path::Path, limit: u64) -> Result<std::fs::File, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > limit {
        return Err(format!(
            "{}: not a regular file within {limit} bytes",
            path.display()
        ));
    }
    std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_bounded(reader: impl std::io::Read, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!("decoded size exceeds {limit} bytes"));
    }
    Ok(bytes)
}
