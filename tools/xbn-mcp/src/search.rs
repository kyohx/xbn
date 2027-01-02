use crate::{Result, files::Root};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

const REFERENCE: &[&str] = &[
    "docs/XBN-LANGUAGE-SPEC.md",
    "docs/XBN-STANDARD-LIBRARY.md",
    "docs/XBN-LIBRARY-REFERENCE.md",
    "docs/XBN-EXCEPTION-REFERENCE.md",
    "docs/XBN-PITFALLS.md",
    "docs/XBN-THREAD-SAFETY-REFERENCE.md",
];

#[derive(Serialize)]
struct Hit {
    path: String,
    heading: String,
    line: usize,
    excerpt: String,
    truncated: bool,
}

fn score(title: &str, body: &str, tokens: &[String]) -> usize {
    let title = title.to_lowercase();
    let body = body.to_lowercase();
    if !tokens
        .iter()
        .all(|word| title.contains(word) || body.contains(word))
    {
        return 0;
    }
    tokens
        .iter()
        .map(|word| if title.contains(word) { 10 } else { 1 })
        .sum()
}

fn add(
    hits: &mut Vec<(usize, Hit)>,
    path: &str,
    heading: &str,
    line: usize,
    body: &str,
    tokens: &[String],
) {
    let s = score(&format!("{path} {heading}"), body, tokens);
    if s == 0 {
        return;
    }
    // If the match is deep in a section, start close to the matching evidence.
    let offset = if score(&format!("{path} {heading}"), "", tokens) > 0 {
        0
    } else {
        body.lines()
            .position(|line| tokens.iter().any(|t| line.to_lowercase().contains(t)))
            .unwrap_or(0)
            .saturating_sub(2)
    };
    let remainder = body.lines().skip(offset).collect::<Vec<_>>().join("\n");
    let excerpt: String = remainder.chars().take(2400).collect();
    hits.push((
        s,
        Hit {
            path: path.into(),
            heading: heading.chars().take(200).collect(),
            line: line + offset,
            truncated: offset > 0 || excerpt.len() < remainder.len(),
            excerpt,
        },
    ));
}

pub fn search(
    root: &Root,
    version: &str,
    query: &str,
    limit: usize,
    examples: bool,
) -> Result<Value> {
    if query.len() > 512 || query.trim().is_empty() || !(1..=10).contains(&limit) {
        return Err("query: 1–512 bytes; limit: 1–10".into());
    }
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut hits = Vec::new();
    if examples {
        let dir = root.dir(Path::new("examples"))?;
        let mut count = 0;
        for entry in dir.entries().map_err(|e| e.to_string())? {
            count += 1;
            if count > 1024 {
                return Err("Too many example files".into());
            }
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.ends_with(".xbn") {
                continue;
            }
            let path = format!("examples/{name}");
            let body = root.text(Path::new(&path), 256 * 1024)?;
            add(&mut hits, &path, name, 1, &body, &tokens);
        }
    } else {
        for path in REFERENCE {
            let body = root.text(Path::new(path), 1024 * 1024)?;
            let mut heading = "";
            let mut start = 1;
            let mut section = String::new();
            let mut fenced = false;
            for (i, line) in body.lines().enumerate() {
                if line.trim_start().starts_with("```") {
                    fenced = !fenced;
                }
                if !fenced && line.starts_with('#') && line.trim_start_matches('#').starts_with(' ')
                {
                    add(&mut hits, path, heading, start, &section, &tokens);
                    heading = line.trim_start_matches('#').trim();
                    start = i + 1;
                    section.clear();
                }
                section.push_str(line);
                section.push('\n');
            }
            add(&mut hits, path, heading, start, &section, &tokens);
        }
    }
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.path.cmp(&b.1.path))
            .then(a.1.line.cmp(&b.1.line))
    });
    let count = hits.len();
    let results: Vec<Hit> = hits.into_iter().take(limit).map(|(_, hit)| hit).collect();
    Ok(json!({"reference_version":version,"results":results,"total_matches":count}))
}
