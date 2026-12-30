use super::*;

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    if op == Operation::TextJoin {
        let parts = args.get(0);
        let Object::Array(array) = &*parts else {
            return Err(VALUE_ERROR);
        };
        return Ok(text(join(&array.elements, &args.text(1))?));
    }

    let input = args.text(0);
    Ok(match op {
        Operation::TextSplit => {
            let separator = args.text(1);
            if separator.is_empty() {
                return Err(VALUE_ERROR);
            }
            let values: Vec<_> = input
                .split(&*separator)
                .map(|part| managed(Object::Text(part.into())))
                .collect();
            let len = values.len();
            Array::from_elements(
                values,
                vec![len],
                StorageKind::Reference.element().as_leaf(),
            )
        }
        Operation::TextTrim => text(input.trim()),
        Operation::TextReplace => {
            let old = args.text(1);
            if old.is_empty() {
                return Err(VALUE_ERROR);
            }
            let new = args.text(2);
            let mut result = String::new();
            let mut tail = 0;
            for (at, matched) in input.match_indices(&*old) {
                append(&mut result, &input[tail..at], &new)?;
                tail = at + matched.len();
            }
            append(&mut result, &input[tail..], "")?;
            text(result)
        }
        Operation::TextFind => optional(
            input
                .find(&*args.text(1))
                .map(|at| Value::Word(input[..at].chars().count() as Word)),
        ),
        Operation::TextStartsWith => Word::from(input.starts_with(&*args.text(1))),
        Operation::TextEndsWith => Word::from(input.ends_with(&*args.text(1))),
        Operation::TextUpper => text(input.to_uppercase()),
        Operation::TextLower => text(input.to_lowercase()),
        _ => return Err(VALUE_ERROR),
    })
}

fn join(parts: &[Value], separator: &str) -> Result<String, i32> {
    let mut result = String::new();
    for (i, item) in parts.iter().enumerate() {
        let Value::Ref(value) = item else {
            return Err(VALUE_ERROR);
        };
        let value = value.borrow();
        let Object::Text(part) = &*value else {
            return Err(VALUE_ERROR);
        };
        append(&mut result, if i == 0 { "" } else { separator }, part)?;
    }
    Ok(result)
}

// Joins and replacements may repeat a large argument many times.
pub(super) fn append(result: &mut String, first: &str, second: &str) -> Result<(), i32> {
    let additional = first.len().checked_add(second.len()).ok_or(SIZE_OVERFLOW)?;
    result.try_reserve(additional).map_err(|_| SIZE_OVERFLOW)?;
    result.push_str(first);
    result.push_str(second);
    Ok(())
}
