#[cfg(any(target_os = "linux", target_os = "macos", xbn_windows_bundle))]
use std::cell::OnceCell;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::{fs::DirBuilderExt, process::ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

use xb_semantic::HirProgram;

use crate::{
    EXECUTABLE_EXTENSION, OBJECT_EXTENSION, check_source_extension, compile, project::Project,
};

#[cfg(target_os = "linux")]
use crate::standalone::BundledLinker;
#[cfg(target_os = "macos")]
use crate::standalone_macos::BundledLinker;
#[cfg(xbn_windows_bundle)]
use crate::standalone_windows::BundledLinker;

#[cfg(any(target_os = "linux", target_os = "macos", xbn_windows_bundle))]
pub fn build_executable(project: &Project, hir: &HirProgram, output: &Path) -> Result<(), String> {
    let linker = BundledLinker::open()?.ok_or(
        "内蔵リンカが見つかりません。配布用ビルドの手順は docs/BUILD.md を参照してください",
    )?;
    build_bundled(&linker, project, hir, output)
}

#[cfg(all(
    windows,
    target_arch = "x86_64",
    target_env = "msvc",
    not(xbn_windows_bundle)
))]
pub fn build_executable(project: &Project, hir: &HirProgram, output: &Path) -> Result<(), String> {
    let object = compile(project, hir)?;
    stage_executable(output, |staged, executable| {
        let input = staged.join("program").with_extension(OBJECT_EXTENSION);
        write_object(&input, &object)?;
        link_external(&input, executable)
    })
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    all(windows, target_arch = "x86_64", target_env = "msvc"),
)))]
pub fn build_executable(
    _project: &Project,
    _hir: &HirProgram,
    _output: &Path,
) -> Result<(), String> {
    Err("実行ファイルの生成は Linux、macOS、Windows x86-64 (MSVC) に対応しています".into())
}

#[cfg(any(target_os = "linux", target_os = "macos", xbn_windows_bundle))]
fn build_bundled(
    linker: &BundledLinker,
    project: &Project,
    hir: &HirProgram,
    output: &Path,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let object = crate::compile_with(project, hir, xb_backend::emit_standalone_object)?;
    #[cfg(any(target_os = "macos", windows))]
    let object = compile(project, hir)?;
    linker.link(&object, output)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn link_bundled_object(
    mut command: Command,
    object: &[u8],
    libraries: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    output: &Path,
) -> Result<(), String> {
    stage_executable(output, |staged, executable| {
        let input = staged.join("program").with_extension(OBJECT_EXTENSION);
        write_object(&input, object)?;
        let result = command
            .arg(&input)
            .args(libraries)
            .arg("-o")
            .arg(executable)
            .output()
            .map_err(|error| format!("内蔵リンカを起動できません: {error}"))?;
        check_link_result(result)
    })
}

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    all(windows, target_arch = "x86_64", target_env = "msvc"),
))]
pub(super) fn stage_executable(
    output: &Path,
    link: impl FnOnce(&Path, &Path) -> Result<(), String>,
) -> Result<(), String> {
    // Keep the staged executable on the destination filesystem for an atomic rename.
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staged = TemporaryDirectory::new(parent)?;
    let executable = staged
        .path()
        .join("program")
        .with_extension(EXECUTABLE_EXTENSION);
    link(staged.path(), &executable)?;
    fs::rename(executable, output).map_err(|error| {
        format!(
            "{}: 実行ファイルを保存できません: {error}",
            output.display()
        )
    })
}

pub(super) fn write_object(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes)
        .map_err(|error| format!("{}: オブジェクトを書き込めません: {error}", path.display()))
}

pub fn run(input: &Path, args: &[OsString]) -> Result<ExitCode, String> {
    check_source_extension(input)?;
    let project = Project::load(input)?;
    let program = project.analyze()?;
    let executable = NativeProgram::new()?;
    executable.build(&project, &program)?;
    let status = executable
        .command()
        .args(args)
        .status()
        .map_err(|error| format!("{}: プログラムを起動できません: {error}", input.display()))?;
    Ok(exit_code(status))
}

fn exit_code(status: ExitStatus) -> ExitCode {
    if let Some(code) = status.code() {
        // XBN exit codes fit in a byte. A Windows crash can report a 32-bit NT status.
        return u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from);
    }
    #[cfg(unix)]
    if let Some(signal) = status.signal() {
        return ExitCode::from((128 + signal) as u8);
    }
    ExitCode::FAILURE
}

pub struct NativeProgram {
    directory: TemporaryDirectory,
    #[cfg(any(target_os = "linux", target_os = "macos", xbn_windows_bundle))]
    bundled: OnceCell<Result<Option<BundledLinker>, String>>,
}

impl NativeProgram {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            directory: TemporaryDirectory::new(&env::temp_dir())?,
            #[cfg(any(target_os = "linux", target_os = "macos", xbn_windows_bundle))]
            bundled: OnceCell::new(),
        })
    }

    pub fn build(&self, project: &Project, program: &HirProgram) -> Result<(), String> {
        // An explicit runtime path selects the external linker.
        #[cfg(any(target_os = "linux", target_os = "macos", xbn_windows_bundle))]
        if env::var_os("XBN_RUNTIME").is_none() {
            let bundled = self.bundled.get_or_init(BundledLinker::open);
            if let Some(linker) = bundled.as_ref().map_err(Clone::clone)? {
                return build_bundled(linker, project, program, &self.executable());
            }
        }

        let object = self
            .directory
            .path()
            .join("program")
            .with_extension(OBJECT_EXTENSION);
        write_object(&object, &compile(project, program)?)?;
        link_external(&object, &self.executable())
    }

    pub fn command(&self) -> Command {
        Command::new(self.executable())
    }

    fn executable(&self) -> PathBuf {
        self.directory
            .path()
            .join("program")
            .with_extension(EXECUTABLE_EXTENSION)
    }
}

pub struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    pub fn new(root: &Path) -> Result<Self, String> {
        let error = |error| format!("{}: 作業領域を作成できません: {error}", root.display());
        #[cfg(not(windows))]
        let root = root.canonicalize().map_err(error)?;
        #[cfg(windows)]
        let root = std::path::absolute(root).map_err(error)?;
        #[cfg(unix)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        let mut attempt = 0;
        loop {
            let path = root.join(format!("xbn-native-{}-{attempt}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
                Err(cause) => return Err(error(cause)),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.path());
    }
}

fn link_external(object: &Path, executable: &Path) -> Result<(), String> {
    let default_runtime = if cfg!(windows) {
        "xb_runtime.lib"
    } else {
        "libxb_runtime.a"
    };
    let runtime = match env::var_os("XBN_RUNTIME") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("xbn の場所を取得できません: {error}"))?
            .with_file_name(default_runtime),
    };
    if !runtime.is_file() {
        return Err(format!(
            "{}: ランタイムが見つかりません。xb-runtime をビルドするか、XBN_RUNTIME でアーカイブを指定してください",
            runtime.display()
        ));
    }

    let (program, mut command) = external_linker(object, &runtime, executable)?;
    let output = command
        .output()
        .map_err(|error| format!("{program} を起動できません: {error}"))?;
    check_link_result(output)
}

#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
fn external_linker(
    object: &Path,
    runtime: &Path,
    executable: &Path,
) -> Result<(&'static str, Command), String> {
    let native_libraries = match env::consts::OS {
        // Match the bundled Linux linker: a static archive member can
        // contain many runtime entry points that the program never calls.
        "linux" => &[
            "-Wl,--gc-sections",
            "-lgcc_s",
            "-lutil",
            "-lrt",
            "-lpthread",
            "-lm",
            "-ldl",
            "-lc",
        ][..],
        "macos" => &[
            "-framework",
            "Security",
            "-framework",
            "CoreFoundation",
            "-liconv",
        ],
        os => return Err(format!("実行ファイルのリンクに未対応の OS です: {os}")),
    };
    let mut command = Command::new("cc");
    command
        .arg(object)
        .arg(runtime)
        .args(native_libraries)
        .arg("-o")
        .arg(executable);
    Ok(("cc", command))
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn external_linker(
    object: &Path,
    runtime: &Path,
    executable: &Path,
) -> Result<(&'static str, Command), String> {
    let mut command = find_msvc_tools::find("x86_64", "link.exe")
        .ok_or("link.exe が見つかりません。Visual Studio Build Tools の C++ ツールと Windows SDK を用意してください")?;
    let mut output = OsString::from("/OUT:");
    output.push(executable);
    command
        .args([
            "/NOLOGO",
            "/MACHINE:X64",
            "/SUBSYSTEM:CONSOLE",
            "/INCREMENTAL:NO",
        ])
        .arg(output)
        .arg(object)
        .arg(runtime)
        // Native dependencies of the MSVC Rust staticlib and the TLS trust store.
        .args([
            "kernel32.lib",
            "ntdll.lib",
            "userenv.lib",
            "ws2_32.lib",
            "dbghelp.lib",
            "synchronization.lib",
            "advapi32.lib",
            "bcrypt.lib",
            "crypt32.lib",
            "/DEFAULTLIB:msvcrt",
        ]);
    Ok(("link.exe", command))
}

pub(super) fn check_link_result(output: std::process::Output) -> Result<(), String> {
    if !output.status.success() {
        return Err(format!(
            "実行ファイルをリンクできません: {}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_external_link_discards_unused_runtime_sections() {
    let (_, command) = external_linker(
        Path::new("program.o"),
        Path::new("libxb_runtime.a"),
        Path::new("program"),
    )
    .unwrap();
    assert!(command.get_args().any(|arg| arg == "-Wl,--gc-sections"));
}
