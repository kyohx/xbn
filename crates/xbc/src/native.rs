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
    directory: PathBuf,
}

impl NativeProgram {
    pub fn new() -> Result<Self, String> {
        let error = |error| format!("作業領域を作成できません: {error}");
        let root = env::temp_dir().canonicalize().map_err(error)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        let mut attempt = 0;
        loop {
            let path = root.join(format!("xbc-native-{}-{attempt}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self { directory: path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
                Err(cause) => return Err(error(cause)),
            }
        }
    }

    pub fn build(&self, project: &Project, program: &HirProgram) -> Result<(), String> {
        let bytes = compile(project, program)?;
        let object = self.directory.join("program.o");
        fs::write(&object, bytes).map_err(|error| {
            format!(
                "{}: オブジェクトを書き込めません: {error}",
                object.display()
            )
        })?;
        link(&object, &self.executable())
    }

    pub fn command(&self) -> Command {
        Command::new(self.executable())
    }

    fn executable(&self) -> PathBuf {
        self.directory.join("program")
    }
}

impl Drop for NativeProgram {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn link(object: &Path, executable: &Path) -> Result<(), String> {
    let runtime = match env::var_os("XBN_RUNTIME") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("xbc の場所を取得できません: {error}"))?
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
