mod interfaces;
pub(crate) mod library;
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
    modules: &[Module<'_>], initialization_order: &[ModuleId], testing: bool, libraries: &LibraryPlan,
) -> Result<(HirProgram, Vec<String>), ProjectDiagnostic> {
    let (programs, contracts) = types::resolve(modules)?;
    let (world, entry) = World::new(modules, &programs, contracts, testing, libraries.export.is_some())?;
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

fn next_id(type_params: &[Name], count: &mut usize) -> FunctionId {
    if type_params.is_empty() {
        let id = FunctionId(*count);
        *count += 1;
        id
    } else {
        FunctionId(usize::MAX) // assigned when this template is instantiated
    }
}

impl<'a> World<'a> {
    fn register_contract_methods(
        &mut self,
        owner: types::DeclId,
        module: ModuleId,
        methods: &'a [Function],
    ) -> Result<(), ProjectDiagnostic> {
        for (ordinal, method) in methods.iter().enumerate() {
            let group = self
                .contract_groups
                .entry(owner)
                .or_default()
                .entry(&method.name.text)
                .or_default();
            let i = self.signatures.len();
            let required = register_overload(&self.signatures, group, method, module)?;
            self.signature_keys.push((owner, ordinal));
            self.signatures.push(DeclaredFunction {
                ast: Cow::Borrowed(method),
                id: FunctionId(i),
                module,
                required,
                first_default: 0,
                applied: Vec::new(),
                yields: false,
                kind: FunctionKind::Ordinary,
            });
        }
        Ok(())
    }

    fn new(
        modules: &'a [Module<'_>],
        programs: &'a [Program],
        contracts: types::InterfaceContracts,
        testing: bool,
        exporting: bool,
    ) -> Result<(Self, EntryPoint), ProjectDiagnostic> {
        let mut world = Self {
            modules: Vec::new(),
            contracts,
            contract_groups: HashMap::new(),
            signatures: Vec::new(),
            signature_keys: Vec::new(),
            template_owners: HashMap::new(),
            checked_overloads: RefCell::default(),
            inferred_contract_sites: RefCell::default(),
            native_only_with: RefCell::default(),
            forbidden_forwards: RefCell::default(),
            abstract_bounds: RefCell::default(),
            contract_sites: RefCell::default(),
            functions: Vec::new(),
            globals: Vec::new(),
            constants: Vec::new(),
            structs: HashMap::new(),
            instances: RefCell::default(),
            enums: HashMap::new(),
        };
        if world.contracts.uses_builtin(context_manager::ID) {
            world.register_contract_methods(
                context_manager::ID,
                ModuleId(0),
                &*context_manager::SIGNATURES,
            )?;
        }
        if world.contracts.uses_builtin(closeable::ID) {
            world.register_contract_methods(closeable::ID, ModuleId(0), &*closeable::SIGNATURES)?;
        }
        let mut main = None;
        let mut tests = Vec::new();
        let mut concrete_count = 0;
        for (index, (input, program)) in modules.iter().zip(programs).enumerate() {
            let module = ModuleId(index);
            let mut namespace = Namespace {
                imports: &input.imports,
                contracts: HashMap::new(),
                symbols: HashMap::new(),
                types: HashMap::new(),
                public_types: HashSet::new(),
                globals: Vec::new(),
                constants: Vec::new(),
            };
            for (item_index, item) in program.items.iter().enumerate() {
                let owner = (index, item_index);
                let first_decl = world.functions.len();
                match item {
                    Item::Interface {
                        name,
                        public,
                        methods,
                        ..
                    } => {
                        namespace.contracts.insert(&name.text, *public);
                        world.register_contract_methods(owner, module, methods)?;
                    }
                    Item::Alias { name, ty, public } => {
                        if *public {
                            namespace.public_types.insert(&name.text);
                        }
                        namespace.types.insert(&name.text, ty.clone());
                    }
                    Item::Struct {
                        name,
                        fields,
                        methods,
                        constructor: explicit,
                        type_params,
                        constraints,
                        public,
                        ..
                    } => {
                        if *public {
                            namespace.public_types.insert(&name.text);
                        }
                        let id = Nominal {
                            module: index,
                            item: item_index,
                            arguments: Vec::new(),
                            name: name.text.clone(),
                        };
                        namespace.types.insert(&name.text, Type::Struct(id.clone()));
                        let mut owner = id.clone();
                        owner.arguments = (0..type_params.len()).map(Type::Param).collect();
                        let required = fields.iter().take_while(|f| f.default.is_none()).count();
                        let constructor = if explicit.is_none() && required < fields.len() {
                            let constructor = world.functions.len();
                            let function_id = next_id(type_params, &mut concrete_count);
                            // Keep constructors out of the function namespace, but reuse
                            // default-argument wrappers and generic specialization.
                            world.functions.push(DeclaredFunction {
                                ast: Cow::Owned(Function {
                                    private: false,
                                    property: false,
                                    name: name.clone(),
                                    type_params: type_params.clone(),
                                    constraints: constraints.clone(),
                                    public: *public,
                                    params: fields.clone(),
                                    result: Some(Type::Struct(owner.clone())),
                                    statements: Vec::new(),
                                }),
                                id: function_id,
                                required,
                                module,
                                first_default: 0,
                                applied: Vec::new(),
                                yields: false,
                                kind: FunctionKind::DirectFields,
                            });
                            Some(constructor)
                        } else {
                            None
                        };
                        let first_method = world.functions.len();
                        let mut member_functions = HashMap::new();
                        for method in methods {
                            if let Some(span) = flow::first_yield(&method.statements) {
                                return Err(ProjectDiagnostic { module, diagnostic: Diagnostic::new(span,
                                    "メソッドは受け手の借用を stream に持ち出せないため、`yield` は使えません".into()) });
                            }
                            let group = member_functions
                                .entry(method.name.text.as_str())
                                .or_default();
                            let required =
                                register_overload(&world.functions, group, method, module)?;
                            world.functions.push(DeclaredFunction {
                                ast: Cow::Borrowed(method),
                                id: next_id(type_params, &mut concrete_count),
                                module,
                                required,
                                first_default: 0,
                                applied: Vec::new(),
                                yields: false,
                                kind: FunctionKind::Method(Type::Struct(owner.clone())),
                            });
                        }
                        let explicit = explicit.as_ref().map(|ctor| {
                            let index = world.functions.len();
                            let mut ast = ctor.body.clone();
                            ast.result = Some(Type::Struct(owner.clone()));
                            let required = ast
                                .params
                                .iter()
                                .take_while(|p| p.default.is_none())
                                .count();
                            world.functions.push(DeclaredFunction {
                                id: next_id(type_params, &mut concrete_count),
                                ast: Cow::Owned(ast),
                                module,
                                required,
                                first_default: 0,
                                applied: vec![],
                                yields: false,
                                kind: FunctionKind::ExplicitConstructor,
                            });
                            index
                        });
                        world.structs.insert(
                            (index, item_index),
                            DeclaredStruct {
                                fields,
                                first_method,
                                explicit,
                                methods: member_functions,
                                public: *public,
                                type_arity: type_params.len(),
                                constructor,
                            },
                        );
                    }
                    Item::Enum {
                        name,
                        public,
                        members,
                    } => {
                        if *public {
                            namespace.public_types.insert(&name.text);
                        }
                        let id = Nominal {
                            module: index,
                            item: item_index,
                            arguments: Vec::new(),
                            name: name.text.clone(),
                        };
                        namespace.types.insert(&name.text, Type::Enum(id));
                        let values = types::enum_members(members)
                            .map_err(|diagnostic| ProjectDiagnostic { module, diagnostic })?;
                        world.enums.insert((index, item_index), values);
                    }
                    Item::Import(_) => {}
                    Item::Declaration(ast) => {
                        if namespace.symbols.contains_key(ast.name.text.as_str()) {
                            return Err(duplicate(module, &ast.name));
                        }
                        let symbol = if ast.constant {
                            let id = world.constants.len();
                            world.constants.push(Constant {
                                ast,
                                value: OnceCell::new(),
                            });
                            namespace.constants.push(id);
                            Symbol::Constant(id)
                        } else {
                            let id = GlobalId(world.globals.len());
                            world.globals.push(DeclaredGlobal {
                                ast,
                                ty: ast
                                    .annotation
                                    .clone()
                                    .map(OnceCell::from)
                                    .unwrap_or_default(),
                                inferring: Cell::new(false),
                            });
                            namespace.globals.push(id);
                            Symbol::Global(id)
                        };
                        namespace.symbols.insert(&ast.name.text, symbol);
                    }
                    Item::Function(ast) => {
                        let report = |diagnostic| ProjectDiagnostic { module, diagnostic };
                        let yields = flow::first_yield(&ast.statements);
                        if let Some(span) = yields
                            && !matches!(ast.result, Some(Type::Stream(_)))
                        {
                            return Err(report(Diagnostic::new(
                                span,
                                "`yield` を含む関数には `-> stream[T]` が必要です".into(),
                            )));
                        }
                        let id = next_id(&ast.type_params, &mut concrete_count);
                        if index == 0 && !testing && !exporting && ast.name.text == "main" {
                            if main.is_some()
                                || !ast.params.is_empty()
                                || ast.result.is_some()
                                || !ast.type_params.is_empty()
                            {
                                return Err(report(Diagnostic::new(ast.name.span, "エントリーファイルには引数と戻り値のない `main()` が1つ必要です".into())));
                            }
                            main = Some(id);
                        }
                        if index == 0 && testing && ast.name.text.starts_with("test_") {
                            if !ast.params.is_empty() || !ast.type_params.is_empty() {
                                return Err(report(Diagnostic::new(
                                    ast.name.span,
                                    "テスト関数に仮引数や型パラメータは指定できません".into(),
                                )));
                            }
                            tests.push(TestCase {
                                name: ast.name.text.clone(),
                                id,
                                result: ast.result.clone().unwrap_or(Type::Void),
                                span: ast.name.span,
                            });
                        }
                        let symbol = namespace
                            .symbols
                            .entry(&ast.name.text)
                            .or_insert_with(|| Symbol::Functions(Vec::new()));
                        let Symbol::Functions(group) = symbol else {
                            return Err(duplicate(module, &ast.name));
                        };
                        let required = register_overload(&world.functions, group, ast, module)?;
                        world.functions.push(DeclaredFunction {
                            ast: Cow::Borrowed(ast),
                            id,
                            required,
                            module,
                            first_default: 0,
                            applied: Vec::new(),
                            yields: yields.is_some(),
                            kind: FunctionKind::Ordinary,
                        });
                    }
                }
                if world.contracts.bounds.contains_key(&owner) {
                    for function in &world.functions[first_decl..] {
                        world
                            .template_owners
                            .insert((index, function.ast.name.span.start), owner);
                    }
                }
            }
            world.modules.push(namespace);
        }
        let entry = if exporting {
            EntryPoint::Library
        } else if testing {
            EntryPoint::Tests(tests)
        } else {
            EntryPoint::Main(main.ok_or_else(|| ProjectDiagnostic {
                module: ModuleId(0),
                diagnostic: Diagnostic::new(
                    programs[0].span,
                    "エントリーファイルに `func main()` が必要です".into(),
                ),
            })?)
        };
        let mut next = concrete_count;
        for function in world
            .functions
            .iter_mut()
            .filter(|f| f.ast.type_params.is_empty())
        {
            function.first_default = next;
            next += function.wrapper_arities().len();
        }
        world.instances.get_mut().next = next;
        Ok((world, entry))
    }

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

        let mut index = 0;
        let mut codec_index = 0;
        let mut wrapper_index = 0;
        loop {
            if let Some(nested) = self.instances.borrow_mut().nested.remove(&functions.len()) {
                functions.push(nested);
                continue;
            }
            let wrapper = self
                .instances
                .borrow()
                .contract_wrappers
                .get(wrapper_index)
                .cloned();
            if let Some(wrapper) = wrapper
                && wrapper.id.0 == functions.len()
            {
                let (module, f) = self.lower_contract_wrapper(&wrapper);
                functions.push(f.map_err(|diagnostic| ProjectDiagnostic { module, diagnostic })?);
                wrapper_index += 1;
                continue;
            }
            let codec = self.instances.borrow().codecs.get(codec_index).cloned();
            if let Some(codec) = codec
                && codec.id.0 == functions.len()
            {
                functions.push(codec.generate(&self));
                codec_index += 1;
                continue;
            }
            let instance = self.instances.borrow().items.get(index).cloned();
            let Some(instance) = instance else { break };
            let diagnostic = |diagnostic| ProjectDiagnostic {
                module: instance.module,
                diagnostic,
            };
            self.instances.borrow_mut().active = instance.lineage;
            let concrete = DeclaredFunction {
                id: instance.id,
                module: instance.module,
                ast: Cow::Borrowed(&instance.ast),
                required: instance.required,
                first_default: instance.id.0 + 1,
                applied: instance.args,
                yields: flow::first_yield(&instance.ast.statements).is_some(),
                kind: instance.kind,
            };
            assert_eq!(functions.len(), concrete.id.0);
            functions.push(self.function(&concrete).map_err(diagnostic)?);
            for arity in concrete.wrapper_arities() {
                functions.push(self.with_defaults(&concrete, arity).map_err(diagnostic)?);
            }
            index += 1;
        }
        self.instances.borrow_mut().active.clear();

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
        Ok(HirProgram {
            libraries,
            functions,
            entry,
            global_count: self.globals.len(),
            managed_globals,
        })
    }

    fn function(&self, function: &DeclaredFunction<'_>) -> Result<HirFunction, Diagnostic> {
        if let FunctionKind::ExplicitConstructor = function.kind {
            let Some(Type::Struct(owner)) = &function.ast.result else {
                unreachable!()
            };
            return super::constructors::declaration(
                self,
                owner,
                self.field_declarations(owner),
                &function.ast,
            );
        }
        let mut analyzer = Analyzer::new(self, function.module, function.result());
        analyzer.prepare_nested(
            &function.ast,
            matches!(function.kind, FunctionKind::Method(_)),
        )?;
        if function.yields {
            let Type::Stream(element) = function.result() else {
                unreachable!("stream function signature was checked in World::new");
            };
            analyzer.yield_type = Some(*element);
        }
        analyzer.applied = &function.applied;
        analyzer.type_arguments = function
            .ast
            .type_params
            .iter()
            .zip(&function.applied)
            .map(|(name, ty)| (name.text.clone(), ty.clone()))
            .collect();
        if let FunctionKind::Method(ty) = &function.kind {
            let name = Name {
                text: "self".into(),
                span: function.ast.name.span,
            };
            let id = analyzer.declare_local(&name, ty.clone(), true)?;
            analyzer.receiver = Some(id);
            if let Type::Struct(nominal) = ty {
                analyzer.member_owner = Some((nominal.module, nominal.item));
            }
        }
        for parameter in &function.ast.params {
            analyzer.declare_local(&parameter.name, parameter.ty.clone(), true)?;
        }
        if matches!(function.kind, FunctionKind::DirectFields) {
            let span = function.ast.name.span;
            let mut fields = Vec::with_capacity(function.ast.params.len());
            for (index, parameter) in function.ast.params.iter().enumerate() {
                generics::validate(&parameter.ty, parameter.name.span)?;
                fields.push(HirExpr {
                    span: parameter.name.span,
                    ty: parameter.ty.clone(),
                    kind: HirExprKind::Local(LocalId(index as u32)),
                });
            }
            let value = self.construct_record(fields, function.result(), span);
            return Ok(analyzer.function(
                vec![HirStmt::Return(Some(value))],
                function.ast.params.len(),
            ));
        }
        let statements = analyzer.statements(&function.ast.statements)?;
        if function.ast.result.is_some() && !function.yields && flow::can_fall_through(&statements)
        {
            return Err(Diagnostic::new(
                function.ast.name.span,
                "値を返さずに関数の末尾に到達する経路があります".into(),
            ));
        }
        Ok(analyzer.function(
            statements,
            function.ast.params.len()
                + usize::from(matches!(function.kind, FunctionKind::Method(_))),
        ))
    }

    fn construct_record(&self, fields: Vec<HirExpr>, result: Type, span: Span) -> HirExpr {
        let mut args = Vec::with_capacity(fields.len() * 2);
        for field in fields {
            args.push(collections::integer(
                self.collection_storage_kind(&field.ty).word(),
                span,
            ));
            args.push(field);
        }
        collections::builtin(Operation::StructLiteral, args, result, span)
    }

    fn with_defaults(
        &self,
        function: &DeclaredFunction<'_>,
        arity: usize,
    ) -> Result<HirFunction, Diagnostic> {
        let mut analyzer = Analyzer::new(self, function.module, function.result());
        analyzer.applied = &function.applied;
        analyzer.type_arguments = function
            .ast
            .type_params
            .iter()
            .zip(&function.applied)
            .map(|(name, ty)| (name.text.clone(), ty.clone()))
            .collect();
        let mut statements = Vec::new();
        let mut args = Vec::new();
        if matches!(function.kind, FunctionKind::DirectFields) {
            if let Type::Struct(owner) = function.result() {
                analyzer.member_owner = Some((owner.module, owner.item));
            }
            analyzer.unavailable_fields = function
                .ast
                .params
                .iter()
                .map(|field| field.name.text.clone())
                .collect();
        }
        // An omitted-argument method wrapper receives the already pinned receiver
        // in slot zero. Keep its slot out of the lexical scope of defaults.
        let receiver_slots =
            if let FunctionKind::Method(ty) | FunctionKind::ContractDefault(ty) = &function.kind {
                let span = function.ast.name.span;
                let local = analyzer.allocate_local(ty, span)?;
                if matches!(function.kind, FunctionKind::ContractDefault(_)) {
                    analyzer.unavailable_fields.insert("self".into());
                } else if let Type::Struct(owner) = ty {
                    analyzer.member_owner = Some((owner.module, owner.item));
                }
                args.push(HirExpr {
                    span,
                    ty: ty.clone(),
                    kind: HirExprKind::Local(local),
                });
                1
            } else {
                0
            };
        // Reserve the ABI prefix for caller-supplied fields. Field names stay
        // unavailable in defaults until their own declaration has been reached.
        for p in function
            .ast
            .params
            .iter()
            .filter(|p| !p.private || p.default.is_none())
            .take(arity)
        {
            analyzer.declare_local(&p.name, p.ty.clone(), true)?;
        }
        let mut incoming = (receiver_slots..receiver_slots + arity as u32).map(LocalId);
        for parameter in &function.ast.params {
            let ty = parameter.ty.clone();
            let supplied = if !parameter.private || parameter.default.is_none() {
                incoming.next()
            } else {
                None
            };
            let local = if let Some(local) = supplied {
                local
            } else {
                let value = analyzer
                    .typed(parameter.default.as_ref().unwrap(), ty.clone())
                    .map_err(|error| {
                        if matches!(function.kind, FunctionKind::DirectFields) {
                            error.in_context(format!(
                                "フィールド `{}` の初期値",
                                parameter.name.text
                            ))
                        } else {
                            error
                        }
                    })?;
                let local = analyzer.declare_local(&parameter.name, ty.clone(), true)?;
                statements.push(HirStmt::Store {
                    local,
                    value,
                    initialize: true,
                });
                local
            };
            analyzer.unavailable_fields.remove(&parameter.name.text);
            args.push(HirExpr {
                span: parameter.name.span,
                ty,
                kind: HirExprKind::Local(local),
            });
        }
        let span = function.ast.name.span;
        let call = if matches!(function.kind, FunctionKind::DirectFields)
            && function.ast.params.iter().any(|p| p.private)
        {
            // Defaults have already produced all physical fields. Avoid a second
            // generated call frame just to allocate the record.
            self.construct_record(args, function.result(), span)
        } else if receiver_slots != 0 {
            HirExpr {
                span,
                ty: function.result(),
                kind: HirExprKind::Call {
                    callee: Callee::Method(function.id),
                    args,
                },
            }
        } else {
            direct_call(function.id, args, function.result(), span)
        };
        statements.push(if call.ty == Type::Void {
            HirStmt::Call(call)
        } else {
            HirStmt::Return(Some(call))
        });
        Ok(analyzer.function(statements, arity + receiver_slots as usize))
    }

    pub(super) fn binding(
        &self,
        module: ModuleId,
        name: &Name,
    ) -> Result<Option<Binding>, Diagnostic> {
        let binding = match self.modules[module.0].symbols.get(name.text.as_str()) {
            Some(Symbol::Constant(id)) => {
                let (ty, value) = self.constants[*id]
                    .value
                    .get()
                    .cloned()
                    .ok_or_else(|| unknown(name))?;
                Binding {
                    ty,
                    value: BindingValue::Constant(value),
                }
            }
            Some(Symbol::Global(id)) => Binding {
                ty: self.global_type(module, *id, name)?,
                value: BindingValue::Global(*id),
            },
            _ => return Ok(None),
        };
        Ok(Some(binding))
    }

    pub(super) fn is_global(&self, module: ModuleId, name: &Name) -> bool {
        matches!(
            self.modules[module.0].symbols.get(name.text.as_str()),
            Some(Symbol::Global(_))
        )
    }

    fn global_type(
        &self,
        module: ModuleId,
        id: GlobalId,
        reference: &Name,
    ) -> Result<Type, Diagnostic> {
        let declared = &self.globals[id.0];
        if let Some(ty) = declared.ty.get() {
            return Ok(ty.clone());
        }
        if declared.inferring.replace(true) {
            return Err(Diagnostic::new(
                reference.span,
                "モジュール変数の型が循環しています。型注釈を指定してください".into(),
            ));
        }
        let analyzer = Analyzer::new(self, module, Type::Void);
        let value = analyzer.initializer(declared.ast);
        declared.inferring.set(false);
        let ty = value?.ty;
        declared.ty.set(ty.clone()).unwrap();
        Ok(ty)
    }

    pub(super) fn type_named(
        &self,
        caller: ModuleId,
        qualifier: Option<&Name>,
        name: &Name,
    ) -> Option<Type> {
        let namespace = if let Some(qualifier) = qualifier {
            let module = self.modules[caller.0].imports.get(&qualifier.text)?;
            if let Some(module) = module.standard() {
                return xb_abi::standard::PublicType::named(module, &name.text)
                    .map(standard::public_type);
            }
            let namespace = self.modules.get(module.0)?;
            if !namespace.public_types.contains(name.text.as_str()) {
                return None;
            }
            namespace
        } else {
            &self.modules[caller.0]
        };
        namespace.types.get(name.text.as_str()).cloned()
    }

    pub(super) fn methods<'m>(
        &'m self,
        caller: ModuleId,
        id: &Nominal,
        name: &Name,
    ) -> Result<
        Option<impl Iterator<Item = &'m DeclaredFunction<'a>> + Clone + use<'m, 'a>>,
        Diagnostic,
    > {
        let record = &self.structs[&(id.module, id.item)];
        let Some(indices) = record.methods.get(name.text.as_str()) else {
            return Ok(None);
        };
        if caller.0 != id.module && !record.public {
            return Err(Diagnostic::new(
                name.span,
                format!(
                    "非公開の構造体 `{}` のメソッドは別モジュールから呼び出せません",
                    id.name
                ),
            ));
        }
        Ok(Some(indices.iter().map(|&i| &self.functions[i])))
    }

    pub(super) fn struct_arity(&self, id: &Nominal) -> usize {
        self.structs[&(id.module, id.item)].type_arity
    }

    // A resolved alias or type parameter denotes a concrete type, not a new template.
    pub(super) fn bind_struct_arguments(
        &self,
        mut id: Nominal,
        name: &Name,
        supplied: Option<Vec<Type>>,
    ) -> Result<Nominal, Diagnostic> {
        if let Some(arguments) = supplied {
            if !id.arguments.is_empty() {
                return Err(types::concrete_type_arguments(name));
            }
            if self.struct_arity(&id) != arguments.len() {
                return Err(Diagnostic::new(
                    name.span,
                    "構造体の型引数の個数が不正です".into(),
                ));
            }
            id.arguments = arguments;
        } else if self.struct_arity(&id) != id.arguments.len() {
            return Err(Diagnostic::new(
                name.span,
                "構造体の型引数を指定してください".into(),
            ));
        }
        self.contracts.check_arguments(
            (id.module, id.item),
            &id.arguments,
            self.abstract_bounds.borrow().as_deref().unwrap_or(&[]),
            name.span,
        )?;
        Ok(id)
    }

    pub(super) fn explicit_constructor(&self, id: &Nominal) -> Option<&DeclaredFunction<'a>> {
        self.structs
            .get(&(id.module, id.item))?
            .explicit
            .map(|index| &self.functions[index])
    }
    pub(super) fn constructor(&self, id: &Nominal) -> Option<&DeclaredFunction<'a>> {
        self.structs[&(id.module, id.item)]
            .constructor
            .map(|index| &self.functions[index])
    }

    pub(super) fn collection_storage_kind(&self, element: &Type) -> ElementStorage {
        let kind = element.storage_kind();
        if kind.is_managed() && self.is_gc_leaf(element) {
            kind.element().as_leaf()
        } else {
            kind.element()
        }
    }

    pub(super) fn is_gc_leaf(&self, ty: &Type) -> bool {
        // This is an optimization, not a type restriction. Stop expanding an
        // unknown or recursive layout, including expanding generic instances.
        self.prove_gc_leaf(ty, &mut Vec::new(), &mut 64)
    }

    fn prove_gc_leaf(
        &self,
        ty: &Type,
        path: &mut Vec<(usize, usize)>,
        remaining_records: &mut usize,
    ) -> bool {
        match ty {
            Type::String | Type::Bytes | Type::Exception(_) | Type::Set(_) => true,
            Type::Array(inner, _) | Type::Dict(_, inner) | Type::Optional(inner) => {
                self.prove_gc_leaf(inner, path, remaining_records)
            }
            Type::Struct(id) => {
                let key = (id.module, id.item);
                if *remaining_records == 0
                    || path.contains(&key)
                    || self.struct_arity(id) != id.arguments.len()
                {
                    return false;
                }
                *remaining_records -= 1;
                path.push(key);
                let leaf = self
                    .fields(id)
                    .iter()
                    .all(|(_, field)| self.prove_gc_leaf(field, path, remaining_records));
                path.pop();
                leaf
            }
            Type::Standard(id) => id.gc_leaf(),
            Type::Named { .. } | Type::Param(_) => false,
            _ => !ty.is_managed(),
        }
    }

    pub(super) fn field_declarations(&self, id: &Nominal) -> &'a [Parameter] {
        self.structs[&(id.module, id.item)].fields
    }

    pub(super) fn fields(&self, id: &Nominal) -> Vec<(&'a Name, Type)> {
        self.field_declarations(id)
            .iter()
            .map(|field| (&field.name, generics::substitute(&field.ty, &id.arguments)))
            .collect()
    }

    pub(super) fn type_argument(
        &self,
        module: ModuleId,
        ty: &Type,
        scope: &HashMap<String, Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let ty = match ty {
            Type::Named {
                module: qualifier,
                name,
                arguments,
            } => {
                let found = qualifier
                    .is_none()
                    .then(|| scope.get(&name.text).cloned())
                    .flatten()
                    .or_else(|| {
                        if qualifier.is_none() {
                            ExceptionKind::named(&name.text).map(Type::Exception)
                        } else {
                            None
                        }
                    })
                    .or_else(|| self.type_named(module, qualifier.as_ref(), name))
                    .ok_or_else(|| unknown(name))?;
                match found {
                    Type::Struct(id) => {
                        let supplied = if arguments.is_empty() {
                            None
                        } else {
                            Some(
                                arguments
                                    .iter()
                                    .map(|arg| self.type_argument(module, arg, scope, span))
                                    .collect::<Result<_, _>>()?,
                            )
                        };
                        Type::Struct(self.bind_struct_arguments(id, name, supplied)?)
                    }
                    found if arguments.is_empty() => found,
                    _ => {
                        return Err(Diagnostic::new(span, "型引数を使える型が必要です".into()));
                    }
                }
            }
            ty => {
                type_walk::map_children(ty, |child| self.type_argument(module, child, scope, span))?
            }
        };
        generics::validate(&ty, span)?;
        self.contracts.check_type(
            &ty,
            self.abstract_bounds.borrow().as_deref().unwrap_or(&[]),
            span,
        )?;
        Ok(ty)
    }

    pub(super) fn member_call_id(
        &self,
        template: &DeclaredFunction<'_>,
        owner: &Nominal,
        arity: usize,
        span: Span,
    ) -> Result<FunctionId, Diagnostic> {
        if owner.arguments.is_empty() {
            Ok(template.call_id(arity))
        } else {
            self.instantiate(template, owner.arguments.clone(), arity, span)
        }
    }

    pub(super) fn instantiate(
        &self,
        template: &DeclaredFunction<'_>,
        args: Vec<Type>,
        arity: usize,
        span: Span,
    ) -> Result<FunctionId, Diagnostic> {
        self.check_function_args(template, &args, span)?;
        // Abstract HIR is used only for validation. Never enqueue incomplete instances.
        if self.abstract_bounds.borrow().is_some() {
            return Ok(FunctionId(usize::MAX));
        }
        let mut instances = self.instances.borrow_mut();
        let key = (template.module, template.ast.name.span.start);
        let id = if let Some(item) = instances
            .items
            .iter()
            .find(|item| (item.module, item.ast.name.span.start) == key && item.args == args)
        {
            item.id
        } else {
            let mut lineage = instances.active.clone();
            if lineage.iter().filter(|&&ancestor| ancestor == key).count() >= 32 {
                return Err(Diagnostic::new(
                    span,
                    format!(
                        "ジェネリック関数 `{}` の再帰的な具体化が収束しません",
                        template.ast.name.text
                    ),
                ));
            }
            lineage.push(key);
            let id = FunctionId(instances.next);
            instances.next += 1 + template.wrapper_arities().len();
            let mut ast = template.ast.as_ref().clone();
            for param in &mut ast.params {
                param.ty = generics::substitute(&param.ty, &args);
            }
            ast.result = ast
                .result
                .as_ref()
                .map(|ty| generics::substitute(ty, &args));
            generics::specialize_body(&mut ast.statements, &args);
            instances.items.push(generics::Instance {
                id,
                module: template.module,
                ast,
                kind: template.kind.specialize(&args),
                args,
                required: template.required,
                lineage,
            });
            id
        };
        Ok(if arity == template.ast.params.len() {
            id
        } else {
            FunctionId(id.0 + 1 + arity - template.required)
        })
    }

    pub(super) fn enum_values_covered(
        &self,
        id: &Nominal,
        mut covered: impl FnMut(i64) -> bool,
    ) -> bool {
        if let Some(module) = ModuleId(id.module).standard() {
            return xb_abi::standard::PublicType::named(module, &id.name)
                .and_then(|ty| ty.enum_members())
                .is_some_and(|members| {
                    !members.is_empty() && members.iter().all(|(_, n)| covered(*n))
                });
        }
        self.enums
            .get(&(id.module, id.item))
            .is_some_and(|members| !members.is_empty() && members.values().copied().all(covered))
    }

    pub(super) fn enum_value(
        &self,
        caller: ModuleId,
        id: &Nominal,
        name: &Name,
    ) -> Result<i64, Diagnostic> {
        if let Some(module) = ModuleId(id.module).standard() {
            return xb_abi::standard::PublicType::named(module, &id.name)
                .and_then(|ty| ty.enum_members())
                .and_then(|members| members.iter().find(|(member, _)| *member == name.text))
                .map(|(_, value)| *value)
                .ok_or_else(|| unknown(name));
        }
        // A public alias can name a private enum without exporting its members.
        if caller.0 != id.module
            && !self.modules[id.module]
                .public_types
                .contains(id.name.as_str())
        {
            return Err(Diagnostic::new(
                name.span,
                "公開されていない列挙型です".into(),
            ));
        }
        self.enums[&(id.module, id.item)]
            .get(&name.text)
            .copied()
            .ok_or_else(|| unknown(name))
    }

    pub(super) fn standard_module(
        &self,
        module: ModuleId,
        name: &Name,
    ) -> Option<xb_abi::standard::Module> {
        self.modules[module.0].imports.get(&name.text)?.standard()
    }

    pub(super) fn is_import(&self, module: ModuleId, name: &Name) -> bool {
        self.modules[module.0].imports.contains_key(&name.text)
    }

    pub(super) fn has_function(&self, module: ModuleId, name: &Name) -> bool {
        matches!(
            self.modules[module.0].symbols.get(name.text.as_str()),
            Some(Symbol::Functions(_))
        )
    }

    pub(super) fn candidates(
        &self,
        caller: ModuleId,
        qualifier: Option<&Name>,
        name: &Name,
    ) -> Result<impl Iterator<Item = &DeclaredFunction<'a>>, Diagnostic> {
        let module = match qualifier {
            Some(qualifier) => self.modules[caller.0]
                .imports
                .get(&qualifier.text)
                .copied()
                .ok_or_else(|| {
                    Diagnostic::new(
                        qualifier.span,
                        format!("インポートしていないモジュールです: {}", qualifier.text),
                    )
                })?,
            None => caller,
        };
        let Some(Symbol::Functions(group)) = self
            .modules
            .get(module.0)
            .and_then(|module| module.symbols.get(name.text.as_str()))
        else {
            return Err(unknown(name));
        };
        let functions = group
            .iter()
            .map(|&id| &self.functions[id])
            .filter(move |function| qualifier.is_none() || function.ast.public);
        let mut functions = functions.peekable();
        if functions.peek().is_none() {
            return Err(Diagnostic::new(
                name.span,
                format!("公開されていない関数です: {}", name.text),
            ));
        }
        Ok(functions)
    }
}

// Both namespaces use the same signature and trailing-default rules.
fn register_overload(
    functions: &[DeclaredFunction<'_>],
    group: &mut Vec<usize>,
    ast: &Function,
    module: ModuleId,
) -> Result<usize, ProjectDiagnostic> {
    if group.iter().any(|&id| {
        functions[id]
            .ast
            .params
            .iter()
            .map(|p| &p.ty)
            .eq(ast.params.iter().map(|p| &p.ty))
    }) {
        return Err(duplicate(module, &ast.name));
    }
    let required = ast
        .params
        .iter()
        .take_while(|p| p.default.is_none())
        .count();
    if let Some(p) = ast.params[required..].iter().find(|p| p.default.is_none()) {
        return Err(ProjectDiagnostic {
            module,
            diagnostic: Diagnostic::new(
                p.name.span,
                "デフォルト引数は仮引数の末尾に並べてください".into(),
            ),
        });
    }
    group.push(functions.len());
    Ok(required)
}

fn duplicate(module: ModuleId, name: &Name) -> ProjectDiagnostic {
    ProjectDiagnostic {
        module,
        diagnostic: Diagnostic::new(name.span, format!("宣言が重複しています: {}", name.text)),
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
