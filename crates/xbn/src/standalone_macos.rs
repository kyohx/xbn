use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_char;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::native::{TemporaryDirectory, link_bundled_object};

use crate::project::LibraryInput;

const MAGIC: &[u8] = b"XBN-MACOS-BUNDLE-v1";
const INVALID_BUNDLE: &str = "不正な内蔵リンカデータ";

unsafe extern "C" {
    static _mh_execute_header: u8;
    fn getsectiondata(
        header: *const u8,
        segment: *const c_char,
        section: *const c_char,
        size: *mut usize,
    ) -> *const u8;
}

pub struct BundledLinker {
    scratch: TemporaryDirectory,
    minimum: &'static str,
    sdk: &'static str,
    libraries: Vec<String>,
}

impl BundledLinker {
    pub fn open() -> Result<Option<Self>, String> {
        let Some(bundle) = bundle_data() else {
            return Ok(None);
        };
        let mut bundle = bundle.strip_prefix(MAGIC).ok_or(INVALID_BUNDLE)?;
        let minimum = version(&mut bundle)?;
        let sdk = version(&mut bundle)?;
        let scratch = TemporaryDirectory::new(&std::env::temp_dir())?;

        // Preserve the sysroot layout used by rust-lld's @loader_path rpath.
        let linker_dir = scratch.path().join("lib/rustlib/host/bin");
        fs::create_dir_all(&linker_dir)
            .map_err(|error| format!("内蔵リンカの作業領域を作成できません: {error}"))?;
        let linker = linker_dir.join("rust-lld");
        write(&linker, field(&mut bundle)?)?;
        fs::set_permissions(&linker, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("内蔵リンカに実行権限を設定できません: {error}"))?;
        write(
            &scratch.path().join("lib/libLLVM.dylib"),
            field(&mut bundle)?,
        )?;
        write(&scratch.path().join("libxb_runtime.a"), field(&mut bundle)?)?;

        let mut libraries = vec![String::from("libxb_runtime.a")];
        while !bundle.is_empty() {
            let name = format!("system-{}.tbd", libraries.len() - 1);
            write(&scratch.path().join(&name), field(&mut bundle)?)?;
            libraries.push(name);
        }
        Ok(Some(Self {
            scratch,
            minimum,
            sdk,
            libraries,
        }))
    }

    pub fn link(
        &self,
        object: &[u8],
        external: &[LibraryInput],
        output: &Path,
    ) -> Result<(), String> {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        let scratch = self.scratch.path();
        let mut command = Command::new(scratch.join("lib/rustlib/host/bin/rust-lld"));
        command
            .current_dir(scratch)
            .args([
                "-flavor",
                "darwin",
                "-arch",
                arch,
                "-platform_version",
                "macos",
                self.minimum,
                self.sdk,
            ])
            .args([
                "-adhoc_codesign",
                "-ignore_auto_link",
                "-no_implicit_dylibs",
            ]);
        // The runtime and Rust libraries can contain the same Rust standard
        // library objects. Resolve from the runtime first; omit unreachable
        // members and OS calls from independently compiled staticlibs.
        if !external.is_empty() {
            command.arg("-dead_strip");
        }
        let (runtime, system) = self.libraries.split_at(1);
        link_bundled_object(command, object, runtime, external, system, output)
    }
}

fn bundle_data() -> Option<&'static [u8]> {
    let mut size = 0;
    // SAFETY: The symbol names the loaded executable's Mach-O header. A
    // successful lookup returns a read-only section mapped for this process.
    unsafe {
        let data = getsectiondata(
            &raw const _mh_execute_header,
            c"__DATA_CONST".as_ptr(),
            c"__xbn_bundle".as_ptr(),
            &mut size,
        );
        if data.is_null() || size > isize::MAX as usize {
            return None;
        }
        Some(std::slice::from_raw_parts(data, size))
    }
}

fn field<'a>(data: &mut &'a [u8]) -> Result<&'a [u8], &'static str> {
    let (digits, tail) = data.split_first_chunk::<20>().ok_or(INVALID_BUNDLE)?;
    let length = std::str::from_utf8(digits)
        .ok()
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .ok_or(INVALID_BUNDLE)?;
    let (field, rest) = tail.split_at_checked(length).ok_or(INVALID_BUNDLE)?;
    *data = rest;
    Ok(field)
}

fn version<'a>(data: &mut &'a [u8]) -> Result<&'a str, &'static str> {
    let version = std::str::from_utf8(field(data)?).map_err(|_| INVALID_BUNDLE)?;
    if version.is_empty()
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return Err(INVALID_BUNDLE);
    }
    Ok(version)
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    fs::write(path, data).map_err(|error| {
        format!(
            "{}: リンク用ファイルを書き込めません: {error}",
            path.display()
        )
    })
}

/// Use only canonical install names and symbols validated by the package
/// reader. The publisher, not the consumer, needs the Apple SDK.
pub(super) fn stage_system_stubs(
    directory: &Path,
    inputs: &[LibraryInput],
) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    let mut imports: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for input in inputs {
        for dependency in &input.system_imports {
            imports
                .entry(&dependency.install_name)
                .or_default()
                .extend(dependency.symbols.iter().map(String::as_str));
        }
    }
    for (index, (install_name, symbols)) in imports.into_iter().enumerate() {
        let file = directory.join(format!("external-system-{index}.tbd"));
        let symbols = symbols
            .into_iter()
            .map(|symbol| format!("\"{symbol}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let stub = format!(
            "--- !tapi-tbd\ntbd-version: 4\ntargets: [ arm64-macos ]\ninstall-name: \"{install_name}\"\nexports:\n  - targets: [ arm64-macos ]\n    symbols: [{symbols}]\n...\n"
        );
        fs::write(&file, stub)
            .map_err(|error| format!("OS ライブラリのリンク情報を書き込めません: {error}"))?;
        paths.push(file);
    }
    Ok(paths)
}
