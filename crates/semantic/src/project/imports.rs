//! Resolve the file's explicitly selected names before resolving declaration types.
//! Only declarations in the source module are eligible, never its own imports.
use super::*;
use xb_syntax::{ImportSelection, is_identifier};

pub(crate) type SelectedNames = HashMap<String, ModuleId>;

fn declaration(item: &Item) -> Option<(&Name, bool)> {
    match item {
        Item::Function(f) => Some((&f.name, f.public)),
        Item::Declaration(d) => Some((&d.name, false)),
        Item::Alias { name, public, .. }
        | Item::Struct { name, public, .. }
        | Item::Enum { name, public, .. }
        | Item::Interface { name, public, .. } => Some((name, *public)),
        Item::NativeReference { name, .. } => Some((name, true)),
        Item::Import(_) => None,
    }
}

fn reserved(name: &str) -> bool {
    !is_identifier(name)
        || ExceptionKind::named(name).is_some()
        || matches!(
            name,
            closeable::NAME | context_manager::NAME | "self" | "read_line" | "contains"
        )
        || argument_names::builtin(name).is_some()
}

/// Resolve once per importing module, not once per use site.
pub(crate) fn resolve(modules: &[Module<'_>]) -> Result<Vec<SelectedNames>, ProjectDiagnostic> {
    let mut exports: HashMap<usize, std::collections::BTreeMap<&str, bool>> = HashMap::new();
    let mut result = Vec::with_capacity(modules.len());
    for (caller, module) in modules.iter().enumerate() {
        let mut names = SelectedNames::new();
        if module.selected_imports.is_empty() {
            result.push(names);
            continue;
        }
        let local: HashMap<_, _> = module
            .program
            .items
            .iter()
            .filter_map(declaration)
            .map(|(n, _)| (n.text.as_str(), n.span))
            .collect();
        let qualifiers: HashMap<_, _> = module
            .program
            .items
            .iter()
            .filter_map(|item| {
                let Item::Import(i) = item else { return None };
                matches!(i.selection, ImportSelection::Module)
                    .then_some((i.name.text.as_str(), i.name.span))
            })
            .collect();
        let mut origins = HashMap::<String, (String, Span)>::new();
        let diagnostic = |span, message| ProjectDiagnostic {
            module: ModuleId(caller),
            diagnostic: Diagnostic::new(span, message),
        };
        for (import, target) in &module.selected_imports {
            let origin = import.name.text.as_str();
            let origin_display = || {
                if import.kind == xb_syntax::ImportKind::Local {
                    format!(".{origin}")
                } else {
                    origin.to_owned()
                }
            };
            let public = exports.entry(target.0).or_insert_with(|| {
                if let Some(standard) = target.standard() {
                    standard
                        .function_names()
                        .chain(standard.constant_names().iter().copied())
                        .chain(
                            xb_abi::standard::PublicType::ALL
                                .iter()
                                .filter(|ty| ty.module() == standard)
                                .map(|ty| ty.name()),
                        )
                        .chain(xb_syntax::ThreadType::ALL.into_iter()
                            .filter(|_| standard == xb_abi::standard::Module::Thread)
                            .map(xb_syntax::ThreadType::name))
                        .map(|name| (name, true))
                        .collect()
                } else {
                    let mut exports = std::collections::BTreeMap::new();
                    for (name, public) in modules[target.0]
                        .program
                        .items
                        .iter()
                        .filter_map(declaration)
                    {
                        exports
                            .entry(name.text.as_str())
                            .and_modify(|p| *p |= public)
                            .or_insert(public);
                    }
                    exports
                }
            });
            let mut add = |name: &str, span: Span| -> Result<(), ProjectDiagnostic> {
                if reserved(name) {
                    return Err(diagnostic(
                        span,
                        format!(
                            "`{name}` は予約名または組み込み名のため `{}` から取り込めません。修飾名で利用してください",
                            origin_display()
                        ),
                    ));
                }
                if let Some(&related) = local.get(name).or_else(|| qualifiers.get(name)) {
                    let mut e = diagnostic(
                        span,
                        format!(
                            "取り込む名前 `{name}` が `{}` とこのモジュールの宣言または import で衝突しています",
                            origin_display()
                        ),
                    );
                    e.diagnostic = e.diagnostic.with_related(Some(related));
                    return Err(e);
                }
                if let Some(previous) = names.get(name) {
                    if previous == target {
                        return Ok(());
                    }
                    let (other, related) = &origins[name];
                    let mut e = diagnostic(
                        span,
                        format!(
                            "取り込む名前 `{name}` が `{other}` と `{}` で衝突しています",
                            origin_display()
                        ),
                    );
                    e.diagnostic = e.diagnostic.with_related(Some(*related));
                    return Err(e);
                }
                names.insert(name.into(), *target);
                origins.insert(name.into(), (origin_display(), span));
                Ok(())
            };
            match &import.selection {
                ImportSelection::Module => unreachable!("qualified imports are separate"),
                ImportSelection::All(span) => {
                    for (&name, &public) in public.iter() {
                        if public {
                            add(name, *span)?;
                        }
                    }
                }
                ImportSelection::Names(selected) => {
                    for name in selected {
                        match public.get(name.text.as_str()) {
                            Some(true) => add(&name.text, name.span)?,
                            Some(false) => {
                                return Err(diagnostic(
                                    name.span,
                                    format!(
                                        "公開されていない名前です: {}.{}",
                                        origin_display(),
                                        name.text
                                    ),
                                ));
                            }
                            None => {
                                return Err(diagnostic(
                                    name.span,
                                    format!(
                                        "公開名が見つかりません: {}.{}",
                                        origin_display(),
                                        name.text
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
        }
        result.push(names);
    }
    Ok(result)
}
