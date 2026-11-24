use std::ffi::c_char;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use crate::native::TemporaryDirectory;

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

pub fn link(object: &[u8], output: &Path) -> Result<(), String> {
    let bundle =
        bundle_data().ok_or("実行ファイルの生成には単体配布用の macOS 版 xbn が必要です")?;
    let mut bundle = bundle.strip_prefix(MAGIC).ok_or(INVALID_BUNDLE)?;
    let minimum = version(&mut bundle)?;
    let sdk = version(&mut bundle)?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };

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
    write(&scratch.path().join("program.o"), object)?;

    let mut command = Command::new(linker);
    command
        .current_dir(scratch.path())
        .args([
            "-flavor",
            "darwin",
            "-arch",
            arch,
            "-platform_version",
            "macos",
            minimum,
            sdk,
        ])
        .args([
            "-adhoc_codesign",
            "-ignore_auto_link",
            "-no_implicit_dylibs",
        ])
        .args(["program.o", "libxb_runtime.a"]);
    let mut index = 0;
    while !bundle.is_empty() {
        let name = format!("system-{index}.tbd");
        write(&scratch.path().join(&name), field(&mut bundle)?)?;
        command.arg(name);
        index += 1;
    }

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staged = TemporaryDirectory::new(parent)?;
    let executable = staged.path().join("program");
    let result = command
        .arg("-o")
        .arg(&executable)
        .output()
        .map_err(|error| format!("内蔵リンカを起動できません: {error}"))?;
    if !result.status.success() {
        return Err(format!(
            "実行ファイルをリンクできません: {}\n{}{}",
            result.status,
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    fs::rename(executable, output).map_err(|error| {
        format!(
            "{}: 実行ファイルを保存できません: {error}",
            output.display()
        )
    })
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
