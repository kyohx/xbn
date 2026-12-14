use super::*;

#[test]
fn styles_follow_spelling_not_just_field_position() {
    for spec in ["04d", ">20", ".3e", "04d", "04d", "<0", ">00000001", ".2f"] {
        for field in [0, 7, 8, 9] {
            assert_eq!(
                format!("{:?}", parsed_style(spec, field)),
                format!("{:?}", Style::parse(spec))
            );
        }
    }
    assert!(parsed_style(">2", 1).is_some());
    assert!(parsed_style(">2\0", 1).is_none());
    assert!(parsed_style(">10001", 1).is_none());
    assert!(matches!(
        parsed_style(">2", 1),
        Some(Style::Align {
            width: 2,
            right: true
        })
    ));
}

#[test]
fn layout_misses_validate_the_whole_input_and_preserve_the_previous_entry() {
    let mut out = Vec::new();
    render_debug(&String::from("i"), &mut out, 42).unwrap();
    for invalid in ["", "i!", "[i", "{Point:x:[i},", "?z"] {
        assert_eq!(render_debug(invalid, &mut out, 42), Err(VALUE_ERROR));
    }
    DEBUG_LAYOUT.with_borrow(|slot| assert_eq!(slot.as_ref().unwrap().0, "i"));
    render_debug("i", &mut out, -5).unwrap();
    render_debug("_", &mut out, 0).unwrap();
    assert_eq!(out, b"42-5...");
}

#[test]
fn nested_names_are_byte_ranges_in_the_full_layout() {
    let input = "[{外:表示:{Label:値:s},ok:b}]";
    let Layout::Array(inner) = Layout::complete(input).unwrap() else {
        panic!()
    };
    let Layout::Record(outer, fields) = *inner else {
        panic!()
    };
    assert_eq!(&input[outer], "外");
    assert_eq!(&input[fields[0].0.clone()], "表示");
    let Layout::Record(inner, entries) = &fields[0].1 else {
        panic!()
    };
    assert_eq!(&input[inner.clone()], "Label");
    assert_eq!(&input[entries[0].0.clone()], "値");
    assert_eq!(&input[fields[1].0.clone()], "ok");
}
