//! The rules ask what a text is for. They never ask for the name of a format, a step, a role or a
//! kind. So no literal in the source is equal to such a name.
#![cfg(test)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use hall_core::format::{Form, Format, Step};

/// Words of the format language that are also a name in a file.
const LANGUAGE: [&str; 4] = ["answer", "vote", "score", "number"];

/// A part of the source: the content of a literal, or one other sign.
#[derive(Debug, PartialEq)]
enum Part {
    Literal(String),
    Sign(char),
}

/// Read the source without its comments and spaces. A sign in quotes is no literal here.
fn parts(source: &str) -> Vec<Part> {
    let mut found = Vec::new();
    let mut rest = source;
    while let Some(sign) = rest.chars().next() {
        let after = &rest[sign.len_utf8()..];
        let hashes = after.len() - after.trim_start_matches('#').len();
        if rest.starts_with("//") {
            rest = rest.split_once('\n').map_or("", |(_, next)| next);
        } else if rest.starts_with("/*") {
            rest = after_block(rest);
        } else if sign == 'r' && after[hashes..].starts_with('"') {
            let end = format!("\"{}", "#".repeat(hashes));
            let (text, next) = after[hashes + 1..].split_once(&end).unwrap();
            found.push(Part::Literal(text.into()));
            rest = next;
        } else if sign == '"' {
            let end = closing(after, '"');
            found.push(Part::Literal(after[..end].into()));
            rest = &after[end + 1..];
        } else if sign == '\'' && (after.starts_with('\\') || after.chars().nth(1) == Some('\'')) {
            rest = &after[closing(after, '\'') + 1..];
        } else {
            if !sign.is_whitespace() {
                found.push(Part::Sign(sign));
            }
            rest = after;
        }
    }
    found
}

/// The place of the closing quote. A sign after a backslash never closes.
fn closing(text: &str, quote: char) -> usize {
    let mut signs = text.char_indices();
    while let Some((at, sign)) = signs.next() {
        if sign == quote {
            return at;
        }
        if sign == '\\' {
            signs.next();
        }
    }
    panic!("A literal has no end.");
}

fn after_block(comment: &str) -> &str {
    let mut depth = 0;
    let mut rest = comment;
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix("/*") {
            depth += 1;
            rest = next;
        } else if let Some(next) = rest.strip_prefix("*/") {
            depth -= 1;
            rest = next;
            if depth == 0 {
                return rest;
            }
        } else {
            rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
        }
    }
    panic!("A comment has no end.");
}

/// The literals of a file, without each item that only a test build has.
fn literals(source: &str) -> Vec<String> {
    let parts = parts(source);
    let mark: Vec<_> = "#[cfg(test)]".chars().map(Part::Sign).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < parts.len() {
        if parts[at..].starts_with(&mark) {
            at += mark.len();
            let mut depth = 0;
            while let Some(part) = parts.get(at) {
                at += 1;
                match part {
                    Part::Sign('{' | '(' | '[') => depth += 1,
                    Part::Sign(sign @ ('}' | ')' | ']')) => {
                        depth -= 1;
                        if depth == 0 && *sign == '}' {
                            break;
                        }
                    }
                    Part::Sign(';' | ',') if depth == 0 => break,
                    _ => (),
                }
            }
        } else {
            if let Part::Literal(text) = &parts[at] {
                found.push(text.clone());
            }
            at += 1;
        }
    }
    found
}

/// Each source file of the two crates, without the files that hold only tests.
fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|end| end == "rs") && !path.ends_with("tests.rs") {
            found.push(path);
        }
    }
}

fn names_of(step: &Step) -> Vec<&str> {
    let mut names = vec![step.name.as_str(), step.who.role.as_str()];
    names.extend(step.show.iter().flatten().map(String::as_str));
    names.extend(step.deal.as_deref());
    for say in &step.say {
        names.push(&say.kind);
        names.extend(say.because.as_ref().map(|because| because.kind.as_str()));
        names.extend(match &say.form {
            Form::Text { to, .. } => to.as_deref(),
            form => form.on(),
        });
    }
    names
}

#[test]
fn no_literal_is_equal_to_a_name_of_a_format() {
    let formats: Vec<_> = Format::names()
        .map(|name| Format::builtin(name).unwrap())
        .collect();
    let mut names = BTreeSet::new();
    for format in &formats {
        names.insert(format.name());
        names.extend(format.roles().keys().map(String::as_str));
        names.extend(format.steps().iter().flat_map(names_of));
    }
    // One name of each sort: a format, a step, a role, and a kind that only `open` makes.
    for name in ["devil", "last_vote", "critic", "position"] {
        assert!(names.contains(name), "{name}");
    }

    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for folder in ["hall-core/src", "hall/src"] {
        sources(&crates.join(folder), &mut files);
    }
    let mut found = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        let file = file.strip_prefix(crates).unwrap().display().to_string();
        let equal = literals(&source)
            .into_iter()
            .filter(|text| names.contains(text.as_str()) && !LANGUAGE.contains(&text.as_str()));
        found.extend(equal.map(|text| (file.clone(), text)));
    }

    // The list of the files, an effect that no file can use yet, a label of a lot, and the kind of
    // a saved record.
    let mut permitted: Vec<_> = Format::names()
        .map(|name| ("hall-core/src/format.rs", name))
        .chain([
            ("hall-core/src/format.rs", "causes"),
            ("hall-core/src/engine.rs", "facts"),
            ("hall-core/src/view.rs", "ruling"),
        ])
        .map(|(file, name)| (file.to_owned(), name.to_owned()))
        .collect();
    found.sort_unstable();
    permitted.sort_unstable();
    assert_eq!(found, permitted);
}

#[test]
fn the_search_reads_each_form_of_a_literal() {
    let source = r##"
        // "comment" and /* "comment" */
        /* "block" /* "inner" */ "block" */
        fn one<'a>(text: &'a str) -> bool { text == "plain" || text == r#"raw "one""# }
        const QUOTE: [char; 3] = ['"', '\'', '\\'];
        const BYTES: &[u8] = b"bytes";
        const SIGN: &str = "a \" b";
        #[cfg(test)]
        mod tests { fn two() { if true { "in a test"; } } }
        #[cfg(test)]
        use crate::{one, two};
        const LAST: &str = "last";
        struct Three { #[cfg(test)] four: Five, six: Seven<"field"> }
    "##;
    assert_eq!(
        literals(source),
        ["plain", "raw \"one\"", "bytes", "a \\\" b", "last", "field"]
    );
}
