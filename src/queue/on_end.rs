// SPDX-License-Identifier: MIT OR Apache-2.0
//! The words of `[queue.held] on_end`, read in every build: the program first, with no
//! placeholder, then its arguments, each text with placeholders (`{id}`, `{asker}`, `{exit}`,
//! `{state}`, `{report}`) anywhere in it; `{{` and `}}` are a literal brace. Filled, each value
//! is put in as text, never split or read again; and no argument may begin with `-` from a
//! value, so nothing given by a person can be read by the program as an option.

/// The placeholders `on_end` fills.
pub const PLACEHOLDERS: &[&str] = &["id", "asker", "exit", "state", "report"];

/// A part of a word: text, or a placeholder by name.
#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Value(&'static str),
}

/// A word's parts, in order; or why it cannot be read.
fn parts(word: &str) -> Result<Vec<Part>, String> {
    let mut out = vec![];
    let mut text = String::new();
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                text.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                text.push('}');
            }
            '{' => {
                let name: String = chars.by_ref().take_while(|c| *c != '}').collect();
                if !word.contains(&format!("{{{name}}}")) {
                    return Err(format!(
                        "{word:?} has a {{ that is not closed (write {{{{ for a brace)"
                    ));
                }
                let Some(known) = PLACEHOLDERS.iter().find(|p| **p == name) else {
                    return Err(format!(
                        "{word:?}: {{{name}}} is no placeholder of on_end's (they are {{id}}, {{asker}}, {{exit}}, {{state}} and {{report}}; write {{{{ for a brace)"
                    ));
                };
                if !text.is_empty() {
                    out.push(Part::Text(std::mem::take(&mut text)));
                }
                out.push(Part::Value(known));
            }
            '}' => {
                return Err(format!("{word:?} has a }} alone (write }}}} for a brace)"));
            }
            c => text.push(c),
        }
    }
    if !text.is_empty() {
        out.push(Part::Text(text));
    }
    Ok(out)
}

/// `on_end` checked where it is read: at least its program, which holds no placeholder, and
/// every placeholder of its arguments one it knows.
pub fn checked(words: &[String]) -> Result<(), String> {
    let Some(program) = words.first() else {
        return Err(
            "[queue.held] on_end = []: it is the program to run and its arguments, the program first"
                .into(),
        );
    };
    let p = parts(program).map_err(|e| format!("[queue.held] on_end: {e}"))?;
    if program.trim().is_empty() || p.iter().any(|x| matches!(x, Part::Value(_))) {
        return Err(format!(
            "[queue.held] on_end: its program {program:?} must be a program's name or path, fixed: placeholders go in the arguments after it"
        ));
    }
    for w in &words[1..] {
        parts(w).map_err(|e| format!("[queue.held] on_end: {e}"))?;
    }
    Ok(())
}

/// The words filled with `values` (each placeholder's name and its text); or why they may not
/// be run: an argument that would begin with `-` from a value.
pub fn filled(words: &[String], values: &[(&str, String)]) -> Result<Vec<String>, String> {
    let mut out = vec![];
    for (i, w) in words.iter().enumerate() {
        let p = parts(w)?;
        let mut s = String::new();
        for part in &p {
            match part {
                Part::Text(t) => s.push_str(t),
                Part::Value(name) => s.push_str(
                    values
                        .iter()
                        .find(|(k, _)| k == name)
                        .map_or("", |(_, v)| v.as_str()),
                ),
            }
        }
        if i > 0
            && s.starts_with('-')
            && let Some(Part::Value(name)) = p.first()
        {
            return Err(format!(
                "its argument {w:?} would begin with \"-\" from the value of {{{name}}}, which its program could read as an option"
            ));
        }
        out.push(s);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn braces_placeholders_and_refusals() {
        let v = [("id", "3".to_string()), ("asker", "-rf".to_string())];
        assert_eq!(
            filled(&words(&["n", "{{id}}", "#{id}", "--to={asker}"]), &v).unwrap(),
            ["n", "{id}", "#3", "--to=-rf"]
        );
        assert!(filled(&words(&["n", "{asker}"]), &v).is_err());
        assert!(checked(&words(&["n", "{id"])).is_err());
        assert!(checked(&words(&["n", "id}"])).is_err());
        assert!(checked(&words(&["n", "{nope}"])).is_err());
        assert!(checked(&words(&["{id}"])).is_err());
        assert!(checked(&words(&[])).is_err());
        assert!(checked(&words(&["n", "{id}{state}", "{{"])).is_ok());
    }

    /// A kind is no placeholder; and none can begin with `-`.
    #[test]
    fn no_kind_begins_with_a_dash() {
        assert!(crate::timer::kind_ok("-x").is_err());
    }
}
