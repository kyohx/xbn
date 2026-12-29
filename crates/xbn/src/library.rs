//! Compile an XBN module to an indexed native archive without an installed archiver.
use crate::{USAGE, check_source_extension, native, project::Project, same_file};
use ar_archive_writer::{
    ArchiveKind, DEFAULT_OBJECT_READER, NewArchiveMember, write_archive_to_stream,
};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    path::{Path, PathBuf},
};
use xb_library_package::Manifest;

pub(super) fn build(args: &[OsString]) -> Result<(), String> {
    let Some((input, mut options)) = args.split_first() else {
        return Err(USAGE.into());
    };
    let input = Path::new(input);
    check_source_extension(input)?;
    let mut output = None;
    let mut version = None;
    while let [flag, value, rest @ ..] = options {
        if flag == "-o" && output.is_none() {
            output = Some(PathBuf::from(value));
        } else if flag == "--lib-version" && version.is_none() {
            version = Some(value.to_str().ok_or("ライブラリの版が不正です")?.to_owned());
        } else {
            return Err(USAGE.into());
        }
        options = rest;
    }
    if !options.is_empty() {
        return Err(USAGE.into());
    }
    let output = output.unwrap_or_else(|| input.with_extension("xbn.lib"));
    let name = input
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("ライブラリの名前が不正です")?;
    let project = Project::load(input)?;
    if project
        .paths()
        .any(|p| p == output || same_file(p, &output))
    {
        return Err("入力と出力には異なるファイルを指定してください".into());
    }
    let (checked, api) = project.analyze_library(name)?;
    let object = crate::compile(checked)?;
    let target = native::library_target(false)?;
    let archive_name = match target {
        "aarch64-apple-darwin" => "macos-arm64.a",
        "aarch64-unknown-linux-musl" | "aarch64-unknown-linux-gnu" => "linux-arm64.a",
        "x86_64-unknown-linux-musl" | "x86_64-unknown-linux-gnu" => "linux-x86_64.a",
        "x86_64-pc-windows-gnu" | "x86_64-pc-windows-msvc" => "windows-x86_64.a",
        _ => return Err(format!("外部ライブラリ未対応のターゲットです: {target}")),
    };
    let kind = if target.ends_with("-darwin") {
        ArchiveKind::Darwin
    } else if target.ends_with("-msvc") {
        ArchiveKind::Coff
    } else {
        ArchiveKind::Gnu
    };
    // The OS-selected temp directory never inherits an archive member's path.
    let scratch = native::TemporaryDirectory::new(&std::env::temp_dir())?;
    let path = scratch.path().join("module.a");
    let member = NewArchiveMember::new(object, &DEFAULT_OBJECT_READER, "module.o".into());
    let mut file = File::create(&path).map_err(|e| e.to_string())?;
    write_archive_to_stream(&mut file, &[member], kind, false, None)
        .map_err(|e| format!("静的ライブラリを生成できません: {e}"))?;
    drop(file);
    let manifest = Manifest {
        format_version: 1,
        name: name.into(),
        version: version.unwrap_or_else(|| "0.1.0".into()),
        xbn_version: env!("CARGO_PKG_VERSION").into(),
        targets: BTreeMap::from([(target.to_owned(), archive_name.to_owned())]),
        system_imports: Default::default(),
    };
    let expected = xb_library_api::symbols(name, &api)?
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    xb_library_package::write_package_checked(
        &output,
        &manifest,
        &api,
        &BTreeMap::from([(target.to_owned(), path)]),
        |_, symbols| {
            xb_library_api::verify_signature(name, &api, symbols)?;
            let actual = symbols
                .iter()
                .filter(|s| s.starts_with("xbn1_"))
                .cloned()
                .collect();
            if expected == actual {
                Ok(())
            } else {
                Err("生成したオブジェクトの公開シンボルが API と一致しません".into())
            }
        },
    )
}
