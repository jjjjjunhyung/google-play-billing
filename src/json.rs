//! Reads JSON with errors that do not repeat it.

#[cfg(feature = "client")]
use std::{borrow::Cow, ops::Range};

use serde::de::DeserializeOwned;
#[cfg(feature = "client")]
use serde::de::IgnoredAny;
use serde_json::error::Category;
use serde_path_to_error::Segment;

/// How many details of one document are passed over at most. Each costs another
/// reading of the document.
#[cfg(feature = "client")]
const MOST_SKIPPED: usize = 100;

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

/// Where reading stopped, and why.
struct Stop {
    /// The way to the member. Empty for the document as a whole.
    way: Vec<Segment>,
    error: serde_json::Error,
}

impl Stop {
    fn new(error: serde_path_to_error::Error<serde_json::Error>) -> Self {
        Self {
            way: error.path().iter().cloned().collect(),
            error: error.into_inner(),
        }
    }

    fn describe(&self, is_known: fn(&str) -> bool) -> Unreadable {
        let mut member = write(&self.way, is_known);
        let missing = missing_member(&self.error).filter(|name| is_known(name));
        if let Some(name) = &missing {
            push_name(&mut member, name);
        }
        Unreadable {
            problem: match self.error.classify() {
                Category::Io => "could not be read",
                Category::Syntax => "is not valid JSON",
                Category::Eof => "is cut short",
                Category::Data if missing.is_some() => "has nothing",
                Category::Data => "is not what this crate expects",
            },
            member,
            line: self.error.line(),
            column: self.error.column(),
        }
    }
}

/// Reads a JSON document. Nothing but whitespace may follow its value.
/// `is_known` tells the member names an error may repeat.
pub(crate) fn read<T: DeserializeOwned>(
    json: &[u8],
    is_known: fn(&str) -> bool,
) -> Result<T, Unreadable> {
    parse(json).map_err(|stop| stop.describe(is_known))
}

/// Reads a JSON document as [`read`] does, but passes over a member it cannot
/// read if that is one of `details` or part of one. Then the smallest of the
/// `details` that holds it is left out, and the way to it is handed back too.
#[cfg(feature = "client")]
pub(crate) fn read_skipping<T: DeserializeOwned>(
    json: &[u8],
    is_known: fn(&str) -> bool,
    details: &[&str],
) -> Result<(T, Vec<String>), Unreadable> {
    let mut json = Cow::Borrowed(json);
    let mut skipped = Vec::new();
    loop {
        let stop = match parse(&json) {
            Ok(value) => return Ok((value, skipped)),
            Err(stop) => stop,
        };
        let detail = way_to_detail(&stop.way, details)
            .filter(|_| skipped.len() < MOST_SKIPPED)
            .filter(|_| stop.error.is_data() || is_json(&json))
            .and_then(|way| Some((way, find_name(&json, way)?)));
        let Some((way, name)) = detail else {
            return Err(stop.describe(is_known));
        };
        skipped.push(write(way, is_known));
        // No member has a name of spaces, and one this crate does not know is
        // passed over. Everything else stays as it is and where it is.
        json.to_mut()[name].fill(b' ');
    }
}

/// Whether a text keeps to the grammar of JSON. The parser also stops at a
/// value that does, such as `1e400`, and calls that an error of the syntax.
#[cfg(feature = "client")]
fn is_json(text: &[u8]) -> bool {
    std::str::from_utf8(text).is_ok_and(|text| serde_json::from_str::<IgnoredAny>(text).is_ok())
}

fn parse<T: DeserializeOwned>(json: &[u8]) -> Result<T, Stop> {
    let mut deserializer = serde_json::Deserializer::from_slice(json);
    let value = serde_path_to_error::deserialize(&mut deserializer).map_err(Stop::new)?;
    match deserializer.end() {
        Ok(()) => Ok(value),
        Err(error) => Err(Stop {
            way: Vec::new(),
            error,
        }),
    }
}

/// The part of `way` that leads to the last of the `details` on it.
#[cfg(feature = "client")]
fn way_to_detail<'a>(way: &'a [Segment], details: &[&str]) -> Option<&'a [Segment]> {
    let last = way.iter().rposition(
        |segment| matches!(segment, Segment::Map { key } if details.contains(&key.as_str())),
    )?;
    Some(&way[..=last])
}

/// Where the name of the member that `way` leads to stands in `json`, between
/// its quotes.
#[cfg(feature = "client")]
fn find_name(json: &[u8], way: &[Segment]) -> Option<Range<usize>> {
    let mut found = None;
    let mut at = 0;
    for segment in way {
        // Into the array or the object.
        at = skip_space(json, at)? + 1;
        match segment {
            Segment::Seq { index } => {
                for _ in 0..*index {
                    (_, at) = next_value(json, at)?;
                }
            }
            Segment::Map { key } => loop {
                let (name, value_at) = next_value(json, at)?;
                at = value_at;
                if serde_json::from_slice::<String>(&json[name.clone()]).ok()? == *key {
                    found = Some(name.start + 1..name.end - 1);
                    break;
                }
                (_, at) = next_value(json, at)?;
            },
            Segment::Enum { .. } | Segment::Unknown => return None,
        }
    }
    found
}

/// The first value from `at` on, which the name of a member is too, and the
/// place behind the comma or the colon after it.
#[cfg(feature = "client")]
fn next_value(json: &[u8], at: usize) -> Option<(Range<usize>, usize)> {
    let start = skip_space(json, at)?;
    let mut values = serde_json::Deserializer::from_slice(&json[start..]).into_iter::<IgnoredAny>();
    values.next()?.ok()?;
    let end = start + values.byte_offset();
    Some((start..end, skip_space(json, end)? + 1))
}

#[cfg(feature = "client")]
fn skip_space(json: &[u8], at: usize) -> Option<usize> {
    let mut rest = json.get(at..)?.iter();
    Some(at + rest.position(|byte| !byte.is_ascii_whitespace())?)
}

/// Writes the way to a member, with `?` for every key that `is_known` does
/// not know.
fn write(way: &[Segment], is_known: fn(&str) -> bool) -> String {
    let mut text = String::new();
    for segment in way {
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
