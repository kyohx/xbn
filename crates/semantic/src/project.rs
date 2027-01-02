//! Shared project state and orchestration of module initialization and HIR generation.
mod declarations;
mod functions;
pub(super) mod imports;
mod interfaces;
pub(crate) mod library;
mod resolve;
mod specialization;
mod threads;
use library::LibraryPlan;

use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::HashSet,
};

use xb_syntax::{Function, Item, Nominal, Parameter};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleId(pub usize);

impl ModuleId {
    pub fn for_standard(module: xb_abi::standard::Module) -> Self {
        Self(usize::MAX - module as usize)
    }

    pub(super) fn standard(self) -> Option<xb_abi::standard::Module> {
        xb_abi::standard::Module::ALL
            .get(usize::MAX - self.0)
            .copied()
    }
}

pub struct Module<'a> {
    pub program: &'a Program,
    pub imports: HashMap<String, ModuleId>,
    pub selected_imports: Vec<(xb_syntax::Import, ModuleId)>,
}

#[derive(Debug)]
pub struct ProjectDiagnostic {
    pub module: ModuleId,
    pub diagnostic: Diagnostic,
}

pub fn analyze_project(
    modules: &[Module<'_>],
    initialization_order: &[ModuleId],
) -> Result<HirProgram, ProjectDiagnostic> {
    analyze_modules(modules, initialization_order, false).map(|(program, _)| program)
}

/// Validate all declarations and call sites without producing executable HIR.
pub fn check_project(modules: &[Module<'_>], order: &[ModuleId]) -> Result<(), ProjectDiagnostic> {
    analyze_modules(modules, order, false).map(|_| ())
}

pub const TEST_FUNCTION_ENV: &str = "XBN_TEST_FUNCTION";

pub fn analyze_test_project(
    modules: &[Module<'_>],
    initialization_order: &[ModuleId],
) -> Result<(HirProgram, Vec<String>), ProjectDiagnostic> {
    analyze_modules(modules, initialization_order, true)
}

enum EntryPoint {
    Library,
    Main(FunctionId),
    Tests(Vec<TestCase>),
}

struct TestCase {
    name: String,
    id: FunctionId,
    result: Type,
    span: Span,
}

fn analyze_modules(
    modules: &[Module<'_>],
    initialization_order: &[ModuleId],
    testing: bool,
) -> Result<(HirProgram, Vec<String>), ProjectDiagnostic> {
    library::analyze_linked_project(modules, initialization_order, testing, &LibraryPlan::default())
}

fn analyze_with_libraries(
    modules: &[Module<'_>],
    initialization_order: &[ModuleId],
    testing: bool,
    libraries: &LibraryPlan,
) -> Result<(HirProgram, Vec<String>), ProjectDiagnostic> {
    let selected = imports::resolve(modules)?;
    let (programs, contracts) = types::resolve(modules, &selected)?;
    let (world, entry) = World::new(
        modules,
        &programs,
        &selected,
        contracts,
        testing,
        libraries.export.is_some(),
    )?;
    let program = world.lower(initialization_order, &entry, libraries)?;
    let tests = match entry {
        EntryPoint::Main(_) | EntryPoint::Library => Vec::new(),
        EntryPoint::Tests(tests) => tests.into_iter().map(|test| test.name).collect(),
    };
    Ok((program, tests))
}

enum Symbol {
    Functions(Vec<usize>),
    Global(GlobalId),
    Constant(usize),
}

struct Namespace<'a> {
    imports: &'a HashMap<String, ModuleId>,
    selected: &'a imports::SelectedNames,
    contracts: HashMap<&'a str, bool>,
    symbols: HashMap<&'a str, Symbol>,
    types: HashMap<&'a str, Type>,
    public_types: HashSet<&'a str>,
    globals: Vec<GlobalId>,
    constants: Vec<usize>,
}

struct DeclaredGlobal<'a> {
    ast: &'a Declaration,
    ty: OnceCell<Type>,
    inferring: Cell<bool>,
}

struct Constant<'a> {
    ast: &'a Declaration,
    value: OnceCell<(Type, ConstantValue)>,
}

#[derive(Clone)]
pub(super) enum FunctionKind {
    Ordinary,
    Method(Type),
    ContractDefault(Type),
    DirectFields,
    ExplicitConstructor,
}

impl FunctionKind {
    fn specialize(&self, args: &[Type]) -> Self {
        match self {
            Self::Method(receiver) => Self::Method(generics::substitute(receiver, args)),
            other => other.clone(),
        }
    }
}

pub(super) struct DeclaredFunction<'a> {
    pub(super) ast: Cow<'a, Function>,
    pub(super) id: FunctionId,
    pub(super) required: usize,
    module: ModuleId,
    first_default: usize,
    applied: Vec<Type>,
    yields: bool,
    kind: FunctionKind,
}

impl DeclaredFunction<'_> {
    pub(super) fn valid_thread_entry(&self) -> bool {
        matches!(self.kind, FunctionKind::Ordinary) && self.ast.params.len() <= 1
    }


    // The raw constructor accepts every physical slot. Its wrappers accept only
    // public arguments; even the maximum public arity needs a wrapper if a
    // hidden default must be evaluated. A required hidden field makes the type
    // unconstructible; keep it as an internal input to type-check its defaults.
    fn wrapper_arities(&self) -> std::ops::Range<usize> {
        let hidden = self
            .ast
            .params
            .iter()
            .filter(|p| p.private && p.default.is_some())
            .count();
        self.required..self.ast.params.len() - hidden + usize::from(hidden != 0)
    }

    pub(super) fn ty(&self) -> Type {
        Type::Function(
            self.ast.params.iter().map(|p| p.ty.clone()).collect(),
            self.ast.result.clone().map(Box::new),
        )
    }

    pub(super) fn source_key(&self) -> (usize, usize) {
        (self.module.0, self.ast.name.span.start)
    }

    pub(super) fn result(&self) -> Type {
        self.ast.result.clone().unwrap_or(Type::Void)
    }

    pub(super) fn call_id(&self, arity: usize) -> FunctionId {
        if arity == self.ast.params.len() {
            self.id
        } else {
            FunctionId(self.first_default + arity - self.required)
        }
    }
}

struct DeclaredStruct<'a> {
    fields: &'a [Parameter],
    first_method: usize,
    explicit: Option<usize>,
    methods: HashMap<&'a str, Vec<usize>>,
    public: bool,
    type_arity: usize,
    constructor: Option<usize>,
}

pub(super) struct World<'a> {
    pub(super) exporting: bool,
    modules: Vec<Namespace<'a>>,
    pub(super) contracts: types::InterfaceContracts,
    contract_groups: HashMap<types::DeclId, HashMap<&'a str, Vec<usize>>>,
    signatures: Vec<DeclaredFunction<'a>>,
    // A signature index is internal to this table; no contract is a runtime function.
    signature_keys: Vec<(types::DeclId, usize)>,
    pub(super) template_owners: HashMap<(usize, usize), types::DeclId>,
    pub(super) checked_overloads: RefCell<HashMap<(usize, usize), (usize, usize)>>,
    pub(super) inferred_contract_sites: RefCell<HashMap<(usize, usize, (usize, usize)), Vec<Option<Type>>>>,
    pub(super) native_only_with: RefCell<HashSet<(usize, usize)>>,
    pub(super) forbidden_forwards: RefCell<HashSet<(usize, usize, usize)>>,
    pub(super) abstract_bounds: RefCell<Option<Vec<Option<types::Contract>>>>,
    pub(super) contract_sites: RefCell<HashMap<(usize, usize), (types::Contract, FunctionId)>>,
    functions: Vec<DeclaredFunction<'a>>,
    globals: Vec<DeclaredGlobal<'a>>,
    constants: Vec<Constant<'a>>,
    structs: HashMap<(usize, usize), DeclaredStruct<'a>>,
    pub(super) instances: RefCell<generics::Instances>,
    enums: HashMap<(usize, usize), HashMap<String, i64>>,
}

impl World<'_> {
    fn lower(
        &self,
        initialization_order: &[ModuleId],
        entry_point: &EntryPoint,
        plan: &LibraryPlan,
    ) -> Result<HirProgram, ProjectDiagnostic> {
        for (index, module) in self.modules.iter().enumerate() {
            let module_id = ModuleId(index);
            let analyzer = Analyzer::new(&self, module_id, Type::Void);
            for &id in &module.constants {
                let constant = &self.constants[id];
                let value = analyzer
                    .initializer(constant.ast)
                    .and_then(|value| Ok((value.ty.clone(), evaluate_constant(&value)?)))
                    .map_err(|diagnostic| ProjectDiagnostic {
                        module: module_id,
                        diagnostic,
                    })?;
                constant.value.set(value).unwrap();
            }
        }

        self.validate_contracts()?;

        let mut libraries = self.library_symbols(plan)?;
        let mut functions = Vec::new();
        for function in self
            .functions
            .iter()
            .filter(|f| f.ast.type_params.is_empty())
        {
            if plan.imports.contains_key(&function.module.0) {
                functions.push(library::stub(function, function.ast.params.len()));
                continue;
            }
            functions.push(
                self.function(function)
                    .map_err(|diagnostic| ProjectDiagnostic {
                        module: function.module,
                        diagnostic,
                    })?,
            );
        }
        for function in self
            .functions
            .iter()
            .filter(|f| f.ast.type_params.is_empty())
        {
            for arity in function.wrapper_arities() {
                if plan.imports.contains_key(&function.module.0) {
                    functions.push(library::stub(function, arity));
                    continue;
                }
                functions.push(self.with_defaults(function, arity).map_err(|diagnostic| {
                    ProjectDiagnostic {
                        module: function.module,
                        diagnostic,
                    }
                })?);
            }
        }

        let mut initializers = Vec::new();
        let mut managed_globals = Vec::new();
        for &module in initialization_order {
            let globals = &self.modules[module.0].globals;
            if globals.is_empty() {
                continue;
            }
            let analyzer = Analyzer::new(&self, module, Type::Void);
            let mut statements = Vec::new();
            for &id in globals {
                let declared = &self.globals[id.0];
                let value = analyzer
                    .initializer(declared.ast)
                    .map_err(|diagnostic| ProjectDiagnostic { module, diagnostic })?;
                if declared.ty.get().is_none() {
                    declared.ty.set(value.ty.clone()).unwrap();
                }
                if value.ty.is_managed() {
                    managed_globals.push(id);
                }
                statements.push(HirStmt::StoreGlobal {
                    global: id,
                    value,
                    initialize: true,
                });
            }
            initializers.push(analyzer.function(statements, 0));
        }

        self.lower_pending_instances(&mut functions)?;

        let mut startup = Vec::new();
        let mut initializers = initializers.into_iter().peekable();
        for &module in initialization_order {
            if let Some(name) = plan.imports.get(&module.0) {
                let init = FunctionId(functions.len());
                functions.push(library::empty(module, 0, false));
                libraries.imports.insert(init.0, library::hook(name, "i"));
                startup.push(call_statement(init, Type::Void, modules_span()));
                let drop = FunctionId(functions.len());
                functions.push(library::empty(module, 0, false));
                libraries.imports.insert(drop.0, library::hook(name, "d"));
                libraries.lifecycle.push((init, drop));
                continue;
            }
            if !initializers.peek().is_some_and(|f| f.module == module) { continue; }
            let initializer = initializers.next().unwrap();
            startup.push(HirStmt::Call(direct_call(
                FunctionId(functions.len()),
                Vec::new(),
                Type::Void,
                modules_span(),
            )));
            functions.push(initializer);
        }
        if let Some(name) = &plan.export {
            let cleanup = FunctionId(functions.len());
            functions.push(library::empty(ModuleId(0), 0, false));
            libraries.cleanup = Some(cleanup);
            libraries.exports.insert(cleanup.0, library::hook(name, "d"));
        }
        match entry_point {
            EntryPoint::Library => {}
            EntryPoint::Main(main) => {
                startup.push(call_statement(*main, Type::Void, modules_span()))
            }
            EntryPoint::Tests(tests) => {
                let initialize = FunctionId(functions.len());
                functions.push(Analyzer::new(&self, ModuleId(0), Type::Void).function(startup, 0));
                startup = vec![test_dispatch(tests, initialize)];
            }
        }
        let entry = FunctionId(functions.len());
        functions.push(Analyzer::new(&self, ModuleId(0), Type::Void).function(startup, 0));
        if let Some(name) = &plan.export {
            libraries.exports.insert(entry.0, library::hook(name, "i"));
        }
        super::nested_captures::finalize(&mut functions, &self.instances.borrow().nested_arities);
        let uses_threads = self.instances.borrow().uses_threads;
        if uses_threads {
            super::threads::validate_workers(&functions, &libraries, plan)?;
        }
        Ok(HirProgram {
            uses_threads,
            libraries,
            functions,
            entry,
            global_count: self.globals.len(),
            managed_globals,
        })
    }
}

pub(super) fn direct_call(id: FunctionId, args: Vec<HirExpr>, ty: Type, span: Span) -> HirExpr {
    HirExpr {
        span,
        ty,
        kind: HirExprKind::Call {
            callee: Callee::Direct(id),
            args,
        },
    }
}

fn call_statement(id: FunctionId, result: Type, span: Span) -> HirStmt {
    HirStmt::Call(direct_call(id, Vec::new(), result, span))
}

fn test_dispatch(tests: &[TestCase], initialize: FunctionId) -> HirStmt {
    use collections::{builtin, integer};

    let span = modules_span();
    let selector = || HirExpr {
        span,
        ty: Type::String,
        kind: HirExprKind::Data(TEST_FUNCTION_ENV.as_bytes().to_vec()),
    };
    let target = builtin(
        Operation::EnvGet,
        vec![selector()],
        Type::Optional(Box::new(Type::String)),
        span,
    );
    let empty = HirExpr {
        span,
        ty: Type::String,
        kind: HirExprKind::Data(Vec::new()),
    };
    let target = HirExpr {
        span,
        ty: Type::String,
        kind: HirExprKind::Binary(BinaryOp::Coalesce, Box::new(target), Box::new(empty)),
    };

    // Consume the runner's selector before any module initializer executes.
    HirStmt::Switch {
        target,
        cases: tests
            .iter()
            .map(|test| HirCase {
                candidates: vec![ConstantValue::Text(test.name.as_bytes().to_vec())],
                body: vec![
                    HirStmt::Call(builtin(
                        Operation::EnvUnset,
                        vec![selector()],
                        Type::Void,
                        span,
                    )),
                    call_statement(initialize, Type::Void, span),
                    call_statement(test.id, test.result.clone(), test.span),
                ],
            })
            .collect(),
        fallback: vec![HirStmt::Call(builtin(
            Operation::SystemExit,
            vec![integer(2, span)],
            Type::Void,
            span,
        ))],
    }
}

fn modules_span() -> Span {
    Span { start: 0, end: 0 }
}
