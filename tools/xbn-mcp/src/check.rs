use crate::{Config, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const MAX_SOURCE: usize = 2 << 20;
const MAX_COPY: usize = 128 << 20;
const MAX_OUTPUT: usize = 64 << 10;
const MAX_CONFIG: usize = 1 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectSettings {
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

fn normalize(root: &crate::files::Root, base: &Path, path: &Path) -> Result<PathBuf> {
    let mut relative = base.to_path_buf();
    let mut components = path.components().peekable();
    while let Some(c) = components.next() {
        match c {
            Component::Normal(n) => {
                relative.push(n);
                // A nonfinal component must really be a directory, even when
                // the next component is `..`. Never erase a missing or linked path.
                if components.peek().is_some() {
                    root.dir(&relative)?;
                }
            }
            Component::CurDir => (),
            Component::ParentDir if relative.pop() => (),
            _ => return Err("Dependency path outside allowed project root".into()),
        }
    }
    Ok(relative)
}

fn write_copy(dir: &Path, rel: &Path, bytes: &[u8]) -> Result<()> {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().ok_or("Missing parent")?).map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

// Copy only the entry's sibling source files and nearest config/dependencies.
// XBN local imports resolve only beside the importing source; symlinks are rejected.
fn snapshot(cfg: &Config, relative: &Path) -> Result<tempfile::TempDir> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let root = tmp.path();
    let parent = relative.parent().ok_or("Missing entry parent")?;
    let dir = cfg.project.dir(parent)?;
    let mut total = 0usize;
    let mut found = false;
    let mut count = 0;
    for entry in dir.entries().map_err(|e| e.to_string())? {
        count += 1;
        if count > 4096 {
            return Err("Project directory entry limit exceeded".into());
        }
        let e = entry.map_err(|e| e.to_string())?;
        let name = e.file_name();
        let path = parent.join(&name);
        if path.extension().and_then(|x| x.to_str()) != Some("xbn") {
            continue;
        }
        let bytes = crate::files::read_regular(&dir, &name, MAX_SOURCE)?;
        total += bytes.len();
        if total > MAX_COPY {
            return Err("Project copy limit exceeded".into());
        }
        write_copy(root, &path, &bytes)?;
        if path == relative {
            found = true;
        }
    }
    if !found {
        return Err("Entry source not found in allowed project".into());
    }
    // Configuration discovery must not reach the ambient filesystem.
    write_copy(root, Path::new("xbn.toml"), b"")?;
    for ancestor in parent.ancestors() {
        let dir = cfg.project.dir(ancestor)?;
        match dir.symlink_metadata("xbn.toml") {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
            Ok(_) => (),
        }
        let config_path = ancestor.join("xbn.toml");
        let bytes = cfg.project.bytes(&config_path, MAX_CONFIG)?;
        let utf8 = std::str::from_utf8(&bytes);
        if let Ok(settings) = utf8
            .map_err(|_| ())
            .and_then(|s| toml::from_str::<ProjectSettings>(s).map_err(|_| ()))
        {
            if settings.dependencies.len() > 128 {
                return Err("Dependency count limit exceeded".into());
            }
            let mut deps = BTreeMap::new();
            for (name, value) in settings.dependencies {
                if value.len() > 4096 {
                    return Err("Dependency path size limit exceeded".into());
                }
                let p = Path::new(&value);
                let rel = if p.is_absolute() {
                    cfg.project.relative(p)?
                } else {
                    normalize(&cfg.project, ancestor, p)?
                };
                if !value.ends_with(".xbn.lib") || !rel.to_string_lossy().ends_with(".xbn.lib") {
                    return Err("Dependency must be an .xbn.lib file inside allowed project".into());
                }
                let bytes = cfg.project.bytes(&rel, MAX_COPY - total)?;
                total += bytes.len();
                write_copy(root, &rel, &bytes)?;
                deps.insert(name, root.join(rel).to_string_lossy().into_owned());
            }
            let rewritten = toml::to_string(&BTreeMap::from([("dependencies", deps)]))
                .map_err(|e| e.to_string())?;
            write_copy(root, &config_path, rewritten.as_bytes())?;
        } else {
            // Do not pass unverified configuration to a possibly different compiler version.
            return Err(format!(
                "{}: invalid or unsupported project configuration",
                config_path.display()
            ));
        }
        break;
    }
    Ok(tmp)
}

async fn read_bounded(mut pipe: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    (&mut pipe)
        .take(MAX_OUTPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_OUTPUT {
        return Err("Compiler output limit exceeded".into());
    }
    Ok(bytes)
}

async fn invoke(
    xbn: &Path,
    args: &[&std::ffi::OsStr],
    cwd: &Path,
    timeout: Duration,
) -> Result<(bool, String, String)> {
    let mut child = Command::new(xbn)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Cannot start compiler: {e}"))?;
    let out = child.stdout.take().ok_or("Missing stdout")?;
    let err = child.stderr.take().ok_or("Missing stderr")?;
    let result = tokio::time::timeout(timeout, async {
        tokio::try_join!(read_bounded(out), read_bounded(err), async {
            child.wait().await.map_err(|e| e.to_string())
        })
    })
    .await;
    match result {
        Ok(Ok((out, err, status))) => Ok((
            status.success(),
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )),
        failure => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(match failure {
                Err(_) => "Compiler timed out; child reaped".into(),
                Ok(Err(e)) => e,
                _ => unreachable!(),
            })
        }
    }
}

fn diagnostic(raw: &str) -> Value {
    let first = raw.lines().next().unwrap_or_default();
    if let Some((location, message)) = first.split_once(": エラー: ") {
        let mut parts = location.rsplitn(3, ':');
        if let (Some(col), Some(line), Some(file)) = (parts.next(), parts.next(), parts.next())
            && let (Ok(column), Ok(line)) = (col.parse::<usize>(), line.parse::<usize>())
        {
            let hint = raw
                .lines()
                .skip_while(|line| !line.starts_with("ヒント: "))
                .collect::<Vec<_>>()
                .join("\n");
            return json!({"file":file,"line":line,"column":column,"message":message,"hint":hint.strip_prefix("ヒント: "),"raw":raw});
        }
    }
    json!({"raw":raw})
}

pub async fn check(cfg: &Config, path: &str) -> Result<Value> {
    if path.len() > 4096 || path.chars().any(char::is_control) {
        return Err("Invalid entry path".into());
    }
    let relative = cfg.project.relative(Path::new(path))?;
    if relative.extension().and_then(|x| x.to_str()) != Some("xbn") {
        return Err("Entry must be an .xbn file".into());
    }
    let deadline = tokio::time::Instant::now() + cfg.timeout;
    let remaining = || {
        deadline
            .checked_duration_since(tokio::time::Instant::now())
            .ok_or_else(|| "Check timed out".to_owned())
    };
    let reference_version = cfg.version()?;
    let tmp = snapshot(cfg, &relative)?;
    let resolved = tmp.path().canonicalize().map_err(|e| e.to_string())?;
    let root = resolved.as_path();
    let (ok, version, err) = invoke(
        &cfg.xbn,
        &[std::ffi::OsStr::new("--version")],
        root,
        remaining()?,
    )
    .await?;
    if !ok {
        return Err(format!("Compiler version query failed: {err}"));
    }
    let compiler_version = version.trim();
    let version_match = compiler_version.strip_prefix("XBN v") == Some(reference_version.as_str());
    let entry = root.join(&relative);
    let (success, stdout, stderr) = invoke(
        &cfg.xbn,
        &[std::ffi::OsStr::new("check"), entry.as_os_str()],
        root,
        remaining()?,
    )
    .await?;
    let raw = stderr
        .replace(
            root.to_string_lossy().as_ref(),
            cfg.project.path.to_string_lossy().as_ref(),
        )
        .replace(
            tmp.path().to_string_lossy().as_ref(),
            cfg.project.path.to_string_lossy().as_ref(),
        );
    Ok(
        json!({"success":success,"reference_version":reference_version,"compiler_version":compiler_version,"version_match":version_match,"warning":if version_match {None} else {Some("Reference and compiler versions differ")}, "diagnostic":if raw.is_empty() {Value::Null} else {diagnostic(raw.trim_end())}, "stdout":stdout}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dependency_normalization_cannot_escape() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("src")).unwrap();
        std::fs::create_dir(tmp.path().join("lib")).unwrap();
        let root = crate::files::Root::new(tmp.path()).unwrap();
        assert_eq!(
            normalize(&root, Path::new("src"), Path::new("../lib/a.xbn.lib")).unwrap(),
            Path::new("lib/a.xbn.lib")
        );
        assert!(normalize(&root, Path::new("src"), Path::new("../../outside.xbn.lib")).is_err());
        assert!(normalize(&root, Path::new(""), Path::new("/outside.xbn.lib")).is_err());
    }
    #[test]
    fn diagnostic_handles_colons_and_raw_fallback() {
        let raw = "path:part.xbn:3:4: エラー: 説明\nヒント: 修正";
        let parsed = diagnostic(raw);
        assert_eq!(parsed["file"], "path:part.xbn");
        assert_eq!(parsed["line"], 3);
        assert_eq!(parsed["column"], 4);
        assert_eq!(parsed["hint"], "修正");
        assert_eq!(diagnostic("unstructured")["raw"], "unstructured");
    }
}
