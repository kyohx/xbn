//! Structured types preserve e.g. the distinction between an optional function
//! and a function returning an optional; source strings cannot add code.
use super::{Names, Spans};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, MapAccess, Visitor},
};
use std::{collections::BTreeSet, fmt};
use xb_abi::standard::{Module, PublicType};
use xb_syntax::{ExceptionKind, Type};

#[derive(Debug, Clone, Eq, PartialEq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Ty {
    Array(Box<Ty>, usize),
    Dict(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    Stream(Box<Ty>),
    Optional(Box<Ty>),
    Function(Vec<Ty>, Option<Box<Ty>>),
    #[serde(untagged)]
    Name(String),
}

// Deserialize the known shape directly. Buffering recursive untagged variants
// would reparse each whole subtree before discovering its alternative.
impl<'de> Deserialize<'de> for Ty {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct TypeVisitor;
        impl<'de> Visitor<'de> for TypeVisitor {
            type Value = Ty;
            fn expecting(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
                fmt.write_str("a concrete XBN type")
            }
            fn visit_str<E: Error>(self, s: &str) -> Result<Ty, E> {
                Ok(Ty::Name(s.to_owned()))
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Ty, M::Error> {
                let kind: String = map
                    .next_key()?
                    .ok_or_else(|| M::Error::custom("missing type"))?;
                let ty = match kind.as_str() {
                    "array" => {
                        let (e, r) = map.next_value()?;
                        Ty::Array(e, r)
                    }
                    "dict" => {
                        let (k, v) = map.next_value()?;
                        Ty::Dict(k, v)
                    }
                    "function" => {
                        let (p, r) = map.next_value()?;
                        Ty::Function(p, r)
                    }
                    "optional" => Ty::Optional(map.next_value()?),
                    "set" => Ty::Set(map.next_value()?),
                    "stream" => Ty::Stream(map.next_value()?),
                    _ => return Err(M::Error::custom("unknown type kind")),
                };
                if map.next_key::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(M::Error::custom("expected exactly one type kind"));
                }
                Ok(ty)
            }
        }
        d.deserialize_any(TypeVisitor)
    }
}

impl Ty {
    pub fn from_ast(ty: &Type) -> Result<Self, String> {
        let b = |t: &Type| Self::from_ast(t).map(Box::new);
        Ok(match ty {
            Type::Standard(PublicType::SharedTcpStream) => {
                return Err("net.SharedTcpStream cannot be exported".into());
            }
            Type::Int
            | Type::Float
            | Type::Bool
            | Type::Byte
            | Type::String
            | Type::Bytes
            | Type::Standard(_)
            | Type::Exception(_) => Self::Name(ty.to_string()),
            Type::Named {
                module,
                name,
                arguments,
            } if arguments.is_empty() => Self::Name(module.as_ref().map_or_else(
                || name.text.clone(),
                |m| format!("{}.{}", m.text, name.text),
            )),
            Type::Optional(e) => Self::Optional(b(e)?),
            Type::Set(e) => Self::Set(b(e)?),
            Type::Stream(e) => Self::Stream(b(e)?),
            Type::Array(e, rank) => Self::Array(b(e)?, *rank),
            Type::Dict(k, v) => Self::Dict(b(k)?, b(v)?),
            Type::Function(p, r) => Self::Function(
                p.iter().map(Self::from_ast).collect::<Result<_, _>>()?,
                r.as_deref().map(b).transpose()?,
            ),
            Type::SharedStruct(_) => {
                return Err(format!(
                    "shared structure references cannot be exported: {ty}"
                ));
            }
            _ => return Err(format!("unsupported or generic public type: {ty}")),
        })
    }

    pub fn ast(
        &self,
        names: &Names,
        spans: &mut Spans,
        std: &mut BTreeSet<String>,
    ) -> Result<Type, String> {
        let mut b = |t: &Ty| t.ast(names, spans, std).map(Box::new);
        Ok(match self {
            Self::Name(n) => match n.as_str() {
                "int" => Type::Int,
                "float" => Type::Float,
                "bool" => Type::Bool,
                "str" => Type::String,
                "bytes" => Type::Bytes,
                "byte" => Type::Byte,
                "net.SharedTcpStream" => {
                    return Err("net.SharedTcpStream cannot be exported".into());
                }
                other => {
                    let (module, name) = if let Some((m, t)) = other.split_once('.') {
                        if Module::named(m)
                            .and_then(|m| PublicType::named(m, t))
                            .is_none()
                        {
                            return Err(format!(
                                "unknown standard type or external dependency: {other}"
                            ));
                        }
                        std.insert(m.to_owned());
                        (Some(spans.name(m)?), spans.name(t)?)
                    } else {
                        if !names.types.contains(other) && ExceptionKind::named(other).is_none() {
                            return Err(format!("private or unknown public API type: {other}"));
                        }
                        (None, spans.name(other)?)
                    };
                    Type::Named {
                        module,
                        name,
                        arguments: vec![],
                    }
                }
            },
            Self::Array(e, rank) if (1..=xb_syntax::limits::MAX_SOURCE_BYTES).contains(rank) => {
                Type::Array(b(e)?, *rank)
            }
            Self::Array(_, _) => return Err("invalid array rank".into()),
            Self::Set(e) => Type::Set(b(e)?),
            Self::Stream(e) => Type::Stream(b(e)?),
            Self::Optional(e) => Type::Optional(b(e)?),
            Self::Dict(k, v) => Type::Dict(b(k)?, b(v)?),
            Self::Function(p, r) => {
                let p = p
                    .iter()
                    .map(|t| t.ast(names, spans, std))
                    .collect::<Result<_, _>>()?;
                Type::Function(
                    p,
                    r.as_deref()
                        .map(|t| t.ast(names, spans, std).map(Box::new))
                        .transpose()?,
                )
            }
        })
    }
}
