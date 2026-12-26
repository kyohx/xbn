mod diagnostic;
mod format;
mod native;
mod project;
mod source;
#[cfg(target_os = "linux")]
mod standalone;
#[cfg(target_os = "macos")]
mod standalone_macos;
#[cfg(xbn_windows_bundle)]
mod standalone_windows;
mod testing;

use diagnostic::render;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use xb_semantic::OverflowChecks;

const SOURCE_EXTENSION: &str = "xbn";
const OBJECT_EXTENSION: &str = if cfg!(windows) { "obj" } else { "o" };
const EXECUTABLE_EXTENSION: &str = if cfg!(windows) { "exe" } else { "" };
const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const USAGE: &str = "使い方: xbn build <入力.xbn> [-o <実行ファイル>]\n        xbn build --emit=obj <入力.xbn> [-o <オブジェクトファイル>]\n        xbn check <入力.xbn>\n        xbn fmt <入力.xbn>\n        xbn run <入力.xbn> [--] [引数...]\n        xbn test [--quiet] [テストファイル.xbn | ディレクトリ]\n        xbn --version\n        build、check、run、test の入力より前に --overflow-checks=on|off を指定できます（既定 on）";

fn main() -> ExitCode {
    // Accepted ASTs are also visited recursively by semantic analysis and code
    // generation. Protect those phases and their cleanup on small OS stacks.
    let worker = std::thread::Builder::new()
        .name("xbn-compiler".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(compiler_main);
    match worker {
        Ok(worker) => match worker.join() {
            Ok(status) => status,
            Err(panic) => std::panic::resume_unwind(panic),
        },
        Err(error) => {
            eprintln!("コンパイル用スレッドを作成できません: {error}");
            ExitCode::FAILURE
        }
    }
}

fn compiler_main() -> ExitCode {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    if args.as_slice() == ["--help"] || args.as_slice() == ["-h"] {
        println!("XBN コンパイラ {VERSION}\n{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args.as_slice() == ["--version"] {
        println!("XBN {VERSION}");
        return ExitCode::SUCCESS;
    }
    let checks = match overflow_checks(&mut args) {
        Ok(checks) => checks,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let success = |()| ExitCode::SUCCESS;
    let result = match args.as_slice() {
        [command, input] if command == "check" => check(Path::new(input), checks).map(success),
        [command, input] if command == "fmt" => format::file(Path::new(input)).map(success),
        [command, input, args @ ..] if command == "run" => {
            let args = match args {
                [separator, remaining @ ..] if separator == "--" => remaining,
                _ => args,
            };
            native::run(Path::new(input), args, checks)
        }
        [command, options @ ..] if command == "test" => test(options, checks).map(success),
        _ => build(&args, checks).map(success),
    };
    match result {
        Ok(status) => status,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

// Stop at the input path. Everything following a run input belongs to the program.
fn overflow_checks(args: &mut Vec<OsString>) -> Result<OverflowChecks, &'static str> {
    let Some(command) = args.first() else {
        return Ok(OverflowChecks::On);
    };
    if !matches!(command.to_str(), Some("build" | "check" | "run" | "test")) {
        return Ok(OverflowChecks::On);
    }
    let mut option = None;
    let mut i = 1;
    while let Some(arg) = args.get(i) {
        if (command == "build" && arg == "--emit=obj") || (command == "test" && arg == "--quiet") {
            i += 1;
            continue;
        }
        let Some(value) = arg
            .to_str()
            .and_then(|s| s.strip_prefix("--overflow-checks="))
        else {
            break;
        };
        if option.is_some() {
            return Err("--overflow-checks は一度だけ指定してください");
        }
        let checks = match value {
            "on" => OverflowChecks::On,
            "off" => OverflowChecks::Off,
            _ => return Err("--overflow-checks には on または off を指定してください"),
        };
        option = Some((i, checks));
        i += 1;
    }
    if let Some((option_index, checks)) = option {
        args.remove(option_index);
        return Ok(checks);
    }
    Ok(OverflowChecks::On)
}

fn check(input: &Path, checks: OverflowChecks) -> Result<(), String> {
    check_source_extension(input)?;
    project::Project::load(input, checks)?.check()
}

fn test(args: &[OsString], checks: OverflowChecks) -> Result<(), String> {
    let (path, quiet) = match args {
        [] => (Path::new("."), false),
        [option] if option == "--quiet" => (Path::new("."), true),
        [path] => (Path::new(path), false),
        [option, path] if option == "--quiet" && path != "--quiet" => (Path::new(path), true),
        [path, option] if option == "--quiet" && path != "--quiet" => (Path::new(path), true),
        _ => return Err(USAGE.into()),
    };
    testing::run(path, quiet, checks)
}

fn build(args: &[OsString], checks: OverflowChecks) -> Result<(), String> {
    let (input, output, emit_object) = match args {
        [command, emit, input] if command == "build" && emit == "--emit=obj" => {
            let input = Path::new(input);
            (input, input.with_extension(OBJECT_EXTENSION), true)
        }
        [command, emit, input, option, output]
            if command == "build" && emit == "--emit=obj" && option == "-o" =>
        {
            (Path::new(input), PathBuf::from(output), true)
        }
        [command, input] if command == "build" && input != "--emit=obj" => {
            let input = Path::new(input);
            (input, input.with_extension(EXECUTABLE_EXTENSION), false)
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

    let project = project::Project::load(input, checks)?;
    if project
        .paths()
        .any(|path| path == output || same_file(path, &output))
    {
        return Err("入力と出力には異なるファイルを指定してください".into());
    }
    let checked = project.analyze()?;
    if emit_object {
        let object = compile(checked)?;
        fs::write(&output, object)
            .map_err(|error| format!("{}: 出力を書き込めません: {error}", output.display()))
    } else {
        native::build_executable(checked, &output)
    }
}

fn compile(project: project::CheckedProject) -> Result<Vec<u8>, String> {
    compile_with(project, xb_backend::emit_object)
}

fn compile_with(
    project: project::CheckedProject,
    emit: impl FnOnce(
        &xb_middle::MirProgram,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>>,
) -> Result<Vec<u8>, String> {
    let mir = project.lower();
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
