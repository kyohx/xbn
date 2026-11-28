use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use xb_semantic::{HirProgram, Module, ModuleId};
use xb_syntax::{Diagnostic, Item, Name, Program};

use crate::{SOURCE_EXTENSION, render};

pub struct Project {
    directory: PathBuf,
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
    pub fn load(entry: &Path) -> Result<Self, String> {
        let mut project = Self {
            directory: entry.parent().unwrap_or_else(|| Path::new(".")).to_owned(),
            files: Vec::new(),
            by_path: HashMap::new(),
            initialization_order: Vec::new(),
        };
        project.visit(entry.to_owned(), None)?;
        Ok(project)
    }

    pub fn analyze(&self) -> Result<HirProgram, String> {
        xb_semantic::analyze_project(&self.modules(), &self.initialization_order)
            .map_err(|error| self.files[error.module.0].render(&error.diagnostic))
    }

    pub fn analyze_tests(&self) -> Result<(HirProgram, Vec<String>), String> {
        xb_semantic::analyze_test_project(&self.modules(), &self.initialization_order)
            .map_err(|error| self.files[error.module.0].render(&error.diagnostic))
    }

    fn modules(&self) -> Vec<Module<'_>> {
        self.files
            .iter()
            .map(|file| Module {
                program: &file.ast,
                imports: file.imports.clone(),
            })
            .collect()
    }

    pub fn source_files(&self) -> Vec<xb_middle::SourceFile> {
        self.files
            .iter()
            .map(|file| xb_middle::SourceFile {
                path: file.path.display().to_string(),
                source: file.source.clone(),
                line_starts: std::iter::once(0)
                    .chain(
                        file.source
                            .bytes()
                            .enumerate()
                            .filter_map(|(index, ch)| (ch == b'\n').then_some(index + 1)),
                    )
                    .collect(),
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

        let source = fs::read_to_string(&canonical).map_err(io_error)?;
        let ast = xb_syntax::parse(&source).map_err(|error| render(&path, &source, &error))?;
        let names: Vec<_> = ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Import(name) => Some(name.clone()),
                _ => None,
            })
            .collect();

        let id = ModuleId(self.files.len());
        self.files.push(SourceFile {
            path,
            source,
            ast,
            imports: HashMap::new(),
            complete: false,
        });
        self.by_path.insert(canonical, id);
        for name in names {
            let import_path = self
                .directory
                .join(format!("{}.{SOURCE_EXTENSION}", name.text));
            let imported = if let Some(standard) = xb_abi::standard::Module::named(&name.text)
                && matches!(fs::symlink_metadata(&import_path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
            {
                ModuleId::for_standard(standard)
            } else {
                self.visit(import_path, Some((id, &name)))?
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
