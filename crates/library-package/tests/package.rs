use object::{
    Architecture as Arch, BinaryFormat as Format, Endianness, SymbolFlags, SymbolKind, SymbolScope,
    write::{Object, StandardSection, Symbol, SymbolSection},
};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Write},
};
use tempfile::tempdir;
use xb_library_package::{Manifest, SystemImport, archive_symbols, discover, load, write_package};
use zip::{CompressionMethod as Method, ZipWriter, write::SimpleFileOptions};

const MAC: &str = "aarch64-apple-darwin";
const LINUX: &str = "x86_64-unknown-linux-musl";
const WINDOWS: &str = "x86_64-pc-windows-gnu";
const SYMBOL: &str = "xbn1_3_foo_f_0__4_test_0_0";

fn object(fmt: Format, arch: Arch, name: &str) -> (Vec<u8>, Vec<u8>) {
    native_object(fmt, arch, name, true, None)
}
fn native_object(
    fmt: Format,
    arch: Arch,
    name: &str,
    code: bool,
    mangling: Option<object::write::Mangling>,
) -> (Vec<u8>, Vec<u8>) {
    let mut obj = Object::new(fmt, arch, Endianness::Little);
    if let Some(m) = mangling {
        obj.mangling = m;
    }
    let section = obj.section_id(if code {
        StandardSection::Text
    } else {
        StandardSection::Data
    });
    obj.append_section_data(section, &[1; 4], 4);
    let id = obj.add_symbol(Symbol {
        name: name.as_bytes().to_vec(),
        value: 0,
        size: 4,
        kind: if code {
            SymbolKind::Text
        } else {
            SymbolKind::Data
        },
        scope: SymbolScope::Dynamic,
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    });
    (obj.symbol(id).name.clone(), obj.write().unwrap())
}
fn member(out: &mut Vec<u8>, name: &str, bytes: &[u8]) {
    writeln!(
        out,
        "{name:<16}{:12}{:6}{:6}{:8}{:<10}`",
        0,
        0,
        0,
        644,
        bytes.len()
    )
    .unwrap();
    out.extend(bytes);
    if !bytes.len().is_multiple_of(2) {
        out.push(b'\n');
    }
}
fn ar(fmt: Format, arch: Arch, symbol: &str) -> Vec<u8> {
    indexed_ar(object(fmt, arch, symbol))
}
fn indexed_ar((name, data): (Vec<u8>, Vec<u8>)) -> Vec<u8> {
    let mut b = b"!<arch>\n".to_vec();
    let idx_len = 9 + name.len();
    let o = 8 + 60 + idx_len.next_multiple_of(2);
    let mut idx = 1u32.to_be_bytes().to_vec();
    idx.extend((o as u32).to_be_bytes());
    idx.extend(&name);
    idx.push(0);
    member(&mut b, "/", &idx);
    member(&mut b, "main.o/", &data);
    b
}
fn manifest() -> Manifest {
    Manifest {
        format_version: 1,
        name: "foo".into(),
        version: "0.1.0".into(),
        xbn_version: env!("CARGO_PKG_VERSION").into(),
        targets: BTreeMap::from([
            (MAC.into(), "mac.a".into()),
            (LINUX.into(), "linux.a".into()),
        ]),
        system_imports: BTreeMap::new(),
    }
}
fn entries() -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "manifest.json".into(),
            serde_json::to_vec(&manifest()).unwrap(),
        ),
        ("api.json".into(), b"{}".to_vec()),
        ("mac.a".into(), ar(Format::MachO, Arch::Aarch64, SYMBOL)),
        ("linux.a".into(), ar(Format::Elf, Arch::X86_64, SYMBOL)),
    ]
}
fn zip(entries: &[(String, Vec<u8>)], method: Method) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (n, bytes) in entries {
        z.start_file(n, SimpleFileOptions::default().compression_method(method))
            .unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap().into_inner()
}
fn read(bytes: &[u8], t: &str) -> Result<xb_library_package::Package, String> {
    let d = tempdir().unwrap();
    let p = d.path().join("foo.xbn.lib");
    fs::write(&p, bytes).unwrap();
    load(&p, "foo", t)
}
#[test]
fn two_native_targets_both_zip_methods() {
    let entries = entries();
    for method in [Method::Stored, Method::Deflated] {
        let p = zip(&entries, method);
        for (target, n) in [(MAC, 2), (LINUX, 3)] {
            let actual = read(&p, target).unwrap();
            assert_eq!(actual.archive, entries[n].1);
            assert!(actual.symbols.contains(SYMBOL));
        }
        assert!(read(&p, WINDOWS).unwrap_err().contains("no static library"));
    }
    assert!(
        archive_symbols(&ar(Format::Coff, Arch::X86_64, SYMBOL), WINDOWS)
            .unwrap()
            .contains(SYMBOL)
    );
}
#[test]
fn writer_atomic_and_validates_every_target() {
    let d = tempdir().unwrap();
    let a = d.path().join("first.a");
    let b = d.path().join("second.a");
    let out = d.path().join("out");
    fs::write(&a, ar(Format::MachO, Arch::Aarch64, SYMBOL)).unwrap();
    fs::write(&b, ar(Format::Elf, Arch::X86_64, SYMBOL)).unwrap();
    let inputs = BTreeMap::from([(MAC.into(), a), (LINUX.into(), b.clone())]);
    write_package(&out, &manifest(), b"{}", &inputs).unwrap();
    let valid = fs::read(&out).unwrap();
    let z = zip::ZipArchive::new(Cursor::new(&valid)).unwrap();
    assert!(z.by_index_data(3).unwrap().compression() == Method::Stored);
    fs::write(b, b"not ar").unwrap();
    assert!(write_package(&out, &manifest(), b"{}", &inputs).is_err());
    assert_eq!(valid, fs::read(out).unwrap());
}
#[test]
fn only_validate_selected_payload_but_check_all_metadata() {
    let mut entries = entries();
    entries[3].1 = b"unused; not an archive".to_vec();
    let p = zip(&entries, Method::Stored);
    assert!(read(&p, MAC).is_ok());
    assert!(read(&p, LINUX).is_err());
    entries[3].1 = ar(Format::MachO, Arch::Aarch64, SYMBOL);
    assert!(
        read(&zip(&entries, Method::Stored), LINUX)
            .unwrap_err()
            .contains("does not match")
    );
    entries.pop();
    assert!(read(&zip(&entries, Method::Stored), MAC).is_err());
}
#[test]
fn invalid_manifests_api_and_archive_names() {
    let mut e = entries();
    let json = String::from_utf8(e[0].1.clone()).unwrap();
    for s in [
        json.replace("mac.a", "linux.a"),
        json.replace("foo", "bar"),
        json.replace("0.1.0", "not-semver"),
        json.replace(env!("CARGO_PKG_VERSION"), "8.9.10"),
        json.replace("version\":1", "version\":2"),
        json.replace(
            "\"targets\":{",
            &format!("\"targets\":{{\"{MAC}\":\"other.a\","),
        ),
    ] {
        e[0].1 = s.into();
        assert!(read(&zip(&e, Method::Stored), MAC).is_err());
    }
    e[0].1 = json.into();
    let original = e[2].0.clone();
    for name in ["../mac.a", "/mac.a", "C:mac.a", "c\\mac.a", "dir/mac.a"] {
        e[2].0 = name.into();
        assert!(read(&zip(&e, Method::Stored), MAC).is_err());
    }
    e[2].0 = original;
    e[1].1 = b"[]".to_vec();
    assert!(read(&zip(&e, Method::Stored), MAC).is_err());
}
#[test]
fn rejects_duplicate_members_encryption_unsupported_compression_and_crc() {
    let e = entries();
    let z = zip(&e, Method::Stored);
    let find = |a: &[u8], b: &[u8]| a.windows(b.len()).position(|w| w == b).unwrap();
    let central = find(&z, b"PK\x01\x02"); // change both local and central first headers
    for (offset, coffset, n) in [(6, 8, 1), (6, 8, 64), (8, 10, 12)] {
        let mut p = z.clone();
        p[offset..offset + 2].copy_from_slice(&(n as u16).to_le_bytes());
        p[central + coffset..central + coffset + 2].copy_from_slice(&(n as u16).to_le_bytes());
        assert!(read(&p, MAC).is_err());
    }
    let mut p = z.clone();
    let payload = find(&p, &e[0].1);
    p[payload] += 1;
    assert!(read(&p, MAC).is_err());
    let mut e = e;
    e.push(("zap.a".into(), b"dup".to_vec()));
    let mut p = zip(&e, Method::Stored);
    while let Some(i) = p.windows(5).position(|w| w == b"zap.a") {
        p[i..i + 5].copy_from_slice(b"mac.a");
    }
    assert!(read(&p, MAC).is_err());
}
#[test]
fn checks_declared_and_actual_output_limits() {
    let mut entries = entries();
    let n = xb_library_package::MAX_API_BYTES as usize + 1;
    entries[1].1 = vec![b' '; n];
    let mut p = zip(&entries, Method::Deflated);
    assert!(read(&p, MAC).unwrap_err().contains("exceeds"));
    // Both headers record 2 decoded bytes. The consumer must still reject the actual longer stream.
    for (sig, sz, name, header_size) in [(b"PK\x03\x04", 22, 26, 30), (b"PK\x01\x02", 24, 28, 46)] {
        for i in (0..p.len())
            .filter(|i| p.get(*i..*i + 4) == Some(sig))
            .collect::<Vec<_>>()
        {
            let Some(name_len) = p.get(i + name..i + name + 2) else {
                continue;
            };
            let name_len = u16::from_le_bytes(name_len.try_into().unwrap()) as usize;
            if p.get(i + header_size..i + header_size + name_len) == Some(b"api.json") {
                p[i + sz..i + sz + 4].copy_from_slice(&2u32.to_le_bytes());
            }
        }
    }
    assert!(read(&p, MAC).is_err());
}
#[test]
fn nearest_project_relative_paths_and_errors() {
    let d = tempdir().unwrap();
    let parent = d.path().join("deep");
    let src = parent.join("src/main.xbn");
    fs::create_dir_all(src.parent().unwrap()).unwrap();
    fs::write(&src, "").unwrap();
    let root = d.path().canonicalize().unwrap();
    fs::write(
        root.join("xbn.toml"),
        "[dependencies]\nfoo = 'lib/foo.xbn.lib'",
    )
    .unwrap();
    assert_eq!(
        discover(&src).unwrap().dependencies["foo"],
        root.join("lib/foo.xbn.lib")
    );
    fs::write(
        parent.join("xbn.toml"),
        "[dependencies]\nbar = 'lib/bar.xbn.lib'",
    )
    .unwrap();
    assert_eq!(
        discover(&src).unwrap().dependencies,
        BTreeMap::from([("bar".into(), root.join("deep/lib/bar.xbn.lib"))])
    );
    for s in [
        "[dependencies]\nfoo='a.xbn.lib'\nfoo='b.xbn.lib'",
        "[dependencies]\nfoo=1",
        "[dependencies]\nfoo='a.so'",
    ] {
        fs::write(parent.join("xbn.toml"), s).unwrap();
        assert!(discover(&src).is_err());
    }
}
#[test]
fn macos_system_imports_are_structured_deduplicated_and_target_bound() {
    let mut m = manifest();
    let lib = SystemImport {
        install_name: "/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio".into(),
        symbols: vec!["_AudioObjectGetPropertyData".into()],
    };
    let mut e = entries();
    let check = |m: &Manifest, e: &mut Vec<(String, Vec<u8>)>| {
        e[0].1 = serde_json::to_vec(m).unwrap();
        read(&zip(e, Method::Stored), MAC)
    };
    m.system_imports.insert(MAC.into(), vec![lib.clone()]);
    assert!(check(&m, &mut e).is_ok());
    m.system_imports.insert(LINUX.into(), vec![lib.clone()]);
    assert!(check(&m, &mut e).is_err());
    m.system_imports.remove(LINUX);
    for n in [
        "--foo",
        "/usr/lib/lib../a.dylib",
        "/usr/lib/liba..b.dylib",
        "/System/Library/Frameworks/F.framework/Versions/A/G",
    ] {
        let mut bad = lib.clone();
        bad.install_name = n.into();
        m.system_imports.insert(MAC.into(), vec![bad]);
        assert!(check(&m, &mut e).is_err());
    }
    for reserved in ["_xb_release", "_xbn1_foo", "_xbn_sdk_v1_retain"] {
        let mut bad = lib.clone();
        bad.symbols = vec![reserved.into()];
        m.system_imports.insert(MAC.into(), vec![bad]);
        assert!(check(&m, &mut e).is_err());
    }
    m.system_imports.insert(MAC.into(), vec![lib.clone(), lib]);
    assert!(check(&m, &mut e).is_err());
}

#[test]
fn checks_reserved_definitions_and_ar_index() {
    for name in ["xb_release", "xbn_sdk_v1_retain"] {
        assert!(
            archive_symbols(&ar(Format::Elf, Arch::X86_64, name), LINUX)
                .unwrap_err()
                .contains("reserved runtime")
        );
    }
    let mut absent = ar(Format::Elf, Arch::X86_64, SYMBOL);
    absent[8 + 60 + 8] = b'z';
    assert!(
        archive_symbols(&absent, LINUX)
            .unwrap_err()
            .contains("index missing")
    );
    let mut thin = absent;
    thin[..8].copy_from_slice(b"!<thin>\n");
    assert!(archive_symbols(&thin, LINUX).is_err());
}

#[test]
fn abi_entries_must_be_callable_native_symbols() {
    let bad =
        |fmt, arch, code, mangling| indexed_ar(native_object(fmt, arch, SYMBOL, code, mangling));
    assert!(
        archive_symbols(&bad(Format::Elf, Arch::X86_64, false, None), LINUX)
            .unwrap_err()
            .contains("not executable")
    );
    assert!(
        archive_symbols(
            &bad(
                Format::MachO,
                Arch::Aarch64,
                true,
                Some(object::write::Mangling::None)
            ),
            MAC
        )
        .unwrap_err()
        .contains("underscore")
    );
}

#[test]
fn different_strong_definitions_rejected_in_either_order() {
    let read_one = |code| {
        let mut e = entries();
        let (n, mut obj) = object(Format::Elf, Arch::X86_64, "amount");
        use object::{Object as _, ObjectSection as _};
        let offset = object::File::parse(&*obj)
            .unwrap()
            .section_by_name(".text")
            .unwrap()
            .file_range()
            .unwrap()
            .0;
        obj[offset as usize] = code;
        e[3].1 = indexed_ar((n, obj));
        read(&zip(&e, Method::Stored), LINUX).unwrap()
    };
    let a = read_one(11);
    let b = read_one(22);
    // Two packages containing identical upstream objects are legitimate, including
    // the standard library in an ordinary pair of Rust SDK staticlibs.
    let ra = ("alpha", a.archive.as_slice(), &a.strong_symbols);
    let rb = ("beta", b.archive.as_slice(), &b.strong_symbols);
    xb_library_package::check_compatible([ra, ("same", ra.1, ra.2)]).unwrap();
    for libs in [[ra, rb], [rb, ra]] {
        let err = xb_library_package::check_compatible(libs).unwrap_err();
        assert!(
            err.contains("amount") && err.contains("alpha") && err.contains("beta"),
            "{err}"
        );
    }
}
