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
                if n == "net.SharedTcpStream" {
                    return Err("net.SharedTcpStream cannot be exported".into());
                }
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

// A native stream can only appear as the directly returned value. Ordinary
// XBN declarations keep their existing type grammar.
fn contains_stream(t: &Ty) -> bool {
    match t {
        Ty::Stream(_) => true,
        Ty::Array(t, _) | Ty::Optional(t) | Ty::Set(t) => contains_stream(t),
        Ty::Dict(k, v) => contains_stream(k) || contains_stream(v),
        Ty::Function(params, result) => {
            params.iter().any(contains_stream) || result.as_deref().is_some_and(contains_stream)
        }
        Ty::Name(_) => false,
    }
}

fn basic(n: &str) -> bool {
    matches!(n, "int" | "float" | "bool" | "byte" | "str" | "bytes")
}
fn copy_type(
    t: &Ty,
    names: &HashMap<&str, &super::wire::Record>,
    records: bool,
    depth: usize,
) -> bool {
    if depth >= xb_abi::library::copy::MAX_DEPTH {
        return false;
    }
    let child = |t| copy_type(t, names, records, depth + 1);
    match t {
        Ty::Name(n) => basic(n) || records && names.contains_key(n.as_str()),
        Ty::Array(e, rank) => (1..=xb_abi::library::copy::MAX_DEPTH).contains(rank) && child(e),
        Ty::Dict(k, v) => {
            matches!(&**k, Ty::Name(n) if matches!(n.as_str(),"int"|"bool"|"byte"|"str"))
                && child(v)
        }
        Ty::Optional(e) => !matches!(&**e, Ty::Optional(_)) && child(e),
        _ => false,
    }
}

impl Api {
    /// The native boundary includes the ordinary exports and the methods of
    /// opaque references. Method names are scoped by their declaring type.
    pub(super) fn sdk_functions(&self) -> impl Iterator<Item = (&str, &Func)> {
        self.functions.iter().map(|f| ("", f)).chain(
            self.native_methods
                .iter()
                .flat_map(|s| s.methods.iter().map(|f| (s.name.as_str(), f))),
        )
    }

    fn validate_native_methods(&self) -> Result<(), String> {
        if self.native_method_abi.is_some() == self.native_methods.is_empty() {
            return Err("methods_v1 requires matching native method declarations".into());
        }
        if self.native_methods.is_empty() {
            return Ok(());
        }
        if self.native_ref_abi.is_none() || !self.interfaces.is_empty() {
            return Err(
                "native methods require registered references and built-in interfaces only".into(),
            );
        }
        if self
            .native_methods
            .windows(2)
            .any(|pair| pair[0].name >= pair[1].name)
        {
            return Err("native method type names must be sorted and unique".into());
        }
        for s in &self.native_methods {
            if self.native_refs.binary_search(&s.name).is_err() || s.methods.is_empty() {
                return Err(format!(
                    "{}: native methods require a registered reference type",
                    s.name
                ));
            }
            let mut names = HashSet::new();
            for f in &s.methods {
                if f.property
                    || f.thread_safe
                    || !names.insert(&f.name)
                    || f.params.iter().any(|p| p.private || p.has_default)
                {
                    return Err(format!(
                        "{}.{}: invalid native method declaration",
                        s.name, f.name
                    ));
                }
            }
            let mut contracts = HashSet::new();
            let matches = |name: &str, result: Option<&Ty>| {
                s.methods
                    .iter()
                    .any(|m| m.name == name && m.params.is_empty() && m.result.as_ref() == result)
            };
            for c in &s.implements {
                if !contracts.insert(c.name.as_str()) {
                    return Err(format!("{}: duplicate native interface {}", s.name, c.name));
                }
                let valid = match c.name.as_str() {
                    "Closeable" => {
                        c.arguments.is_empty()
                            && matches("close", None)
                            && matches("is_closed", Some(&Ty::Name("bool".into())))
                    }
                    "ContextManager" => {
                        c.arguments.len() == 1
                            && matches("enter", c.arguments.first())
                            && matches("exit", None)
                    }
                    _ => false,
                };
                if !valid {
                    return Err(format!(
                        "{}: native method signatures do not implement {}",
                        s.name, c.name
                    ));
                }
            }
        }
        Ok(())
    }

    fn is_native_ref(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Name(n) if self.native_refs.binary_search(n).is_ok())
    }

    fn contains_native_ref(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Name(_) => self.is_native_ref(ty),
            Ty::Array(t, _) | Ty::Set(t) | Ty::Stream(t) | Ty::Optional(t) => {
                self.contains_native_ref(t)
            }
            Ty::Dict(k, v) => self.contains_native_ref(k) || self.contains_native_ref(v),
            Ty::Function(params, result) => {
                params.iter().any(|t| self.contains_native_ref(t))
                    || result.as_ref().is_some_and(|t| self.contains_native_ref(t))
            }
        }
    }

    fn validate_native_refs(&self) -> Result<(), String> {
        if self.native_ref_abi.is_none() && self.native_refs.is_empty() {
            return Ok(());
        }
        if self.native_ref_abi.is_some() == self.native_refs.is_empty() {
            return Err("opaque_v1 requires matching native reference declarations".into());
        }
        // The publisher emits sorted names. Keep lookups bounded even with
        // many registered names in an untrusted manifest.
        if self.native_refs.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err("native reference names must be sorted and unique".into());
        }
        for n in &self.native_refs {
            if !xb_syntax::is_identifier(n) {
                return Err(format!("invalid native reference type: {n}"));
            }
        }
        for record in &self.structs {
            for field in &record.fields {
                if self.contains_native_ref(&field.ty) {
                    return Err(format!(
                        "{}.{}: native references cannot occur inside SDK data structures",
                        record.name, field.name
                    ));
                }
            }
        }
        for (_, f) in self.sdk_functions() {
            for p in &f.params {
                if !self.is_native_ref(&p.ty) && self.contains_native_ref(&p.ty) {
                    return Err(format!(
                        "{}.{}: native references must be direct SDK arguments",
                        f.name, p.name
                    ));
                }
            }
            if f.result
                .as_ref()
                .is_some_and(|t| !self.is_native_ref(t) && self.contains_native_ref(t))
            {
                return Err(format!(
                    "{}: native references must be direct SDK results",
                    f.name
                ));
            }
            if f.thread_safe
                && (f.params.iter().any(|p| self.is_native_ref(&p.ty))
                    || f.result.as_ref().is_some_and(|t| self.is_native_ref(t)))
            {
                return Err(format!(
                    "{}: native reference functions cannot be thread_safe",
                    f.name
                ));
            }
        }
        Ok(())
    }

    pub fn has_record_return(&self) -> bool {
        if self.structs.is_empty() {
            return false;
        }
        let names: HashSet<_> = self.structs.iter().map(|s| &s.name).collect();
        self.sdk_functions()
            .any(|(_, f)| matches!(&f.result, Some(Ty::Name(n)) if names.contains(n)))
    }

    pub fn has_stream_return(&self) -> bool {
        self.sdk_functions()
            .any(|(_, f)| matches!(&f.result, Some(Ty::Stream(_))))
    }

    fn stream_result(&self, ty: &Ty) -> bool {
        self.native_stream_abi.is_some() && matches!(ty, Ty::Stream(_))
    }

    // Ordinary XBN libraries already support stream signatures. A native
    // publisher opts into the pull service explicitly, and the signature
    // marker binds that requirement to the native archive.
    pub(super) fn validate_native_streams(&self, publisher: bool) -> Result<(), String> {
        let native = publisher
            || self.native_return_abi.is_some()
            || self.native_value_abi.is_some()
            || self.native_ref_abi.is_some()
            || self.native_method_abi.is_some()
            || self.native_stream_abi.is_some();
        if !native {
            return Ok(());
        }
        if self.has_stream_return() != self.native_stream_abi.is_some() {
            return Err("pull_v1 requires matching native stream return declarations".into());
        }
        if self.native_stream_abi.is_some()
            && self.has_copy_declaration() != self.native_value_abi.is_some()
        {
            return Err("pull_v1 requires the matching native value ABI declaration".into());
        }
        for record in &self.structs {
            for field in &record.fields {
                if contains_stream(&field.ty) {
                    return Err(format!(
                        "{}.{}: native streams cannot occur in SDK data structures",
                        record.name, field.name
                    ));
                }
            }
        }
        let no_records = HashMap::new();
        for (_, f) in self.sdk_functions() {
            if f.params.iter().any(|p| contains_stream(&p.ty)) {
                return Err(format!(
                    "{}: native streams cannot be SDK arguments",
                    f.name
                ));
            }
            if let Some(Ty::Stream(element)) = &f.result {
                if f.thread_safe {
                    return Err(format!(
                        "{}: native stream functions cannot be thread_safe",
                        f.name
                    ));
                }
                if !copy_type(element, &no_records, false, 0) {
                    return Err(format!(
                        "{}: native stream elements must be owned basic values, arrays, dictionaries or optional values (no structs or native references)",
                        f.name
                    ));
                }
            } else if f.result.as_ref().is_some_and(contains_stream) {
                return Err(format!(
                    "{}: native streams must be direct SDK returns",
                    f.name
                ));
            }
        }
        Ok(())
    }

    pub fn has_copy_declaration(&self) -> bool {
        let names: HashSet<_> = self.structs.iter().map(|s| s.name.as_str()).collect();
        let compound = |t: &Ty| matches!(t, Ty::Array(..) | Ty::Dict(..) | Ty::Optional(_));
        self.structs
            .iter()
            .any(|s| s.fields.iter().any(|f| compound(&f.ty)))
            || self.sdk_functions().any(|(_, f)| {
                f.params.iter().any(|p| {
                    compound(&p.ty) || matches!(&p.ty, Ty::Name(n) if names.contains(n.as_str()))
                }) || f.result.as_ref().is_some_and(|t| {
                    compound(t) || matches!(t, Ty::Stream(element) if compound(element))
                })
            })
    }

    fn validate_native_copy(&self) -> Result<(), String> {
        if self.native_value_abi.is_none() {
            return Ok(());
        }
        if !self.has_copy_declaration()
            || !self.aliases.is_empty()
            || !self.enums.is_empty()
            || !self.interfaces.is_empty()
            || self.has_record_return() != self.native_return_abi.is_some()
        {
            return Err(
                "read_only_v1 requires the matching native value and record ABI declarations"
                    .into(),
            );
        }
        let records: HashMap<_, _> = self.structs.iter().map(|s| (s.name.as_str(), s)).collect();
        // A legacy record result has the old ABI even in a read_only_v1 library.
        // Its transitive field graph must consist of plain records only.
        fn plain_record(
            name: &str,
            records: &HashMap<&str, &super::wire::Record>,
            seen: &mut HashSet<String>,
            path: &mut HashSet<String>,
        ) -> bool {
            if seen.contains(name) {
                return true;
            }
            if path.len() >= MAX_TYPE_DEPTH || !path.insert(name.into()) {
                return false;
            }
            let ok = records.get(name).is_some_and(|s|
                s.fields.iter().all(|f| matches!(&f.ty, Ty::Name(n) if basic(n) || plain_record(n, records, seen, path))));
            path.remove(name);
            if ok {
                seen.insert(name.into());
            }
            ok
        }
        for s in &self.structs {
            if s.constructor.is_some() || !s.implements.is_empty() || !s.methods.is_empty() {
                return Err(format!(
                    "{}: native data structures cannot have constructors, methods or interfaces",
                    s.name
                ));
            }
            for f in &s.fields {
                if f.private || f.has_default || !copy_type(&f.ty, &records, true, 0) {
                    return Err(format!(
                        "{}.{}: invalid native copy field (type, visibility or default)",
                        s.name, f.name
                    ));
                }
            }
        }
        let mut functions = HashSet::new();
        let mut plain = HashSet::new();
        for (owner, f) in self.sdk_functions() {
            if f.property
                || !functions.insert((owner, &f.name))
                || f.params.iter().any(|p| {
                    p.private
                        || p.has_default
                        || (!self.is_native_ref(&p.ty) && !copy_type(&p.ty, &records, true, 0))
                })
            {
                return Err(format!(
                    "{}: invalid native copy function argument or declaration",
                    f.name
                ));
            }
            if let Some(t) = &f.result {
                if let Ty::Name(n) = t
                    && records.contains_key(n.as_str())
                {
                    if !plain_record(n, &records, &mut plain, &mut HashSet::new()) {
                        return Err(format!(
                            "{}: structure returns require the record_v1 plain data fields",
                            f.name
                        ));
                    }
                } else if !self.is_native_ref(t)
                    && !self.stream_result(t)
                    && !copy_type(t, &records, false, 0)
                {
                    return Err(format!(
                        "{}: unsupported native copy return type (structs inside compound returns are not supported)",
                        f.name
                    ));
                }
            }
        }
        Ok(())
    }

    // Checked both while publishing and importing. Unmarked XBN APIs retain
    // their richer semantics; the signature binds the marker to the archive.
    fn validate_native_records(&self) -> Result<(), String> {
        if self.native_value_abi.is_some() {
            return self.validate_native_copy();
        }
        if self.native_return_abi.is_none()
            && self.native_ref_abi.is_none()
            && self.native_stream_abi.is_none()
        {
            return Ok(());
        }
        if self.has_record_return() != self.native_return_abi.is_some()
            || !self.aliases.is_empty()
            || !self.enums.is_empty()
            || !self.interfaces.is_empty()
        {
            return Err(if self.native_ref_abi.is_some() {
                "native ABI requires matching functions and plain data structure declarations"
                    .into()
            } else {
                "record_v1 requires a native API of functions and plain data structs with a struct result".into()
            });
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
        for (owner, f) in self.sdk_functions() {
            if !functions.insert((owner, &f.name))
                || f.property
                || f.params.iter().any(|p| {
                    p.private
                        || p.has_default
                        || (!self.is_native_ref(&p.ty) && !supported(&p.ty, false))
                })
                || f.result.as_ref().is_some_and(|r| {
                    !self.is_native_ref(r) && !self.stream_result(r) && !supported(r, true)
                })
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
        self.validate_native_refs()?;
        self.validate_native_methods()?;
        self.validate_native_streams(false)?;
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
        for s in &mut self.native_methods {
            types.funcs(&mut s.methods)?;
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
