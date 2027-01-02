use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use xb_semantic::{HirProgram, LibraryPlan, Module, ModuleId};
use xb_syntax::{Diagnostic, ImportKind, ImportSelection, Item, Name, Program};

use crate::{SOURCE_EXTENSION, render};

pub struct LibraryInput {
    pub module: String,
    pub archive: Vec<u8>,
    pub strong_symbols: xb_library_package::StrongDefinitions,
    pub system_imports: Vec<xb_library_package::SystemImport>,
}

pub struct Project {
    config: Option<PathBuf>,
    dependencies: BTreeMap<String, PathBuf>,
    libraries: Vec<LibraryInput>,
    plan: LibraryPlan,
    symbols: BTreeMap<String, BTreeSet<String>>,
    external_runtime: bool,
    files: Vec<SourceFile>,
    by_path: HashMap<PathBuf, ModuleId>,
    initialization_order: Vec<ModuleId>,
}

struct SourceFile {
    path: PathBuf,
    source: String,
    external: bool,
    ast: Program,
    imports: HashMap<String, ModuleId>,
    selected_imports: Vec<(xb_syntax::Import, ModuleId)>,
    complete: bool,
}

impl Project {
    pub fn load(entry: &Path) -> Result<Self, String> {
        Self::load_mode(entry, false)
    }

    pub fn load_for_execution(entry: &Path) -> Result<Self, String> {
        Self::load_mode(entry, std::env::var_os("XBN_RUNTIME").is_some())
    }

    fn load_mode(entry: &Path, external_runtime: bool) -> Result<Self, String> {
        let config = xb_library_package::discover(entry)?;
        let dependencies = config.dependencies;
        for name in dependencies.keys() {
            if xb_abi::standard::Module::named(name).is_some() {
                return Err(format!(
                    "外部ライブラリ名 `{name}` は標準モジュール名と重複しています"
                ));
            }
        }
        let mut project = Self {
            config: config.path,
            dependencies,
            libraries: vec![],
            plan: LibraryPlan::default(),
            symbols: BTreeMap::new(),
            external_runtime,
            files: Vec::new(),
            by_path: HashMap::new(),
            initialization_order: Vec::new(),
        };
        project.visit(entry.to_owned(), None)?;
        Ok(project)
    }

    pub fn check(self) -> Result<(), String> {
        self.analyze().map(|_| ())
    }

    pub fn analyze(self) -> Result<CheckedProject, String> {
        self.analyze_mode(false).map(|v| v.0)
    }

    pub fn analyze_tests(self) -> Result<(CheckedProject, Vec<String>), String> {
        self.analyze_mode(true)
    }

    pub fn analyze_library(mut self, name: &str) -> Result<(CheckedProject, Vec<u8>), String> {
        if !self.libraries.is_empty() {
            return Err("外部ライブラリ同士の依存には対応していません".into());
        }
        let api = xb_library_api::encode(name, &self.files[0].ast)?;
        self.plan.export = Some(name.into());
        let mut project = self.analyze()?;
        project.hir.libraries.signature = Some(xb_library_api::signature_marker(name, &api));
        Ok((project, api))
    }

    fn analyze_mode(mut self, testing: bool) -> Result<(CheckedProject, Vec<String>), String> {
        crate::native::validate_library_inputs(&self.libraries)?;
        let modules = Self::modules(&mut self.files);
        let (hir, tests) = xb_semantic::analyze_linked_project(
            &modules,
            &self.initialization_order,
            testing,
            &self.plan,
        )
        .map_err(|e| self.files[e.module.0].render(&e.diagnostic))?;
        for (&id, name) in &hir.libraries.imports {
            let file = &self.files[hir.functions[id].module.0];
            let lib = &self.plan.imports[&hir.functions[id].module.0];
            if !self.symbols[lib].contains(name) {
                return Err(format!(
                    "{}: 公開シンボル `{name}` がありません",
                    file.path.display()
                ));
            }
        }
        Ok((
            CheckedProject {
                hir,
                files: self.files,
                libraries: self.libraries,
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
                selected_imports: std::mem::take(&mut file.selected_imports),
            })
            .collect()
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files
            .iter()
            .map(|file| file.path.as_path())
            .chain(self.config.as_deref())
    }

    fn visit_library(&mut self, name: &str) -> Result<ModuleId, String> {
        if let Some((&id, _)) = self.plan.imports.iter().find(|(_, n)| n.as_str() == name) {
            return Ok(ModuleId(id));
        }
        let path = self.dependencies[name].clone();
        let target = crate::native::library_target(self.external_runtime)?;
        let package = xb_library_package::load(&path, name, target)?;
        xb_library_api::verify_signature(name, &package.api, &package.symbols)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let (ast, api_symbols, thread_safe) = xb_library_api::decode_with_thread_safety(name, &package.api)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        self.plan.thread_safe_symbols.extend(thread_safe);
        let expected = api_symbols.into_iter().collect::<BTreeSet<_>>();
        let actual = package
            .symbols
            .iter()
            .filter(|s| s.starts_with("xbn1_"))
            .cloned()
            .collect::<BTreeSet<_>>();
        if let Some(missing) = expected.difference(&actual).next() {
            return Err(format!(
                "{}: 宣言したシンボル `{missing}` が見つかりません",
                path.display()
            ));
        }
        if let Some(extra) = actual.difference(&expected).next() {
            return Err(format!(
                "{}: 他のモジュールまたは未宣言のシンボル `{extra}` を公開しています",
                path.display()
            ));
        }
        let mut imports = HashMap::new();
        for item in &ast.items {
            if let Item::Import(import) = item {
                let module = xb_abi::standard::Module::named(&import.name.text)
                    .filter(|_| matches!(import.kind, ImportKind::Standard))
                    .ok_or_else(|| {
                        format!(
                            "{}: ライブラリから他の外部モジュールには依存できません",
                            path.display()
                        )
                    })?;
                imports.insert(import.name.text.clone(), ModuleId::for_standard(module));
            }
        }
        let id = ModuleId(self.files.len());
        self.files.push(SourceFile {
            path,
            source: String::new(),
            external: true,
            ast,
            imports,
            selected_imports: vec![],
            complete: true,
        });
        self.symbols.insert(name.into(), package.symbols);
        let mut imports = package.manifest.system_imports;
        self.libraries.push(LibraryInput {
            module: name.into(),
            archive: package.archive,
            strong_symbols: package.strong_symbols,
            system_imports: imports.remove(target).unwrap_or_default(),
        });
        self.plan.imports.insert(id.0, name.into());
        self.initialization_order.push(id);
        Ok(id)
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
            external: false,
            ast,
            imports: HashMap::new(),
            selected_imports: vec![],
            complete: false,
        });
        self.by_path.insert(canonical, id);
        let mut import_spans = HashMap::new();
        for import in imports {
            let name = &import.name;
            if matches!(import.selection, ImportSelection::Module)
                && let Some(span) = import_spans.insert(name.text.clone(), name.span) {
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
                ImportKind::Standard if self.dependencies.contains_key(&name.text) => {
                    self.visit_library(&name.text)?
                }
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
            if matches!(import.selection, ImportSelection::Module) {
                self.files[id.0].imports.insert(name.text.clone(), imported);
            } else {
                self.files[id.0].selected_imports.push((import, imported));
            }
        }
        self.files[id.0].complete = true;
        self.initialization_order.push(id);
        Ok(id)
    }
}

impl SourceFile {
    fn render(&self, diagnostic: &Diagnostic) -> String {
        if self.external {
            return format!("{}: {}", self.path.display(), diagnostic.message);
        }
        render(&self.path, &self.source, diagnostic)
    }
}

pub struct CheckedProject {
    libraries: Vec<LibraryInput>,
    hir: HirProgram,
    files: Vec<SourceFile>,
}

impl CheckedProject {
    pub fn take_library_inputs(&mut self) -> Vec<LibraryInput> {
        std::mem::take(&mut self.libraries)
    }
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
    let project = Project::load(&entry).unwrap();
    let library = &project.files[1];
    let buffer = library.source.as_ptr();
    let offset = library.source.find("FileError").unwrap();
    let location = format!("{}:3:11", library.path.display());
    let mir = project.analyze().unwrap().lower();
    assert_eq!(mir.sources[1].source.as_ptr(), buffer);
    assert_eq!(mir.sources[1].location(offset), location);
}
