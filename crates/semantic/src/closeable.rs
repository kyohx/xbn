//! The predeclared resource contract is nominal, not a spelling convention.
use super::*;
use std::sync::LazyLock;
use xb_abi::standard::PublicType;
use xb_syntax::Function;

// Neither component is a source declaration index. Never use this ID to index a Program.
pub(super) const ID: types::DeclId = (usize::MAX, usize::MAX);
pub(super) const NAME: &str = "Closeable";

pub(super) static SIGNATURES: LazyLock<[Function; 2]> = LazyLock::new(|| {
    [("close", None), ("is_closed", Some(Type::Bool))].map(|(text, result)| Function {
        name: Name {
            text: text.into(),
            span: Span { start: 0, end: 0 },
        },
        private: false,
        property: false,
        public: true,
        params: vec![],
        type_params: vec![],
        constraints: vec![],
        result,
        statements: vec![],
    })
});

/// Reuse the same runtime entry points as the standard module functions.
pub(super) fn close_op(ty: &Type) -> Option<Operation> {
    match ty {
        Type::Standard(PublicType::File) => Some(Operation::FilesClose),
        Type::Standard(PublicType::TcpStream | PublicType::TcpListener) => {
            Some(Operation::TcpClose)
        }
        Type::Standard(PublicType::SharedTcpStream) => Some(Operation::TcpSharedClose),
        Type::Standard(PublicType::UdpSocket) => Some(Operation::UdpClose),
        _ => None,
    }
}

pub(super) fn is_closed_op(ty: &Type) -> Operation {
    if matches!(ty, Type::Standard(PublicType::SharedTcpStream)) {
        Operation::TcpSharedIsClosed
    } else {
        Operation::IsClosed
    }
}

pub(super) fn handle_method(
    receiver: &HirExpr,
    name: &Name,
    actual: &CallArguments,
    span: Span,
) -> Result<Option<(Operation, Type)>, Diagnostic> {
    let Some(op) = close_op(&receiver.ty) else {
        return Ok(None);
    };
    let selected = match name.text.as_str() {
        "close" => (op, Type::Void),
        "is_closed" => (is_closed_op(&receiver.ty), Type::Bool),
        _ => return Ok(None),
    };
    if !actual.values.is_empty() {
        return Err(argument_count(
            span,
            &name.text,
            actual.values.len(),
            [(0, 0)],
        ));
    }
    Ok(Some(selected))
}
