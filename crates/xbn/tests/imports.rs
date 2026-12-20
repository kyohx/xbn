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
fn datetime_zone_is_a_nominal_enum() {
    let directory = Directory::new();
    let entry = directory.write(
        "main.xbn",
        concat!(
            "import datetime\nalias View = datetime.Zone\n",
            "func day(t: datetime.DateTime, z: View) -> datetime.Date\n",
            "return datetime.date(t, z)\nendfunc\n",
            "func main()\nlet local: View = datetime.Zone.Local\n",
            "let zulu: datetime.Zone = View.Utc\n",
            "print(day(datetime.now(), zulu).day, local == datetime.Zone.Local)\nendfunc\n",
        ),
    );
    accepted(&entry, &directory.0);
    for (name, error) in [
        ("Zone", "列挙型に型引数は指定できません"),
        ("Unknown", "未定義の名前です: Unknown"),
    ] {
        let source = format!(
            "import datetime\nfunc main()\nlet z: datetime.{name}[int] = datetime.Zone.Local\nendfunc\n"
        );
        let entry = directory.write("main.xbn", &source);
        rejected(&entry, &directory.0, "3:17", error);
    }
    for zone in ["0", "true", "Zone.Utc"] {
        let source = format!(
            "import datetime\nenum Zone\nUtc\nendenum\nfunc main()\nprint(datetime.date(datetime.now(), {zone}).day)\nendfunc\n"
        );
        let entry = directory.write("main.xbn", &source);
        let output = check(&entry, &directory.0);
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{zone}: {error}");
        assert!(
            error.contains("型") && error.contains("Zone"),
            "{zone}: {error}"
        );
    }
}

#[test]
fn formatted_public_enum_and_qualified_members_type_check() {
    let directory = Directory::new();
    let palette = directory.write(
        "palette.xbn",
        "pub  enum Color\nRed=7\nBlue\nendenum\npub alias Shade = Color\n",
    );
    let entry = directory.write(
        "main.xbn",
        concat!(
            "import .palette\n",
            "struct Values\nRed: int\nendstruct\n",
            "struct Box\nColor: Values\nendstruct\n",
            "func id[T](value:T)->T\nreturn value\nendfunc\n",
            "func main()\n",
            "const red:palette . Color=palette . Color . Red\n",
            "let color=id[palette.Color](red)\n",
            "let blue: palette.Color = palette.Shade.Blue\n",
            "let palette=Box(Values(42))\n",
            "let field:int=palette.Color.Red\n",
            "endfunc\n",
        ),
    );
    for file in [&palette, &entry] {
        let output = Command::new(env!("CARGO_BIN_EXE_xbn"))
            .arg("fmt")
            .arg(file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        fs::read_to_string(&palette).unwrap(),
        "pub enum Color\n    Red = 7\n    Blue\nendenum\npub alias Shade = Color\n"
    );
    assert!(
        fs::read_to_string(&entry)
            .unwrap()
            .contains("const red: palette.Color = palette.Color.Red\n")
    );
    accepted(&entry, &directory.0);
}

#[test]
fn imported_enum_errors_point_to_the_reference() {
    let directory = Directory::new();
    for module in ["palette", "other"] {
        directory.write(
            &format!("{module}.xbn"),
            "pub enum Color\nRed\nendenum\nenum Hidden\nRed\nendenum\npub alias Token = Hidden\n",
        );
    }
    for (statement, position, message) in [
        (
            "let c: palette.Color = other.Color.Red",
            "4:24",
            "定義元のモジュールが異なります",
        ),
        (
            "let src = [other.Color.Red]\nlet dst: palette.Color[] = src",
            "5:28",
            "列挙型 `Color` の定義元のモジュールが異なります",
        ),
        (
            "let src = [[other.Color.Red]]\nlet dst: palette.Color[][] = src",
            "5:30",
            "列挙型 `Color` の定義元のモジュールが異なります",
        ),
        (
            "let src = {\"red\": other.Color.Red}\nlet dst: dict[str, palette.Color] = src",
            "5:37",
            "列挙型 `Color` の定義元のモジュールが異なります",
        ),
        (
            "let src = [other.Color.Red]\nlet dst: palette.Color[,] = src",
            "5:29",
            "必要な型は `Color[,]`、実際の型は `Color[]`",
        ),
        (
            "let c: palette.Color[int] = palette.Color.Red",
            "4:16",
            "列挙型に型引数は指定できません",
        ),
        (
            "let c: palette.Hidden[int] = palette.Color.Red",
            "4:16",
            "公開されていない型",
        ),
        (
            "let c: palette.Hidden = palette.Color.Red",
            "4:16",
            "公開されていない型",
        ),
        (
            "let c = palette.Hidden.Red",
            "4:17",
            "未定義の名前です: Hidden",
        ),
        (
            "let c = palette.Token.Red",
            "4:23",
            "公開されていない列挙型",
        ),
        (
            "let c = palette.Color.Missing",
            "4:23",
            "未定義の名前です: Missing",
        ),
    ] {
        let entry = directory.write(
            "main.xbn",
            &format!("import .palette\nimport .other\nfunc main()\n{statement}\nendfunc\n"),
        );
        rejected(&entry, &directory.0, position, message);
    }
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
fn duplicate_imports_report_the_second_name_and_first_declaration() {
    let directory = Directory::new();
    directory.write("string.xbn", "");
    for (first, second, first_column, second_column) in [
        ("import string", "import string", 8, 8),
        ("import .string", "import .string", 9, 9),
        ("import string", "import .string", 8, 9),
        ("import .string", "import string", 9, 8),
    ] {
        for between in ["", "const marker = 0\nimport math\n"] {
            let source = format!("{first}\n{between}{second}\n{second}\nfunc main()\nendfunc\n");
            let entry = directory.write("main.xbn", &source);
            let line = 2 + between.lines().count();
            let error = rejected(
                &entry,
                &directory.0,
                &format!("{line}:{second_column}"),
                "import する名前が重複しています: string",
            );
            assert!(
                error.contains(&format!("開始位置: {}:1:{first_column}", entry.display())),
                "{error}"
            );
        }
    }
}

#[test]
fn every_compilation_command_rejects_duplicate_imports_before_execution() {
    let directory = Directory::new();
    directory.write("string.xbn", "");
    let object = directory.0.join("rejected.o");
    for (first, second, column) in [
        ("import string", "import string", 8),
        ("import .string", "import .string", 9),
        ("import string", "import .string", 9),
        ("import .string", "import string", 8),
    ] {
        let entry = directory.write("test_imports.xbn", &format!("{first}\n{second}\nfunc main()\nprint(\"unexpected execution\")\nendfunc\nfunc test_imports()\nprint(\"unexpected execution\")\nendfunc\n"));
        for command in ["check", "build", "run", "test"] {
            let mut invocation = Command::new(env!("CARGO_BIN_EXE_xbn"));
            invocation.arg(command);
            if command == "build" {
                invocation.arg("--emit=obj");
            } else if command == "test" {
                invocation.arg("--quiet");
            }
            invocation.arg(&entry);
            if command == "build" {
                invocation.arg("-o").arg(&object);
            }
            let output = invocation.current_dir(&directory.0).output().unwrap();
            let error = String::from_utf8(output.stderr).unwrap();
            assert_eq!(output.status.code(), Some(1), "{command}: {error}");
            assert!(
                error.contains("import する名前が重複しています: string"),
                "{command}: {error}"
            );
            assert!(
                error.contains(&format!("{}:2:{column}: エラー:", entry.display())),
                "{command}: {error}"
            );
            assert!(
                error.contains(&format!("開始位置: {}:1:", entry.display())),
                "{command}: {error}"
            );
            if command == "test" {
                assert_eq!(output.stdout, b"0 passed, 0 failed, 1 errors\n");
            } else {
                assert!(
                    output.stdout.is_empty(),
                    "{command}: program must not execute"
                );
            }
            assert!(!object.exists());
        }
    }
}

#[test]
fn duplicate_imports_in_dependencies_report_the_dependency_file() {
    let directory = Directory::new();
    let dependency = directory.write(
        "dependency.xbn",
        "import string\nconst marker = 0\nimport string\n",
    );
    let entry = directory.write("main.xbn", "import .dependency\nfunc main()\nendfunc\n");
    let output = check(&entry, &directory.0);
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        error.contains(&format!(
            "{}:3:8: エラー: import する名前が重複しています: string",
            dependency.display()
        )),
        "{error}"
    );
    assert!(
        error.contains(&format!("開始位置: {}:1:8", dependency.display())),
        "{error}"
    );
}

#[test]
fn distinct_names_and_shared_imports_in_different_files_are_accepted() {
    let directory = Directory::new();
    directory.write(
        "shared.xbn",
        "pub func value() -> int\nreturn 42\nendfunc\n",
    );
    for name in ["left", "right"] {
        directory.write(&format!("{name}.xbn"), "import string\nimport .shared\npub func value() -> int\nreturn shared.value() + string.len(\"\")\nendfunc\n");
    }
    let entry = directory.write("main.xbn", "import string\nimport .left\nimport .right\nimport .shared\nfunc main()\nprint(left.value(), right.value(), shared.value(), string.len(\"\"))\nendfunc\n");
    accepted(&entry, &directory.0);
}

#[test]
fn imports_in_a_flat_layout_are_independent_of_the_working_directory() {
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
fn linked_sources_resolve_imports_beside_their_targets_without_fallback() {
    let directory = Directory::new();
    // Both the working directory and the entry directory contain a helper.
    directory.write("helper.xbn", "pub func child() -> int\nreturn 1\nendfunc\n");
    directory.write(
        "app/helper.xbn",
        "pub func root() -> int\nreturn 2\nendfunc\n",
    );
    let helper = directory.write(
        "lib/helper.xbn",
        "pub func child() -> int\nreturn 3\nendfunc\n",
    );
    let reader = directory.write(
        "lib/reader.xbn",
        "import .helper\npub func value() -> int\nreturn helper.child()\nendfunc\n",
    );
    let main = directory.write(
        "app/main.xbn",
        "import .helper\nimport .reader\nfunc main()\nprint(helper.root(), reader.value())\nendfunc\n",
    );
    std::os::unix::fs::symlink(&reader, directory.0.join("app/reader.xbn")).unwrap();
    std::os::unix::fs::symlink(main, directory.0.join("start.xbn")).unwrap();

    let entry = Path::new("start.xbn");
    accepted(entry, &directory.0);
    let expected_missing = helper.canonicalize().unwrap();
    fs::remove_file(helper).unwrap();
    let output = check(entry, &directory.0);
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(error.contains("reader.xbn:1:9: エラー:"), "{error}");
    assert!(
        error.contains(&format!(
            "{}: 入力を読み込めません",
            expected_missing.display()
        )),
        "{error}"
    );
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
