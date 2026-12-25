use super::*;
use std::collections::BTreeSet;
use std::io::Cursor;

#[test]
fn help_parser_and_process_list_the_same_commands() {
    let help = help();
    let visible: Vec<_> = help
        .lines()
        .filter_map(|line| {
            line.strip_prefix("  hall ")?
                .split_ascii_whitespace()
                .next()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(visible.len(), SPECS.len());
    assert_eq!(visible[..4], ["join", "next", "read", "say"]);
    let mut commands: BTreeSet<_> = visible.into_iter().collect();
    assert!(commands.remove("help"));
    assert_eq!(commands, door::command_names());
    for spec in SPECS {
        let args = [spec.word, "--not-a-flag"].map(OsString::from);
        let (answer, _) = parse(&args, &mut io::empty(), false);
        assert!(
            answer
                .err()
                .is_some_and(|error| error.text.contains(&format!("Use: hall {}", spec.word)))
        );
    }
}

#[test]
fn text_answers_refuse_terminal_input_without_reading() {
    let mut unreadable = Cursor::new(b"This should not be read.");
    assert_eq!(
        body(&mut unreadable, true, &["fact"]).err().as_deref(),
        Some("Put the answer text on standard input. Use a pipe or a here-document.")
    );
    assert_eq!(unreadable.position(), 0);
    for head in [&["pass"][..], &["score", "A=5", "B=8"][..]] {
        assert_eq!(body(&mut unreadable, true, head).as_deref(), Ok(""));
        assert_eq!(unreadable.position(), 0);
    }
}

#[test]
fn a_pipe_is_read_for_a_score_but_not_for_a_pass() {
    let mut input = Cursor::new(b"This option costs less.");
    assert_eq!(body(&mut input, false, &["pass"]).as_deref(), Ok(""));
    assert_eq!(input.position(), 0);
    assert_eq!(
        body(&mut input, false, &["score", "A=5", "B=8"]).as_deref(),
        Ok("This option costs less.")
    );
    assert_eq!(input.position(), 23);
}

#[test]
fn standard_input_accepts_one_mebibyte_but_not_one_more_byte() {
    let exact = vec![b'x'; 1_048_576];
    let longer = vec![b'x'; 1_048_577];
    assert!(
        body(&mut exact.as_slice(), false, &["fact"]).is_ok_and(|body| body.len() == 1_048_576)
    );
    let mut input = Cursor::new(&longer);
    assert_eq!(
        body(&mut input, false, &["fact"]).err().as_deref(),
        Some("Standard input is too long.")
    );
    let mut input = Cursor::new(vec![b'x'; 1_048_578]);
    assert!(body(&mut input, false, &["fact"]).is_err());
    assert_eq!(input.position(), 1_048_577);
}

#[test]
fn standard_input_refuses_non_utf8() {
    assert_eq!(
        body(&mut [0xff].as_slice(), false, &["fact"])
            .err()
            .as_deref(),
        Some("Standard input is not UTF-8.")
    );
}

#[test]
fn default_open_width_is_five_and_seats_are_a_format_value() {
    let args = ["open", "decision", "Where?", "--seats", "2"].map(OsString::from);
    let (result, _) = parse(&args, &mut io::empty(), false);
    assert!(matches!(
        result,
        Ok(Some(Command::Open {
            width: 5,
            seats: 2,
            ..
        }))
    ));
}
