use super::*;

pub(super) struct Arguments {
    pub values: Vec<HirExpr>,
    converted: Vec<bool>,
}

pub(super) struct Match<T> {
    pub candidate: T,
    pub arguments: Arguments,
    pub arity: usize,
}

impl Analyzer<'_, '_> {
    // Callers filter candidates by arity before checking the supplied arguments.
    pub(super) fn check_arguments(
        &self,
        args: &[Expr],
        parameters: impl IntoIterator<Item = Type>,
    ) -> Result<Arguments, Diagnostic> {
        let mut values = Vec::with_capacity(args.len());
        let mut converted = Vec::with_capacity(args.len());
        for (index, (arg, ty)) in args.iter().zip(parameters).enumerate() {
            generics::validate(&ty, arg.span)?;
            let mut value = self.expression(arg, false, Some(&ty))?;
            converted.push(value.ty != ty);
            promote(&mut value, &ty);
            require_type(&value, &ty)
                .map_err(|error| error.in_context(format!("{} 番目の引数", index + 1)))?;
            values.push(value);
        }
        Ok(Arguments { values, converted })
    }
}

/// Keep a sole candidate's diagnostic; competing candidates report no match or ambiguity.
pub(super) fn resolve<C, T>(
    candidates: impl IntoIterator<Item = C>,
    mut check: impl FnMut(C) -> Result<Match<T>, Diagnostic>,
    no_match: impl FnOnce() -> Diagnostic,
    ambiguous_span: Span,
) -> Result<Match<T>, Diagnostic> {
    let mut candidates = candidates.into_iter().peekable();
    let Some(first) = candidates.next() else {
        return Err(no_match());
    };
    if candidates.peek().is_none() {
        return check(first);
    }
    let mut rejected = Vec::new();
    let mut matching: Vec<_> = std::iter::once(first)
        .chain(candidates)
        .filter_map(|candidate| match check(candidate) {
            Ok(candidate) => Some(candidate),
            Err(error) => {
                rejected.push(error);
                None
            }
        })
        .collect();
    let mut best = matching.iter().enumerate().filter(|(index, candidate)| {
        !matching
            .iter()
            .enumerate()
            .any(|(other_index, other)| other_index != *index && preferred(other, candidate))
    });
    let Some((index, _)) = best.next() else {
        // A bad name in a nested call may have made every outer candidate fail.
        // Keep its caret and positional fix only if all candidates agree exactly.
        if let Some(first) = rejected.first()
            && first.argument_name.is_some()
            && rejected.iter().all(|other| other == first)
        {
            return Err(rejected.swap_remove(0));
        }
        let details = rejected
            .iter()
            .map(|error| format!("  - {}", error.message))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(no_match().with_hint(format!(
            "呼び出し先の候補ごとに、次の不一致を確認してください。\n{details}"
        )));
    };
    if best.next().is_some() {
        return Err(ambiguous(ambiguous_span));
    }
    Ok(matching.swap_remove(index))
}

fn preferred<T>(lhs: &Match<T>, rhs: &Match<T>) -> bool {
    let lhs_ranks = &lhs.arguments.converted;
    let rhs_ranks = &rhs.arguments.converted;
    if lhs_ranks == rhs_ranks {
        return lhs.arity < rhs.arity;
    }
    lhs_ranks
        .iter()
        .zip(rhs_ranks)
        .all(|(&lhs, &rhs)| !lhs || rhs)
}
