use xb_syntax::IfBranch;

use super::*;

impl Analyzer<'_, '_> {
    pub(super) fn if_statement(
        &mut self,
        branches: &[IfBranch],
        else_body: &[Stmt],
    ) -> Result<HirStmt, Diagnostic> {
        let mut checked = Vec::with_capacity(branches.len());
        let mut outcomes = Vec::with_capacity(branches.len());
        for branch in branches {
            let condition = self.typed(&branch.condition, Type::Bool)?;
            let (yes, no) = self.condition_facts(&branch.condition)?;
            self.facts.replace(yes);
            let body = self.block(&branch.body)?;
            let facts = self.facts.replace(no);
            outcomes.push((facts, flow::can_fall_through(&body, self.world.checks)));
            checked.push(HirIfBranch { condition, body });
        }
        let else_body = self.block(else_body)?;
        let mut tail_falls = flow::can_fall_through(&else_body, self.world.checks);
        let mut result = self.facts.borrow().clone();
        // Merge from the last branch, exactly as nested if/else would, without
        // constructing a recursive HIR chain or repeatedly walking its suffix.
        for (branch, (facts, falls)) in checked.iter().zip(outcomes).rev() {
            let known = flow::known_bool(&branch.condition, self.world.checks);
            (result, tail_falls) = merge_branch(known, (facts, falls), (result, tail_falls));
        }
        self.facts.replace(result);
        Ok(HirStmt::If {
            branches: checked,
            else_body,
        })
    }
}

/// Join exactly the paths that can continue after an if/elseif/else.
/// The symbolic forwarding check and ordinary lowering use the same rule.
pub(super) fn merge_branch(
    known: Option<bool>,
    yes: (optional::Facts, bool),
    no: (optional::Facts, bool),
) -> (optional::Facts, bool) {
    match known {
        Some(true) => yes,
        Some(false) => no,
        None => match (yes.1, no.1) {
            (true, true) => (optional::intersect(yes.0, &no.0), true),
            (true, false) => yes,
            (false, true) => no,
            (false, false) => (optional::Facts::new(), false),
        },
    }
}
