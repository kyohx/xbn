//! A nominal, statically dispatched contract. Native handles enter as themselves.
use super::*;
use std::sync::LazyLock;
use xb_abi::standard::PublicType;
use xb_syntax::Function;

pub(super) const ID: types::DeclId = (usize::MAX, usize::MAX - 1);
pub(super) const NAME: &str = "ContextManager";

pub(super) static SIGNATURES: LazyLock<[Function; 2]> = LazyLock::new(|| {
    [("enter", Some(Type::Param(0))), ("exit", None)].map(|(text, result)| Function {
        name: Name {
            text: text.into(),
            span: Span { start: 0, end: 0 },
        },
        private: false,
        property: false,
        public: true,
        params: vec![],
        type_params: vec![Name {
            text: "T".into(),
            span: Span { start: 0, end: 0 },
        }],
        constraints: vec![],
        result,
        statements: vec![],
    })
});

pub(super) fn native(ty: &Type) -> Option<&'static types::Contract> {
    use PublicType::{File, SharedTcpStream, TcpListener, TcpStream, UdpSocket};
    static NATIVE: LazyLock<[types::Contract; 5]> = LazyLock::new(|| {
        [File, TcpStream, TcpListener, UdpSocket, SharedTcpStream].map(|h| types::Contract {
            decl: ID,
            arguments: vec![Type::Standard(h)],
        })
    });
    let i = match ty {
        Type::Standard(File) => 0,
        Type::Standard(TcpStream) => 1,
        Type::Standard(TcpListener) => 2,
        Type::Standard(UdpSocket) => 3,
        Type::Standard(SharedTcpStream) => 4,
        _ => return None,
    };
    Some(&NATIVE[i])
}

/// In an unconstrained template, record native-only with sites even if no
/// other declaration mentions a contract.
pub(super) fn contains_with(body: &[Stmt]) -> bool {
    use std::ops::ControlFlow;
    struct Find;
    impl<'a> walk::Visit<'a> for Find {
        type Break = ();
        fn statement(&mut self, stmt: &'a Stmt) -> ControlFlow<()> {
            if let StmtKind::NestedFunction(f) = &stmt.kind {
                return walk::statements(self, &f.statements);
            }
            if matches!(stmt.kind, StmtKind::With { .. }) {
                ControlFlow::Break(())
            } else {
                walk::statement(self, stmt)
            }
        }
    }
    walk::statements(&mut Find, body).is_break()
}
