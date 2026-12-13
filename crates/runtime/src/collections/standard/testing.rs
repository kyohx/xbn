use super::*;
use xb_abi::{ExceptionKind, PRINT_OPTIONAL, PRINT_TEXT};

pub(super) fn failure(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    let (default, detail) = match op {
        Operation::AssertFailure => ("アサーションに失敗しました", None),
        Operation::AssertEqualFailure => {
            let actual = describe(args.word(1), args.word(2))?;
            let expected = describe(args.word(3), args.word(4))?;
            (
                "値が一致しません",
                Some(format!("実際値: {actual}、期待値: {expected}")),
            )
        }
        Operation::AssertThrowsFailure => {
            let expected = exception_name(args.word(1))?;
            let actual = if args.word(2) == 0 {
                "例外なし"
            } else {
                exception_name(args.word(2))?
            };
            (
                "期待した例外が送出されませんでした",
                Some(format!("期待した例外型: {expected}、実際: {actual}")),
            )
        }
        _ => return Err(VALUE_ERROR),
    };
    let mut message = if args.word(0) == 0 {
        default.to_owned()
    } else {
        let optional = args.get(0);
        let Object::Optional(Value::Ref(value)) = &*optional else {
            return Err(VALUE_ERROR);
        };
        let value = value.borrow();
        let Object::Text(message) = &*value else {
            return Err(VALUE_ERROR);
        };
        message.as_str().to_owned()
    };
    if let Some(detail) = detail {
        if !message.is_empty() {
            message.push_str("（");
            message.push_str(&detail);
            message.push('）');
        } else {
            message = detail;
        }
    }
    Ok(exceptions::exception_value(
        ExceptionKind::AssertionError,
        message,
    ))
}

fn exception_name(word: Word) -> Result<&'static str, i32> {
    ExceptionKind::ALL
        .into_iter()
        .find(|kind| *kind as Word == word)
        .map(ExceptionKind::name)
        .ok_or(VALUE_ERROR)
}

fn describe(tag: Word, word: Word) -> Result<String, i32> {
    if tag == PRINT_TEXT {
        let payload = unsafe { object_at(&word) }.borrow();
        let Object::Text(text) = &*payload else {
            return Err(VALUE_ERROR);
        };
        return Ok(format!("{:?}", text.as_str()));
    }
    if tag == PRINT_OPTIONAL + PRINT_TEXT && word != 0 {
        let payload = unsafe { object_at(&word) }.borrow();
        let Object::Optional(value) = &*payload else {
            return Err(VALUE_ERROR);
        };
        return describe(PRINT_TEXT, value.borrowed_word());
    }
    let mut output = Vec::new();
    unsafe { print_value(&mut output, tag, word) }?;
    String::from_utf8(output).map_err(|_| VALUE_ERROR)
}
