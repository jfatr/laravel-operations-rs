//! Reading the application's registry file, the Rust source holding its `operations!` list, the
//! way the compiler does: comments and string literals are never code.

use crate::commands::REGISTRY_MARKER;

/// Where `operations:make` writes and registers, read from the registry file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RegistryTarget<'a> {
    /// The list holding the marker: its directory literal and where a new entry goes.
    Listed {
        directory: &'a str,
        insertion: Insertion<'a>,
        /// The offsets of the list's `[` and `]`.
        list: (usize, usize),
    },
    /// A marker whose list can't be read: write, but don't register.
    Unreadable(&'static str),
    /// The directory literal of the list uses escapes, which aren't interpreted.
    Escaped(&'a str),
    /// No marker: the first readable list's directory, if any; nothing is registered.
    Unlisted { directory: Option<&'a str> },
}

/// Where and how `operations:make` adds an entry to the list holding the marker.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Insertion<'a> {
    /// Where the entry goes.
    pub(crate) at: usize,
    /// Where a `,` must go first, after an entry that has none.
    pub(crate) comma_at: Option<usize>,
    /// The marker's indentation when it's alone on its line: the entry gets a line of its own.
    /// `None` when code precedes the marker on its line: the entry follows that code.
    pub(crate) own_line: Option<&'a str>,
}

impl Insertion<'_> {
    /// `contents` with the entry `name` added.
    pub(crate) fn apply(&self, contents: &str, name: &str) -> String {
        let entry = match self.own_line {
            Some(indent) => format!("{indent}\"{name}\",\n"),
            None => format!(" \"{name}\","),
        };
        let mut updated = String::with_capacity(contents.len() + entry.len() + 1);
        match self.comma_at {
            Some(comma_at) => {
                updated.push_str(&contents[..comma_at]);
                updated.push(',');
                updated.push_str(&contents[comma_at..self.at]);
            }
            None => updated.push_str(&contents[..self.at]),
        }
        updated.push_str(&entry);
        updated.push_str(&contents[self.at..]);
        updated
    }
}

/// The registry's source with every comment's text and every string literal's contents blanked
/// out (same length in bytes, line breaks kept), and its line comments.
struct Scan<'a> {
    masked: Vec<u8>,
    line_comments: Vec<(usize, &'a str)>,
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn blank(masked: &mut [u8], from: usize, to: usize) {
    for byte in &mut masked[from..to] {
        if *byte != b'\n' {
            *byte = b' ';
        }
    }
}

/// The end of a string literal's contents starting at `start` (just past its opening quote), and
/// the index just past its closing delimiter. `hashes` is `None` for a normal (escaped) string.
fn string_end(bytes: &[u8], start: usize, hashes: Option<usize>) -> (usize, usize) {
    let mut index = start;
    while index < bytes.len() {
        match (bytes[index], hashes) {
            (b'\\', None) => index += 2,
            (b'"', None) => return (index, index + 1),
            (b'"', Some(count))
                if bytes.len() >= index + 1 + count
                    && bytes[index + 1..index + 1 + count]
                        .iter()
                        .all(|byte| *byte == b'#') =>
            {
                return (index, index + 1 + count);
            }
            _ => index += 1,
        }
    }
    (bytes.len(), bytes.len())
}

/// The number of `#` of a raw string starting at `index` (on its `r`), or `None` when the `r`
/// doesn't start one.
fn raw_string_hashes(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes.get(index) != Some(&b'r') {
        return None;
    }
    // `r"..."`, or the byte and C raw strings `br"..."` and `cr"..."`, but not an identifier
    // ending in `r`.
    let prefix_start = match index.checked_sub(1).map(|before| bytes[before]) {
        Some(b'b' | b'c') => index - 1,
        _ => index,
    };
    if prefix_start > 0 && is_identifier_byte(bytes[prefix_start - 1]) {
        return None;
    }
    let hashes = bytes[index + 1..]
        .iter()
        .take_while(|byte| **byte == b'#')
        .count();
    (bytes.get(index + 1 + hashes) == Some(&b'"')).then_some(hashes)
}

fn scan(contents: &str) -> Scan<'_> {
    let bytes = contents.as_bytes();
    let mut masked = bytes.to_vec();
    let mut line_comments = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                let end = contents[index..]
                    .find('\n')
                    .map_or(bytes.len(), |offset| index + offset);
                line_comments.push((index, &contents[index..end]));
                blank(&mut masked, index, end);
                index = end;
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                let start = index;
                let mut depth = 0;
                while index < bytes.len() {
                    if bytes[index..].starts_with(b"/*") {
                        depth += 1;
                        index += 2;
                    } else if bytes[index..].starts_with(b"*/") {
                        depth -= 1;
                        index += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        index += 1;
                    }
                }
                blank(&mut masked, start, index);
            }
            b'"' => {
                let (end, next) = string_end(bytes, index + 1, None);
                blank(&mut masked, index + 1, end);
                index = next;
            }
            b'r' if raw_string_hashes(bytes, index).is_some() => {
                let hashes = raw_string_hashes(bytes, index).unwrap_or_default();
                let start = index + 1 + hashes + 1;
                let (end, next) = string_end(bytes, start, Some(hashes));
                blank(&mut masked, start, end);
                index = next;
            }
            b'\'' => {
                // A character literal such as '"' or '\'', so its quote opens nothing; a lifetime
                // such as 'a has no closing quote and is left as code.
                let close = if bytes.get(index + 1) == Some(&b'\\') {
                    bytes[index + 2..]
                        .iter()
                        .position(|byte| *byte == b'\'')
                        .map(|offset| index + 2 + offset)
                } else {
                    contents[index + 1..]
                        .chars()
                        .next()
                        .map(|character| index + 1 + character.len_utf8())
                        .filter(|close| bytes.get(*close) == Some(&b'\''))
                };
                match close {
                    Some(close) => {
                        blank(&mut masked, index + 1, close);
                        index = close + 1;
                    }
                    None => index += 1,
                }
            }
            _ => index += 1,
        }
    }
    Scan {
        masked,
        line_comments,
    }
}

fn skip_whitespace(masked: &[u8], mut index: usize) -> usize {
    while masked.get(index).is_some_and(u8::is_ascii_whitespace) {
        index += 1;
    }
    index
}

/// The directory literal of the invocation whose `!` ends just before `offset`, and the index
/// just past the literal.
fn invocation_literal<'a>(
    contents: &'a str,
    masked: &[u8],
    offset: usize,
) -> Option<(Result<&'a str, &'a str>, usize)> {
    let bytes = contents.as_bytes();
    let index = skip_whitespace(masked, offset);
    if !matches!(masked.get(index), Some(b'(' | b'{' | b'[')) {
        return None;
    }
    let index = skip_whitespace(masked, index + 1);
    if let Some(hashes) = raw_string_hashes(bytes, index) {
        let start = index + 1 + hashes + 1;
        let (end, next) = string_end(bytes, start, Some(hashes));
        return (next <= bytes.len() && end < next).then(|| (Ok(&contents[start..end]), next));
    }
    if bytes.get(index) != Some(&b'"') {
        return None;
    }
    let (end, next) = string_end(bytes, index + 1, None);
    if end >= next {
        return None;
    }
    let literal = &contents[index + 1..end];
    Some((
        if literal.contains('\\') {
            Err(literal)
        } else {
            Ok(literal)
        },
        next,
    ))
}

/// The `[` that opens the invocation's list after its directory, and the `]` that closes it.
fn list_bounds(masked: &[u8], after_literal: usize) -> Option<(usize, usize)> {
    let index = skip_whitespace(masked, after_literal);
    if !masked[index..].starts_with(b"=>") {
        return None;
    }
    let open = skip_whitespace(masked, index + 2);
    if masked.get(open) != Some(&b'[') {
        return None;
    }
    let mut depth = 0usize;
    for (offset, byte) in masked[open..].iter().enumerate() {
        match byte {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((open, open + offset));
                }
            }
            _ => {}
        }
    }
    None
}

fn last_code_byte(masked: &[u8], from: usize, to: usize) -> Option<usize> {
    (from..to)
        .rev()
        .find(|index| !masked[*index].is_ascii_whitespace())
}

/// Where a new entry goes in the list opened at `open`.
fn insertion<'a>(contents: &'a str, masked: &[u8], open: usize, marker: usize) -> Insertion<'a> {
    let line_start = contents[..marker].rfind('\n').map_or(0, |index| index + 1);
    let indent = &contents[line_start..marker];
    // Only a marker preceded by nothing but whitespace in the original (no code, no comment)
    // gets the entry on a line of its own; otherwise the entry follows the last code before it,
    // which may be on an earlier line or be the `[` itself.
    let (at, own_line) =
        if line_start > open && indent.bytes().all(|byte| byte.is_ascii_whitespace()) {
            (line_start, Some(indent))
        } else {
            let code = last_code_byte(masked, open, marker).unwrap_or(open);
            (code + 1, None)
        };
    let comma_at = last_code_byte(masked, open + 1, at)
        .filter(|index| masked[*index] != b',')
        .map(|index| index + 1);
    Insertion {
        at,
        comma_at,
        own_line,
    }
}

/// Whether the code between `open` and `close` is exactly what `operations!` accepts after `=>`:
/// string literals without a prefix, each followed by a comma except, optionally, the last; and
/// how many of them are `name`.
fn list_entries(
    contents: &str,
    masked: &[u8],
    open: usize,
    close: usize,
    name: &str,
) -> Option<usize> {
    let bytes = contents.as_bytes();
    let mut index = skip_whitespace(masked, open + 1);
    let mut matches = 0;
    while index < close {
        let (literal, next) = if let Some(hashes) = raw_string_hashes(bytes, index) {
            let start = index + 1 + hashes + 1;
            let (end, next) = string_end(bytes, start, Some(hashes));
            (&contents[start..end], next)
        } else if bytes[index] == b'"' {
            let (end, next) = string_end(bytes, index + 1, None);
            (&contents[index + 1..end], next)
        } else {
            return None;
        };
        if next > close {
            return None;
        }
        matches += usize::from(literal == name);
        index = skip_whitespace(masked, next);
        match masked.get(index) {
            Some(b',') => index = skip_whitespace(masked, index + 1),
            _ if index == close => {}
            _ => return None,
        }
    }
    (index == close).then_some(matches)
}

/// `contents` with `name` added to the list holding the marker, or `None` when the result
/// wouldn't be a list `operations!` accepts with `name` in it once: a layout make doesn't know
/// how to extend is left for the developer rather than broken.
pub(crate) fn add_entry(contents: &str, insertion: &Insertion<'_>, name: &str) -> Option<String> {
    let updated = insertion.apply(contents, name);
    let RegistryTarget::Listed {
        list: (open, close),
        ..
    } = registry_target(&updated)
    else {
        return None;
    };
    let masked = scan(&updated).masked;
    (list_entries(&updated, &masked, open, close, name) == Some(1)).then_some(updated)
}

/// Read where `operations:make` writes and registers from the registry's source.
pub(crate) fn registry_target(contents: &str) -> RegistryTarget<'_> {
    let Scan {
        masked,
        line_comments,
    } = scan(contents);
    // `operations`, as a whole identifier, then `!` with optional whitespace between: each
    // invocation is kept as the index just past its `!`.
    let invocations: Vec<usize> = masked
        .windows("operations".len())
        .enumerate()
        .filter(|(offset, window)| {
            *window == b"operations"
                && (*offset == 0 || !is_identifier_byte(masked[offset - 1]))
                && !masked
                    .get(offset + "operations".len())
                    .copied()
                    .is_some_and(is_identifier_byte)
        })
        .filter_map(|(offset, _)| {
            let bang = skip_whitespace(&masked, offset + "operations".len());
            (masked.get(bang) == Some(&b'!')).then_some(bang + 1)
        })
        .collect();
    let marker = line_comments
        .iter()
        .find(|(_, text)| text.trim_end() == REGISTRY_MARKER)
        .map(|(offset, _)| *offset);

    let Some(marker) = marker else {
        let directory = invocations.iter().find_map(|offset| {
            invocation_literal(contents, &masked, *offset).map(|(literal, _)| literal)
        });
        return match directory {
            Some(Err(escaped)) => RegistryTarget::Escaped(escaped),
            Some(Ok(directory)) => RegistryTarget::Unlisted {
                directory: Some(directory),
            },
            None => RegistryTarget::Unlisted { directory: None },
        };
    };
    let Some(offset) = invocations.iter().rev().find(|offset| **offset < marker) else {
        return RegistryTarget::Unreadable("no operations! list comes before it");
    };
    let Some((literal, after)) = invocation_literal(contents, &masked, *offset) else {
        return RegistryTarget::Unreadable("its operations! list has no directory string to read");
    };
    let directory = match literal {
        Ok(directory) => directory,
        Err(escaped) => return RegistryTarget::Escaped(escaped),
    };
    match list_bounds(&masked, after) {
        Some((open, close)) if open < marker && marker < close => RegistryTarget::Listed {
            directory,
            insertion: insertion(contents, &masked, open, marker),
            list: (open, close),
        },
        _ => RegistryTarget::Unreadable("it is not inside the brackets of an operations! list"),
    }
}

#[cfg(test)]
mod tests {
    use super::{RegistryTarget, add_entry, registry_target};

    fn refused(contents: &str) -> bool {
        match registry_target(contents) {
            RegistryTarget::Listed { insertion, .. } => {
                add_entry(contents, &insertion, "new").is_none()
            }
            other => panic!("not listed: {other:?}"),
        }
    }

    #[test]
    fn a_layout_that_would_break_the_list_is_left_alone() {
        // The marker before a leading comma: adding after it would leave two commas.
        assert!(refused(
            "operations!(\"ops\" => [\n    \"a\"\n    // operations:make\n    , \"b\"\n])"
        ));
        // Something that isn't a string literal in the list.
        assert!(refused(
            "operations!(\"ops\" => [\n    NAME,\n    // operations:make\n])"
        ));
        assert!(refused(
            "operations!(\"ops\" => [\n    b\"a\",\n    // operations:make\n])"
        ));
        // The new name already listed.
        assert!(refused(
            "operations!(\"ops\" => [\n    \"new\",\n    // operations:make\n])"
        ));
        // Entries after the marker are fine.
        assert!(!refused(
            "operations!(\"ops\" => [\n    \"a\",\n    // operations:make\n    \"b\",\n])"
        ));
    }

    /// The registry after `operations:make` adds `new` to it.
    fn added(contents: &str) -> String {
        match registry_target(contents) {
            RegistryTarget::Listed { insertion, .. } => {
                add_entry(contents, &insertion, "new").expect("a list operations! accepts")
            }
            other => panic!("not listed: {other:?}"),
        }
    }

    #[test]
    fn a_new_entry_keeps_the_list_valid() {
        let own_line = "operations!(\"ops\" => [\n    // operations:make\n])";
        assert_eq!(
            added(own_line),
            "operations!(\"ops\" => [\n    \"new\",\n    // operations:make\n])"
        );
        let with_comma = "operations!(\"ops\" => [\n    \"a\",\n    // operations:make\n])";
        assert_eq!(
            added(with_comma),
            "operations!(\"ops\" => [\n    \"a\",\n    \"new\",\n    // operations:make\n])"
        );
        let without_comma =
            "operations!(\"ops\" => [\n    \"a\" // the first\n    // operations:make\n])";
        assert_eq!(
            added(without_comma),
            "operations!(\"ops\" => [\n    \"a\", // the first\n    \"new\",\n    // operations:make\n])"
        );
        assert_eq!(
            added("operations!(\"ops\" => [\"a\" // operations:make\n])"),
            "operations!(\"ops\" => [\"a\", \"new\", // operations:make\n])"
        );
        assert_eq!(
            added("operations!(\"ops\" => [\"a\", // operations:make\n])"),
            "operations!(\"ops\" => [\"a\", \"new\", // operations:make\n])"
        );
        assert_eq!(
            added("operations!(\"ops\" => [ // operations:make\n])"),
            "operations!(\"ops\" => [ \"new\", // operations:make\n])"
        );
        // A comment before the marker on its line: the entry follows the last code.
        assert_eq!(
            added("operations!(\"ops\" => [\n    \"a\"\n    /* x */ // operations:make\n])"),
            "operations!(\"ops\" => [\n    \"a\", \"new\",\n    /* x */ // operations:make\n])"
        );
        // A block comment over several lines that ends on the marker's line.
        assert_eq!(
            added(
                "operations!(\"ops\" => [\n    \"a\",\n    /* one\n    two */ // operations:make\n])"
            ),
            "operations!(\"ops\" => [\n    \"a\", \"new\",\n    /* one\n    two */ // operations:make\n])"
        );
    }

    #[test]
    fn more_of_the_syntax_rust_accepts() {
        assert_eq!(
            listed("laravel_operations::operations !(\"ops\" => [\n    // operations:make\n])"),
            Some("ops")
        );
        assert_eq!(
            listed(
                "const Q: &[u8] = br#\"\"\"#;\nconst C: &CStr = cr\"x\";\noperations!(\"ops\" => [\n    // operations:make\n])"
            ),
            Some("ops")
        );
        assert_eq!(
            listed(
                "let operations_count = 1;\noperations!(\"ops\" => [\n    // operations:make\n])"
            ),
            Some("ops")
        );
    }

    fn listed(contents: &str) -> Option<&str> {
        match registry_target(contents) {
            RegistryTarget::Listed { directory, .. } => Some(directory),
            _ => None,
        }
    }

    #[test]
    fn the_directory_is_the_literal_of_the_list_holding_the_marker() {
        for list in [
            "operations!(\"ops\" => [\n    // operations:make\n])",
            "operations! { \"ops\" => [\n    // operations:make\n] }",
            "operations![\n    \"ops\" => [\n    // operations:make\n]]",
            "operations!(r\"ops\" => [\n    // operations:make\n])",
            "operations!(r#\"ops\"# => [\n    // operations:make\n])",
        ] {
            assert_eq!(listed(list), Some("ops"), "{list}");
        }
        assert_eq!(
            listed(
                "operations!(\"first\" => []);\noperations!(\"second\" => [\n    // operations:make\n])"
            ),
            Some("second")
        );
    }

    #[test]
    fn comments_and_strings_are_not_code() {
        // An `operations!` mentioned in comments, before or inside the list.
        assert_eq!(
            listed(
                "// call operations! below\n/* operations!(\"no\" => [ /* nested */ ]) */\noperations!(\"ops\" => [\n    \"a\", // see operations! docs\n    // operations:make\n])"
            ),
            Some("ops")
        );
        // `//` and brackets inside strings, and a character literal holding a quote.
        assert_eq!(
            listed(
                "const A: &str = \"a // b ]\";\nconst Q: char = '\"';\noperations!(\"ops\" => [\n    \"x]y\",\n    r#\"z\"]\"#,\n    // operations:make\n])"
            ),
            Some("ops")
        );
    }

    #[test]
    fn only_a_real_line_comment_inside_the_list_is_the_marker() {
        assert_eq!(
            registry_target("operations!(\"ops\" => [\n    /// operations:make\n])"),
            RegistryTarget::Unlisted {
                directory: Some("ops")
            }
        );
        assert_eq!(
            registry_target("operations!(\"ops\" => [\n    \"// operations:make\",\n])"),
            RegistryTarget::Unlisted {
                directory: Some("ops")
            }
        );
        assert!(matches!(
            registry_target("operations!(\"ops\" => []);\n// operations:make\n"),
            RegistryTarget::Unreadable(_)
        ));
        assert!(matches!(
            registry_target("operations!(DIRECTORY => [\n    // operations:make\n])"),
            RegistryTarget::Unreadable(_)
        ));
        assert!(matches!(
            registry_target("// operations:make"),
            RegistryTarget::Unreadable(_)
        ));
    }

    #[test]
    fn an_escaped_directory_is_reported_rather_than_guessed() {
        assert_eq!(
            registry_target("operations!(\"ops\\x2fb\" => [\n    // operations:make\n])"),
            RegistryTarget::Escaped("ops\\x2fb")
        );
    }
}
