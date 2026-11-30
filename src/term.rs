// SPDX-License-Identifier: MIT OR Apache-2.0
//! What reaches a terminal. Text that others wrote (an issue's title, body and comments, a
//! tracker's answer) may hold control characters that a terminal obeys: set its title, clear
//! the screen, hide text, write to the clipboard. Every place `lt` prints such text passes it
//! through `visible` (or `visible_json` for JSON), which shows each control character but
//! newline and tab as an escape anyone can read; what is stored stays as it was sent.

use std::borrow::Cow;
use std::fmt::Write as _;

/// Whether a character is one a terminal may act on (C0 but newline and tab, DEL, and C1),
/// or one that makes text read other than it is: the bidirectional marks, embeddings,
/// overrides and isolates, which reorder what follows them.
fn is_control(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(
            c,
            '\u{7f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// The text with every control character but newline and tab shown as an escape: `\x1b` for
/// C0 and DEL, `\u{9b}` for C1 and the bidirectional controls (`\u{202e}`). A Windows line
/// end (`\r\n`) is a line end. Text without any comes back as it was.
pub fn visible(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_control) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            continue;
        }
        if !is_control(c) {
            out.push(c);
        } else if (c as u32) < 0x80 {
            let _ = write!(out, "\\x{:02x}", c as u32);
        } else {
            let _ = write!(out, "\\u{{{:x}}}", c as u32);
        }
    }
    Cow::Owned(out)
}

/// JSON with every control character JSON leaves raw (DEL and C1; serializers escape C0
/// already) written as a `\u00XX` escape: the same data, nothing a terminal acts on. Such a
/// character can stand only inside a string, where the escape means the same.
pub fn visible_json(json: &str) -> Cow<'_, str> {
    if !json.chars().any(is_control) {
        return Cow::Borrowed(json);
    }
    let mut out = String::with_capacity(json.len() + 16);
    for c in json.chars() {
        if is_control(c) && c != '\r' {
            let _ = write!(out, "\\u{:04x}", c as u32);
        } else if c == '\r' {
            out.push_str("\\r");
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// A count of bytes as a person reads it (`12 kB`, `3.4 MB`; powers of 1000).
pub fn bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} kB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_shown_and_the_rest_is_kept() {
        assert_eq!(visible("plain\ttext\nline"), "plain\ttext\nline");
        assert!(matches!(visible("plain"), Cow::Borrowed(_)));
        assert_eq!(
            visible("a\u{1b}]0;T\u{7}b\u{1b}[2J"),
            "a\\x1b]0;T\\x07b\\x1b[2J"
        );
        assert_eq!(visible("one\r\ntwo\rthree"), "one\ntwo\\x0dthree");
        assert_eq!(visible("x\u{9b}31m\u{7f}"), "x\\u{9b}31m\\x7f");
        assert_eq!(visible("café ✓"), "café ✓");
        // An override that would make `evil` read `live` is shown.
        assert_eq!(visible("a\u{202e}live"), "a\\u{202e}live");
        assert_eq!(visible("x\u{2066}y\u{2069}"), "x\\u{2066}y\\u{2069}");
    }

    #[test]
    fn json_keeps_its_meaning() {
        let v = serde_json::json!({"t": "a\u{9b}b\u{7f}c\u{1b}d"});
        let text = serde_json::to_string(&v).unwrap();
        let safe = visible_json(&text);
        assert!(!safe.chars().any(is_control), "{safe}");
        let back: serde_json::Value = serde_json::from_str(&safe).unwrap();
        assert_eq!(back, v);
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            /// Nothing a terminal acts on comes out, and text with nothing to show is unchanged.
            #[test]
                        fn nothing_a_terminal_obeys_is_left(s in "(\\PC|[\\x00-\\x1f\\x7f\\u{80}-\\u{9f}\\u{202a}-\\u{202e}\\u{2066}-\\u{2069}])*") {
                let v = visible(&s);
                prop_assert!(!v.chars().any(is_control), "{:?}", v);
                if !s.chars().any(is_control) {
                    prop_assert_eq!(v.as_ref(), s.as_str());
                }
            }

            /// Any JSON made safe reads back as the same value.
            #[test]
            fn json_made_safe_is_the_same_json(s in "(\\PC|[\\x00-\\x1f\\x7f\\u{80}-\\u{9f}\\u{202a}-\\u{202e}])*") {
                let v = serde_json::json!({ "s": s, "list": [s.clone()] });
                let text = serde_json::to_string_pretty(&v).unwrap();
                let safe = visible_json(&text);
                prop_assert!(!safe.chars().any(is_control), "{:?}", safe);
                let back: serde_json::Value = serde_json::from_str(&safe).unwrap();
                prop_assert_eq!(back, v);
            }
        }
    }
}
