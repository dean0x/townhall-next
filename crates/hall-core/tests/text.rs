//! Text of others can not hide a sign or act on the terminal.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use hall_core::text::{OptionId, escape};

#[test]
fn options_after_z_have_two_letters_and_keep_their_order() {
    for (index, letters) in [
        (0, "A"),
        (25, "Z"),
        (26, "AA"),
        (39, "AN"),
        (51, "AZ"),
        (52, "BA"),
        (701, "ZZ"),
    ] {
        let id = OptionId::new(index).unwrap();
        assert_eq!(id.to_string(), letters);
        assert_eq!(OptionId::parse(letters), Some(id));
    }
    assert_eq!(OptionId::new(702), None);
    let all: Vec<_> = (0..702)
        .map(|index| OptionId::new(index).unwrap())
        .collect();
    assert!(all.is_sorted_by(|a, b| a < b));
}

#[test]
fn forty_options_never_use_the_template_word() {
    assert!((0..40).all(|index| OptionId::new(index).unwrap().to_string() != "ID"));
}

#[test]
fn an_option_is_only_one_or_two_capital_letters() {
    for wrong in ["", "a", "1", "É", "Aa", "aA", "A1", " A", "A ", "AAA"] {
        assert_eq!(OptionId::parse(wrong), None, "{wrong:?}");
    }
    let saved = toml::from_str::<BTreeMap<OptionId, i16>>("AA = 3\nZ = 2\nA = 1").unwrap();
    assert!(saved.into_values().eq([1, 2, 3]));
    assert!(toml::from_str::<BTreeMap<OptionId, i16>>("Aa = 1").is_err());
}

#[test]
fn control_signs_and_line_breaks_show_as_codes() {
    assert_eq!(
        escape("a\u{1b}[2Jb\r\n\tc\u{9b}"),
        "a\\u{1b}[2Jb\\u{d}\\u{a}\\u{9}c\\u{9b}"
    );
}

#[test]
fn hidden_signs_show_as_codes() {
    for code in [
        0x00ad, 0x034f, 0x061c, 0x115f, 0x1160, 0x17b4, 0x17b5, 0x180b, 0x180f, 0x200b, 0x200e,
        0x2028, 0x2029, 0x202e, 0x2060, 0x206f, 0x3164, 0xfe00, 0xfe0d, 0xfeff, 0xffa0, 0xfff0,
        0xfffb, 0x1bca0, 0x1d17a, 0xe0000, 0xe0fff,
    ] {
        let text = format!("a{}b", char::from_u32(code).unwrap());
        assert_eq!(escape(&text), format!("a\\u{{{code:x}}}b"));
    }
}

#[test]
fn joiners_and_variation_selectors_need_visible_context() {
    for valid in [
        "👩🏽\u{200d}🚀",
        "🏳\u{fe0f}\u{200d}🌈",
        "ب\u{200c}ت",
        "ܒ\u{200d}ܓ",
        "क\u{200d}ख",
        "অ\u{200c}আ",
        "क्\u{200d}ष",
        "ශ්\u{200d}ර",
        "র\u{200d}্য",
        "ᠠ\u{200d}ᠡ",
        "1\u{fe0e}#\u{fe0f}*\u{fe0e}",
    ] {
        assert_eq!(escape(valid), valid);
    }
    for (text, wanted) in [
        ("a\u{200d}b", "a\\u{200d}b"),
        ("👩\u{200d}", "👩\\u{200d}"),
        ("👩\u{200d}🏽", "👩\\u{200d}🏽"),
        ("ب\u{200c}\u{200d}ت", "ب\\u{200c}\\u{200d}ت"),
        ("ك\u{200c}ܒ", "ك\\u{200c}ܒ"),
        ("क\u{200d}অ", "क\\u{200d}অ"),
        ("ा\u{200d}ख", "ा\\u{200d}ख"),
        ("A\u{fe0f}", "A\\u{fe0f}"),
        ("1\u{fe0e}\u{fe0f}", "1\u{fe0e}\\u{fe0f}"),
    ] {
        assert_eq!(escape(text), wanted);
    }
}
