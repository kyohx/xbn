//! Bound alias expansion before feeding the existing semantic resolver. Aliases
//! are transparent; nominal types keep their declaration names in their module.
use super::{
    ty::Ty,
    wire::{Api, Func, Param},
};
use std::collections::{HashMap, HashSet};
use xb_abi::standard::{Module, PublicType};

const MAX_EXPANDED_NODES: usize = 1_048_576;
const MAX_TYPE_DEPTH: usize = 128;

struct Types<'a> {
    aliases: HashMap<&'a str, &'a Ty>,
    enums: HashSet<&'a str>,
    remaining: usize,
}
impl Types<'_> {
    fn ty(&mut self, t: &Ty, depth: usize) -> Result<Ty, String> {
        if self.remaining == 0 || depth > MAX_TYPE_DEPTH {
            return Err(
                "public type expansion exceeds its limit (recursive alias or excessive size)"
                    .into(),
            );
        }
        self.remaining -= 1;
        let next = depth + 1;
        let mut b = |t: &Ty| self.ty(t, next).map(Box::new);
        let ty = match t {
            Ty::Name(n) => {
                if let Some(alias) = self.aliases.get(n.as_str()).copied() {
                    return self.ty(alias, next);
                } else {
                    t.clone()
                }
            }
            Ty::Array(e, r) => Ty::Array(b(e)?, *r),
            Ty::Function(p, r) => Ty::Function(
                p.iter()
                    .map(|t| self.ty(t, next))
                    .collect::<Result<_, _>>()?,
                r.as_deref()
                    .map(|t| self.ty(t, next).map(Box::new))
                    .transpose()?,
            ),
            Ty::Dict(k, v) => Ty::Dict(b(k)?, b(v)?),
            Ty::Set(e) => Ty::Set(b(e)?),
            Ty::Optional(e) => Ty::Optional(b(e)?),
            Ty::Stream(e) => Ty::Stream(b(e)?),
        };
        match &ty {
            Ty::Set(k) | Ty::Dict(k, _) if !self.key(k) => {
                Err("invalid dictionary key or set element type".into())
            }
            Ty::Optional(e) if matches!(**e, Ty::Optional(_)) => {
                Err("nested optional type is invalid".into())
            }
            _ => Ok(ty),
        }
    }

    fn key(&self, ty: &Ty) -> bool {
        let Ty::Name(n) = ty else { return false };
        matches!(n.as_str(), "int" | "bool" | "byte" | "str")
            || self.enums.contains(n.as_str())
            || n.split_once('.')
                .and_then(|(m, t)| PublicType::named(Module::named(m)?, t))
                .is_some_and(|s| s.enum_members().is_some())
    }

    fn params(&mut self, params: &mut [Param]) -> Result<(), String> {
        for p in params {
            p.ty = self.ty(&p.ty, 0)?;
        }
        Ok(())
    }
    fn funcs(&mut self, fs: &mut [Func]) -> Result<(), String> {
        for f in fs {
            self.params(&mut f.params)?;
            if let Some(t) = &mut f.result {
                *t = self.ty(t, 0)?;
            }
        }
        Ok(())
    }
}

impl Api {
    pub fn has_record_return(&self) -> bool {
        if self.structs.is_empty() {
            return false;
        }
        let names: HashSet<_> = self.structs.iter().map(|s| &s.name).collect();
        self.functions
            .iter()
            .any(|f| matches!(&f.result, Some(Ty::Name(n)) if names.contains(n)))
    }

    // Checked both while publishing and importing. Unmarked XBN APIs retain
    // their richer semantics; the signature binds the marker to the archive.
    fn validate_native_records(&self) -> Result<(), String> {
        if self.native_return_abi.is_none() {
            return Ok(());
        }
        if !self.has_record_return()
            || !self.aliases.is_empty()
            || !self.enums.is_empty()
            || !self.interfaces.is_empty()
        {
            return Err("record_v1 requires a native API of functions and plain data structs with a struct result".into());
        }
        let names: HashSet<_> = self.structs.iter().map(|s| &s.name).collect();
        let supported = |t: &Ty, allow_record: bool| {
            matches!(t, Ty::Name(n) if
            matches!(n.as_str(), "int" | "float" | "bool" | "byte" | "str" | "bytes") || (allow_record && names.contains(n)))
        };
        for s in &self.structs {
            if s.constructor.is_some() || !s.implements.is_empty() || !s.methods.is_empty() {
                return Err(format!(
                    "{}: native records cannot have a constructor, interfaces or methods",
                    s.name
                ));
            }
            for f in &s.fields {
                if f.private || f.has_default || !supported(&f.ty, true) {
                    return Err(format!(
                        "{}.{}: invalid native field (type, visibility or default)",
                        s.name, f.name
                    ));
                }
            }
        }
        let mut functions = HashSet::new();
        for f in &self.functions {
            if !functions.insert(&f.name)
                || f.property
                || f.params
                    .iter()
                    .any(|p| p.private || p.has_default || !supported(&p.ty, false))
                || f.result.as_ref().is_some_and(|r| !supported(r, true))
            {
                return Err(format!(
                    "{}: invalid native function (overload, property, argument or return type)",
                    f.name
                ));
            }
        }
        Ok(())
    }
    pub fn normalize(&mut self) -> Result<(), String> {
        self.validate_native_records()?;
        // Preserve the original definitions while replacing references. Work
        // is bounded across the whole file, not independently per alias.
        let originals = std::mem::take(&mut self.aliases);
        let mut types = Types {
            aliases: originals.iter().map(|a| (a.name.as_str(), &a.ty)).collect(),
            enums: self.enums.iter().map(|e| e.name.as_str()).collect(),
            remaining: MAX_EXPANDED_NODES,
        };
        for a in &originals {
            self.aliases.push(super::wire::Alias {
                name: a.name.clone(),
                ty: types.ty(&a.ty, 0)?,
            });
        }
        types.funcs(&mut self.functions)?;
        for i in &mut self.interfaces {
            types.funcs(&mut i.methods)?;
        }
        for s in &mut self.structs {
            types.params(&mut s.fields)?;
            types.funcs(&mut s.methods)?;
            if let Some(params) = &mut s.constructor {
                types.params(params)?;
            }
            for c in &mut s.implements {
                for t in &mut c.arguments {
                    *t = types.ty(t, 0)?;
                }
            }
        }
        // Check by-value containment independently of declaration order. A
        // record in an array/optional is not a direct by-value layout edge.
        let records: HashMap<_, _> = self.structs.iter().map(|s| (s.name.as_str(), s)).collect();
        let mut complete = HashMap::new();
        fn height<'a>(
            name: &'a str,
            records: &HashMap<&'a str, &'a super::wire::Record>,
            complete: &mut HashMap<&'a str, usize>,
            active: &mut HashSet<&'a str>,
        ) -> Result<usize, String> {
            if let Some(h) = complete.get(name) {
                return Ok(*h);
            }
            if active.len() >= MAX_TYPE_DEPTH || !active.insert(name) {
                return Err("recursive or excessive by-value struct layout".into());
            }
            let mut h = 1;
            for f in &records[name].fields {
                if let Ty::Name(child) = &f.ty
                    && records.contains_key(child.as_str())
                {
                    h = h.max(1 + height(child, records, complete, active)?);
                }
            }
            if h > MAX_TYPE_DEPTH {
                return Err("excessive by-value struct layout".into());
            }
            active.remove(name);
            complete.insert(name, h);
            Ok(h)
        }
        let mut active = HashSet::new();
        for name in records.keys() {
            height(name, &records, &mut complete, &mut active)?;
        }
        Ok(())
    }
}
