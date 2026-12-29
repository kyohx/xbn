use super::{
    MAX_API_BYTES, MAX_ARCHIVE, MAX_ENTRIES, MAX_MANIFEST, MAX_PACKAGE, Manifest, archive_symbols,
    manifest::is_archive_name, read_bounded, regular_file,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use zip::{
    CompressionMethod, ZipArchive, ZipWriter,
    read::{ArchiveOffset, Config},
    write::SimpleFileOptions,
};

#[derive(Debug)]
pub struct Package {
    pub manifest: Manifest,
    pub api: Vec<u8>,
    pub archive: Vec<u8>,
    pub symbols: BTreeSet<String>,
    pub strong_symbols: super::StrongDefinitions,
}

/// Bound the central directory *before* the ZIP reader allocates its index. Format v1 uses the
/// ordinary single-volume ZIP directory; the maximum package size is well below ZIP64's threshold.
fn check_directory(r: &mut File) -> Result<(usize, u64), String> {
    let len = r.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    if !(22..=MAX_PACKAGE).contains(&len) {
        return Err("invalid ZIP file size".into());
    }
    // Look first at the common zero-comment footer; do not read an unselected payload unnecessarily.
    let mut tail = vec![0; 22];
    r.seek(SeekFrom::End(-22))
        .and_then(|_| r.read_exact(&mut tail))
        .map_err(|e| e.to_string())?;
    if !tail.starts_with(b"PK\x05\x06") || tail[20..] != [0, 0] {
        tail.resize(len.min(22 + 65535) as usize, 0);
        r.seek(SeekFrom::End(-(tail.len() as i64)))
            .and_then(|_| r.read_exact(&mut tail))
            .map_err(|e| e.to_string())?;
    }
    let u16le = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
    let u32le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    for i in (0..=tail.len() - 22).rev() {
        let b = &tail[i..];
        if !b.starts_with(b"PK\x05\x06") || usize::from(u16le(&b[20..])) != b.len() - 22 {
            continue;
        }
        let offset = u64::from(u32le(&b[16..]));
        let size = u64::from(u32le(&b[12..]));
        let n = usize::from(u16le(&b[10..]));
        if b[4..8] != [0; 4]
            || b[8..10] != b[10..12]
            || !(3..=MAX_ENTRIES).contains(&n)
            || size > 1 << 20
            || offset + size != len - b.len() as u64
        {
            return Err("invalid or oversized classic ZIP directory".into());
        }
        return Ok((n, offset));
    }
    Err("classic ZIP end record not found".into())
}

fn read_entry<R: Read + Seek>(
    z: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let file = z.by_name(name).map_err(|e| format!("{name}: {e}"))?;
    let declared = file.size();
    let bytes = read_bounded(file, declared.min(limit)).map_err(|e| format!("{name}: {e}"))?;
    if bytes.len() as u64 != declared {
        return Err(format!("{name}: decoded size differs from declared size"));
    }
    Ok(bytes)
}

fn validate_api(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_API_BYTES {
        return Err("api.json exceeds size limit".into());
    }
    // The API decoder in the compiler/SDK checks the schema; avoid constructing a second JSON tree.
    if bytes.iter().find(|x| !x.is_ascii_whitespace()) != Some(&b'{') {
        return Err("expected an object in api.json".into());
    }
    serde_json::from_slice::<serde::de::IgnoredAny>(bytes).map_err(|e| format!("api.json: {e}"))?;
    Ok(())
}

pub fn load(path: &Path, name: &str, target: &str) -> Result<Package, String> {
    load_inner(path, name, target).map_err(|e| format!("{}: {e}", path.display()))
}
fn load_inner(path: &Path, name: &str, target: &str) -> Result<Package, String> {
    let mut f = regular_file(path, MAX_PACKAGE)?;
    let (n, offset) = check_directory(&mut f)?;
    let cfg = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    let mut z = ZipArchive::with_config(cfg, BufReader::new(f)).map_err(|e| e.to_string())?;
    if n != z.len() || z.central_directory_start() != offset || z.has_duplicate_names() {
        return Err("inconsistent or duplicate ZIP entries".into());
    }
    z.validate_header_consistency().map_err(|e| e.to_string())?;
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..z.len() {
        let m = z.by_index_data(i).map_err(|e| e.to_string())?;
        let raw = m.name_raw();
        let member = std::str::from_utf8(raw).map_err(|_| "invalid entry name")?;
        let limit = match member {
            "manifest.json" => MAX_MANIFEST,
            "api.json" => MAX_API_BYTES,
            s if is_archive_name(s) => MAX_ARCHIVE,
            _ => return Err(format!("invalid archive entry {member:?}")),
        };
        let declared = m.name().map_err(|e| e.to_string())?;
        if declared != member
            || !m.is_file()
            || m.unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
            || m.encrypted()
            || m.flags().as_u16() & !0x080e != 0
            || !matches!(
                m.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
            || (m.compression() == CompressionMethod::Stored && m.compressed_size() != m.size())
        {
            return Err(format!("{member}: unsupported ZIP entry"));
        }
        if m.size() > limit {
            return Err(format!("{member} exceeds {limit} bytes"));
        }
        total = total
            .checked_add(m.size())
            .filter(|n| *n <= MAX_PACKAGE)
            .ok_or("aggregate ZIP size exceeds limit")?;
        names.insert(member.to_owned());
    }
    let manifest: Manifest =
        serde_json::from_slice(&read_entry(&mut z, "manifest.json", MAX_MANIFEST)?)
            .map_err(|e| format!("manifest.json: {e}"))?;
    manifest.validate(name)?;
    let expected = manifest
        .targets
        .values()
        .map(String::as_str)
        .chain(["manifest.json", "api.json"])
        .collect::<BTreeSet<_>>();
    if !names.iter().map(String::as_str).eq(expected) {
        return Err("archive entries and manifest target mapping differ".into());
    }
    let selected = manifest
        .targets
        .get(target)
        .ok_or_else(|| format!("no static library for output target {target}"))?;
    let api = read_entry(&mut z, "api.json", MAX_API_BYTES)?;
    validate_api(&api)?;
    let archive = read_entry(&mut z, selected, MAX_ARCHIVE)?;
    let symbols =
        super::archive::inspect(&archive, target).map_err(|e| format!("{selected}: {e}"))?;
    Ok(Package {
        manifest,
        api,
        archive,
        symbols: symbols.all,
        strong_symbols: symbols.strong,
    })
}

pub fn write_package(
    out: &Path,
    manifest: &Manifest,
    api: &[u8],
    archives: &BTreeMap<String, PathBuf>,
) -> Result<(), String> {
    write_package_checked(out, manifest, api, archives, |_, _| Ok(()))
}

/// Publish atomically: validate the exact bytes written for every output target before replacement.
pub fn write_package_checked(
    out: &Path,
    manifest: &Manifest,
    api: &[u8],
    archives: &BTreeMap<String, PathBuf>,
    mut check: impl FnMut(&str, &BTreeSet<String>) -> Result<(), String>,
) -> Result<(), String> {
    manifest.validate(&manifest.name)?;
    validate_api(api)?;
    if !archives.keys().eq(manifest.targets.keys()) {
        return Err("input archives do not match manifest targets".into());
    }
    let manifest_json = serde_json::to_vec(manifest).map_err(|e| e.to_string())?;
    if manifest_json.len() as u64 > MAX_MANIFEST {
        return Err("manifest exceeds size limit".into());
    }
    let dest = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp =
        tempfile::NamedTempFile::new_in(dest).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut z = ZipWriter::new(tmp.as_file_mut());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut put = |name: &str, bytes: &[u8]| -> Result<(), String> {
        z.start_file(name, options).map_err(|e| e.to_string())?;
        z.write_all(bytes).map_err(|e| e.to_string())
    };
    put("manifest.json", &manifest_json)?;
    put("api.json", api)?;
    let mut total = (manifest_json.len() + api.len()) as u64;
    for (target, path) in archives {
        let archive = read_bounded(regular_file(path, MAX_ARCHIVE)?, MAX_ARCHIVE)?;
        total += archive.len() as u64;
        if total > MAX_PACKAGE {
            return Err("aggregate package exceeds size limit".into());
        }
        let symbols =
            archive_symbols(&archive, target).map_err(|e| format!("{}: {e}", path.display()))?;
        check(target, &symbols)?;
        put(&manifest.targets[target], &archive)?;
    }
    let file = z.finish().map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_PACKAGE {
        return Err("ZIP exceeds package size limit".into());
    }
    tmp.persist(out)
        .map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(())
}
