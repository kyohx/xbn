//! Shared by normal CI and the subprocess fuzz/replay driver. No public lexer API.
use crate::lexer::{Kind, Token, lex, lex_for_format};
use crate::limits::Limit;
use crate::{Diagnostic, format_source, parse};

fn diagnostic(source: &str, error: &Diagnostic) {
    for span in std::iter::once(error.span).chain(error.related) {
        assert!(
            span.start <= span.end && span.end <= source.len(),
            "{error:?}"
        );
        assert!(source.is_char_boundary(span.start), "{error:?}");
        assert!(source.is_char_boundary(span.end), "{error:?}");
    }
}

fn tokens<'a>(source: &'a str, tokens: &[Token]) -> Vec<(Kind, &'a str)> {
    tokens
        .iter()
        .filter(|token| token.kind != Kind::Eof)
        .map(|token| (token.kind, &source[token.span.start..token.span.end]))
        .collect()
}

fn check(source: &str) {
    for result in [lex(source), lex_for_format(source)] {
        match result {
            Ok(items) => {
                for token in items {
                    assert!(token.span.start <= token.span.end && token.span.end <= source.len());
                    assert!(source.is_char_boundary(token.span.start));
                    assert!(source.is_char_boundary(token.span.end));
                }
            }
            Err(error) => diagnostic(source, &error),
        }
    }
    let parsed = parse(source);
    if let Err(error) = &parsed {
        diagnostic(source, error);
    }
    match format_source(source) {
        Err(error) => {
            diagnostic(source, &error);
            assert!(
                parsed.is_err() || error.limit == Some(Limit::FormattedBytes),
                "{error:?}"
            );
        }
        Ok(formatted) => {
            assert!(parsed.is_ok());
            parse(&formatted).expect("formatted source must parse");
            assert_eq!(
                format_source(&formatted).unwrap(),
                formatted,
                "formatting must be idempotent"
            );
            // Check both logical newlines and preserved comment/literal contents.
            assert_eq!(
                tokens(source, &lex(source).unwrap()),
                tokens(&formatted, &lex(&formatted).unwrap())
            );
            assert_eq!(
                tokens(source, &lex_for_format(source).unwrap()),
                tokens(&formatted, &lex_for_format(&formatted).unwrap())
            );
        }
    }
}

const SEEDS: &[&str] = &[
    "import string\nimport .sample\nimport /* module */ .other\n",
    "import ..sample\nimport .\nimport\n",
    "",
    "let x = 1\r\n",
    "pub interface Named\nfunc name() -> str\nendinterface\nstruct S implements Named\nendstruct\n",
    "pub interface Sink[T]\nfunc put(value: T)\nendinterface\nstruct S implements Sink[int], api.Sink[str[]]\nendstruct\nfunc send[T, S: Sink[T]](sink: S, value: T)\nsink.put(value)\nendfunc\n",
    "let x = (",
    "struct Pair[T]\nfirst: T\nsecond: T = first\nitems: T[] = [first, second]\nendstruct\n",
    "'日本語\r\n",
    "let x = b\"\\xff\"\n",
    include_str!("../../../tests/fixtures/fuzz/literals.xbn"),
    include_str!("../../../tests/fixtures/fuzz/control.xbn"),
    include_str!("../../../tests/fixtures/fuzz/types.xbn"),
    include_str!("../../../tests/fixtures/fuzz/incomplete.xbn"),
];

#[test]
fn corpus_and_deterministic_mutations() {
    for seed in SEEDS {
        check(seed);
    }
    let fragments = [
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        "f\"",
        "\"",
        "/*",
        "*/",
        "'",
        "\r\n",
        "日本語",
        "**",
        "??",
        "elseif",
        "continue",
        "\\u{",
        "\0",
    ];
    let mut state = 63u64;
    for _ in 0..512 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let seed = SEEDS[(state as usize >> 8) % SEEDS.len()];
        let mut chars: Vec<char> = seed.chars().collect();
        let position = (state as usize >> 16) % (chars.len() + 1);
        if state & 1 == 0 && position < chars.len() {
            chars.remove(position);
        } else {
            chars.splice(
                position..position,
                fragments[(state as usize >> 24) % fragments.len()].chars(),
            );
        }
        check(&chars.iter().collect::<String>());
    }
}

#[test]
#[ignore = "subprocess entry point for scripts/fuzz-syntax.py"]
fn replay() {
    let path = std::env::var_os("XBN_FUZZ_INPUT").expect("set XBN_FUZZ_INPUT");
    let source = std::fs::read_to_string(path).unwrap();
    check(&source);
}
