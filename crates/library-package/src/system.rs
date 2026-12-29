use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Explicit macOS system imports; never forwarded as arbitrary linker arguments.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SystemImport {
    pub install_name: String,
    pub symbols: Vec<String>,
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
fn valid_install(name: &str) -> bool {
    if name.len() > 255 {
        return false;
    }
    if let Some(lib) = name
        .strip_prefix("/usr/lib/lib")
        .and_then(|s| s.strip_suffix(".dylib"))
    {
        return lib.split('.').all(token);
    }
    let Some(path) = name.strip_prefix("/System/Library/Frameworks/") else {
        return false;
    };
    let Some((stem, tail)) = path.split_once(".framework/Versions/") else {
        return false;
    };
    let Some((version, file)) = tail.split_once('/') else {
        return false;
    };
    token(stem) && stem == file && version.len() == 1 && version.as_bytes()[0].is_ascii_uppercase()
}
pub(crate) fn validate(
    imports: &BTreeMap<String, Vec<SystemImport>>,
    targets: &BTreeMap<String, String>,
) -> Result<(), String> {
    for (target, list) in imports {
        if target != "aarch64-apple-darwin" || !targets.contains_key(target) || list.len() > 64 {
            return Err(format!("invalid system_imports for {target}"));
        }
        let mut libraries = BTreeSet::new();
        let mut names = BTreeSet::new();
        for lib in list {
            if !valid_install(&lib.install_name)
                || !libraries.insert(&lib.install_name)
                || lib.symbols.is_empty()
            {
                return Err(format!(
                    "invalid system install name or symbol list: {:?}",
                    lib.install_name
                ));
            }
            for s in &lib.symbols {
                let Some(suffix) = s.strip_prefix('_') else {
                    return Err(format!("invalid native symbol {s:?}"));
                };
                if suffix.is_empty()
                    || ["xb_", "xbn1_", "xbn_sdk_"]
                        .iter()
                        .any(|prefix| suffix.starts_with(prefix))
                    || s.len() > 255
                    || suffix.starts_with('.')
                    || !suffix
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'$'))
                    || names.len() >= 8192
                    || !names.insert(s)
                {
                    return Err(format!("invalid or duplicated native symbol {s:?}"));
                }
            }
        }
    }
    Ok(())
}
