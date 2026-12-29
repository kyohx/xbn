use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};
use xb_library_package::{Manifest, write_package_checked};

fn read_bounded(path: &str, limit: u64) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{path}: expected a regular file"));
    }
    let mut buf = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{path}: {e}"))?;
    if buf.len() as u64 > limit {
        return Err(format!("{path}: exceeds {limit} bytes"));
    }
    Ok(buf)
}

fn pack(args: &[String]) -> Result<(), String> {
    let [module, version, api_path, out, targets @ ..] = args else {
        return Err(usage());
    };
    // Refuse to replace a publisher input, including another name for the same
    // file. An unrelated existing package remains a valid republish target.
    let exists = Path::new(out)
        .try_exists()
        .map_err(|e| format!("{out}: {e}"))?;
    let protect = |input: &str| -> Result<(), String> {
        if exists && same_file::is_same_file(input, out).map_err(|e| format!("{input}: {e}"))? {
            return Err(format!("{out}: output would replace input: {input}"));
        }
        Ok(())
    };
    protect(api_path)?;
    let (system_imports, targets) = match targets {
        [flag, file, rest @ ..] if flag == "--system-imports" => {
            protect(file)?;
            let bytes = read_bounded(file, 64 << 10)?;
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
    let api = read_bounded(api_path, xb_library_package::MAX_API_BYTES)?;
    let required: BTreeSet<_> = xb_library_api::symbols(module, &api)?.into_iter().collect();
    let mut archives = BTreeMap::new();
    let mut entries = BTreeMap::new();
    for target in targets {
        let (target, path) = target.split_once('=').ok_or_else(usage)?;
        protect(path)?;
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
            xb_library_api::verify_signature(module, &api, symbols)
                .map_err(|e| format!("{target}: {e}"))?;
            if let Some(extra) = symbols
                .iter()
                .find(|s| s.starts_with("xbn1_") && !required.contains(*s))
            {
                return Err(format!("{target}: undeclared native entry: {extra}"));
            }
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
