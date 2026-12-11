use std::fmt;

use serde::Deserialize;

use crate::BoxError;

/// What stands in an error for a purchase token the server echoed.
const BLOTTED_OUT: &str = "[purchase token]";

/// How many layers of percent-encoding a purchase token the server echoed is
/// still found under.
const ENCODING_LAYERS: usize = 2;

/// How many ways of reading one stretch of text are followed at a time. Text
/// has more than one reading only around a `%` of the token itself.
const MOST_READINGS: usize = 8;

/// How much of one text the server sent is kept, in bytes.
const KEPT_BYTES: usize = 1024;

/// How many times a byte of the purchase token is held against the texts of
/// one response before the search is given up. An error response of ordinary
/// size takes a few thousand.
const MOST_COMPARISONS: usize = 100_000;

/// An error from the [`Client`](super::Client).
///
/// The purchase token of the request is kept out of the messages. Request
/// URLs are stripped from transport errors. Where the answer of a server
/// repeats the token, as a proxy may do when it quotes the request path, the
/// token is blotted out, whether it is written as it was given or
/// percent-encoded, once or twice.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The client could not be built from the given settings.
    #[error("invalid client configuration")]
    Configuration(#[source] BoxError),
    /// An argument was unusable, for example an empty purchase token.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    /// No access token could be obtained.
    #[error("failed to get an access token")]
    Auth(#[source] BoxError),
    /// The request could not be sent or the response could not be read.
    #[error("request to the Google Play Developer API failed")]
    Transport(#[source] BoxError),
    /// The API answered with a status other than success. That includes a
    /// redirect, which the client does not follow.
    #[error("{0}")]
    Api(ApiError),
    /// The API answered with a body that could not be decoded.
    #[error("failed to decode the response of the Google Play Developer API")]
    Decode(#[source] BoxError),
}

impl Error {
    /// The error status the API answered with, if that is what went wrong.
    pub fn as_api_error(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error) => Some(error),
            _ => None,
        }
    }
}

/// An error status answered by the Google Play Developer API.
///
/// The texts are the ones the server sent, with two changes. The purchase
/// token of the request is blotted out of them, and a text longer than 1024
/// bytes is cut. A response that would take too much work to search for the
/// token loses the texts that were not searched.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiError {
    /// HTTP status code of the response.
    pub status: u16,
    /// The message Google sent. If the body was not in Google's error format,
    /// the beginning of the body.
    pub message: String,
    /// Google's name for the status, such as `NOT_FOUND`, if the body had one.
    pub status_name: Option<String>,
    /// The entries of the error list in the body, which name what went wrong.
    pub reasons: Vec<ErrorReason>,
}

/// One entry of the error list of an [`ApiError`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ErrorReason {
    /// The part of Google that raised the error, such as `androidpublisher`.
    pub domain: Option<String>,
    /// A short identifier of what went wrong.
    pub reason: Option<String>,
    /// A description for humans.
    pub message: Option<String>,
}

impl ApiError {
    /// The identifier of the first entry of the error list, if any.
    pub fn reason(&self) -> Option<&str> {
        self.reasons
            .iter()
            .find_map(|entry| entry.reason.as_deref())
    }

    /// Whether the status is 404 Not Found.
    pub fn is_not_found(&self) -> bool {
        self.status == 404
    }

    /// Whether the status is 410 Gone.
    pub fn is_gone(&self) -> bool {
        self.status == 410
    }

    /// Whether the same request may succeed later: the status is 429 Too Many
    /// Requests or a server error (500, 502, 503 or 504).
    pub fn is_retryable(&self) -> bool {
        matches!(self.status, 429 | 500 | 502 | 503 | 504)
    }

    /// Reads the body of an error response, which may repeat the purchase
    /// token of the request.
    pub(crate) fn from_response(status: u16, body: &[u8], purchase_token: &str) -> Self {
        // How much of a body that is not in Google's format ends up in the message.
        const EXCERPT_CHARS: usize = 200;

        let mut blotter = Blotter::new(purchase_token);
        let Ok(Envelope { error }) = serde_json::from_slice::<Envelope>(body) else {
            return Self {
                status,
                // Blotted out before the cut to the excerpt, which could
                // leave the head of a token behind.
                message: blotter
                    .blot(&String::from_utf8_lossy(body))
                    .trim()
                    .chars()
                    .take(EXCERPT_CHARS)
                    .collect(),
                status_name: None,
                reasons: Vec::new(),
            };
        };
        let message = blotter.blot(&error.message.unwrap_or_default());
        let status_name = blotter.blot_whole(error.status);
        let mut reasons = Vec::new();
        for entry in error.errors {
            let entry = ErrorReason {
                domain: blotter.blot_whole(entry.domain),
                reason: blotter.blot_whole(entry.reason),
                message: blotter.blot_whole(entry.message),
            };
            // An entry that was not searched to its end is left out, and so
            // are the entries after it.
            if blotter.gave_up() {
                break;
            }
            reasons.push(entry);
        }
        Self {
            status,
            message,
            status_name,
            reasons,
        }
    }
}

/// Blots the purchase token of a request out of the texts of its response.
///
/// The token is replaced wherever a text spells it: as it is, or with any of
/// its bytes percent-encoded, with hex digits in either case, also when the
/// encoding was applied twice. Only the bytes that spell the token are
/// replaced. The rest stays as the server wrote it, and nothing in it is
/// decoded.
///
/// The work is bounded, because the token and the texts can both come from
/// someone who wants to keep the caller busy. A text is cut at
/// [`KEPT_BYTES`], and after [`MOST_COMPARISONS`] the search is given up.
/// What was not searched by then is left out rather than kept unsearched.
struct Blotter<'a> {
    token: &'a [u8],
    comparisons_left: usize,
    gave_up: bool,
}

/// What looking for a spelling of the token at one place of a text came to.
enum Spelling {
    /// The text spells the token there, up to this place. If it spells it in
    /// several ways, this is where the longest ends.
    Ends(usize),
    /// The text does not spell the token there.
    Absent,
    /// The search was given up.
    GaveUp,
}

impl<'a> Blotter<'a> {
    fn new(purchase_token: &'a str) -> Self {
        Self {
            token: purchase_token.as_bytes(),
            comparisons_left: MOST_COMPARISONS,
            gave_up: false,
        }
    }

    /// Whether the search was given up, after which texts come back empty.
    fn gave_up(&self) -> bool {
        self.gave_up
    }

    /// Blots the token out of a text that is of use only whole, such as an
    /// identifier. If the text could not be searched to its end, none of it
    /// is kept.
    fn blot_whole(&mut self, text: Option<String>) -> Option<String> {
        let kept = self.blot(&text?);
        (!self.gave_up).then_some(kept)
    }

    /// Blots the token out of a text. If the text could not be searched to
    /// its end, the part that was searched is kept.
    fn blot(&mut self, text: &str) -> String {
        let mut kept_bytes = text.len().min(KEPT_BYTES);
        while !text.is_char_boundary(kept_bytes) {
            kept_bytes -= 1;
        }
        let mut kept = String::with_capacity(kept_bytes);
        let mut at = 0;
        // A spelling begins with the first byte of the token or with a `%`,
        // so it begins where a character does, and it ends where one ends.
        // The text is therefore gone through character by character.
        while at < kept_bytes {
            // The search reads on past the cut, which tells a spelling the
            // cut falls in from text that only begins like one.
            match self.spelling_at(text.as_bytes(), at) {
                Spelling::Ends(end) => {
                    kept.push_str(BLOTTED_OUT);
                    at = end;
                }
                Spelling::Absent => {
                    let Some(character) = text.get(at..).and_then(|rest| rest.chars().next())
                    else {
                        break;
                    };
                    kept.push(character);
                    at += character.len_utf8();
                }
                // What was not searched is not kept.
                Spelling::GaveUp => break,
            }
        }
        kept
    }

    fn spelling_at(&mut self, text: &[u8], start: usize) -> Spelling {
        if self.token.is_empty() {
            return Spelling::Absent;
        }
        // The places the next byte of the token may start at. There are
        // several where the text reads in more than one way, as `%2541` does:
        // a `%` that was encoded and then `41`, or an `A` encoded twice.
        let mut places = [start; MOST_READINGS];
        let mut count = 1;

        for &byte in self.token {
            let mut next = [0; MOST_READINGS];
            let mut next_count = 0;
            for &at in &places[..count] {
                let Some(left) = self.comparisons_left.checked_sub(1) else {
                    self.gave_up = true;
                    return Spelling::GaveUp;
                };
                self.comparisons_left = left;
                for layers in 0..=ENCODING_LAYERS {
                    let found = read(text, at, layers).filter(|&(read, _)| read == byte);
                    let Some((_, after)) = found else {
                        continue;
                    };
                    if next[..next_count].contains(&after) {
                        continue;
                    }
                    if next_count == MOST_READINGS {
                        // More readings than are followed.
                        self.comparisons_left = 0;
                        self.gave_up = true;
                        return Spelling::GaveUp;
                    }
                    next[next_count] = after;
                    next_count += 1;
                }
            }
            if next_count == 0 {
                return Spelling::Absent;
            }
            (places, count) = (next, next_count);
        }
        Spelling::Ends(places[..count].iter().copied().max().unwrap_or(start))
    }
}

/// Reads the byte at `at` through `layers` layers of percent-encoding.
/// Returns it with the place the next byte starts at.
fn read(text: &[u8], at: usize, layers: usize) -> Option<(u8, usize)> {
    fn hex(digit: u8) -> Option<u8> {
        char::from(digit)
            .to_digit(16)
            .and_then(|value| u8::try_from(value).ok())
    }

    let Some(inner) = layers.checked_sub(1) else {
        return text.get(at).map(|&byte| (byte, at + 1));
    };
    let (first, after) = read(text, at, inner)?;
    if first == b'%' {
        let encoded = read(text, after, inner).and_then(|(high, between)| {
            let (low, end) = read(text, between, inner)?;
            Some((hex(high)?, hex(low)?, end))
        });
        if let Some((high, low, end)) = encoded {
            return Some((high << 4 | low, end));
        }
    }
    Some((first, after))
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Google Play Developer API answered {}",
            self.status
        )?;
        if let Some(reason) = self.reason() {
            write!(formatter, " ({reason})")?;
        }
        if !self.message.is_empty() {
            write!(formatter, ": {}", self.message)?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Envelope {
    error: Body,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Body {
    message: Option<String>,
    status: Option<String>,
    errors: Vec<ErrorReason>,
}

#[cfg(test)]
mod tests {
    use super::{BLOTTED_OUT, Blotter, KEPT_BYTES};

    /// What is left of one text when `token` is blotted out of it.
    fn blot_out(text: &str, token: &str) -> String {
        Blotter::new(token).blot(text)
    }

    #[test]
    fn blots_out_every_spelling_of_the_token_and_nothing_else() {
        let token = "53CR3T/T0K3N";
        let cases = [
            // As it is.
            ("at tokens/53CR3T/T0K3N.", "at tokens/[purchase token]."),
            // As it is written in a request path, in either case.
            ("at 53CR3T%2FT0K3N.", "at [purchase token]."),
            ("at 53CR3T%2fT0K3N.", "at [purchase token]."),
            // Between `%` signs, the first of which reads as `%53` together
            // with the first two characters of the token.
            ("%53CR3T%2FT0K3N%", "%[purchase token]%"),
            // More encoded than it has to be, and encoded twice.
            ("at %353CR3%54%2f%540K3N.", "at [purchase token]."),
            ("at 53CR3T%252FT0K3N.", "at [purchase token]."),
            ("at 53CR3T%25%32%46T0K3N.", "at [purchase token]."),
            // Twice in one text.
            (
                "53CR3T/T0K3N as 53CR3T%2FT0K3N",
                "[purchase token] as [purchase token]",
            ),
            // The rest of the text is not decoded.
            (
                "53CR3T%2FT0K3N line%0Abreak 100%25",
                "[purchase token] line%0Abreak 100%25",
            ),
            // No token.
            ("bad value %7B, 53CR3T only", "bad value %7B, 53CR3T only"),
        ];

        for (text, expected) in cases {
            assert_eq!(blot_out(text, token), expected, "{text}");
        }
    }

    #[test]
    fn blots_out_a_token_that_holds_a_percent_sign() {
        let token = "a%41b";

        // As it is, written in a request path, and encoded twice.
        for text in ["<a%41b>", "<a%2541b>", "<a%252541b>"] {
            assert_eq!(blot_out(text, token), "<[purchase token]>", "{text}");
        }
        assert_eq!(blot_out("<aAb>", token), "<aAb>");

        // A text with more than one reading. Read as it is, `%25` is the
        // whole token. Read as an encoded `%`, it is only the first byte of
        // one, and the longer spelling is the one to replace.
        assert_eq!(blot_out("<100%25>", "100%25"), "<[purchase token]>");
        assert_eq!(blot_out("<%25>", "%25"), "<[purchase token]>");
        assert_eq!(blot_out("<%2525>", "%25"), "<[purchase token]>");
        assert_eq!(blot_out("<%25252525>", "%2525"), "<[purchase token]>");
    }

    /// A small generator with a fixed seed, so that a failure can be
    /// reproduced.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % sides as u64).unwrap()
        }

        fn text(&mut self, alphabet: &[u8], longest: usize) -> String {
            (0..self.roll(longest + 1))
                .map(|_| char::from(alphabet[self.roll(alphabet.len())]))
                .collect()
        }

        /// Percent-encodes some of the bytes of `text`, in either case.
        fn encoded(&mut self, text: &str) -> String {
            text.bytes()
                .map(|byte| match self.roll(3) {
                    0 => format!("%{byte:02x}"),
                    1 => format!("%{byte:02X}"),
                    _ => char::from(byte).to_string(),
                })
                .collect()
        }
    }

    #[test]
    fn finds_every_spelling_of_tokens_made_to_be_hard_to_read() {
        // Percent signs and hex digits, so that tokens, their spellings and
        // the text around them run into each other in every way.
        const ALPHABET: &[u8] = b"%25aAfF4/1";
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);

        for _ in 0..50_000 {
            let token = format!("{}{}", dice.text(ALPHABET, 5), dice.text(ALPHABET, 1));
            if token.is_empty() {
                continue;
            }
            let once = dice.encoded(&token);
            let spelling = if dice.roll(2) == 0 {
                once
            } else {
                dice.encoded(&once)
            };
            let text = format!(
                "{}{spelling}{}",
                dice.text(ALPHABET, 4),
                dice.text(ALPHABET, 4)
            );

            let kept = blot_out(&text, &token).replace(BLOTTED_OUT, "\u{0}");

            assert!(
                !kept.contains(&spelling),
                "the token {token:?}, spelled {spelling:?} in {text:?}, is still in {kept:?}"
            );
        }
    }

    #[test]
    fn leaves_the_text_alone_when_the_token_is_empty() {
        assert_eq!(blot_out("nothing to hide", ""), "nothing to hide");
    }

    #[test]
    fn blots_out_a_token_the_cut_of_a_long_text_falls_in() {
        for (token, kept_of_the_spelling, text) in [
            // The cut falls between two characters of the token.
            ("S3CR3T/T0K3N", 5, "S3CR3T/T0K3N and more"),
            // It falls inside the encoding of one.
            ("S3CR3T/T0K3N", 5, "S3C%523T%2FT0K3N and more"),
            // It falls inside the encoding of a `%` that the token holds.
            ("S3CR3T%Z", 8, "S3CR3T%25Z and more"),
        ] {
            let filler = "x".repeat(KEPT_BYTES - kept_of_the_spelling);

            let kept = blot_out(&format!("{filler}{text}"), token);

            assert_eq!(kept, format!("{filler}{BLOTTED_OUT}"), "{text}");
        }
    }

    #[test]
    fn keeps_text_that_only_begins_like_the_token() {
        // At the cut: `%Z` encodes nothing, so this is not the token.
        let filler = "x".repeat(KEPT_BYTES - 8);
        let kept = blot_out(&format!("{filler}S3CR3T%ZZZ"), "S3CR3T/Z");
        assert_eq!(kept, format!("{filler}S3CR3T%Z"));

        // At the end of a text that is not cut.
        assert_eq!(blot_out("costs S3", "S3CR3T/T0K3N"), "costs S3");
    }

    #[test]
    fn cuts_a_long_text_between_characters() {
        let text = "é".repeat(KEPT_BYTES);

        let kept = blot_out(&text, "TOKEN");

        assert!(kept.len() <= KEPT_BYTES);
        assert!(kept.chars().all(|character| character == 'é'));
    }

    #[test]
    fn gives_up_on_a_text_that_almost_spells_a_long_token() {
        let token = format!("{}b", "a".repeat(100_000));
        let text = "a".repeat(1_000_000);
        let mut blotter = Blotter::new(&token);

        // Nothing of the text was searched to the end, so nothing is kept.
        assert_eq!(blotter.blot(&text), "");
        assert!(blotter.gave_up());
    }

    #[test]
    fn gives_up_on_a_response_whose_texts_take_too_much_work() {
        // Every place in every text spells most of the token before it turns
        // out not to spell it.
        let token = format!("{}B", "A".repeat(KEPT_BYTES - 1));
        let text = "A".repeat(KEPT_BYTES);
        let mut blotter = Blotter::new(&token);

        let kept: Vec<String> = (0..1000).map(|_| blotter.blot(&text)).collect();

        assert!(blotter.gave_up());
        // The first text keeps what was searched before that. The rest of
        // it, and the texts after it, are left out.
        assert!(!kept[0].is_empty() && kept[0].len() < text.len());
        assert!(text.starts_with(&kept[0]));
        assert!(kept[1..].iter().all(String::is_empty));
    }

    #[test]
    fn gives_up_between_characters() {
        let token = format!("{}B", "A".repeat(KEPT_BYTES - 1));
        let mut gave_up_among_the_wide_characters = false;

        // The two runs of `A` use up nearly all the comparisons, the second
        // one a different share each time, so that the search is given up
        // at a different place among the characters that follow.
        for second_run in 0..=24 {
            let text = format!(
                "{}가{}{}",
                "A".repeat(445),
                "A".repeat(second_run),
                "가".repeat(150)
            );
            let mut blotter = Blotter::new(&token);

            let kept = blotter.blot(&text);

            // What is kept is the beginning of the text, up to the end of a
            // character.
            assert!(text.starts_with(&kept), "{second_run}: {kept:?}");
            gave_up_among_the_wide_characters |=
                blotter.gave_up() && kept.ends_with("가가") && kept.len() < text.len();
        }
        assert!(gave_up_among_the_wide_characters);
    }

    #[test]
    fn keeps_an_identifier_whole_or_not_at_all() {
        let token = format!("{}B", "A".repeat(KEPT_BYTES - 1));
        let mut blotter = Blotter::new(&token);

        let searched = blotter.blot_whole(Some("backendError".to_owned()));
        // The search is given up in this one.
        let half_searched = blotter.blot_whole(Some("A".repeat(KEPT_BYTES)));
        let not_searched = blotter.blot_whole(Some("backendError".to_owned()));

        assert_eq!(searched.as_deref(), Some("backendError"));
        assert_eq!(half_searched, None);
        assert_eq!(not_searched, None);
        assert_eq!(blotter.blot_whole(None), None);
    }

    #[test]
    fn does_not_give_up_on_a_response_of_ordinary_size() {
        let token = "S3CR3T-T0K3N.".repeat(15);
        let text = format!(
            "{}The purchase token {token} is no longer valid.",
            "Lorem ipsum dolor sit amet. ".repeat(25)
        );
        let mut blotter = Blotter::new(&token);

        for _ in 0..20 {
            let kept = blotter.blot(&text);

            assert!(
                kept.ends_with("The purchase token [purchase token] is no longer valid."),
                "{kept}"
            );
        }
        assert!(!blotter.gave_up());
    }
}
