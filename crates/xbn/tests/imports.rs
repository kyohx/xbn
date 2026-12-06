use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "xbn imports 日本語 {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, path: &str, source: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, source).unwrap();
        path
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check(entry: &Path, cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xbn"))
        .arg("check")
        .arg(entry)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn accepted(entry: &Path, cwd: &Path) {
    let output = check(entry, cwd);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

fn rejected(entry: &Path, cwd: &Path, position: &str, message: &str) -> String {
    let output = check(entry, cwd);
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(output.stdout.is_empty());
    assert!(
        error.contains(&format!("{}:{position}: エラー:", entry.display())),
        "{error}"
    );
    assert!(error.contains(message), "{error}");
    error
}

#[test]
fn standard_imports_ignore_all_same_named_local_files() {
    let directory = Directory::new();
    let mut source = String::new();
    for module in xb_abi::standard::Module::ALL {
        directory.write(
            &format!("{}.xbn", module.name()),
            "@ invalid local source\n",
        );
        source.push_str(&format!("import {}\n", module.name()));
    }
    source.push_str("func main()\nprint(string.len(\"hello\"))\nendfunc\n");
    let entry = directory.write("main.xbn", &source);
    accepted(&entry, &directory.0);
}

#[test]
fn local_imports_resolve_public_functions_types_and_aliases() {
    let directory = Directory::new();
    directory.write("string.xbn", "pub struct Box\nvalue: int\nendstruct\npub alias Count = int\npub func value() -> Count\nreturn 42\nendfunc\n");
    let entry = directory.write("main.xbn", "import .string\nfunc main()\nlet value: string.Count = string.value()\nlet box: string.Box = string.Box(value)\nprint(box.value)\nendfunc\n");
    accepted(&entry, &directory.0);
}

#[test]
fn imports_never_fall_back_to_the_other_kind() {
    let directory = Directory::new();
    directory.write(
        "helper.xbn",
        "pub func value() -> int\nreturn 42\nendfunc\n",
    );
    let entry = directory.write("main.xbn", "import helper\nfunc main()\nendfunc\n");
    let error = rejected(
        &entry,
        &directory.0,
        "1:8",
        "未定義の標準モジュールです: helper",
    );
    assert!(error.contains("import .helper"));
    fs::write(&entry, "import .math\nfunc main()\nendfunc\n").unwrap();
    rejected(
        &entry,
        &directory.0,
        "1:9",
        "math.xbn: 入力を読み込めません",
    );
}

#[test]
fn standard_and_local_imports_cannot_share_a_qualifier_in_either_order() {
    let directory = Directory::new();
    directory.write("string.xbn", "");
    for (imports, column) in [
        ("import string\nimport .string", 9),
        ("import .string\nimport string", 8),
    ] {
        let entry = directory.write("main.xbn", &format!("{imports}\nfunc main()\nendfunc\n"));
        let error = rejected(
            &entry,
            &directory.0,
            &format!("2:{column}"),
            "同じ名前で読み込めません: string",
        );
        assert!(
            error.contains(&format!("開始位置: {}:1:", entry.display())),
            "{error}"
        );
    }
}

#[test]
fn duplicate_imports_preserve_the_first_binding_in_conflict_diagnostics() {
    let directory = Directory::new();
    directory.write("string.xbn", "");
    for (first, conflicting, column, first_column) in [
        ("import string", "import .string", 9, 8),
        ("import .string", "import string", 8, 9),
    ] {
        for count in [2, 5] {
            let imports = format!("{first}\n").repeat(count);
            let entry = directory.write("main.xbn", &format!("{imports}func main()\nendfunc\n"));
            accepted(&entry, &directory.0);
            fs::write(
                &entry,
                format!("{imports}{conflicting}\nfunc main()\nendfunc\n"),
            )
            .unwrap();
            let error = rejected(
                &entry,
                &directory.0,
                &format!("{}:{column}", count + 1),
                "同じ名前で読み込めません: string",
            );
            assert!(
                error.contains(&format!("開始位置: {}:1:{first_column}", entry.display())),
                "{error}"
            );
        }
    }
}

#[test]
fn imports_use_the_entry_directory_from_a_different_working_directory() {
    let directory = Directory::new();
    directory.write("helper.xbn", "@ wrong working directory\n");
    directory.write(
        "src/helper.xbn",
        "pub func value() -> int\nreturn 42\nendfunc\n",
    );
    directory.write(
        "src/dependency.xbn",
        "import .helper\npub func value() -> int\nreturn helper.value()\nendfunc\n",
    );
    let entry = directory.write(
        "src/main.xbn",
        "import .dependency\nfunc main()\nprint(dependency.value())\nendfunc\n",
    );
    accepted(Path::new("src/main.xbn"), &directory.0);
    accepted(&entry, &directory.0);
}

#[cfg(unix)]
#[test]
fn imports_in_a_symlinked_module_still_use_the_entry_directory() {
    let directory = Directory::new();
    directory.write(
        "helper.xbn",
        "pub func value() -> int\nreturn 42\nendfunc\n",
    );
    directory.write("other/helper.xbn", "@ wrong importing directory\n");
    let dependency = directory.write(
        "other/dependency.xbn",
        "import .helper\npub func value() -> int\nreturn helper.value()\nendfunc\n",
    );
    std::os::unix::fs::symlink(dependency, directory.0.join("dependency.xbn")).unwrap();
    let entry = directory.write(
        "main.xbn",
        "import .dependency\nfunc main()\nprint(dependency.value())\nendfunc\n",
    );
    accepted(&entry, &directory.0);
}

#[test]
fn formatting_preserves_import_kind_and_checks_the_formatted_program() {
    let directory = Directory::new();
    directory.write(
        "helper.xbn",
        "pub func value() -> int\nreturn 42\nendfunc\n",
    );
    for import in ["import .helper", "import   .helper", "import\t.helper"] {
        let entry = directory.write("main.xbn", &format!("import   string\n{import}\nfunc main()\nprint(string.len(\"hi\"),helper.value())\nendfunc\n"));
        accepted(&entry, &directory.0);
        let output = Command::new(env!("CARGO_BIN_EXE_xbn"))
            .arg("fmt")
            .arg(&entry)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            fs::read_to_string(&entry)
                .unwrap()
                .starts_with("import string\nimport .helper\n")
        );
        accepted(&entry, &directory.0);
    }
}

#[test]
fn invalid_import_spacing_is_rejected_and_fmt_preserves_the_source() {
    let directory = Directory::new();
    directory.write("helper.xbn", "");
    for (import, column, message) in [
        ("import.helper", 7, "`import` と `.` の間には空白が必要"),
        ("import. helper", 7, "`import` と `.` の間には空白が必要"),
        ("import . helper", 10, "モジュール名の間に空白やコメント"),
        ("import .\thelper", 10, "モジュール名の間に空白やコメント"),
    ] {
        let source = format!("{import}\nfunc main()\nendfunc\n");
        let entry = directory.write("main.xbn", &source);
        rejected(&entry, &directory.0, &format!("1:{column}"), message);
        let output = Command::new(env!("CARGO_BIN_EXE_xbn"))
            .arg("fmt")
            .arg(&entry)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert_eq!(fs::read_to_string(&entry).unwrap(), source);
    }
}
