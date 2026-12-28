use hall_core::format::Format;

/// A built-in format that takes up to 500 seats.
pub fn up_to_500(name: &str) -> Format {
    let format = Format::builtin(name).unwrap_or_else(|err| panic!("Invalid format: {err:?}"));
    let source = format.source().replacen("[3, 50]", "[3, 500]", 1);
    Format::parse(&source).unwrap_or_else(|err| panic!("Invalid format: {err:?}"))
}
