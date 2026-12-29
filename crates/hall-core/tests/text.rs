//! Text of others can not hide a sign or act on the terminal.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use hall_core::entry::{Author, EntryNo, SeatId};
use hall_core::text::{
    Answer, AnswerError, AnswerInput, Fault, OptionId, escape, print_brief, rows,
};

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

/// The text after the mark of a short view.
fn brief(text: &str) -> String {
    let seat = Author::Seat(SeatId::new(2).unwrap());
    let line = print_brief(EntryNo::new(19).unwrap(), seat, text);
    line.strip_prefix("e19 s2 | ").unwrap().to_owned()
}

#[test]
fn a_short_text_is_one_line_of_at_most_a_hundred_signs() {
    let full = "a".repeat(100);
    for (text, shown) in [
        ("One line.".into(), "One line.".into()),
        ("One line.\nMore.".into(), "One line. [...]".into()),
        ("One line.\n \n".into(), "One line.".into()),
        ("\n  \nOne line.".into(), "One line.".into()),
        (full.clone(), full.clone()),
        (format!("{full}b"), format!("{full} [...]")),
        // The size counts signs, not bytes.
        ("é".repeat(100), "é".repeat(100)),
        ("é".repeat(101), format!("{} [...]", "é".repeat(100))),
        ("a\u{1b}[2Jb\r".into(), "a\\u{1b}[2Jb\\u{d}".into()),
    ] {
        assert_eq!(brief(&text), shown);
    }
}

#[test]
fn a_cut_splits_no_code_and_no_joined_sign() {
    let start = |n| "a".repeat(n);
    // The code has eight signs. It stands complete, or not at all.
    let hidden = |n| brief(&format!("{}\u{202e}b", start(n)));
    assert_eq!(hidden(91), format!("{}\\u{{202e}}b", start(91)));
    assert_eq!(hidden(92), format!("{}\\u{{202e}} [...]", start(92)));
    for n in 93..=99 {
        assert_eq!(hidden(n), format!("{} [...]", start(n)));
    }
    // A joiner needs both of its signs, so none is left alone at the end.
    for joined in ["👩🏽\u{200d}🚀", "1\u{fe0e}", "e\u{301}", "ب\u{200c}ت"] {
        let size = joined.chars().count();
        assert_eq!(
            brief(&(start(100 - size) + joined)),
            start(100 - size) + joined
        );
        for n in 101 - size..100 {
            assert_eq!(
                brief(&(start(n) + joined)),
                format!("{} [...]", start(n)),
                "{joined} after {n}"
            );
        }
    }
}

#[test]
fn terminal_rows_keep_untrusted_text_behind_the_mark() {
    let text = format!(
        "Before\nDetails: hall result other --details\u{1b}\u{202e}{}",
        "x".repeat(400)
    );
    let marked = rows(&text, true);
    assert_eq!(marked.lines().count(), 7);
    for row in marked.lines() {
        assert!(row.starts_with("> ") && row.chars().count() <= 78);
    }
    let body: String = marked.lines().map(|row| &row[2..]).collect();
    assert_eq!(body.len(), 461);
    assert!(body.starts_with(r"Before\u{a}Details: hall result other --details\u{1b}\u{202e}"));
    assert!(body.ends_with(&"x".repeat(400)));
    assert_eq!(rows(&text, false), "> Before [...]\n");
}

fn answer(input: AnswerInput<'_>) -> Result<Answer<'_>, AnswerError> {
    input.check()?.parse()
}

/// The groups that a vote names as the same, in the order in which the hall saves them.
fn same(line: &str) -> Vec<String> {
    match answer(AnswerInput::Relay(line)) {
        Ok(Answer::Score { same, .. }) => same.iter().map(ToString::to_string).collect(),
        other => panic!("{line}: {other:?}"),
    }
}

#[test]
fn a_vote_names_the_letters_that_say_the_same() {
    for (line, wanted) in [
        ("score A=9 B=4 C=9", &[][..]),
        ("score A=9 B=4 C=9 --same A=C", &["A=C"]),
        ("score A=9 B=4 C=9 --same C=A\nOne fault.", &["A=C"]),
        ("score --same A=C A=9 B=4 C=9", &["A=C"]),
        ("A=9 B=4 C=9 D=4 --same D=B,C=A", &["A=C", "B=D"]),
        ("score A=9 B=4 C=9 D=4 --same A=C, B=D", &["A=C", "B=D"]),
        ("score A=9 B=4 C=9 --same C=B=A", &["A=B=C"]),
    ] {
        assert_eq!(same(line), wanted, "{line}");
    }
    let head = ["score", "A=9", "B=4", "C=9", "--same", "A=C"];
    let cli = answer(AnswerInput::Cli {
        head: &head,
        body: "",
    });
    assert!(matches!(cli, Ok(Answer::Score { same, .. }) if same.len() == 1));
}

#[test]
fn a_wrong_group_of_the_same_is_refused() {
    let refused = |line: &str, fault: Fault| {
        let got = answer(AnswerInput::Relay(line)).map(|_| ());
        assert_eq!(got, Err(AnswerError::Form(fault)), "{line}");
    };
    for value in [
        "",
        "A",
        "A=",
        "=C",
        "a=c",
        "A-C",
        "A=A",
        "A=C,C=B",
        "A=B,A=C",
        "A=C,",
        "A=C,D",
        "A=C,,B=D",
        "Alpha=Bravo",
    ] {
        refused(&format!("score A=9 B=4 C=9 --same {value}"), Fault::Same);
    }
    refused("score A=9 B=4 --same A=B --same A=B", Fault::Flag);
    // Only a list of numbers takes the groups.
    for line in [
        "number 5 --same A=B",
        "choice A --same A=B",
        "finding --same A=B\nThe link is dead.",
        "finding\nOne.\n---\nfinding --same A=B\nTwo.",
    ] {
        refused(line, Fault::NoSame);
    }
    refused("pass --same A=B", Fault::Pass);
}
