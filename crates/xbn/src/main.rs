mod format;
mod native;
mod project;
#[cfg(target_os = "linux")]
mod standalone;
#[cfg(target_os = "macos")]
mod standalone_macos;
mod testing;

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use xb_syntax::Diagnostic;

const SOURCE_EXTENSION: &str = "xbn";
const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const USAGE: &str = "使い方: xbn build <入力.xbn> [-o <実行ファイル>] (単体配布用の Linux・macOS 版)\n        xbn build --emit=obj <入力.xbn> [-o <出力.o>]\n        xbn check <入力.xbn>\n        xbn fmt <入力.xbn>\n        xbn run <入力.xbn> [--] [引数...]\n        xbn test [--quiet] [テストファイル.xbn | ディレクトリ]\n        xbn --version";

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.as_slice() == ["--help"] || args.as_slice() == ["-h"] {
        println!("XBN コンパイラ {VERSION}\n{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args.as_slice() == ["--version"] {
        println!("XBN {VERSION}");
        return ExitCode::SUCCESS;
    }
    let success = |()| ExitCode::SUCCESS;
    let result = match args.as_slice() {
        [command, input] if command == "check" => check(Path::new(input)).map(success),
        [command, input] if command == "fmt" => format::file(Path::new(input)).map(success),
        [command, input, args @ ..] if command == "run" => {
            let args = match args {
                [separator, remaining @ ..] if separator == "--" => remaining,
                _ => args,
            };
            native::run(Path::new(input), args)
        }
        [command, options @ ..] if command == "test" => test(options).map(success),
        _ => build(&args).map(success),
    };
    match result {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn check(input: &Path) -> Result<(), String> {
    check_source_extension(input)?;
    project::Project::load(input)?.analyze()?;
    Ok(())
}

fn test(args: &[OsString]) -> Result<(), String> {
    let (path, quiet) = match args {
        [] => (Path::new("."), false),
        [option] if option == "--quiet" => (Path::new("."), true),
        [path] => (Path::new(path), false),
        [option, path] if option == "--quiet" && path != "--quiet" => (Path::new(path), true),
        [path, option] if option == "--quiet" && path != "--quiet" => (Path::new(path), true),
        _ => return Err(USAGE.into()),
    };
    testing::run(path, quiet)
}

fn build(args: &[OsString]) -> Result<(), String> {
    let (input, output, emit_object) = match args {
        [command, emit, input] if command == "build" && emit == "--emit=obj" => {
            let input = Path::new(input);
            (input, input.with_extension("o"), true)
        }
        [command, emit, input, option, output]
            if command == "build" && emit == "--emit=obj" && option == "-o" =>
        {
            (Path::new(input), PathBuf::from(output), true)
        }
        [command, input] if command == "build" && input != "--emit=obj" => {
            let input = Path::new(input);
            (input, input.with_extension(""), false)
        }
        [command, input, option, output] if command == "build" && option == "-o" => {
            (Path::new(input), PathBuf::from(output), false)
        }
        _ => return Err(USAGE.into()),
    };

    check_source_extension(input)?;
    if input == output || same_file(input, &output) {
        return Err("入力と出力には異なるファイルを指定してください".into());
    }

    let project = project::Project::load(input)?;
    if project
        .paths()
        .any(|path| path == output || same_file(path, &output))
    {
        return Err("入力と出力には異なるファイルを指定してください".into());
    }
    let hir = project.analyze()?;
    if emit_object {
        let object = compile(&project, &hir)?;
        fs::write(&output, object)
            .map_err(|error| format!("{}: 出力を書き込めません: {error}", output.display()))
    } else {
        build_executable(&project, &hir, &output)
    }
}

#[cfg(target_os = "linux")]
fn build_executable(
    project: &project::Project,
    hir: &xb_semantic::HirProgram,
    output: &Path,
) -> Result<(), String> {
    let object = compile_with(project, hir, xb_backend::emit_standalone_object)?;
    standalone::link(&object, output)
}

#[cfg(target_os = "macos")]
fn build_executable(
    project: &project::Project,
    hir: &xb_semantic::HirProgram,
    output: &Path,
) -> Result<(), String> {
    standalone_macos::link(&compile(project, hir)?, output)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn build_executable(
    _project: &project::Project,
    _hir: &xb_semantic::HirProgram,
    _output: &Path,
) -> Result<(), String> {
    Err("実行ファイルの生成には単体配布用の Linux・macOS 版 xbn が必要です".into())
}

fn compile(project: &project::Project, hir: &xb_semantic::HirProgram) -> Result<Vec<u8>, String> {
    compile_with(project, hir, xb_backend::emit_object)
}

fn compile_with(
    project: &project::Project,
    hir: &xb_semantic::HirProgram,
    emit: impl FnOnce(
        &xb_middle::MirProgram,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>>,
) -> Result<Vec<u8>, String> {
    let mut mir = xb_middle::lower(hir);
    mir.sources = project.source_files();
    emit(&mir).map_err(|error| format!("オブジェクトの生成に失敗しました: {error}"))
}

fn check_source_extension(input: &Path) -> Result<(), String> {
    if input.extension() != Some(OsStr::new(SOURCE_EXTENSION)) {
        return Err(format!(
            "{}: XBN ソースの拡張子は .{SOURCE_EXTENSION} です",
            input.display()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn same_file(input: &Path, output: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    match (fs::metadata(input), fs::metadata(output)) {
        (Ok(input), Ok(output)) => input.dev() == output.dev() && input.ino() == output.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(input: &Path, output: &Path) -> bool {
    match (input.canonicalize(), output.canonicalize()) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}

fn render(path: &Path, source: &str, error: &Diagnostic) -> String {
    let prefix = &source[..error.span.start];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    format!("{}:{line}:{column}: {}", path.display(), error.message)
}
