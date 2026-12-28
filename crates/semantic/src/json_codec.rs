//! Generate ordinary, statically typed HIR functions. The runtime only sees JSON
//! operations and field/index accesses, never an XBN schema or type descriptor.
use super::*;
use collections::{builtin, integer, literal};
use project::direct_call;
use xb_abi::standard::PublicType;
use xb_abi::{JSON_MAX_DEPTH, JsonKind};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Decode,
    Encode,
}

#[derive(Clone)]
pub(super) struct Codec {
    pub id: FunctionId,
    direction: Direction,
    ty: Type,
    module: ModuleId,
    span: Span,
}

fn json() -> Type {
    Type::Standard(PublicType::Json)
}

impl Analyzer<'_, '_> {
    pub(super) fn json_codec_call(
        &self,
        name: &Name,
        args: &[Expr],
        explicit: Option<&[Type]>,
        span: Span,
    ) -> Result<HirExpr, Diagnostic> {
        let [arg] = args else {
            return Err(argument_count(
                span,
                &format!("json.{}", name.text),
                args.len(),
                [(1, 1)],
            ));
        };
        let (direction, ty, input) = match (name.text.as_str(), explicit) {
            ("decode", Some([ty])) => {
                let text = self.typed(arg, Type::String)?;
                (
                    Direction::Decode,
                    ty.clone(),
                    builtin(Operation::JsonParse, vec![text], json(), span),
                )
            }
            ("encode", None) => {
                // A narrowed Optional still has the same JSON representation.
                let value = self.expression(arg, false, None)?;
                (Direction::Encode, value.ty.clone(), value)
            }
            ("decode", _) => {
                return Err(Diagnostic::new(
                    span,
                    "json.decode[T]() には型引数が1つ必要です".into(),
                ));
            }
            _ => {
                return Err(Diagnostic::new(
                    span,
                    "json.encode() の型は引数の値から決まります".into(),
                ));
            }
        };
        let id = register(self.world, direction, &ty, self.module, span)?;
        let args = vec![input, literal(b"$", Type::String, span), integer(0, span)];
        if direction == Direction::Decode {
            Ok(direct_call(id, args, ty, span))
        } else {
            Ok(builtin(
                Operation::JsonStringify,
                vec![direct_call(id, args, json(), span)],
                Type::String,
                span,
            ))
        }
    }
}

/// Reserve every reachable helper, including recursive references, before building
/// any bodies. Failed type checks do not leave half-registered functions behind.
fn register(
    world: &World<'_>,
    direction: Direction,
    root: &Type,
    module: ModuleId,
    span: Span,
) -> Result<FunctionId, Diagnostic> {
    let mut registry = world.instances.borrow_mut();
    let existing = |ty: &Type| {
        registry
            .codecs
            .iter()
            .find(|c| c.ty == *ty && c.direction == direction)
            .map(|c| c.id)
    };
    if let Some(id) = existing(root) {
        return Ok(id);
    }
    let mut types = Vec::new();
    let mut todo = vec![(root.clone(), Vec::<(usize, usize, usize)>::new())];
    while let Some((ty, mut ancestry)) = todo.pop() {
        if existing(&ty).is_some() || types.contains(&ty) {
            continue;
        }
        generics::validate(&ty, span)?;
        match &ty {
            Type::Bool | Type::Int | Type::Float | Type::String => (),
            Type::Array(inner, 1) | Type::Optional(inner) => {
                todo.push((inner.as_ref().clone(), ancestry))
            }
            Type::Struct(nominal) => {
                if direction == Direction::Decode && world.explicit_constructor(nominal).is_some() {
                    return Err(Diagnostic::new(
                        span,
                        format!("コンストラクターを持つ型 `{ty}` は JSON から直接生成できません"),
                    ));
                }
                if world
                    .field_declarations(nominal)
                    .iter()
                    .any(|field| field.private)
                {
                    return Err(Diagnostic::new(
                        span,
                        format!(
                            "非公開フィールドを持つ型 `{ty}` は JSON への型付き変換に使用できません"
                        ),
                    ));
                }
                // A generic struct can refer through an array to a successively
                // larger instantiation of itself. Do not generate infinitely many helpers.
                let size = type_size(&ty);
                if size > 4096
                    || ancestry
                        .iter()
                        .filter(|&&(m, i, s)| (m, i) == (nominal.module, nominal.item) && s < size)
                        .count()
                        >= 32
                {
                    return Err(Diagnostic::new(
                        span,
                        "JSON 変換用の型の具体化が上限を超えています".into(),
                    ));
                }
                ancestry.push((nominal.module, nominal.item, size));
                for (_, field) in world.fields(nominal) {
                    todo.push((field, ancestry.clone()));
                }
            }
            _ => {
                return Err(Diagnostic::new(
                    span,
                    format!("型 `{ty}` は JSON への型付き変換に対応していません"),
                ));
            }
        }
        types.push(ty);
    }
    let first = FunctionId(registry.next);
    for ty in types {
        let id = FunctionId(registry.next);
        registry.next += 1;
        registry.codecs.push(Codec {
            id,
            direction,
            ty,
            module,
            // Helpers have no source of their own. Report the actual caller,
            // not the first call that caused this specialization to be emitted.
            span: Span { start: 0, end: 0 },
        });
    }
    Ok(first)
}

fn type_size(root: &Type) -> usize {
    let mut todo = vec![root];
    let mut size = 0;
    while let Some(ty) = todo.pop() {
        size += 1;
        if size > 4096 {
            break;
        }
        todo.extend(type_walk::children(ty));
    }
    size
}

impl Codec {
    fn decode(&self) -> bool {
        self.direction == Direction::Decode
    }
    fn input(&self) -> HirExpr {
        self.local(
            0,
            if self.decode() {
                json()
            } else {
                self.ty.clone()
            },
        )
    }
    fn path(&self) -> HirExpr {
        self.local(1, Type::String)
    }
    fn depth(&self) -> HirExpr {
        self.local(2, Type::Int)
    }
    fn local(&self, id: u32, ty: Type) -> HirExpr {
        HirExpr {
            span: self.span,
            ty,
            kind: HirExprKind::Local(LocalId(id)),
        }
    }
    fn int(&self, n: i64) -> HirExpr {
        integer(n, self.span)
    }
    fn text(&self, s: &str) -> HirExpr {
        literal(s.as_bytes(), Type::String, self.span)
    }
    fn op(&self, op: Operation, args: Vec<HirExpr>, ty: Type) -> HirExpr {
        builtin(op, args, ty, self.span)
    }
    fn bin(&self, op: BinaryOp, left: HirExpr, right: HirExpr, ty: Type) -> HirExpr {
        HirExpr {
            span: self.span,
            ty,
            kind: HirExprKind::Binary(op, Box::new(left), Box::new(right)),
        }
    }
    fn cmp(&self, op: Comparison, left: HirExpr, right: HirExpr) -> HirExpr {
        self.bin(BinaryOp::Compare(op), left, right, Type::Bool)
    }
    fn concat(&self, a: HirExpr, b: HirExpr) -> HirExpr {
        self.op(Operation::Concat, vec![a, b], Type::String)
    }
    fn child(
        &self,
        world: &World<'_>,
        ty: &Type,
        input: HirExpr,
        path: HirExpr,
        descend: bool,
    ) -> HirExpr {
        let registry = world.instances.borrow();
        let codec = registry
            .codecs
            .iter()
            .find(|c| c.direction == self.direction && c.ty == *ty)
            .expect("registered JSON codec");
        let depth = if descend {
            self.bin(BinaryOp::Add, self.depth(), self.int(1), Type::Int)
        } else {
            self.depth()
        };
        direct_call(
            codec.id,
            vec![input, path, depth],
            if self.decode() { ty.clone() } else { json() },
            self.span,
        )
    }
    fn when(condition: HirExpr, body: Vec<HirStmt>) -> HirStmt {
        HirStmt::If {
            branches: vec![HirIfBranch { condition, body }],
            else_body: vec![],
        }
    }
    fn error(&self, message: &str) -> HirStmt {
        let kind = ExceptionKind::ValueError;
        HirStmt::Throw(self.op(
            Operation::ExceptionNew,
            vec![
                self.int(kind as i64),
                self.concat(self.path(), self.text(message)),
            ],
            Type::Exception(kind),
        ))
    }
    fn is_kind(&self, kind: JsonKind) -> HirExpr {
        self.cmp(
            Comparison::Equal,
            self.op(Operation::JsonKindOf, vec![self.input()], Type::Int),
            self.int(kind as i64),
        )
    }
    fn require(&self, kinds: &[JsonKind], message: &str) -> HirStmt {
        let correct = kinds
            .iter()
            .map(|k| self.is_kind(*k))
            .reduce(|a, b| self.bin(BinaryOp::Or, a, b, Type::Bool))
            .unwrap();
        Self::when(
            self.cmp(Comparison::Equal, correct, self.int(0)),
            vec![self.error(message)],
        )
    }

    pub(super) fn generate(&self, world: &World<'_>) -> HirFunction {
        use Operation as O;
        let mut body = vec![];
        if !self.decode() {
            // Protect recursive arrays/records (including cycles) before traversing
            // them. Decoding is bounded by the same limit in the existing parser.
            body.push(Self::when(
                self.cmp(
                    Comparison::Greater,
                    self.depth(),
                    self.int(JSON_MAX_DEPTH as i64),
                ),
                vec![self.error(": JSON nesting limit exceeded")],
            ));
        }
        let result = match &self.ty {
            Type::Optional(inner) => {
                let is_null = if self.decode() {
                    self.is_kind(JsonKind::Null)
                } else {
                    self.cmp(Comparison::Equal, self.input(), self.int(0))
                };
                let empty = if self.decode() {
                    HirExpr {
                        span: self.span,
                        ty: self.ty.clone(),
                        kind: HirExprKind::Int(0),
                    }
                } else {
                    self.op(O::JsonNull, vec![], json())
                };
                body.push(Self::when(is_null, vec![HirStmt::Return(Some(empty))]));
                if self.decode() {
                    let value = self.child(world, inner, self.input(), self.path(), false);
                    self.op(
                        O::OptionalSome,
                        vec![self.int(inner.storage_kind().word()), value],
                        self.ty.clone(),
                    )
                } else {
                    let value =
                        self.op(O::OptionalValue, vec![self.input()], inner.as_ref().clone());
                    self.child(world, inner, value, self.path(), false)
                }
            }
            Type::Struct(nominal) => {
                let fields = world.fields(nominal);
                if self.decode() {
                    body.push(self.require(&[JsonKind::Object], ": expected object"));
                    let mut values = Vec::with_capacity(fields.len() * 2);
                    for (name, ty) in fields {
                        let value = self.op(
                            O::JsonFieldOrNull,
                            vec![self.input(), self.text(&name.text)],
                            json(),
                        );
                        let path = self.concat(self.path(), self.text(&format!(".{}", name.text)));
                        values.push(self.int(world.collection_storage_kind(&ty).word()));
                        values.push(self.child(world, &ty, value, path, true));
                    }
                    self.op(O::StructLiteral, values, self.ty.clone())
                } else {
                    body.push(store(3, self.op(O::JsonObject, vec![], json())));
                    for (i, (name, ty)) in fields.iter().enumerate() {
                        let value = self.op(
                            O::GetField,
                            vec![self.input(), self.int(i as i64)],
                            ty.clone(),
                        );
                        let path = self.concat(self.path(), self.text(&format!(".{}", name.text)));
                        let converted = self.child(world, ty, value, path, true);
                        body.push(HirStmt::Call(self.op(
                            O::JsonSetKey,
                            vec![self.local(3, json()), self.text(&name.text), converted],
                            Type::Void,
                        )));
                    }
                    self.local(3, json())
                }
            }
            Type::Array(inner, 1) => {
                let (target, len_op, get_op, append_op, element) = if self.decode() {
                    body.push(self.require(&[JsonKind::Array], ": expected array"));
                    (
                        self.op(
                            O::ArrayLiteral,
                            vec![self.int(world.collection_storage_kind(inner).word())],
                            self.ty.clone(),
                        ),
                        O::JsonArrayLen,
                        O::JsonGetIndex,
                        O::Append,
                        json(),
                    )
                } else {
                    (
                        self.op(O::JsonArray, vec![], json()),
                        O::Len,
                        O::Get,
                        O::JsonAppend,
                        inner.as_ref().clone(),
                    )
                };
                let out = target.ty.clone();
                body.push(store(3, target));
                let index = || self.local(4, Type::Int);
                let number = self.op(
                    O::StrCast,
                    vec![index(), self.int(xb_abi::PRINT_INT)],
                    Type::String,
                );
                let path = self.concat(
                    self.concat(self.path(), self.text("[")),
                    self.concat(number, self.text("]")),
                );
                let value = self.op(get_op, vec![self.input(), index()], element);
                let converted = self.child(world, inner, value, path, true);
                let len = self.op(len_op, vec![self.input()], Type::Int);
                body.push(HirStmt::For {
                    local: LocalId(4),
                    start: self.int(0),
                    end: self.bin(BinaryOp::Subtract, len, self.int(1), Type::Int),
                    step: self.int(1),
                    body: vec![HirStmt::Call(self.op(
                        append_op,
                        vec![self.local(3, out.clone()), converted],
                        Type::Void,
                    ))],
                });
                self.local(3, out)
            }
            scalar => {
                let (decode_op, encode_op, kinds, message): (O, O, &[JsonKind], &str) = match scalar
                {
                    Type::Bool => (
                        O::JsonAsBool,
                        O::JsonBool,
                        &[JsonKind::Bool],
                        ": expected bool",
                    ),
                    Type::Int => (O::JsonAsInt, O::JsonInt, &[JsonKind::Int], ": expected int"),
                    Type::Float => (
                        O::JsonAsFloat,
                        O::JsonFloat,
                        &[JsonKind::Int, JsonKind::Float],
                        ": expected float",
                    ),
                    Type::String => (
                        O::JsonAsString,
                        O::JsonString,
                        &[JsonKind::Text],
                        ": expected str",
                    ),
                    _ => unreachable!("validated JSON shape"),
                };
                if self.decode() {
                    body.push(self.require(kinds, message));
                    self.op(decode_op, vec![self.input()], self.ty.clone())
                } else {
                    self.op(encode_op, vec![self.input()], json())
                }
            }
        };
        body.push(HirStmt::Return(Some(result)));
        let mut managed_parameters = vec![LocalId(1)];
        if self.input().ty.is_managed() {
            managed_parameters.insert(0, LocalId(0));
        }
        HirFunction {
            constructor: None,
            share_signal_cleanup: matches!(self.ty, Type::Struct(_)),
            statements: body,
            local_count: 5,
            parameter_count: 3,
            managed_parameters,
            returns_value: true,
            stream_kind: None,
            module: self.module,
        }
    }
}
fn store(n: u32, value: HirExpr) -> HirStmt {
    HirStmt::Store {
        local: LocalId(n),
        value,
        initialize: true,
    }
}
