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
    ) -> Result<Self, String> {
        let mut api = Api {
            module: module.into(),
            native_return_abi: None,
            native_value_abi: None,
            native_ref_abi: None,
            native_refs: vec![],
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
