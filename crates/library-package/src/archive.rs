use super::MAX_ARCHIVE;
use object::{
    Architecture, BinaryFormat, Object, ObjectComdat, ObjectKind, ObjectSection, ObjectSymbol,
    read::archive::ArchiveFile,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Exact span of a validated object in an ar, indexed by its native linker symbol.
#[derive(Debug, Default)]
pub struct StrongDefinitions(BTreeMap<Vec<u8>, (u64, u64)>);

fn member_bytes(archive: &[u8], range: (u64, u64)) -> Option<&[u8]> {
    let (offset, size) = range;
    archive.get(usize::try_from(offset).ok()?..usize::try_from(offset.checked_add(size)?).ok()?)
}

/// Rust staticlibs can carry identical upstream objects (e.g. libstd). Permit
/// repeated strong definitions only for byte-identical complete members, including
/// relocations. Local ELF/COFF file-name metadata may differ; see the identity
/// checks for each format. Compare each shared member pair just once.
pub fn check_compatible<'a>(
    libraries: impl IntoIterator<Item = (&'a str, &'a [u8], &'a StrongDefinitions)>,
) -> Result<(), String> {
    let mut owners = HashMap::new();
    for (lib, archive, indexes) in libraries {
        let mut checked = HashSet::new();
        for (name, &range) in &indexes.0 {
            let (prev, other, other_range) = *owners
                .entry(name.as_slice())
                .or_insert((lib, archive, range));
            if prev == lib || !checked.insert((prev, other_range, range)) {
                continue;
            }
            let left = member_bytes(other, other_range).ok_or("invalid archive member range")?;
            let right = member_bytes(archive, range).ok_or("invalid archive member range")?;
            if !super::elf_identity::equivalent(left, right)
                && !super::coff_identity::equivalent(left, right)
            {
                return Err(format!(
                    "conflicting strong native symbol {} in {prev} and {lib}",
                    String::from_utf8_lossy(name)
                ));
            }
        }
    }
    Ok(())
}

/// Inspect the actual relocatable members. A target triple also describes properties such as libc
/// that cannot in general be recovered from an individual object file.
pub fn archive_symbols(data: &[u8], target: &str) -> Result<BTreeSet<String>, String> {
    Ok(inspect(data, target)?.all)
}

pub(crate) struct Symbols {
    pub all: BTreeSet<String>,
    pub strong: StrongDefinitions,
}

pub(crate) fn inspect(data: &[u8], target: &str) -> Result<Symbols, String> {
    if data.len() as u64 > MAX_ARCHIVE || !data.starts_with(b"!<arch>\n") {
        return Err("expected a bounded, self-contained ar archive".into());
    }
    let machine = match target {
        "aarch64-apple-darwin" => (Architecture::Aarch64, BinaryFormat::MachO),
        "aarch64-unknown-linux-gnu" | "aarch64-unknown-linux-musl" => {
            (Architecture::Aarch64, BinaryFormat::Elf)
        }
        "x86_64-unknown-linux-gnu" | "x86_64-unknown-linux-musl" => {
            (Architecture::X86_64, BinaryFormat::Elf)
        }
        "x86_64-pc-windows-gnu" | "x86_64-pc-windows-msvc" => {
            (Architecture::X86_64, BinaryFormat::Coff)
        }
        _ => return Err(format!("unsupported output target {target:?}")),
    };
    let archive = ArchiveFile::parse(data).map_err(|e| e.to_string())?;
    let mut symbols = BTreeSet::new();
    let mut entries = BTreeMap::new();
    let mut strong = StrongDefinitions::default();
    let mut seen_pairs = HashSet::new();
    let normalize = |raw: &[u8]| {
        let name = if machine.1 == BinaryFormat::MachO {
            raw.strip_prefix(b"_").unwrap_or(raw)
        } else {
            raw
        };
        std::str::from_utf8(name).ok().map(str::to_owned)
    };
    let abi_entry = |s: &str| s.starts_with("xbn1_") || s.starts_with("xbn_sdk_signature_");
    let mut count = 0;
    let mut symbol_bytes = 0usize;
    for m in archive.members() {
        let m = m.map_err(|e| e.to_string())?;
        count += 1;
        if count > 65536 {
            return Err("ar member count exceeds limit".into());
        }
        let bytes = m.data(data).map_err(|e| e.to_string())?;
        if object::FileKind::parse(bytes) == Ok(object::FileKind::CoffImport) {
            let imp = object::read::coff::ImportFile::parse(bytes).map_err(|e| e.to_string())?;
            if machine.1 != BinaryFormat::Coff || imp.architecture() != machine.0 {
                return Err(format!("wrong COFF import architecture for {target}"));
            }
            // A short import object is not an implementation of an exported XBN entry point.
            continue;
        }
        let obj = object::File::parse(bytes).map_err(|e| format!("invalid ar member: {e}"))?;
        if (obj.architecture(), obj.format()) != machine
            || obj.kind() != ObjectKind::Relocatable
            || !obj.is_little_endian()
            || (obj.format() != BinaryFormat::Coff && !obj.is_64())
        {
            return Err(format!(
                "archive object does not match {target} (found {:?} {:?} {:?})",
                obj.format(),
                obj.architecture(),
                obj.kind()
            ));
        }
        if let object::File::MachO64(ref mac) = obj {
            use object::macho::*;
            let mut commands = mac.macho_load_commands().map_err(|e| e.to_string())?;
            while let Some(command) = commands.next().map_err(|e| e.to_string())? {
                let incompatible = match command.cmd() {
                    LC_VERSION_MIN_IPHONEOS | LC_VERSION_MIN_TVOS | LC_VERSION_MIN_WATCHOS => true,
                    LC_BUILD_VERSION => command
                        .build_version()
                        .map_err(|e| e.to_string())?
                        .is_some_and(|b| b.platform.get(mac.endian()) != PLATFORM_MACOS),
                    _ => false,
                };
                if incompatible {
                    return Err(format!("wrong Mach-O platform for {target}"));
                }
            }
        }
        let comdat = obj
            .comdats()
            .flat_map(|g| g.sections().map(|i| i.0))
            .collect::<BTreeSet<_>>();
        for symbol in obj.symbols().filter(|s| s.is_global() && !s.is_undefined()) {
            let bytes = symbol.name_bytes().map_err(|e| e.to_string())?;
            symbol_bytes = symbol_bytes.saturating_add(bytes.len());
            if symbol_bytes > 32 << 20 || symbols.len().max(strong.0.len()) >= 262144 {
                return Err("ar symbol table exceeds limit".into());
            }
            // Use the raw (possibly non-UTF-8) linker name, without display normalization.
            if !symbol.is_weak()
                && !symbol.is_common()
                && !symbol
                    .section_index()
                    .is_some_and(|s| comdat.contains(&s.0))
                && let Some(prior) = strong.0.insert(bytes.to_vec(), m.file_range())
                && prior != m.file_range()
                && seen_pairs.insert((prior, m.file_range()))
                && member_bytes(data, prior) != member_bytes(data, m.file_range())
            {
                return Err(format!(
                    "conflicting strong native symbol {} within archive",
                    String::from_utf8_lossy(bytes)
                ));
            }
            let Some(name) = normalize(bytes) else {
                continue;
            };
            if abi_entry(&name) && machine.1 == BinaryFormat::MachO && !bytes.starts_with(b"_") {
                return Err(format!("Mach-O ABI symbol lacks native underscore: {name}"));
            }
            // A data symbol with a matching name is not a callable entry point.
            if name.starts_with("xbn1_") {
                let section = symbol
                    .section_index()
                    .and_then(|idx| obj.section_by_index(idx).ok());
                if !section.is_some_and(|s| s.kind() == object::SectionKind::Text)
                    || (obj.format() != BinaryFormat::Coff
                        && symbol.kind() == object::SymbolKind::Data)
                {
                    return Err(format!("ABI entry {name} is not executable code"));
                }
            }
            if name.starts_with("xb_") || name.starts_with("xbn_sdk_v1_") {
                return Err(format!("archive defines reserved runtime symbol {name}"));
            }
            if abi_entry(&name) && entries.insert(name.clone(), m.file_range()).is_some() {
                return Err(format!("duplicate ABI definition {name}"));
            }
            symbols.insert(name);
        }
    }
    if count == 0 {
        return Err("empty static library".into());
    }
    // These are the entries the linker actually looks up. Checking only the object symbols
    // would accept a missing or stale index that points the linker to a different member.
    let index = archive
        .symbols()
        .map_err(|e| e.to_string())?
        .ok_or("missing static archive symbol index")?;
    let mut index_bytes = 0usize;
    for (i, entry) in index.enumerate() {
        let entry = entry.map_err(|e| e.to_string())?;
        index_bytes = index_bytes.saturating_add(entry.name().len());
        if i >= 262144 || index_bytes > 32 << 20 {
            return Err("ar symbol index exceeds limit".into());
        }
        let raw = entry.name();
        let bare = if machine.1 == BinaryFormat::MachO {
            raw.strip_prefix(b"_").unwrap_or(raw)
        } else {
            raw
        };
        if let Ok(name) = std::str::from_utf8(bare)
            && abi_entry(name)
        {
            let member = archive.member(entry.offset()).map_err(|e| e.to_string())?;
            if entries.remove(name) != Some(member.file_range()) {
                return Err(format!("invalid ar index for {name}"));
            }
        }
    }
    if let Some(name) = entries.keys().next() {
        return Err(format!("ar index missing ABI entry {name}"));
    }
    Ok(Symbols {
        all: symbols,
        strong,
    })
}
