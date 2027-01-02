//! Look up registered symbols, methods and types in a module or on a receiver.
use super::*;

impl<'a> World<'a> {
    pub(crate) fn binding(
        &self,
        module: ModuleId,
        name: &Name,
    ) -> Result<Option<Binding>, Diagnostic> {
        if let Some(standard) = self
            .selected_module(module, name)
            .and_then(ModuleId::standard)
            && let Some((ty, word)) = standard.constant(&name.text)
        {
            return Ok(Some(Binding {
                ty: standard::language_type(ty),
                value: BindingValue::Constant(ConstantValue::Word(word)),
            }));
        }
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

    pub(crate) fn is_global(&self, module: ModuleId, name: &Name) -> bool {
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

    pub(crate) fn type_named(
        &self,
        caller: ModuleId,
        qualifier: Option<&Name>,
        name: &Name,
    ) -> Option<Type> {
        let foreign = if let Some(qualifier) = qualifier {
            Some(*self.modules[caller.0].imports.get(&qualifier.text)?)
        } else {
            self.selected_module(caller, name)
        };
        let namespace = if let Some(module) = foreign {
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

    pub(crate) fn methods<'m>(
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

    pub(crate) fn struct_arity(&self, id: &Nominal) -> usize {
        self.structs[&(id.module, id.item)].type_arity
    }

    // A resolved alias or type parameter denotes a concrete type, not a new template.
    pub(crate) fn bind_struct_arguments(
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

    pub(crate) fn explicit_constructor(&self, id: &Nominal) -> Option<&DeclaredFunction<'a>> {
        self.structs
            .get(&(id.module, id.item))?
            .explicit
            .map(|index| &self.functions[index])
    }
    pub(crate) fn constructor(&self, id: &Nominal) -> Option<&DeclaredFunction<'a>> {
        self.structs[&(id.module, id.item)]
            .constructor
            .map(|index| &self.functions[index])
    }

    pub(crate) fn collection_storage_kind(&self, element: &Type) -> ElementStorage {
        let kind = element.storage_kind();
        if kind.is_managed() && self.is_gc_leaf(element) {
            kind.element().as_leaf()
        } else {
            kind.element()
        }
    }

    pub(crate) fn is_gc_leaf(&self, ty: &Type) -> bool {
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
            Type::String | Type::Bytes | Type::Exception(_) | Type::Set(_) | Type::Thread(..) => true,
            Type::Array(inner, _) | Type::Dict(_, inner) | Type::Optional(inner) => {
                self.prove_gc_leaf(inner, path, remaining_records)
            }
            Type::SharedStruct(inner) => self.prove_gc_leaf(inner, path, remaining_records),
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
            // Native payloads cannot retain XBN-managed values.
            Type::NativeReference(_) => true,
            Type::Standard(id) => id.gc_leaf(),
            Type::Named { .. } | Type::Param(_) => false,
            _ => !ty.is_managed(),
        }
    }

    pub(crate) fn field_declarations(&self, id: &Nominal) -> &'a [Parameter] {
        self.structs[&(id.module, id.item)].fields
    }

    pub(crate) fn fields(&self, id: &Nominal) -> Vec<(&'a Name, Type)> {
        self.field_declarations(id)
            .iter()
            .map(|field| (&field.name, generics::substitute(&field.ty, &id.arguments)))
            .collect()
    }

    pub(crate) fn type_argument(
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
                if let Some(kind) = xb_syntax::ThreadType::named(&name.text) {
                    let standard = qualifier.as_ref().and_then(|q| self.standard_module(module, q))
                        .or_else(|| {
                            if qualifier.is_none() && !scope.contains_key(&name.text) {
                                self.selected_module(module, name).and_then(ModuleId::standard)
                            } else { None }
                        });
                    if standard == Some(xb_abi::standard::Module::Thread) {
                        let [arg] = arguments.as_slice() else {
                            return Err(Diagnostic::new(name.span, "スレッド型には型引数が1つ必要です".into()));
                        };
                        let arg = if kind == xb_syntax::ThreadType::Thread
                            && super::super::threads::is_void_spelling(arg)
                        {
                            Type::Void
                        } else {
                            self.type_argument(module, arg, scope, span)?
                        };
                        return Ok(Type::Thread(kind, Box::new(arg)));
                    }
                }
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

    pub(crate) fn enum_values_covered(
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

    pub(crate) fn enum_value(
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

    pub(crate) fn selected_module(&self, module: ModuleId, name: &Name) -> Option<ModuleId> {
        self.modules[module.0].selected.get(&name.text).copied()
    }

    pub(crate) fn standard_module(
        &self,
        module: ModuleId,
        name: &Name,
    ) -> Option<xb_abi::standard::Module> {
        self.modules[module.0].imports.get(&name.text)?.standard()
    }

    pub(crate) fn is_import(&self, module: ModuleId, name: &Name) -> bool {
        self.modules[module.0].imports.contains_key(&name.text)
    }

    pub(crate) fn has_function(&self, module: ModuleId, name: &Name) -> bool {
        let target = self.selected_module(module, name).unwrap_or(module);
        matches!(
            self.modules
                .get(target.0)
                .and_then(|ns| ns.symbols.get(name.text.as_str())),
            Some(Symbol::Functions(_))
        )
    }

    pub(crate) fn candidates(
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
            None => self.selected_module(caller, name).unwrap_or(caller),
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
            .filter(move |function| {
                (qualifier.is_none() && caller == module) || function.ast.public
            });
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
