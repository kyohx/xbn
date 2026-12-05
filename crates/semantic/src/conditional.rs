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
            outcomes.push((facts, flow::can_fall_through(&body)));
            checked.push(HirIfBranch { condition, body });
        }
        let else_body = self.block(else_body)?;
        let mut tail_falls = flow::can_fall_through(&else_body);
        let mut result = self.facts.borrow().clone();
        // Merge from the last branch, exactly as nested if/else would, without
        // constructing a recursive HIR chain or repeatedly walking its suffix.
        for (branch, (facts, falls)) in checked.iter().zip(outcomes).rev() {
            let known = flow::known_bool(&branch.condition);
            result = match known {
                Some(true) => facts,
                Some(false) => result,
                None => match (falls, tail_falls) {
                    (true, true) => optional::intersect(facts, &result),
                    (true, false) => facts,
                    (false, true) => result,
                    (false, false) => optional::Facts::new(),
                },
            };
            tail_falls = match known {
                Some(true) => falls,
                Some(false) => tail_falls,
                None => falls || tail_falls,
            };
        }
        self.facts.replace(result);
        Ok(HirStmt::If {
            branches: checked,
            else_body,
        })
    }
}
