//! An unconstrained template retains XBN's existing per-specialization checks.
//! Only calls crossing into a constrained declaration need a guarantee before
//! specialization. Keep symbolic local types so copying a parameter to a local
//! cannot manufacture that guarantee.
use super::*;
use xb_syntax::{Function, InterpolationPart};

// A result that can only be typed after specialization carries no guarantee.
const UNKNOWN: Type = Type::Param(usize::MAX);

pub(super) fn check(
    world: &World<'_>,
    module: ModuleId,
    f: &Function,
    kind: &project::FunctionKind,
) -> Result<(), Diagnostic> {
    let mut a = Analyzer::new(world, module, Type::Void);
    a.type_arguments = f.type_params.iter().enumerate()
        .map(|(i,n)| (n.text.clone(),Type::Param(i))).collect();
    for p in &f.params {
        if let Some(e) = &p.default { scan_expr(&a,e)?; }
        a.declare_local(&p.name,p.ty.clone(),true)?;
    }
    let owner = match kind {
        project::FunctionKind::Method(ty) => Some(ty),
        project::FunctionKind::ExplicitConstructor => f.result.as_ref(),
        _ => None,
    };
    if let Some(Type::Struct(owner)) = owner {
        a.member_owner = Some((owner.module,owner.item));
        let name = Name { text:"self".into(), span:f.name.span };
        a.receiver = Some(a.declare_local(&name,Type::Struct(owner.clone()),true)?);
    }
    scan_body(&mut a,&f.statements)
}

fn scoped(a: &mut Analyzer<'_, '_>, name: Option<(&Name, Type)>, body: &[Stmt]) -> Result<(), Diagnostic> {
    a.scopes.push(HashMap::new());
    if let Some((n,ty))=name { a.declare_local(n,ty,true)?; }
    let result = scan_body(a,body);
    a.scopes.pop();
    result
}

fn scan_body(a:&mut Analyzer<'_, '_>, body:&[Stmt]) -> Result<(),Diagnostic> {
    for stmt in body {
        match &stmt.kind {
            StmtKind::Declare(d) => {
                scan_expr(a,&d.value)?;
                let ty = d.annotation.clone().or_else(|| a.expression(&d.value,false,None).ok().map(|e|e.ty)).unwrap_or(UNKNOWN);
                a.declare_local(&d.name,ty,true)?;
            }
            StmtKind::Return(Some(x)) | StmtKind::Call(x) | StmtKind::Yield(x) | StmtKind::Throw(x) => scan_expr(a,x)?,
            StmtKind::Assign{target,value,..} => { scan_expr(a,target)?; scan_expr(a,value)?; }
            StmtKind::Print(args) => for e in &args.values { scan_expr(a,e)?; },
            StmtKind::If{branches,else_body} => {
                for b in branches { scan_expr(a,&b.condition)?; scoped(a,None,&b.body)?; }
                scoped(a,None,else_body)?;
            }
            StmtKind::While{condition,body} => { scan_expr(a,condition)?; scoped(a,None,body)?; }
            StmtKind::For{name,start,end,step,body} => {
                for e in [Some(start),Some(end),step.as_ref()].into_iter().flatten() { scan_expr(a,e)?; }
                scoped(a,Some((name,Type::Int)),body)?;
            }
            StmtKind::ForIn{name,iterable,body} => {
                scan_expr(a,iterable)?;
                let ty=match a.expression(iterable,false,None).ok().map(|e|e.ty) {
                    Some(Type::Array(t,_) | Type::Set(t) | Type::Stream(t))=>*t,
                    Some(Type::Bytes)=>Type::Byte,
                    _=>UNKNOWN,
                };
                scoped(a,Some((name,ty)),body)?;
            }
            StmtKind::Try{body,catches,finally} => {
                scoped(a,None,body)?;
                for c in catches { scoped(a,Some((&c.name,c.ty.clone().unwrap_or(UNKNOWN))),&c.body)?; }
                if let Some(b)=finally { scoped(a,None,b)?; }
            }
            StmtKind::With{name,resource,body} => {
                scan_expr(a,resource)?;
                let ty=a.expression(resource,false,None).ok().map(|e|e.ty).unwrap_or(UNKNOWN);
                scoped(a,Some((name,ty)),body)?;
            }
            StmtKind::Switch{target,cases,fallback} => {
                scan_expr(a,target)?;
                for c in cases {
                    for e in &c.candidates {scan_expr(a,e)?;}
                    scoped(a,None,&c.body)?;
                }
                scoped(a,None,fallback)?;
            }
            StmtKind::Return(None)|StmtKind::Break|StmtKind::Continue => {}
        }
    }
    Ok(())
}

fn scan_expr(a:&Analyzer<'_, '_>,e:&Expr)->Result<(),Diagnostic>{
    let scan=|v:&Expr| scan_expr(a,v);
    match &e.kind{
        ExprKind::Call{target,args} => {
            scan(target)?;
            for v in &args.values {scan(v)?;}
            let base=match &target.kind {
                ExprKind::Index{target,..}=>target.as_ref(),
                _=>target,
            };
            let named=match &base.kind {
                ExprKind::Name(n) if a.resolve(n)?.is_none()=>Some((None,n)),
                ExprKind::Member{target,name}=>match &target.kind {
                    ExprKind::Name(q) if a.resolve(q)?.is_none() && a.world.is_import(a.module,q) => Some((Some(q),name)),
                    _=>None,
                },
                _=>None,
            };
            if let Some((q,n))=named {
                let bounded_struct=matches!(a.world.type_named(a.module,q,n),Some(Type::Struct(id)) if a.world.contracts.bounds.contains_key(&(id.module,id.item)));
                let bounded_function=a.world.candidates(a.module,q,n).ok().is_some_and(|mut fs| fs.any(|f|f.ast.constraints.iter().any(Option::is_some)));
                if bounded_struct || bounded_function {a.expression(e,false,None)?;}
            }
        }
        ExprKind::Index{target,indices,..}=>{scan(target)?; for v in indices {scan(v)?;}}
        ExprKind::Member{target,..}|ExprKind::Unary(_,target)=>scan(target)?,
        ExprKind::Binary(_,x,y)=>{scan(x)?;scan(y)?;}
        ExprKind::Array(es)=>for x in es{scan(x)?;},
        ExprKind::Braces(es)=>for (k,v) in es{scan(k)?;if let Some(v)=v{scan(v)?;}},
        ExprKind::Interpolated(ps)=>for p in ps{if let InterpolationPart::Value{expr,..}=p{scan(expr)?;}},
        _=>{}
    }
    Ok(())
}
