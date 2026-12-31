//! Rust SDK uses ordinary owned Rust values, so even an empty runtime packet
//! can require a large fixed-size Rust frame. This is a declaration budget,
//! separate from the byte/node/depth limits on the copied value.
use super::{
    ty::Ty,
    wire::{Api, Record},
};
use std::collections::{HashMap, HashSet};
use xb_abi::library::copy::MAX_DEPTH;

// Conservative upper estimates on the supported 64-bit targets: round small
// scalars to a word, allow 3 words for Vec/String and a word for an Option
// discriminant. A record is the sum of its by-value fields. A module
// using the new read-only ABI is conservatively budgeted for the larger
// of its view adapter and owned snapshot representations.
const WORD: usize = 8;
const FIXED: usize = 16 * 1024;
const PATH: usize = 64 * 1024;

struct Limits<'a> {
    records: HashMap<&'a str, &'a Record>,
    readonly: bool,
    native_refs: HashSet<&'a str>,
    widths: HashMap<&'a str, usize>,
    active: HashSet<&'a str>,
    paths: HashMap<(&'a str, usize), usize>,
}

fn add_width(left: usize, right: usize) -> Result<usize, String> {
    left.checked_add(right)
        .filter(|&n| n <= FIXED)
        .ok_or_else(|| {
            format!("Rust SDK fixed-size value or combined signature exceeds {FIXED} bytes")
        })
}

fn add_path(left: usize, right: usize) -> Result<usize, String> {
    left.checked_add(right)
        .filter(|&n| n <= PATH)
        .ok_or_else(|| format!("Rust SDK nested fixed-size value path exceeds {PATH} bytes"))
}

impl<'a> Limits<'a> {
    fn record_name(&self, name: &str) -> Option<&'a str> {
        self.records.get_key_value(name).map(|(&n, _)| n)
    }

    fn width(&mut self, t: &Ty) -> Result<usize, String> {
        Ok(match t {
            Ty::Name(n) => match n.as_str() {
                "int" | "float" | "bool" | "byte" => WORD,
                "str" | "bytes" => WORD * 3,
                // NativeOwned<T> and NativeRef<'_, T> are bounded handles,
                // never the author's arbitrary-size native T itself.
                n if self.native_refs.contains(n) => WORD * 2,
                n => {
                    let name = self
                        .record_name(n)
                        .ok_or_else(|| format!("unsupported Rust SDK type {n}"))?;
                    self.record_width(name)?
                }
            },
            Ty::Array(_, rank) => add_width(
                WORD * if self.readonly {
                    xb_abi::library::view::FIXED_VIEW_WORDS
                } else {
                    3
                },
                if *rank > 1 {
                    WORD.checked_mul(*rank)
                        .ok_or("Rust SDK array rank too large")?
                } else {
                    0
                },
            )?,
            Ty::Dict(_, _) => {
                WORD * if self.readonly {
                    xb_abi::library::view::FIXED_VIEW_WORDS
                } else {
                    3
                }
            }
            // NativeStream owns an erased Rust iterator through a bounded
            // handle. Its item conversion is checked separately below.
            Ty::Stream(_) => WORD * 2,
            // The generated representation for a record optional breaks
            // by-value recursion by owning a Box.
            Ty::Optional(t) => {
                if matches!(&**t, Ty::Name(name) if self.record_name(name).is_some()) {
                    WORD
                } else {
                    add_width(self.width(t)?, WORD)?
                }
            }
            _ => return Err("unsupported Rust SDK fixed-size type".into()),
        })
    }

    fn record_width(&mut self, name: &'a str) -> Result<usize, String> {
        if let Some(&width) = self.widths.get(name) {
            return Ok(width);
        }
        if self.active.len() >= MAX_DEPTH || !self.active.insert(name) {
            return Err(format!(
                "{name}: recursive or excessive Rust SDK fixed-size record"
            ));
        }
        let mut width = 0;
        for field in &self.records[name].fields {
            width = add_width(width, self.width(&field.ty)?)
                .map_err(|e| format!("{name}.{}: {e}", field.name))?;
        }
        self.active.remove(name);
        width = width.max(WORD); // a zero-field record still uses an adapter
        self.widths.insert(name, width);
        Ok(width)
    }

    // The runtime rejects actual values deeper than MAX_DEPTH. Account for
    // every possible path of that length, including recursive Vec/Box edges.
    // Memoizing by (nominal declaration, remaining depth) avoids expanding
    // shared type graphs exponentially. Dynamic collection lengths are not
    // fixed storage and never multiply these estimates.
    fn path(&mut self, t: &Ty, remaining: usize) -> Result<usize, String> {
        if remaining == 0 {
            return Ok(0);
        }
        let width = self.width(t)?;
        if let Ty::Name(n) = t
            && let Some(name) = self.record_name(n)
        {
            if let Some(&cached) = self.paths.get(&(name, remaining)) {
                return Ok(cached);
            }
            let mut child = 0;
            for field in &self.records[name].fields {
                child = child.max(self.path(&field.ty, remaining - 1)?);
            }
            let total = add_path(width, child).map_err(|e| format!("{name}: {e}"))?;
            self.paths.insert((name, remaining), total);
            return Ok(total);
        }
        let child = match t {
            Ty::Array(e, _) | Ty::Optional(e) | Ty::Stream(e) => self.path(e, remaining - 1)?,
            Ty::Dict(k, v) => self
                .path(k, remaining - 1)?
                .max(self.path(v, remaining - 1)?),
            _ => 0,
        };
        add_path(width, child)
    }
}

impl Api {
    pub(super) fn validate_native_fixed_layout(&self) -> Result<(), String> {
        let mut limits = Limits {
            records: self.structs.iter().map(|s| (s.name.as_str(), s)).collect(),
            readonly: self.native_value_abi.is_some(),
            native_refs: self.native_refs.iter().map(String::as_str).collect(),
            widths: HashMap::new(),
            active: HashSet::new(),
            paths: HashMap::new(),
        };
        for s in &self.structs {
            limits.record_width(&s.name)?;
        }
        for (owner, f) in self.sdk_functions() {
            let types: Vec<_> = f
                .params
                .iter()
                .map(|p| &p.ty)
                .chain(f.result.iter())
                .collect();
            // Opaque methods additionally carry their receiver and, for a
            // native result, the owned-or-borrowed result discriminant.
            let mut fixed = if owner.is_empty() { 0 } else { WORD * 2 };
            if !owner.is_empty()
                && matches!(&f.result, Some(Ty::Name(n)) if limits.native_refs.contains(n.as_str()))
            {
                fixed = add_width(fixed, WORD * 2)?;
            }
            for t in &types {
                let width = limits.width(t).map_err(|e| format!("{}: {e}", f.name))?;
                fixed = add_width(fixed, width).map_err(|e| format!("{}: {e}", f.name))?;
            }
            for t in &types {
                let path = limits
                    .path(t, MAX_DEPTH)
                    .map_err(|e| format!("{}: {e}", f.name))?;
                add_path(fixed, path).map_err(|e| format!("{}: {e}", f.name))?;
            }
        }
        Ok(())
    }
}
