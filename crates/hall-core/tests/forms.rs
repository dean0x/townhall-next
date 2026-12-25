//! The forms of words and act codes in a text.

use hall_core::entry::SeatId;
use hall_core::integrity::{Form, forms};

fn found(text: &str) -> Vec<(String, Form)> {
    forms(text)
        .map(|(id, form, _)| (id.as_str().to_owned(), form))
        .collect()
}

#[test]
fn a_text_names_each_form_that_it_holds() {
    let seat = SeatId::new(3);
    assert!(seat.is_some());
    for (text, expected) in [
        ("use tabcd-s3-01234567 now", Form::Word(seat)),
        ("(tabcd-s3-01234567)", Form::Word(seat)),
        ("--lead=tabcd-lead-zyxwvtsr", Form::Word(None)),
        ("hall say tabcd-s3-1.2-o0.4-01234567 fact", Form::Act),
        ("é tabcd-s3-1.2-o0.4-01234567é", Form::Act),
    ] {
        assert_eq!(found(text), [("tabcd".to_owned(), expected)], "{text}");
    }
    let both = found("tabcd-s3-01234567 tefgh-lead-01234567");
    assert_eq!(both.len(), 2, "{both:?}");
}

#[test]
fn a_part_of_a_form_is_only_text() {
    for text in [
        "tabcd",
        "tabcd-s3",
        "tabcd-s3-0123456",
        "tabcd-s3-0123456i",
        "tabcd-s0-01234567",
        "tabcd-x3-01234567",
        "tabcd-lead-1.2-o0.4-01234567",
        "tabcd-s3-1.2-o0.4-0123456",
        "tabcd-s3-1.2-0.4-01234567",
        "tabcd-s3-1.-o0.4-01234567",
        "tabcd-s3-12-o0.4-01234567",
    ] {
        assert_eq!(found(text), [], "{text}");
    }
}
