use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
};
use xb_library_package::{Manifest, write_package_checked};

fn pack(args: &[String]) -> Result<(), String> {
    let [module, version, api_path, out, targets @ ..] = args else {
        return Err(usage());
    };
    let (system_imports, targets) = match targets {
        [flag, file, rest @ ..] if flag == "--system-imports" => {
            let bytes = fs::read(file).map_err(|e| format!("{file}: {e}"))?;
            (
                serde_json::from_slice(&bytes).map_err(|e| format!("{file}: {e}"))?,
                rest,
            )
        }
        _ => (BTreeMap::new(), targets),
    };
    if targets.is_empty() {
        return Err(usage());
    }
    let api = fs::read(api_path).map_err(|e| format!("{api_path}: {e}"))?;
    let mut required: BTreeSet<_> = xb_library_api::symbols(module, &api)?.into_iter().collect();
    required.insert(xb_library_sdk::publisher::signature_marker(module, &api));
    let mut archives = BTreeMap::new();
    let mut entries = BTreeMap::new();
    for target in targets {
        let (target, path) = target.split_once('=').ok_or_else(usage)?;
        if archives
            .insert(target.to_string(), PathBuf::from(path))
            .is_some()
        {
            return Err(format!("duplicate target: {target}"));
        }
        entries.insert(target.to_string(), format!("{target}.a"));
    }
    let manifest = Manifest {
        format_version: 1,
        name: module.clone(),
        version: version.clone(),
        xbn_version: env!("CARGO_PKG_VERSION").into(),
        targets: entries,
        system_imports,
    };
    write_package_checked(
        Path::new(out),
        &manifest,
        &api,
        &archives,
        |target, symbols| {
            if let Some(missing) = required.difference(symbols).next() {
                Err(format!(
                    "{target}: archive does not implement this API (missing {missing})"
                ))
            } else {
                Ok(())
            }
        },
    )
}

fn usage() -> String {
    "usage: xbn-sdk-pack MODULE VERSION API_JSON OUTPUT [--system-imports JSON] TARGET=STATICLIB [TARGET=STATICLIB ...]"
        .into()
}
fn main() -> std::process::ExitCode {
    match pack(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
