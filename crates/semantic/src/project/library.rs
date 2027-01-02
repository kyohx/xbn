//! Bridge separately compiled declarations to the ordinary nominal type checker.
//! The linker sees only named C ABI bridges; local function IDs never cross an object boundary.
use super::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
pub struct LibraryPlan {
    pub export: Option<String>,
    pub imports: HashMap<usize, String>,
    pub thread_safe_symbols: std::collections::HashSet<String>,
}

#[derive(Debug, Default, Clone)]
pub struct LibraryLinkage {
    pub signature: Option<String>,
    pub imports: BTreeMap<usize, String>,
    pub exports: BTreeMap<usize, String>,
    /// Global cleanup is owned by this exported hook instead of the initializer.
    pub cleanup: Option<FunctionId>,
    /// Paired import hooks in the same order as the startup calls.
    pub lifecycle: Vec<(FunctionId, FunctionId)>,
}

pub fn analyze_linked_project(
    modules: &[Module<'_>],
    order: &[ModuleId],
    testing: bool,
    plan: &LibraryPlan,
) -> Result<(HirProgram, Vec<String>), ProjectDiagnostic> {
    super::analyze_with_libraries(modules, order, testing, plan)
}

pub(super) fn hook(name: &str, kind: &str) -> String {
    xb_abi::library::symbol(name, kind, "", "", 0, 0)
}
pub(super) fn empty(module: ModuleId, n: usize, returns_value: bool) -> HirFunction {
    HirFunction {
        module,
        constructor: None,
        share_signal_cleanup: false,
        statements: vec![],
        local_count: n as u32,
        parameter_count: n,
        managed_parameters: vec![],
        returns_value,
        stream_kind: None,
    }
}
pub(super) fn stub(f: &DeclaredFunction<'_>, arity: usize) -> HirFunction {
    empty(
        f.module,
        arity + usize::from(matches!(f.kind, FunctionKind::Method(_))),
        f.result() != Type::Void,
    )
}

impl World<'_> {
    pub(super) fn library_symbols(
        &self,
        plan: &LibraryPlan,
    ) -> Result<LibraryLinkage, ProjectDiagnostic> {
        let mut linkage = LibraryLinkage::default();
        if plan.imports.is_empty() && plan.export.is_none() {
            return Ok(linkage);
        }
        let map_module = |index: usize, module: &str, out: &mut BTreeMap<usize, String>| {
            let ns = &self.modules[index];
            let mut emit =
                |f: &DeclaredFunction<'_>, k: &str, owner: &str, name: &str, ordinal: usize| {
                    if !f.ast.type_params.is_empty() {
                        return Err(ProjectDiagnostic {
                            module: ModuleId(index),
                            diagnostic: Diagnostic::new(
                                f.ast.name.span,
                                "外部ライブラリの公開 API にジェネリック宣言は指定できません"
                                    .into(),
                            ),
                        });
                    }
                    let direct = matches!(f.kind, FunctionKind::DirectFields);
                    if direct
                        && f.ast
                            .params
                            .iter()
                            .any(|p| p.private && p.default.is_none())
                    {
                        return Ok(());
                    }
                    let visible = f.ast.params.iter().filter(|p| !p.private).count();
                    for arity in std::iter::once(f.ast.params.len())
                        .chain(f.wrapper_arities())
                        .filter(|arity| !direct || *arity <= visible)
                    {
                        let id = f.call_id(arity);
                        out.insert(
                            id.0,
                            xb_abi::library::symbol(module, k, owner, name, ordinal, arity),
                        );
                    }
                    Ok(())
                };
            for (name, sym) in &ns.symbols {
                let Symbol::Functions(group) = sym else {
                    continue;
                };
                for (ordinal, f) in group
                    .iter()
                    .map(|&i| &self.functions[i])
                    .filter(|f| f.ast.public)
                    .enumerate()
                {
                    emit(f, "f", "", name, ordinal)?;
                }
            }
            for ty in ns.types.values() {
                let (Type::Struct(owner) | Type::NativeReference(owner)) = ty else {
                    continue;
                };
                if owner.module != index {
                    continue;
                }
                let info = &self.structs[&(index, owner.item)];
                if !info.public {
                    continue;
                }
                if let Some(ctor) = info.explicit.or(info.constructor) {
                    emit(&self.functions[ctor], "c", &owner.name, "", 0)?;
                }
                for (name, group) in &info.methods {
                    for (ordinal, f) in group
                        .iter()
                        .map(|&i| &self.functions[i])
                        .filter(|f| !f.ast.private)
                        .enumerate()
                    {
                        emit(f, "m", &owner.name, name, ordinal)?;
                    }
                }
            }
            Ok(())
        };
        for (&id, name) in &plan.imports {
            map_module(id, name, &mut linkage.imports)?;
        }
        if let Some(name) = &plan.export {
            map_module(0, name, &mut linkage.exports)?;
        }
        Ok(linkage)
    }
}
