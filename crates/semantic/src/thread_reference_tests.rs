//! Keep the separate compiler-lowered entry points visible in the user reference.
use super::*;
use std::collections::BTreeSet;

const REFERENCE: &str = include_str!("../../../docs/XBN-THREAD-SAFETY-REFERENCE.md");

fn reference_rows(section: &str) -> Vec<Vec<&'static str>> {
    let (_, body) = REFERENCE
        .split_once(&format!("<!-- {section}-begin -->"))
        .unwrap();
    let (body, _) = body.split_once(&format!("<!-- {section}-end -->")).unwrap();
    body.lines()
        .filter(|line| line.starts_with("| `"))
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().trim_matches('`'))
                .collect()
        })
        .collect()
}

// The unqualified calls have compiler lowering rather than an ABI function
// table. Enumerate their string-pattern arms as well as the argument-name
// registry. A new name at any of these dispatch points must be documented.
fn arm_names(source: &str, marker: &str, indentation: usize) -> BTreeSet<String> {
    let (_, body) = source.split_once(marker).expect("builtin dispatch marker");
    let indent = " ".repeat(indentation);
    let wildcard = format!("{indent}_ =>");
    let mut names = BTreeSet::new();
    let mut pattern = String::new();
    for line in body.lines() {
        if line.starts_with(&wildcard) {
            break;
        }
        if line.starts_with(&format!("{indent}\"")) || !pattern.is_empty() {
            pattern.push_str(line);
            if let Some((header, _)) = pattern.split_once("=>") {
                names.extend(header.split('"').skip(1).step_by(2).map(str::to_owned));
                pattern.clear();
            }
        }
    }
    assert!(pattern.is_empty());
    assert!(!names.is_empty(), "dispatch enumeration: {marker}");
    names
}

#[test]
fn all_unqualified_builtin_names_match_the_thread_reference() {
    let mut expected = arm_names(
        include_str!("argument_names.rs"),
        "let fixed: &'static [&'static str] = match name {",
        8,
    );
    expected.extend(arm_names(
        include_str!("standard.rs"),
        "let (op, ty) = match name.text.as_str() {",
        12,
    ));
    expected.extend(arm_names(
        include_str!("collections.rs"),
        "let result = match name.text.as_str() {",
        12,
    ));
    // print is a statement, not an ordinary function call.
    expected.insert("print".into());
    assert!(threads::worker_operation(Operation::Input));
    assert!(threads::worker_operation(Operation::ReadLine));
    assert!(!threads::worker_operation(Operation::SystemExit));
    assert!(!threads::worker_operation(Operation::ThreadSpawn));
    let rows = reference_rows("builtins");
    let actual: BTreeSet<_> = rows.iter().map(|row| row[0].to_owned()).collect();
    assert_eq!(expected, actual);
    for row in rows {
        assert_eq!(
            row[2],
            match row[0] {
                "input" | "read_line" | "is_closed" => "条件付き",
                _ => "利用可",
            },
            "{} {}",
            row[0],
            row[1]
        );
    }
}

#[test]
fn all_standard_contract_methods_match_the_thread_reference() {
    let close = closeable::SIGNATURES.iter().map(|f| f.name.text.as_str());
    let context = context_manager::SIGNATURES
        .iter()
        .map(|f| f.name.text.as_str());
    let mut expected: BTreeSet<_> = close
        .clone()
        .map(|name| format!("Closeable.{name}"))
        .collect();
    expected.extend(
        context
            .clone()
            .map(|name| format!("ContextManager[T].{name}")),
    );
    for public in xb_abi::standard::PublicType::ALL {
        let ty = Type::Standard(public);
        let nominal = format!("{}.{}", public.module().name(), public.name());
        if closeable::close_op(&ty).is_some() {
            expected.extend(close.clone().map(|name| format!("{nominal}.{name}")));
        }
        if context_manager::native(&ty).is_some() {
            expected.extend(context.clone().map(|name| format!("{nominal}.{name}")));
        }
    }
    let rows = reference_rows("methods");
    assert_eq!(
        expected,
        rows.iter()
            .map(|row| row[0].to_owned())
            .collect::<BTreeSet<_>>()
    );
    assert!(rows.iter().all(|row| row[2] == "条件付き"));
}

fn compact(source: &str) -> String {
    source.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn all_thread_type_and_method_names_match_the_thread_reference() {
    // ThreadType is a syntax enum, not a PublicType. Its type name and the
    // semantic receiver match are the independent declaration sources.
    let syntax = compact(include_str!("../../syntax/src/lib.rs"));
    let (_, kinds) = syntax.split_once("pubenumThreadType{").expect("ThreadType");
    let (kinds, _) = kinds.split_once('}').unwrap();
    let expected_types: BTreeSet<_> = kinds
        .trim_end_matches(',')
        .split(',')
        .map(|kind| format!("thread.{kind}[T]"))
        .collect();
    let types = reference_rows("types");
    let actual_types: BTreeSet<_> = types
        .iter()
        .map(|r| r[0].to_owned())
        .filter(|name| name.starts_with("thread.") && name.contains('['))
        .collect();
    assert_eq!(expected_types, actual_types);

    let source = compact(include_str!("threads.rs"));
    let (_, matcher) = source
        .split_once("match(kind,name.text.as_str()){")
        .expect("thread receiver dispatch");
    let (matcher, _) = matcher.split_once("};").unwrap();
    let mut expected = BTreeSet::new();
    for part in matcher.split("(K::").skip(1) {
        let Some((header, _)) = part.split_once(")=>") else {
            continue;
        };
        let Some((kinds, quoted)) = header.split_once(",\"") else {
            continue;
        };
        let Some(name) = quoted.strip_suffix('"') else {
            continue;
        };
        for kind in kinds.split("|K::") {
            assert!(xb_syntax::ThreadType::named(kind).is_some());
            expected.insert(format!("thread.{kind}[T].{name}"));
        }
    }
    assert!(!expected.is_empty());
    let rows = reference_rows("thread-methods");
    let actual: BTreeSet<_> = rows.iter().map(|r| r[0].replace("[void]", "[T]")).collect();
    assert_eq!(expected, actual);
    assert!(rows.iter().all(|r| r[2] == "条件付き"));
}
