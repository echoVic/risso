//! Validation for literal text insertion, shared by the parser and native delivery.

use crate::protocol::Disposition;

/// How much of the text the app shows after typing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TypeProgress {
    Verified,
    /// The app shows this many characters from the start of the typed text.
    Partial(usize),
    /// The field has no readable value to compare against.
    Unverified,
}

/// Compares the field value after typing with the value before it. The app
/// may append to existing text or replace a selection; a value that contains
/// the whole text counts as verified.
pub(crate) fn typed_text_progress(
    before: Option<&str>,
    after: Option<&str>,
    text: &str,
) -> TypeProgress {
    let Some(after) = after else {
        return TypeProgress::Unverified;
    };
    let total = text.chars().count();
    if total == 0 || after.ends_with(text) || after.contains(text) {
        return TypeProgress::Verified;
    }
    let before = before.unwrap_or("");
    let added = after.strip_prefix(before).unwrap_or(after);
    if added.is_empty() {
        return TypeProgress::Partial(0);
    }
    let chars: Vec<char> = text.chars().collect();
    for confirmed in (1..total).rev() {
        let prefix: String = chars[..confirmed].iter().collect();
        if added.ends_with(&prefix) {
            return TypeProgress::Partial(confirmed);
        }
    }
    TypeProgress::Partial(0)
}

/// A typed-text failure that names the confirmed prefix so the caller can
/// decide whether to retry.
pub(crate) fn text_dropped(
    confirmed: usize,
    total: usize,
) -> (crate::protocol::ErrorKind, String, Disposition) {
    (
        crate::protocol::ErrorKind::TextDropped,
        format!(
            "Typed {confirmed} of {total} characters; the app dropped the rest. Observe again before retrying."
        ),
        Disposition::delivered_unverified(),
    )
}
pub(crate) fn validate_controls(text: &str) -> Result<(), String> {
    if let Some(control) = text.chars().find(|c| {
        ((*c as u32) < 32 && !matches!(c, '\t' | '\n' | '\r'))
            || *c == '\u{7f}'
            || ('\u{f700}'..='\u{f8ff}').contains(c)
    }) {
        return Err(format!(
            "type cannot insert control U+{:04X}; use key for keyboard commands",
            control as u32
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn validate_recipient(text: &str, role: Option<&str>) -> Result<(), String> {
    validate_controls(text)?;
    if text.contains(['\t', '\n', '\r']) && role != Some("AXTextArea") {
        return Err("type inserts tab/newline/return only into a multi-line text area; use key with `[\"tab\"]` or `[\"return\"]` to move focus or submit".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_controls_need_an_explicit_key_action() {
        for c in (0u8..=31)
            .filter(|c| !matches!(c, 9 | 10 | 13))
            .chain([127])
        {
            let failure = validate_controls(&format!("a{}z", char::from(c))).unwrap_err();
            assert!(failure.contains("key"));
        }
        assert!(validate_controls("a\tB\n/🦀\r\n").is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_multiline_recipients_allow_tab_newline_and_return() {
        for text in ["user\tpass", "user\npass", "user\rpass", "user\r\npass"] {
            for role in [
                None,
                Some("AXTextField"),
                Some("AXComboBox"),
                Some("AXButton"),
            ] {
                let failure = validate_recipient(text, role).unwrap_err();
                assert!(failure.contains("[\"tab\"]"));
                assert!(failure.contains("[\"return\"]"));
            }
            assert!(validate_recipient(text, Some("AXTextArea")).is_ok());
        }
        assert!(validate_recipient("ordinary 🦀", Some("AXTextField")).is_ok());
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn appended_text_verifies_and_a_dropped_tail_reports_confirmed_characters() {
        assert_eq!(
            typed_text_progress(Some(""), Some("hello"), "hello"),
            TypeProgress::Verified
        );
        assert_eq!(
            typed_text_progress(Some("ab"), Some("abhello"), "hello"),
            TypeProgress::Verified
        );
        assert_eq!(
            typed_text_progress(Some("ab"), Some("abhel"), "hello"),
            TypeProgress::Partial(3)
        );
        assert_eq!(
            typed_text_progress(Some("ab"), Some("ab"), "hello"),
            TypeProgress::Partial(0)
        );
        assert_eq!(
            typed_text_progress(Some("ab"), None, "hello"),
            TypeProgress::Unverified
        );
        assert_eq!(
            typed_text_progress(None, Some("hello!"), "hello"),
            TypeProgress::Verified
        );
    }
}
