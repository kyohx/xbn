use super::{Names, Spans, ctor_arities, wire::*};
use std::collections::{BTreeSet, HashMap, HashSet};
use xb_abi::{library::symbol, standard::Module};
use xb_syntax::{
    Constructor, ContractRef, Expr, ExprKind, Function, Import, ImportKind, Item, Parameter,
    Program, Span,
};

pub(super) struct Decode<'a> {
    module: &'a str,
    names: Names<'a>,
    spans: Spans,
    std: BTreeSet<String>,
    symbols: Vec<String>,
}

impl Api {
    pub fn declarations(&self, module: &str) -> Result<(Program, Vec<String>), String> {
        if self.module != module
            || !xb_syntax::is_identifier(module)
            || Module::named(module).is_some()
        {
            return Err(format!(
                "invalid or conflicting library module: expected {module:?}, got {:?}",
                self.module
            ));
        }
        let mut names = Names {
            types: HashSet::new(),
            contracts: HashSet::new(),
        };
        for n in self
            .aliases
            .iter()
            .map(|s| s.name.as_str())
            .chain(self.enums.iter().map(|s| s.name.as_str()))
            .chain(self.structs.iter().map(|s| s.name.as_str()))
            .chain(self.native_refs.iter().map(String::as_str))
        {
            if !names.types.insert(n) || xb_syntax::ExceptionKind::named(n).is_some() {
                return Err(format!("duplicate or reserved public type: {n}"));
            }
        }
        for i in &self.interfaces {
            if names.types.contains(i.name.as_str()) || !names.contracts.insert(i.name.as_str()) {
                return Err(format!("conflicting public interface: {}", i.name));
            }
        }
        let mut ctx = Decode {
            module,
            names,
            spans: Spans::default(),
            std: BTreeSet::new(),
            symbols: Vec::new(),
        };
        for (actual, kind) in [(&self.init, "i"), (&self.cleanup, "d")] {
            if actual != &symbol(module, kind, "", "", 0, 0) {
                return Err(format!("invalid {kind} symbol"));
            }
            ctx.symbols.push(actual.clone());
        }
        let mut items = Vec::new();
        for n in &self.native_refs {
            let (methods, implements) =
                if let Ok(i) = self.native_methods.binary_search_by(|s| s.name.cmp(n)) {
                    let declaration = &self.native_methods[i];
                    (
                        ctx.functions(n, &declaration.methods, "m", &HashSet::new())?,
                        ctx.contracts(&declaration.implements)?,
                    )
                } else {
                    (vec![], vec![])
                };
            items.push(Item::NativeReference {
                name: ctx.spans.name(n)?,
                methods,
                implements,
            });
        }
        for a in &self.aliases {
            items.push(Item::Alias {
                name: ctx.spans.name(&a.name)?,
                public: true,
                ty: a.ty.ast(&ctx.names, &mut ctx.spans, &mut ctx.std)?,
            });
        }
        for e in &self.enums {
            let name = ctx.spans.name(&e.name)?;
            let mut member_names = HashSet::new();
            let mut values = HashSet::new();
            let members = e
                .members
                .iter()
                .map(|(name, v)| {
                    if !member_names.insert(name) || !values.insert(*v) {
                        return Err(format!("duplicate enum member of {}", e.name));
                    }
                    Ok((
                        ctx.spans.name(name)?,
                        Some(Expr {
                            span: ctx.spans.next(),
                            kind: ExprKind::Int(*v),
                        }),
                    ))
                })
                .collect::<Result<_, _>>()?;
            items.push(Item::Enum {
                name,
                public: true,
                members,
            });
        }
        for i in &self.interfaces {
            items.push(Item::Interface {
                name: ctx.spans.name(&i.name)?,
                public: true,
                type_params: vec![],
                methods: ctx.functions(&i.name, &i.methods, "", &HashSet::new())?,
            });
        }
        for r in &self.structs {
            items.push(ctx.record(r)?);
        }
        let conflicts: HashSet<&str> = ctx
            .names
            .types
            .union(&ctx.names.contracts)
            .copied()
            .collect();
        items.extend(
            ctx.functions("", &self.functions, "f", &conflicts)?
                .into_iter()
                .map(Item::Function),
        );
        for standard in std::mem::take(&mut ctx.std) {
            if conflicts.contains(standard.as_str())
                || self.functions.iter().any(|f| f.name == standard)
            {
                return Err(format!(
                    "standard import conflicts with public declaration: {standard}"
                ));
            }
            items.push(Item::Import(Import {
                name: ctx.spans.name(&standard)?,
                kind: ImportKind::Standard,
                selection: xb_syntax::ImportSelection::Module,
            }));
        }
        Ok((
            Program {
                span: Span {
                    start: 0,
                    end: ctx.spans.0,
                },
                items,
            },
            ctx.symbols,
        ))
    }
}

impl Decode<'_> {
    fn functions(
        &mut self,
        owner: &str,
        values: &[Func],
        kind: &str,
        conflicts: &HashSet<&str>,
    ) -> Result<Vec<Function>, String> {
        let mut ordinals = HashMap::new();
        let mut signatures = HashSet::new();
        let mut properties = HashSet::new();
        let mut out = Vec::new();
        for f in values {
            let name = self.spans.name(&f.name)?;
            if conflicts.contains(f.name.as_str())
                || properties.contains(f.name.as_str())
                || (f.property
                    && (kind != "m"
                        || f.result.is_none()
                        || !f.params.is_empty()
                        || ordinals.contains_key(f.name.as_str())))
            {
                return Err(format!("invalid name or conflicting property: {}", f.name));
            }
            if f.property {
                properties.insert(f.name.as_str());
            }
            if !signatures.insert((&f.name, f.params.iter().map(|p| &p.ty).collect::<Vec<_>>())) {
                return Err(format!("duplicate public overload: {}", f.name));
            }
            let ordinal = ordinals.entry(f.name.as_str()).or_insert(0);
            let params = self.parameters(&f.params, false)?;
            let min = params.iter().take_while(|p| p.default.is_none()).count();
            if kind.is_empty() {
                if min != params.len() || f.thread_safe || !f.symbols.is_empty() {
                    return Err(format!(
                        "interface defaults or concrete exports are not supported: {}",
                        f.name
                    ));
                }
            } else {
                let module = self.module;
                self.check_symbols(
                    &f.symbols,
                    (min..=params.len()).map(|n| symbol(module, kind, owner, &f.name, *ordinal, n)),
                )?;
            }
            *ordinal += 1;
            let result = f
                .result
                .as_ref()
                .map(|t| t.ast(&self.names, &mut self.spans, &mut self.std))
                .transpose()?;
            out.push(Function {
                name,
                public: kind == "f",
                private: false,
                property: f.property,
                params,
                result,
                type_params: vec![],
                constraints: vec![],
                statements: vec![],
            });
        }
        Ok(out)
    }

    fn parameters(&mut self, params: &[Param], fields: bool) -> Result<Vec<Parameter>, String> {
        let mut names = HashSet::new();
        let mut seen_default = false;
        params
            .iter()
            .map(|p| {
                if !names.insert(&p.name)
                    || (!fields && p.private)
                    || (seen_default && !p.has_default)
                {
                    return Err(format!(
                        "duplicate, private, or misordered parameter: {}",
                        p.name
                    ));
                }
                seen_default |= p.has_default;
                Ok(Parameter {
                    name: self.spans.name(&p.name)?,
                    private: p.private,
                    ty: p.ty.ast(&self.names, &mut self.spans, &mut self.std)?,
                    // Only the presence matters: the omitted-arity wrapper runs the real expression.
                    default: p.has_default.then(|| Expr {
                        span: self.spans.next(),
                        kind: ExprKind::Null,
                    }),
                })
            })
            .collect()
    }

    fn record(&mut self, r: &Record) -> Result<Item, String> {
        let name = self.spans.name(&r.name)?;
        let fields = self.parameters(&r.fields, true)?;
        let conflicts = r.fields.iter().map(|p| p.name.as_str()).collect();
        let methods = self.functions(&r.name, &r.methods, "m", &conflicts)?;
        let constructor = r
            .constructor
            .as_ref()
            .map(|params| {
                Ok::<_, String>(Box::new(Constructor {
                    body: Function {
                        name: self.spans.name("init")?,
                        private: false,
                        public: false,
                        property: false,
                        type_params: vec![],
                        constraints: vec![],
                        params: self.parameters(params, false)?,
                        result: None,
                        statements: vec![],
                    },
                    end: self.spans.next(),
                }))
            })
            .transpose()?;
        let module = self.module;
        let expected = ctor_arities(r)
            .into_iter()
            .flatten()
            .map(|n| symbol(module, "c", &r.name, "", 0, n));
        self.check_symbols(&r.constructor_symbols, expected)?;
        let implements = self.contracts(&r.implements)?;
        Ok(Item::Struct {
            name,
            public: true,
            fields,
            methods,
            constructor,
            implements,
            type_params: vec![],
            constraints: vec![],
        })
    }

    fn contracts(&mut self, values: &[Contract]) -> Result<Vec<ContractRef>, String> {
        let mut seen = HashSet::new();
        values
            .iter()
            .map(|c| {
                let arity =
                    if self.names.contracts.contains(c.name.as_str()) || c.name == "Closeable" {
                        0
                    } else if c.name == "ContextManager" {
                        1
                    } else {
                        return Err(format!("unknown or private interface: {}", c.name));
                    };
                if c.arguments.len() != arity || !seen.insert((&c.name, &c.arguments)) {
                    return Err(format!("invalid or duplicate interface: {}", c.name));
                }
                Ok(ContractRef {
                    name: self.spans.name(&c.name)?,
                    arguments: c
                        .arguments
                        .iter()
                        .map(|t| t.ast(&self.names, &mut self.spans, &mut self.std))
                        .collect::<Result<_, _>>()?,
                })
            })
            .collect()
    }

    fn check_symbols(
        &mut self,
        symbols: &[String],
        expected: impl Iterator<Item = String>,
    ) -> Result<(), String> {
        if !symbols.iter().map(String::as_str).eq(expected) {
            return Err("link symbol does not match public declaration and arity".into());
        }
        self.symbols.extend(symbols.iter().cloned());
        Ok(())
    }
}
