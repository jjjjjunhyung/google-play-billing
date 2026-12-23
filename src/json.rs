//! Reads JSON with errors that do not repeat it.

use serde::de::DeserializeOwned;
use serde_json::error::Category;
use serde_path_to_error::{Path, Segment};

/// Why a JSON document could not be read, and where reading stopped.
///
/// What a parser says about a document it cannot read often quotes the
/// document, and a document can hold a purchase token. So this tells only the
/// member, the line and the column. The member is named by the keys that lead
/// to it, and those come from the document too: one that is not a member name
/// this crate reads is shown as `?`.
pub(crate) struct Unreadable {
    problem: &'static str,
    /// The way to the member, such as `lineItems[1].expiryTime`. Empty for
    /// the document as a whole.
    pub(crate) member: String,
    line: usize,
    column: usize,
}

impl Unreadable {
    /// Says so of `document`, such as `the response`.
    pub(crate) fn describe(&self, document: &str) -> String {
        let Self {
            problem,
            member,
            line,
            column,
        } = self;
        let place = if member.is_empty() {
            String::new()
        } else {
            format!(" at `{member}`")
        };
        format!("{document} {problem}{place} (line {line}, column {column})")
    }
}

/// Reads a JSON document. Nothing but whitespace may follow its value.
/// `is_known` tells the member names an error may repeat.
pub(crate) fn read<T: DeserializeOwned>(
    json: &[u8],
    is_known: fn(&str) -> bool,
) -> Result<T, Unreadable> {
    let mut deserializer = serde_json::Deserializer::from_slice(json);
    let read = serde_path_to_error::deserialize::<_, T>(&mut deserializer)
        .map_err(|error| (path(error.path(), is_known), error.into_inner()))
        .and_then(|value| match deserializer.end() {
            Ok(()) => Ok(value),
            Err(error) => Err((String::new(), error)),
        });
    read.map_err(|(mut member, error)| {
        let missing = missing_member(&error).filter(|name| is_known(name));
        if let Some(name) = &missing {
            push_name(&mut member, name);
        }
        Unreadable {
            problem: match error.classify() {
                Category::Io => "could not be read",
                Category::Syntax => "is not valid JSON",
                Category::Eof => "is cut short",
                Category::Data if missing.is_some() => "has nothing",
                Category::Data => "is not what this crate expects",
            },
            member,
            line: error.line(),
            column: error.column(),
        }
    })
}

/// Writes the way to a member, with `?` for every key that `is_known` does
/// not know.
fn path(path: &Path, is_known: fn(&str) -> bool) -> String {
    let mut text = String::new();
    for segment in path.iter() {
        match segment {
            Segment::Seq { index } => text.push_str(&format!("[{index}]")),
            Segment::Map { key } if is_known(key) => push_name(&mut text, key),
            Segment::Map { .. } | Segment::Enum { .. } | Segment::Unknown => {
                push_name(&mut text, "?");
            }
        }
    }
    text
}

fn push_name(path: &mut String, name: &str) {
    if !path.is_empty() {
        path.push('.');
    }
    path.push_str(name);
}

/// The name of the member that is missing, if that is what `error` says. The
/// parser gives no other way to tell than its message.
fn missing_member(error: &serde_json::Error) -> Option<String> {
    let message = error.to_string();
    let (name, _) = message.strip_prefix("missing field `")?.split_once('`')?;
    Some(name.to_owned())
}
