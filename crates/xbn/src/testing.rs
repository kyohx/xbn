use std::env;
use std::fs;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use xb_semantic::{HirProgram, TEST_FUNCTION_ENV};

use crate::{compile, project::Project};

struct Suite {
    project: Project,
    program: HirProgram,
    tests: Vec<String>,
}

impl Suite {
    fn load(path: &Path) -> Result<Self, String> {
        let project = Project::load(path)?;
        let (program, tests) = project.analyze_tests()?;
        Ok(Self {
            project,
            program,
            tests,
        })
    }
}

#[derive(Default)]
struct Report {
    quiet: bool,
    passed: usize,
    failed: usize,
    errors: usize,
    details: Vec<Detail>,
}

enum Detail {
    Failure(String, Output),
    Error(String, String),
}

impl Report {
    fn completed(&self) -> usize {
        self.passed + self.failed + self.errors
    }

    fn error(&mut self, path: &Path, error: String, count: usize) -> Result<(), String> {
        self.errors += count;
        self.details
            .push(Detail::Error(path.display().to_string(), error));
        if !self.quiet {
            progress(&"E".repeat(count))?;
        }
        Ok(())
    }

    fn finish(self) -> Result<(), String> {
        if !self.details.is_empty() {
            let mut stderr = io::stderr().lock();
            writeln!(
                stderr,
                "==================== failures and errors ===================="
            )
            .map_err(output_error)?;
            for detail in self.details {
                match detail {
                    Detail::Failure(label, output) => {
                        writeln!(stderr, "FAIL {label} ({})", output.status)
                            .and_then(|()| stderr.write_all(&output.stdout))
                            .and_then(|()| stderr.write_all(&output.stderr))
                            .and_then(|()| writeln!(stderr))
                            .map_err(output_error)?;
                    }
                    Detail::Error(label, error) => {
                        writeln!(stderr, "ERROR {label}\n{error}").map_err(output_error)?;
                    }
                }
            }
        }
        println!(
            "{} passed, {} failed, {} errors",
            self.passed, self.failed, self.errors
        );
        match (self.passed, self.failed, self.errors) {
            (0, 0, 0) => Err("テスト関数が見つかりません".into()),
            (_, 0, 0) => Ok(()),
            _ => Err("テストが失敗しました".into()),
        }
    }
}

pub fn run(path: &Path, quiet: bool) -> Result<(), String> {
    let files = discover(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !quiet {
        println!("==================== test session starts ====================");
    }
    let suites: Vec<_> = files
        .into_iter()
        .map(|file| {
            let suite = Suite::load(&file);
            (file, suite)
        })
        .collect();
    let items: usize = suites
        .iter()
        .filter_map(|(_, suite)| suite.as_ref().ok())
        .map(|suite| suite.tests.len())
        .sum();
    let collection_errors = suites.iter().filter(|(_, suite)| suite.is_err()).count();
    if !quiet {
        if collection_errors == 0 {
            println!("collected {items} items");
        } else {
            println!("collected {items} items / {collection_errors} collection errors");
        }
    }

    let workspace = TempDir::new().map_err(|error| format!("作業領域を作成できません: {error}"))?;
    let executable = workspace.0.join("xbn-tests");
    let mut report = Report {
        quiet,
        ..Report::default()
    };
    for (file, suite) in suites {
        if matches!(&suite, Ok(suite) if suite.tests.is_empty()) {
            continue;
        }
        if !quiet {
            progress(&format!("{} ", file.display()))?;
        }
        match suite {
            Ok(suite) => match prepare(&suite, &workspace.0, &executable) {
                Ok(()) => run_suite(&file, suite.tests, &executable, &mut report)?,
                Err(error) => report.error(&file, error, suite.tests.len())?,
            },
            Err(error) => report.error(&file, error, 1)?,
        }
        if !quiet {
            let percent = report.completed() * 100 / (items + collection_errors);
            println!(" [{percent:>3}%]");
        }
    }
    report.finish()
}

fn run_suite(
    file: &Path,
    tests: Vec<String>,
    executable: &Path,
    report: &mut Report,
) -> Result<(), String> {
    for test in tests {
        let label = format!("{}::{test}", file.display());
        let marker = match Command::new(executable)
            .env(TEST_FUNCTION_ENV, test)
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) if output.status.success() => {
                report.passed += 1;
                "."
            }
            Ok(output) => {
                report.failed += 1;
                report.details.push(Detail::Failure(label, output));
                "F"
            }
            Err(error) => {
                report.errors += 1;
                report.details.push(Detail::Error(
                    label,
                    format!("テストを起動できません: {error}"),
                ));
                "E"
            }
        };
        if !report.quiet {
            progress(marker)?;
        }
    }
    Ok(())
}

fn progress(text: &str) -> Result<(), String> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(output_error)
}

fn output_error(error: io::Error) -> String {
    format!("テスト出力を書き込めません: {error}")
}

fn discover(path: &Path) -> io::Result<Vec<PathBuf>> {
    let metadata = fs::metadata(path)?;
    if metadata.is_file() && is_test_file(path) {
        return Ok(vec![path.to_owned()]);
    }
    if !metadata.is_dir() {
        return Err(io::Error::other(
            "test_*.xbn ファイルかディレクトリを指定してください",
        ));
    }
    let mut directories = vec![path.to_owned()];
    let mut files = Vec::new();
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(&directory).map_err(|error| path_error(&directory, error))? {
            let entry = entry.map_err(|error| path_error(&directory, error))?;
            let candidate = entry.path();
            let kind = entry
                .file_type()
                .map_err(|error| path_error(&candidate, error))?;
            if kind.is_dir() {
                directories.push(candidate);
            } else if kind.is_file() && is_test_file(&candidate) {
                files.push(candidate);
            }
        }
    }
    files.sort();
    Ok(files)
}

fn path_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn is_test_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.as_encoded_bytes().starts_with(b"test_") && name.as_encoded_bytes().ends_with(b".xbn")
    })
}

fn prepare(suite: &Suite, directory: &Path, executable: &Path) -> Result<(), String> {
    let object = directory.join("xbn-tests.o");
    let bytes = compile(&suite.project, &suite.program)?;
    fs::write(&object, bytes).map_err(|error| {
        format!(
            "{}: オブジェクトを書き込めません: {error}",
            object.display()
        )
    })?;
    link(&object, executable)
}

fn link(object: &Path, executable: &Path) -> Result<(), String> {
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
        os => return Err(format!("テスト実行に未対応の OS です: {os}")),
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
            "テスト実行ファイルをリンクできません: {}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        ));
    }
    Ok(())
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> io::Result<Self> {
        let root = env::temp_dir().canonicalize()?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        let mut attempt = 0;
        loop {
            let path = root.join(format!("xbn-test-{}-{attempt}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
