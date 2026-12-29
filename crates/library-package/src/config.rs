use super::{read_bounded, regular_file, valid_module};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug, Default)]
pub struct ProjectConfig {
    pub path: Option<PathBuf>,
    pub dependencies: BTreeMap<String, PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

/// Start from the canonical entry source, not the working directory or an imported source.
pub fn discover(entry: &Path) -> Result<ProjectConfig, String> {
    let entry = entry
        .canonicalize()
        .map_err(|e| format!("{}: 入力を読み込めません: {e}", entry.display()))?;
    let start = if entry.is_dir() {
        entry.as_path()
    } else {
        entry.parent().ok_or("entry has no parent")?
    };
    for dir in start.ancestors() {
        let config = dir.join("xbn.toml");
        match config.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", config.display())),
            Ok(_) => {}
        }
        let bytes = read_bounded(regular_file(&config, 1 << 20)?, 1 << 20)?;
        let s = std::str::from_utf8(&bytes).map_err(|e| format!("{}: {e}", config.display()))?;
        let settings: Project =
            toml::from_str(s).map_err(|e| format!("{}: {e}", config.display()))?;
        let dependencies = settings
            .dependencies
            .into_iter()
            .map(|(name, path)| {
                if !valid_module(&name) || !path.ends_with(".xbn.lib") || path.contains('\0') {
                    Err(format!(
                        "{}: invalid dependency {name:?} ({path:?})",
                        config.display()
                    ))
                } else {
                    Ok((name, dir.join(path)))
                }
            })
            .collect::<Result<_, _>>()?;
        return Ok(ProjectConfig {
            path: Some(config),
            dependencies,
        });
    }
    Ok(ProjectConfig::default())
}
