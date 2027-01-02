//! Register module declarations and their overloads in source order.
use super::*;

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

    fn register_member_methods(
        &mut self,
        methods: &'a [Function],
        owner: impl Fn() -> Type,
        type_params: &[Name],
        module: ModuleId,
        concrete_count: &mut usize,
    ) -> Result<HashMap<&'a str, Vec<usize>>, ProjectDiagnostic> {
        let mut groups = HashMap::new();
        for method in methods {
            if let Some(span) = flow::first_yield(&method.statements) {
                return Err(ProjectDiagnostic {
                    module,
                    diagnostic: Diagnostic::new(
                        span,
                        "メソッドは受け手の借用を stream に持ち出せないため、`yield` は使えません"
                            .into(),
                    ),
                });
            }
            let group = groups.entry(method.name.text.as_str()).or_default();
            let required = register_overload(&self.functions, group, method, module)?;
            self.functions.push(DeclaredFunction {
                ast: Cow::Borrowed(method),
                id: next_id(type_params, concrete_count),
                module,
                required,
                first_default: 0,
                applied: Vec::new(),
                yields: false,
                kind: FunctionKind::Method(owner()),
            });
        }
        Ok(groups)
    }

    pub(super) fn new(
        modules: &'a [Module<'_>],
        programs: &'a [Program],
        selected: &'a [imports::SelectedNames],
        contracts: types::InterfaceContracts,
        testing: bool,
        exporting: bool,
    ) -> Result<(Self, EntryPoint), ProjectDiagnostic> {
        let mut world = Self {
            exporting,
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
                selected: &selected[index],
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
                        let member_functions = world.register_member_methods(
                            methods,
                            || Type::Struct(owner.clone()),
                            type_params,
                            module,
                            &mut concrete_count,
                        )?;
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
                    Item::NativeReference { name, methods, .. } => {
                        namespace.public_types.insert(&name.text);
                        let id = Nominal {
                            module: index,
                            item: item_index,
                            arguments: Vec::new(),
                            name: name.text.clone(),
                        };
                        let owner = Type::NativeReference(id);
                        let first_method = world.functions.len();
                        let methods = world.register_member_methods(
                            methods,
                            || owner.clone(),
                            &[],
                            module,
                            &mut concrete_count,
                        )?;
                        namespace.types.insert(&name.text, owner);
                        // Reuse the nominal method table. Opaque references have
                        // no field slots, constructor, or generic arguments.
                        world.structs.insert(
                            (index, item_index),
                            DeclaredStruct {
                                fields: &[],
                                first_method,
                                explicit: None,
                                methods,
                                public: true,
                                type_arity: 0,
                                constructor: None,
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
