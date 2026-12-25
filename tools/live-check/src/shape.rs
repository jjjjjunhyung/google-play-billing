//! What a JSON value is made of, apart from what it says: the paths of its
//! members, how it differs from another value, and the strings it carries.
//!
//! The paths are built from the names of the members, and a name is whatever
//! the sender wrote. `report` decides which of them can be printed.

use std::collections::BTreeSet;

use google_play_billing::Timestamp;
use serde_json::Value;

/// One difference between a JSON value and what the crate wrote back for it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Difference {
    /// A member of the original that the crate did not keep.
    Dropped(String),
    /// A member of the original that the crate did not write back, and
    /// whose value is what an absent member stands for: null, zero, false,
    /// an empty string or array, or an `_UNSPECIFIED` constant. The crate
    /// leaves such a value of a member it knows unwritten.
    Unwritten(String),
    /// A member the crate wrote that the original did not have.
    Added(String),
    /// A member that came back saying something else.
    Changed(String),
}

/// How `written` differs from `original`, by the path of each member.
///
/// Two values that say the same in another way are no difference: a point in
/// time written with other digits, or an integer written as a string of its
/// digits, which is how Google writes a 64-bit integer.
pub fn differences(original: &Value, written: &Value) -> Vec<Difference> {
    let mut found = BTreeSet::new();
    compare(original, written, "", &mut found);
    found.into_iter().collect()
}

fn compare(original: &Value, written: &Value, path: &str, found: &mut BTreeSet<Difference>) {
    match (original, written) {
        (Value::Object(original), Value::Object(written)) => {
            for (name, value) in original {
                let path = member(path, name);
                match written.get(name) {
                    Some(other) => compare(value, other, &path, found),
                    None if stands_for_absent(value) => {
                        found.insert(Difference::Unwritten(path));
                    }
                    None => {
                        found.insert(Difference::Dropped(path));
                    }
                }
            }
            for (name, value) in written {
                if !original.contains_key(name) && !value.is_null() {
                    found.insert(Difference::Added(member(path, name)));
                }
            }
        }
        (Value::Array(original), Value::Array(written)) => {
            let path = format!("{path}[]");
            if original.len() != written.len() {
                found.insert(Difference::Changed(path.clone()));
            }
            for (value, other) in original.iter().zip(written) {
                compare(value, other, &path, found);
            }
        }
        _ if same_scalar(original, written) => {}
        _ => {
            found.insert(Difference::Changed(path.to_owned()));
        }
    }
}

/// Whether an answer can have come between two others: whether it says at each
/// place what the one `before` it or the one `after` it says. While a
/// subscription is renewed, or ends, each answer has other times, and some have
/// another entity tag. Where the two others do not have the same one, it may
/// have a third.
pub fn is_between(before: &Value, between: &Value, after: &Value) -> bool {
    fits("", [before, between, after])
}

fn fits(name: &str, answers: [&Value; 3]) -> bool {
    let [before, between, after] = answers;
    if between == before || between == after {
        return true;
    }
    // What one of them does not have is null there.
    match between {
        Value::Object(_) => answers
            .into_iter()
            .filter_map(Value::as_object)
            .flat_map(|members| members.keys())
            .all(|name| fits(name, answers.map(|answer| &answer[name]))),
        Value::Array(_) => {
            let lengths = answers
                .into_iter()
                .filter_map(Value::as_array)
                .map(Vec::len);
            (0..lengths.max().unwrap_or(0))
                .all(|index| fits(name, answers.map(|answer| &answer[index])))
        }
        Value::String(text) => {
            before != after && (name == "etag" || text.parse::<Timestamp>().is_ok())
        }
        _ => false,
    }
}

fn same_scalar(one: &Value, other: &Value) -> bool {
    match (one, other) {
        _ if one == other => true,
        // An integer and the string of exactly its digits. A string with
        // other digits, such as leading zeros, is an identifier.
        (Value::String(text), Value::Number(number))
        | (Value::Number(number), Value::String(text)) => {
            (number.is_i64() || number.is_u64()) && *text == number.to_string()
        }
        // One point in time, written with other digits.
        (Value::String(one), Value::String(other)) => matches!(
            (one.parse::<Timestamp>(), other.parse::<Timestamp>()),
            (Ok(one), Ok(other)) if one == other
        ),
        _ => false,
    }
}

/// Whether a value is what an absent member stands for.
fn stands_for_absent(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => {
            text.is_empty() || text == "0" || (is_constant(text) && text.ends_with("_UNSPECIFIED"))
        }
        Value::Array(elements) => elements.is_empty(),
        Value::Object(_) => false,
    }
}

/// The path of every member of a value, an element of an array standing for
/// all of them: `lineItems[].expiryTime`.
pub fn paths(value: &Value) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    collect_paths(value, "", &mut found);
    found
}

fn collect_paths(value: &Value, path: &str, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(members) => {
            for (name, value) in members {
                let path = member(path, name);
                collect_paths(value, &path, found);
                found.insert(path);
            }
        }
        Value::Array(elements) => {
            let path = format!("{path}[]");
            for element in elements {
                collect_paths(element, &path, found);
            }
        }
        _ => {}
    }
}

/// A string of a value, with the path that leads to it and the name of the
/// member that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text<'a> {
    /// Where the string is.
    pub path: String,
    /// The name of the member the string, or the array it is in, belongs to.
    pub member: &'a str,
    /// The string itself.
    pub text: &'a str,
}

/// Every string of a value.
pub fn texts(value: &Value) -> Vec<Text<'_>> {
    let mut found = Vec::new();
    collect_texts(value, "", "", &mut found);
    found
}

fn collect_texts<'a>(value: &'a Value, path: &str, name: &'a str, found: &mut Vec<Text<'a>>) {
    match value {
        Value::Object(members) => {
            for (name, value) in members {
                collect_texts(value, &member(path, name), name, found);
            }
        }
        Value::Array(elements) => {
            let path = format!("{path}[]");
            for element in elements {
                collect_texts(element, &path, name, found);
            }
        }
        Value::String(text) => found.push(Text {
            path: path.to_owned(),
            member: name,
            text,
        }),
        _ => {}
    }
}

/// Whether a string is written the way Google writes its constants, as
/// `SUBSCRIPTION_STATE_ACTIVE` is.
pub fn is_constant(text: &str) -> bool {
    let mut bytes = text.bytes();
    text.len() <= 80
        && bytes.next().is_some_and(|first| first.is_ascii_uppercase())
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The path of a member inside the value at `path`. A name that could not be
/// the name of a member of Google's stands as `?`, so that a path always
/// splits at its dots.
pub fn member(path: &str, name: &str) -> String {
    let name = if is_member_name(name) { name } else { "?" };
    if path.is_empty() {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

/// Whether a string is written like the name of a member: letters, digits and
/// underscores, starting with a letter.
pub fn is_member_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 64
        && bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn equal_values_do_not_differ() {
        let value = json!({"a": {"b": [1, "x", {"c": true}]}, "d": null});
        assert_eq!(differences(&value, &value), []);
    }

    #[test]
    fn names_a_member_that_was_dropped_added_or_changed() {
        let original =
            json!({"kept": 1, "dropped": {"inner": 2}, "items": [{"a": 1, "b": 2}], "x": "one"});
        let written = json!({"kept": 1, "added": 3, "items": [{"a": 1}], "x": "two"});
        assert_eq!(
            differences(&original, &written),
            [
                Difference::Dropped("dropped".to_owned()),
                Difference::Dropped("items[].b".to_owned()),
                Difference::Added("added".to_owned()),
                Difference::Changed("x".to_owned()),
            ]
        );
    }

    #[test]
    fn tells_a_member_that_stands_for_an_absent_one() {
        let original = json!({
            "zero": 0, "no": false, "empty": "", "none": [], "unset": "STATE_UNSPECIFIED",
            "null": null, "zero_text": "0",
            "one": 1, "yes": true, "text": "x", "object": {},
        });
        assert_eq!(
            differences(&original, &json!({})),
            [
                Difference::Dropped("object".to_owned()),
                Difference::Dropped("one".to_owned()),
                Difference::Dropped("text".to_owned()),
                Difference::Dropped("yes".to_owned()),
                Difference::Unwritten("empty".to_owned()),
                Difference::Unwritten("no".to_owned()),
                Difference::Unwritten("none".to_owned()),
                Difference::Unwritten("null".to_owned()),
                Difference::Unwritten("unset".to_owned()),
                Difference::Unwritten("zero".to_owned()),
                Difference::Unwritten("zero_text".to_owned()),
            ]
        );
    }

    #[test]
    fn a_null_the_crate_writes_is_not_a_member_it_added() {
        assert_eq!(differences(&json!({}), &json!({"a": null})), []);
    }

    #[test]
    fn an_array_of_another_length_is_a_change() {
        assert_eq!(
            differences(&json!({"a": [1, 2]}), &json!({"a": [1]})),
            [Difference::Changed("a[]".to_owned())]
        );
    }

    #[test]
    fn an_answer_between_two_others_says_what_one_of_them_does() {
        let at = |second: u8| format!("2026-12-25T05:00:0{second}Z");
        let item = |id: &str, second: u8| json!({"id": id, "until": at(second)});
        let renewed =
            |second: u8| json!({"etag": second.to_string(), "items": [item("a", second)]});
        let grown = |second| json!({"items": [item("a", second), item("b", second)]});
        let ended = |second| json!({"items": [item("a", 0)], "end": {"at": at(second), "by": 1}});
        for (before, between, after) in [
            (renewed(0), renewed(0), renewed(1)),
            (renewed(0), renewed(1), renewed(1)),
            (renewed(0), renewed(1), renewed(2)),
            (renewed(0), grown(1), grown(2)),
            (grown(0), grown(1), renewed(2)),
            (renewed(0), ended(1), ended(2)),
        ] {
            assert!(is_between(&before, &between, &after), "{between}");
        }

        let mut other_first = grown(1);
        other_first["items"][0]["id"] = json!("c");
        let mut other_second = grown(1);
        other_second["items"][1]["id"] = json!("c");
        let mut other_end = ended(1);
        other_end["end"]["by"] = json!(2);
        let mut timeless = renewed(1);
        timeless["items"][0]
            .as_object_mut()
            .unwrap()
            .remove("until");
        for (before, between, after) in [
            // The two others agree.
            (renewed(0), renewed(1), renewed(0)),
            (renewed(0), other_first, grown(2)),
            (renewed(0), other_second, grown(2)),
            (renewed(0), other_end, ended(2)),
            (renewed(0), timeless, renewed(2)),
            (grown(0), renewed(1), grown(2)),
        ] {
            assert!(!is_between(&before, &between, &after), "{between}");
        }
    }

    #[test]
    fn the_same_time_in_other_digits_is_no_difference() {
        let original = json!({"t": "2026-12-13T08:53:35.969Z", "u": "2026-12-13T08:53:35Z"});
        let written = json!({"t": "2026-12-13T08:53:35.969000Z", "u": "2026-12-13T08:53:35.000Z"});
        assert_eq!(differences(&original, &written), []);
        let later = json!({"t": "2026-12-13T08:53:36.969Z", "u": "2026-12-13T08:53:35Z"});
        assert_eq!(
            differences(&original, &later),
            [Difference::Changed("t".to_owned())]
        );
    }

    #[test]
    fn an_integer_written_as_the_string_of_its_digits_is_no_difference() {
        let big = 9_007_199_254_740_993_i64;
        assert_eq!(
            differences(&json!({"n": "9007199254740993"}), &json!({"n": big})),
            []
        );
        assert_eq!(
            differences(&json!({"n": big}), &json!({"n": "9007199254740993"})),
            []
        );
        assert_eq!(differences(&json!({"n": "-5"}), &json!({"n": -5})), []);
        assert_eq!(
            differences(&json!({"n": "9007199254740993"}), &json!({"n": big - 1})),
            [Difference::Changed("n".to_owned())]
        );
    }

    #[test]
    fn an_identifier_made_of_digits_has_to_come_back_as_it_was() {
        for (original, written) in [
            (json!("00123"), json!("123")),
            (json!("00123"), json!(123)),
            (json!("123"), json!("0123")),
            (json!("1.0"), json!("1")),
            (json!("1.0"), json!(1)),
            (json!(1), json!(1.5)),
        ] {
            assert_eq!(
                differences(&json!({"id": original}), &json!({"id": written})),
                [Difference::Changed("id".to_owned())]
            );
        }
    }

    #[test]
    fn lists_the_paths_of_all_members() {
        let value = json!({"a": {"b": 1}, "items": [{"c": 1}, {"d": [2]}]});
        let found: Vec<String> = paths(&value).into_iter().collect();
        assert_eq!(found, ["a", "a.b", "items", "items[].c", "items[].d"]);
    }

    #[test]
    fn a_name_that_is_not_written_like_one_stands_as_a_question_mark() {
        let value = json!({"attributes": {"user@example.com": "x", "a.b": "y", "ok_name": "z"}});
        let found: Vec<String> = paths(&value).into_iter().collect();
        assert_eq!(found, ["attributes", "attributes.?", "attributes.ok_name"]);
    }

    #[test]
    fn finds_the_strings_with_the_member_that_holds_them() {
        let value = json!({"state": "ACTIVE", "items": [{"tags": ["a", "b"]}], "n": 1});
        let found = texts(&value);
        assert_eq!(found.len(), 3);
        assert_eq!(
            (found[0].path.as_str(), found[0].member, found[0].text),
            ("items[].tags[]", "tags", "a")
        );
        assert_eq!(
            (found[2].path.as_str(), found[2].member, found[2].text),
            ("state", "state", "ACTIVE")
        );
    }

    #[test]
    fn tells_what_is_written_like_a_constant() {
        assert!(is_constant("SUBSCRIPTION_STATE_ACTIVE"));
        assert!(is_constant("PURCHASED"));
        assert!(is_constant("FOP_TYPE_2"));
        assert!(!is_constant(""));
        assert!(!is_constant("GPA.3345-1234-5678-90123"));
        assert!(!is_constant("someone@example.com"));
        assert!(!is_constant("abc.DEF-ghi_jkl"));
        assert!(!is_constant("_LEADING"));
        assert!(!is_constant(&"A".repeat(81)));
    }
}
