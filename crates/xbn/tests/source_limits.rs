use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use xb_syntax::limits::MAX_SOURCE_BYTES;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "xbn-limits-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(command: &str, path: &Path) -> Output {
    #[cfg(unix)]
    let mut builder = {
        let mut command = Command::new("/bin/sh");
        // Use structured arguments, including the executable and input path.
        command
            .args(["-c", "ulimit -s 1024 && exec \"$@\"", "xbn-limited-stack"])
            .arg(env!("CARGO_BIN_EXE_xbn"));
        command
    };
    #[cfg(not(unix))]
    let mut builder = Command::new(env!("CARGO_BIN_EXE_xbn"));
    builder.arg(command);
    if command == "test" {
        builder.arg("--quiet");
    }
    let mut child = builder
        .arg(path)
        .current_dir(path.parent().unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{command} exceeded the 10 second limit");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    child.wait_with_output().unwrap()
}

fn rejected(command: &str, path: &Path, category: &str) {
    let output = run(command, path);
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{command}: {error}");
    assert!(error.contains(category), "{command}: {error}");
    assert!(
        error.contains(".xbn:") && error.contains(": エラー:"),
        "{error}"
    );
    assert!(!error.contains('^') && !error.contains(" | "), "{error}");
    if command == "test" {
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "0 passed, 0 failed, 1 errors"
        );
    } else {
        assert!(output.stdout.is_empty(), "invalid input must not execute");
    }
}

#[test]
fn every_cli_entry_rejects_generated_inputs_before_analysis_or_execution() {
    let directory = Directory::new();
    let path = directory.0.join("test_limit.xbn");
    let inputs = [
        (" ".repeat(MAX_SOURCE_BYTES * 4), "ソースファイル"),
        (
            format!("let {} = unknown_name\n", "a".repeat(256)),
            "識別子",
        ),
        (
            format!("let x = f\"{{{}}}\"\n", "a".repeat(10_000)),
            "識別子",
        ),
        (
            format!("let x = {}0{}\n", "(".repeat(10_000), ")".repeat(10_000)),
            "入れ子",
        ),
        (
            format!("alias T = {}int{}\n", "set[".repeat(1000), "]".repeat(1000)),
            "入れ子",
        ),
        (format!("let x = {}1\n", "not ".repeat(10_000)), "入れ子"),
        (format!("let x = {}1\n", "1**".repeat(10_000)), "入れ子"),
        (
            format!(
                "let x = {}1{}\n",
                "f\"{".repeat(10_000),
                "}\"".repeat(10_000)
            ),
            "入れ子",
        ),
        (
            format!(
                "func main()\n{}return 1\n{}endfunc\n",
                "if true then\n".repeat(1000),
                "endif\n".repeat(1000)
            ),
            "入れ子",
        ),
        (
            format!("let x = {}", "f\"{".repeat((MAX_SOURCE_BYTES - 8) / 3)),
            "入れ子",
        ),
        (format!("let x = a{}\n", ".a".repeat(1000)), "構文木"),
        (
            format!(
                "let x = {}f\"{{{}1{}}}\"{}\n",
                "(".repeat(70),
                "(".repeat(70),
                ")".repeat(70),
                ")".repeat(70)
            ),
            "入れ子",
        ),
    ];
    for (source, category) in inputs {
        fs::write(&path, &source).unwrap();
        for command in ["check", "build", "run", "test", "fmt"] {
            rejected(command, &path, category);
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
            assert_eq!(
                fs::read_dir(&directory.0).unwrap().count(),
                1,
                "no object, executable or temporary output"
            );
        }
    }
}

#[test]
fn imports_cannot_bypass_size_identifier_or_tree_limits() {
    let directory = Directory::new();
    let entry = directory.0.join("test_entry.xbn");
    fs::write(
        &entry,
        "import .dependency\nfunc main()\nprint(42)\nendfunc\n",
    )
    .unwrap();
    let dependency = directory.0.join("dependency.xbn");
    for (source, category) in [
        (" ".repeat(MAX_SOURCE_BYTES + 1), "ソースファイル"),
        (format!("let {} = 0\n", "a".repeat(256)), "識別子"),
        (format!("alias T = int{}\n", "[]".repeat(1000)), "構文木"),
    ] {
        fs::write(&dependency, source).unwrap();
        for command in ["check", "build", "run", "test"] {
            rejected(command, &entry, category);
        }
    }
}

#[test]
fn source_size_includes_multibyte_characters_and_crlf() {
    let directory = Directory::new();
    let path = directory.0.join("sized.xbn");
    let prefix = "'日本語\r\nfunc main()\r\nendfunc\r\n";
    for size in [MAX_SOURCE_BYTES - 1, MAX_SOURCE_BYTES, MAX_SOURCE_BYTES + 1] {
        let source = format!("{prefix}{}", " ".repeat(size - prefix.len()));
        assert_eq!(source.len(), size);
        fs::write(&path, source).unwrap();
        if size <= MAX_SOURCE_BYTES {
            let output = run("check", &path);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        } else {
            rejected("check", &path, "ソースファイル");
        }
    }
    // The bounded read ends inside a multibyte character.
    let source = format!("'{}あ", " ".repeat(MAX_SOURCE_BYTES - 2));
    assert_eq!(source.len(), MAX_SOURCE_BYTES + 2);
    fs::write(&path, source).unwrap();
    rejected("check", &path, "ソースファイル");
}

#[test]
fn fmt_does_not_replace_a_file_when_formatted_output_is_too_large() {
    let directory = Directory::new();
    let path = directory.0.join("large_output.xbn");
    let source = format!("func main()\n{}endfunc\n", "print(1)\n".repeat(90_000));
    assert!(source.len() < MAX_SOURCE_BYTES);
    fs::write(&path, &source).unwrap();
    rejected("fmt", &path, "整形後");
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

#[test]
fn accepted_boundaries_also_complete_analysis_on_the_minimum_stack() {
    let directory = Directory::new();
    let path = directory.0.join("accepted.xbn");
    for source in [
        format!("func main()\nlet x = 1{}\nendfunc\n", "+0".repeat(252)),
        format!(
            "func main()\n{}return\n{}endfunc\n",
            "if true then\n".repeat(127),
            "endif\n".repeat(127)
        ),
        format!(
            "let x = {}1{}\nfunc main()\nendfunc\n",
            "(".repeat(128),
            ")".repeat(128)
        ),
        format!(
            "func main()\nif false then\n{}endif\nendfunc\n",
            "elseif false then\n".repeat(10_000)
        ),
    ] {
        fs::write(&path, source).unwrap();
        let output = run("check", &path);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn long_incomplete_elseif_chains_report_syntax_errors_in_every_cli_entry() {
    let directory = Directory::new();
    let path = directory.0.join("test_elseif.xbn");
    let source = format!(
        "func main()\nif false then\n{}",
        "elseif false then\n".repeat(10_000)
    );
    fs::write(&path, &source).unwrap();
    for command in ["check", "build", "run", "test", "fmt"] {
        let output = run(command, &path);
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{command}: {error}");
        assert!(error.contains("test_elseif.xbn:10003:1:"), "{error}");
        assert!(error.contains("`endif`"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
    }
}
