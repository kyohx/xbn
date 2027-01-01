//! Export declaration order and presence of defaults, not bodies or default code.
use super::{ctor_arities, ty::Ty, wire::*};
use std::collections::{HashMap, HashSet};
use xb_abi::library::symbol;
use xb_syntax::{Function, Item, Parameter, Program};

impl Api {
    pub(super) fn from_program(
        module: &str,
        root: &Program,
        safe: impl Fn(&str, &str, usize) -> bool,
        references: &[String],
    ) -> Result<Self, String> {
        let mut api = Api {
            module: module.into(),
            native_return_abi: None,
            native_value_abi: None,
            native_ref_abi: None,
            native_refs: vec![],
            native_method_abi: None,
            native_methods: vec![],
            native_stream_abi: None,
            init: symbol(module, "i", "", "", 0, 0),
            cleanup: symbol(module, "d", "", "", 0, 0),
            functions: vec![],
            structs: vec![],
            aliases: vec![],
            enums: vec![],
            interfaces: vec![],
        };
        // A declaration in this module shadows a built-in contract of the same name.
        // Private contracts are not part of the exported nominal API.
        let private_contracts: HashSet<_> = root
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Interface {
                    public: false,
                    name,
                    ..
                } => Some(name.text.as_str()),
                _ => None,
            })
            .collect();
        let mut groups = HashMap::new();
        let references: HashSet<_> = references.iter().map(String::as_str).collect();
        for item in &root.items {
            match item {
                Item::NativeReference { .. } => {
                    return Err("native references must be registered by the Rust SDK".into());
                }
                Item::Function(f) if f.public => {
                    let ordinal = groups.entry(&f.name.text).or_insert(0);
                    api.functions
                        .push(func(module, "", f, *ordinal, "f", &safe)?);
                    *ordinal += 1;
                }
                Item::Alias {
                    public: true,
                    name,
                    ty,
                } => api.aliases.push(Alias {
                    name: name.text.clone(),
                    ty: Ty::from_ast(ty)?,
                }),
                Item::Enum {
                    public: true,
                    name,
                    members,
                } => {
                    let values = xb_syntax::enum_members(members).map_err(|e| e.message)?;
                    api.enums.push(Enum {
                        name: name.text.clone(),
                        members: members
                            .iter()
                            .map(|(n, _)| (n.text.clone(), values[&n.text]))
                            .collect(),
                    });
                }
                Item::Struct {
                    name,
                    fields,
                    methods,
                    constructor,
                    type_params,
                    constraints,
                    implements,
                    public,
                } if references.contains(name.text.as_str()) => {
                    if !public
                        || !fields.is_empty()
                        || constructor.is_some()
                        || !type_params.is_empty()
                        || !constraints.is_empty()
                        || methods.is_empty()
                    {
                        return Err(format!(
                            "{}: a registered native method type must be public and have only method declarations",
                            name.text
                        ));
                    }
                    let mut names = HashSet::new();
                    let mut native = NativeMethods {
                        name: name.text.clone(),
                        methods: vec![],
                        implements: vec![],
                    };
                    for method in methods {
                        if method.private
                            || method.property
                            || !method.type_params.is_empty()
                            || !method.constraints.is_empty()
                            || !method.statements.is_empty()
                            || !names.insert(&method.name.text)
                            || method
                                .params
                                .iter()
                                .any(|p| p.default.is_some() || p.private)
                        {
                            return Err(format!(
                                "{}.{}: native methods require a non-generic, public signature without overloads, defaults, properties or a body",
                                name.text, method.name.text
                            ));
                        }
                        native.methods.push(func(
                            module,
                            &name.text,
                            method,
                            0,
                            "m",
                            &|_, _, _| false,
                        )?);
                    }
                    for c in implements {
                        native.implements.push(Contract {
                            name: c.name.text.clone(),
                            arguments: c
                                .arguments
                                .iter()
                                .map(Ty::from_ast)
                                .collect::<Result<_, _>>()?,
                        });
                    }
                    api.native_methods.push(native);
                }
                Item::Struct {
                    public: true,
                    name,
                    fields,
                    methods,
                    constructor,
                    type_params,
                    implements,
                    ..
                } => {
                    reject_generic(type_params, &name.text)?;
                    let mut record = Record {
                        name: name.text.clone(),
                        fields: params(fields)?,
                        implements: implements
                            .iter()
                            .filter(|c| !private_contracts.contains(c.name.text.as_str()))
                            .map(|c| {
                                Ok::<_, String>(Contract {
                                    name: c.name.text.clone(),
                                    arguments: c
                                        .arguments
                                        .iter()
                                        .map(Ty::from_ast)
                                        .collect::<Result<_, _>>()?,
                                })
                            })
                            .collect::<Result<_, _>>()?,
                        constructor: constructor
                            .as_ref()
                            .map(|c| params(&c.body.params))
                            .transpose()?,
                        constructor_symbols: vec![],
                        methods: vec![],
                    };
                    if let Some(r) = ctor_arities(&record) {
                        record.constructor_symbols = r
                            .map(|n| symbol(module, "c", &name.text, "", 0, n))
                            .collect();
                    }
                    let mut methods_by_name = HashMap::new();
                    for method in methods.iter().filter(|m| !m.private) {
                        let ordinal = methods_by_name.entry(&method.name.text).or_insert(0);
                        record
                            .methods
                            .push(func(module, &name.text, method, *ordinal, "m", &safe)?);
                        *ordinal += 1;
                    }
                    api.structs.push(record);
                }
                Item::Interface {
                    public: true,
                    name,
                    methods,
                    type_params,
                } => {
                    reject_generic(type_params, &name.text)?;
                    api.interfaces.push(Interface {
                        name: name.text.clone(),
                        methods: methods
                            .iter()
                            .map(|m| func(module, &name.text, m, 0, "", &|_, _, _| false))
                            .collect::<Result<_, _>>()?,
                    });
                }
                _ => {} // Imports, globals and implementation-private declarations stay in the library.
            }
        }
        api.native_methods
            .sort_unstable_by(|a, b| a.name.cmp(&b.name));
        if !api.native_methods.is_empty() {
            api.native_method_abi = Some(NativeMethodAbi::MethodsV1);
        }
        Ok(api)
    }
}

fn reject_generic(params: &[xb_syntax::Name], name: &str) -> Result<(), String> {
    if params.is_empty() {
        Ok(())
    } else {
        Err(format!("public generics are not supported: {name}"))
    }
}

fn params(parameters: &[Parameter]) -> Result<Vec<Param>, String> {
    parameters
        .iter()
        .map(|p| {
            Ok(Param {
                name: p.name.text.clone(),
                ty: Ty::from_ast(&p.ty)?,
                has_default: p.default.is_some(),
                private: p.private,
            })
        })
        .collect()
}

fn func(
    module: &str,
    owner: &str,
    f: &Function,
    ordinal: usize,
    kind: &str,
    safe: &impl Fn(&str, &str, usize) -> bool,
) -> Result<Func, String> {
    reject_generic(&f.type_params, &f.name.text)?;
    let min = f.params.iter().take_while(|p| p.default.is_none()).count();
    Ok(Func {
        name: f.name.text.clone(),
        params: params(&f.params)?,
        result: f.result.as_ref().map(Ty::from_ast).transpose()?,
        property: f.property,
        symbols: if kind.is_empty() {
            vec![]
        } else {
            (min..=f.params.len())
                .map(|n| symbol(module, kind, owner, &f.name.text, ordinal, n))
                .collect()
        },
        thread_safe: safe(owner, &f.name.text, ordinal),
    })
}

/// Keep the serialized public API independent of the source's import spelling.
/// The wire format already uses standard-module-qualified type names.
pub(super) fn qualify_selected_standard_types(api: &mut Api, root: &Program) -> Result<(), String> {
    use xb_abi::standard::{Module, PublicType};
    use xb_syntax::{ImportKind, ImportSelection};
    let mut selected = HashMap::new();
    let mut qualified = HashSet::new();
    for item in &root.items {
        let Item::Import(import) = item else { continue };
        if import.kind != ImportKind::Standard {
            continue;
        }
        let Some(module) = Module::named(&import.name.text) else {
            continue;
        };
        match &import.selection {
            ImportSelection::Module => {
                qualified.insert(module.name());
            }
            selection => {
                for ty in PublicType::ALL.iter().filter(|ty| ty.module() == module) {
                    if matches!(selection, ImportSelection::All(_))
                        || matches!(selection, ImportSelection::Names(names) if names.iter().any(|n| n.text == ty.name()))
                    {
                        if let Some(previous) = selected.insert(ty.name(), module.name()) {
                            if previous != module.name() {
                                return Err(format!(
                                    "ambiguous imported public type: {}",
                                    ty.name()
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    // Do not change existing encoding or lookup paths without selected names.
    if selected.is_empty() {
        return Ok(());
    }
    fn ty(
        value: &mut Ty,
        selected: &HashMap<&str, &str>,
        qualified: &HashSet<&str>,
    ) -> Result<(), String> {
        match value {
            Ty::Name(name) => {
                if let Some((module, _)) = name.split_once('.') {
                    if !qualified.contains(module) {
                        return Err(format!(
                            "public type uses a nonstandard or unimported module: {module}"
                        ));
                    }
                } else if let Some(module) = selected.get(name.as_str()) {
                    *name = format!("{module}.{name}");
                }
            }
            Ty::Array(e, _) | Ty::Set(e) | Ty::Stream(e) | Ty::Optional(e) => {
                ty(e, selected, qualified)?
            }
            Ty::Dict(k, v) => {
                ty(k, selected, qualified)?;
                ty(v, selected, qualified)?;
            }
            Ty::Function(p, r) => {
                for t in p {
                    ty(t, selected, qualified)?;
                }
                if let Some(t) = r {
                    ty(t, selected, qualified)?;
                }
            }
        }
        Ok(())
    }
    let mut apply = |t: &mut Ty| ty(t, &selected, &qualified);
    fn params(
        p: &mut [Param],
        apply: &mut impl FnMut(&mut Ty) -> Result<(), String>,
    ) -> Result<(), String> {
        for p in p {
            apply(&mut p.ty)?;
        }
        Ok(())
    }
    fn funcs(
        f: &mut [Func],
        apply: &mut impl FnMut(&mut Ty) -> Result<(), String>,
    ) -> Result<(), String> {
        for f in f {
            params(&mut f.params, apply)?;
            if let Some(t) = &mut f.result {
                apply(t)?;
            }
        }
        Ok(())
    }
    fn contracts(
        c: &mut [Contract],
        apply: &mut impl FnMut(&mut Ty) -> Result<(), String>,
    ) -> Result<(), String> {
        for c in c {
            for t in &mut c.arguments {
                apply(t)?;
            }
        }
        Ok(())
    }
    funcs(&mut api.functions, &mut apply)?;
    for a in &mut api.aliases {
        apply(&mut a.ty)?;
    }
    for i in &mut api.interfaces {
        funcs(&mut i.methods, &mut apply)?;
    }
    for r in &mut api.structs {
        params(&mut r.fields, &mut apply)?;
        if let Some(p) = &mut r.constructor {
            params(p, &mut apply)?;
        }
        funcs(&mut r.methods, &mut apply)?;
        contracts(&mut r.implements, &mut apply)?;
    }
    for r in &mut api.native_methods {
        funcs(&mut r.methods, &mut apply)?;
        contracts(&mut r.implements, &mut apply)?;
    }
    Ok(())
}
