use std::collections::HashMap;
use std::path::{Path, PathBuf};

use xb_semantic::{HirProgram, Module, ModuleId, OverflowChecks};
use xb_syntax::{Diagnostic, ImportKind, Item, Name, Program};

use crate::{SOURCE_EXTENSION, render};

pub struct Project {
    checks: OverflowChecks,
    files: Vec<SourceFile>,
    by_path: HashMap<PathBuf, ModuleId>,
    initialization_order: Vec<ModuleId>,
}

struct SourceFile {
    path: PathBuf,
    source: String,
    ast: Program,
    imports: HashMap<String, ModuleId>,
    complete: bool,
}

impl Project {
    pub fn load(entry: &Path, checks: OverflowChecks) -> Result<Self, String> {
        let mut project = Self {
            checks,
            files: Vec::new(),
            by_path: HashMap::new(),
            initialization_order: Vec::new(),
        };
        project.visit(entry.to_owned(), None)?;
        Ok(project)
    }

    pub fn check(mut self) -> Result<(), String> {
        let modules = Self::modules(&mut self.files);
        xb_semantic::analyze_project_with_checks(&modules, &self.initialization_order, self.checks)
            .map(|_| ())
            .map_err(|error| self.files[error.module.0].render(&error.diagnostic))
    }

    pub fn analyze(mut self) -> Result<CheckedProject, String> {
        let modules = Self::modules(&mut self.files);
        let hir = xb_semantic::analyze_project_with_checks(
            &modules,
            &self.initialization_order,
            self.checks,
        )
        .map_err(|error| self.files[error.module.0].render(&error.diagnostic))?;
        Ok(CheckedProject {
            hir,
            files: self.files,
        })
    }

    pub fn analyze_tests(mut self) -> Result<(CheckedProject, Vec<String>), String> {
        let modules = Self::modules(&mut self.files);
        let (hir, tests) = xb_semantic::analyze_test_project_with_checks(
            &modules,
            &self.initialization_order,
            self.checks,
        )
        .map_err(|error| self.files[error.module.0].render(&error.diagnostic))?;
        Ok((
            CheckedProject {
                hir,
                files: self.files,
            },
            tests,
        ))
    }

    fn modules(files: &mut [SourceFile]) -> Vec<Module<'_>> {
        files
            .iter_mut()
            .map(|file| Module {
                program: &file.ast,
                imports: std::mem::take(&mut file.imports),
            })
            .collect()
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|file| file.path.as_path())
    }

    fn visit(
        &mut self,
        path: PathBuf,
        origin: Option<(ModuleId, &Name)>,
    ) -> Result<ModuleId, String> {
        let io_error = |error| {
            let message = format!("{}: 入力を読み込めません: {error}", path.display());
            match origin {
                Some((module, name)) => {
                    self.files[module.0].render(&Diagnostic::new(name.span, message))
                }
                None => message,
            }
        };
        let canonical = path.canonicalize().map_err(io_error)?;
        if let Some(&id) = self.by_path.get(&canonical) {
            if self.files[id.0].complete {
                return Ok(id);
            }
            let (module, name) = origin.expect("only an import can form a cycle");
            return Err(self.files[module.0].render(&Diagnostic::new(
                name.span,
                format!("循環する import です: {}", name.text),
            )));
        }

        let source = crate::source::read(&canonical)?;
        let ast = xb_syntax::parse(&source).map_err(|error| render(&path, &source, &error))?;
        let imports: Vec<_> = ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Import(import) => Some(import.clone()),
                _ => None,
            })
            .collect();

        // Resolve siblings of a linked source next to its target. For ordinary files,
        // keep the caller's path spelling in diagnostics and runtime stack traces.
        let symlink_target = path.is_symlink().then(|| canonical.clone());
        let id = ModuleId(self.files.len());
        self.files.push(SourceFile {
            path,
            source,
            ast,
            imports: HashMap::new(),
            complete: false,
        });
        self.by_path.insert(canonical, id);
        let mut import_spans = HashMap::new();
        for import in imports {
            let name = import.name;
            if let Some(span) = import_spans.insert(name.text.clone(), name.span) {
                return Err(self.files[id.0].render(
                    &Diagnostic::new(
                        name.span,
                        format!("import する名前が重複しています: {}", name.text),
                    )
                    .with_related(Some(span))
                    .with_hint("同じ名前の import はファイル内で1回だけにしてください"),
                ));
            }
            let imported = match import.kind {
                ImportKind::Standard => {
                    let standard = xb_abi::standard::Module::named(&name.text).ok_or_else(|| {
                        self.files[id.0].render(&Diagnostic::new(
                            name.span,
                            format!("未定義の標準モジュールです: {}", name.text),
                        ).with_hint(format!("ローカルモジュールを読み込む場合は `import .{}` と書いてください", name.text)))
                    })?;
                    ModuleId::for_standard(standard)
                }
                ImportKind::Local => {
                    let importer = symlink_target.as_ref().unwrap_or(&self.files[id.0].path);
                    let import_path =
                        importer.with_file_name(format!("{}.{SOURCE_EXTENSION}", name.text));
                    self.visit(import_path, Some((id, &name)))?
                }
            };
            self.files[id.0].imports.insert(name.text, imported);
        }
        self.files[id.0].complete = true;
        self.initialization_order.push(id);
        Ok(id)
    }
}

impl SourceFile {
    fn render(&self, diagnostic: &Diagnostic) -> String {
        render(&self.path, &self.source, diagnostic)
    }
}

pub struct CheckedProject {
    hir: HirProgram,
    files: Vec<SourceFile>,
}

impl CheckedProject {
    pub fn lower(self) -> xb_middle::MirProgram {
        let mut mir = xb_middle::lower(&self.hir);
        mir.sources = self
            .files
            .into_iter()
            .map(|file| xb_middle::SourceFile {
                path: file.path.display().to_string(),
                line_starts: std::iter::once(0)
                    .chain(
                        file.source
                            .bytes()
                            .enumerate()
                            .filter_map(|(index, ch)| (ch == b'\n').then_some(index + 1)),
                    )
                    .collect(),
                source: file.source,
            })
            .collect();
        mir
    }
}

#[test]
fn lowering_keeps_the_imported_source_buffer_and_location() {
    let entry =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke/m8/trace/main.xbn");
    let project = Project::load(&entry, OverflowChecks::On).unwrap();
    let library = &project.files[1];
    let buffer = library.source.as_ptr();
    let offset = library.source.find("FileError").unwrap();
    let location = format!("{}:3:11", library.path.display());
    let mir = project.analyze().unwrap().lower();
    assert_eq!(mir.sources[1].source.as_ptr(), buffer);
    assert_eq!(mir.sources[1].location(offset), location);
}
