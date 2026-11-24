#[cfg(any(target_os = "linux", target_os = "macos"))]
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

use crate::{check_source_extension, compile, project::Project};

#[cfg(target_os = "linux")]
use crate::standalone::BundledLinker;
#[cfg(target_os = "macos")]
use crate::standalone_macos::BundledLinker;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn build_executable(project: &Project, hir: &HirProgram, output: &Path) -> Result<(), String> {
    let linker = BundledLinker::open()?.ok_or(
        "内蔵リンカが見つかりません。配布用ビルドの手順は docs/BUILD.md を参照してください",
    )?;
    build_bundled(&linker, project, hir, output)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn build_executable(
    _project: &Project,
    _hir: &HirProgram,
    _output: &Path,
) -> Result<(), String> {
    Err("実行ファイルの生成は Linux と macOS に対応しています".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn build_bundled(
    linker: &BundledLinker,
    project: &Project,
    hir: &HirProgram,
    output: &Path,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let object = crate::compile_with(project, hir, xb_backend::emit_standalone_object)?;
    #[cfg(target_os = "macos")]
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
    // Keep the staged executable on the destination filesystem for an atomic rename.
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staged = TemporaryDirectory::new(parent)?;
    let input = staged.path().join("program.o");
    let executable = staged.path().join("program");
    write_object(&input, object)?;
    let result = command
        .arg(&input)
        .args(libraries)
        .arg("-o")
        .arg(&executable)
        .output()
        .map_err(|error| format!("内蔵リンカを起動できません: {error}"))?;
    check_link_result(result)?;
    fs::rename(executable, output).map_err(|error| {
        format!(
            "{}: 実行ファイルを保存できません: {error}",
            output.display()
        )
    })
}

fn write_object(path: &Path, bytes: &[u8]) -> Result<(), String> {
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
        // XBN and the supported platforms report exit codes in 0..=255.
        return ExitCode::from(code as u8);
    }
    #[cfg(unix)]
    if let Some(signal) = status.signal() {
        return ExitCode::from((128 + signal) as u8);
    }
    ExitCode::FAILURE
}

pub struct NativeProgram {
    directory: TemporaryDirectory,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    bundled: OnceCell<Result<Option<BundledLinker>, String>>,
}

impl NativeProgram {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            directory: TemporaryDirectory::new(&env::temp_dir())?,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            bundled: OnceCell::new(),
        })
    }

    pub fn build(&self, project: &Project, program: &HirProgram) -> Result<(), String> {
        // An explicit runtime path selects the external linker.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if env::var_os("XBN_RUNTIME").is_none() {
            let bundled = self.bundled.get_or_init(BundledLinker::open);
            if let Some(linker) = bundled.as_ref().map_err(Clone::clone)? {
                return build_bundled(linker, project, program, &self.executable());
            }
        }

        let object = self.directory.path().join("program.o");
        write_object(&object, &compile(project, program)?)?;
        link_external(&object, &self.executable())
    }

    pub fn command(&self) -> Command {
        Command::new(self.executable())
    }

    fn executable(&self) -> PathBuf {
        self.directory.path().join("program")
    }
}

pub struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    pub fn new(root: &Path) -> Result<Self, String> {
        let error = |error| format!("{}: 作業領域を作成できません: {error}", root.display());
        let root = root.canonicalize().map_err(error)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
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
    let runtime = match env::var_os("XBN_RUNTIME") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("xbn の場所を取得できません: {error}"))?
            .with_file_name("libxb_runtime.a"),
    };
    if !runtime.is_file() {
        return Err(format!(
            "{}: ランタイムが見つかりません。xb-runtime をビルドするか、XBN_RUNTIME でアーカイブを指定してください",
            runtime.display()
        ));
    }

    let native_libraries = match env::consts::OS {
        "linux" => &[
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
    let output = Command::new("cc")
        .arg(object)
        .arg(runtime)
        .args(native_libraries)
        .arg("-o")
        .arg(executable)
        .output()
        .map_err(|error| format!("cc を起動できません: {error}"))?;
    check_link_result(output)
}

fn check_link_result(output: std::process::Output) -> Result<(), String> {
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
