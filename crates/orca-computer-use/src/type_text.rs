//! Validation for literal text insertion, shared by the parser and native delivery.

#[cfg(target_os = "macos")]
use crate::protocol::Disposition;

#[cfg(any(test, target_os = "macos"))]
pub(crate) fn delivery_text(text: &str) -> String {
    text.replace("\r\n", "\n")
}

#[cfg(any(test, target_os = "macos"))]
/// How much of the text the app shows after typing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TypeProgress {
    Verified,
    /// The app shows this many characters from the start of the typed text.
    Partial(usize),
    /// The observed edit cannot be attributed to the request.
    Unverified,
}

/// AX selection offsets count UTF-16 units. Refuse offsets inside a surrogate pair.
#[cfg(any(test, target_os = "macos"))]
fn byte_offset(value: &str, mut units: usize) -> Option<usize> {
    for (index, ch) in value.char_indices() {
        if units == 0 {
            return Some(index);
        }
        units = units.checked_sub(ch.len_utf16())?;
    }
    (units == 0).then_some(value.len())
}

/// Compare the normalized payload only with the edit at the original selection.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn typed_text_progress(
    before: Option<&str>,
    after: Option<&str>,
    text: &str,
    selection: Option<(usize, usize)>,
) -> TypeProgress {
    let (Some(before), Some(after)) = (before, after) else {
        return TypeProgress::Unverified;
    };
    if before == after || text.is_empty() {
        return TypeProgress::Unverified;
    }
    let Some((location, length)) = selection else {
        // A complete append is observable without a caret. Never infer a
        // missing tail when the replacement range is unknown.
        return if after.strip_prefix(before) == Some(text) {
            TypeProgress::Verified
        } else {
            TypeProgress::Unverified
        };
    };
    let Some(start) = byte_offset(before, location) else {
        return TypeProgress::Unverified;
    };
    let Some(selected) = byte_offset(&before[start..], length) else {
        return TypeProgress::Unverified;
    };
    let Some(added) = after
        .strip_prefix(&before[..start])
        .and_then(|rest| rest.strip_suffix(&before[start + selected..]))
    else {
        return TypeProgress::Unverified;
    };
    if added == text {
        TypeProgress::Verified
    } else if !added.is_empty() && text.starts_with(added) {
        TypeProgress::Partial(added.chars().count())
    } else {
        TypeProgress::Unverified
    }
}

#[cfg(target_os = "macos")]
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
    fn readback_requires_a_new_insertion() {
        for (before, after, selection) in [
            (Some("hello"), "hello", Some((5, 0))),
            (Some("hello"), "hello", Some((0, 5))),
            (Some("hello"), "hello!", Some((5, 0))),
            (None, "hello", None),
            (Some("old"), "unrelated hel", Some((0, 3))),
            (Some("ab"), "abhel", None),
        ] {
            assert_eq!(
                typed_text_progress(before, Some(after), "hello", selection),
                TypeProgress::Unverified
            );
        }
    }

    #[test]
    fn normalized_and_mid_field_input_never_replay_the_whole_request() {
        assert_eq!(
            typed_text_progress(
                Some(""),
                Some("a\nb"),
                &delivery_text("a\r\nb"),
                Some((0, 0))
            ),
            TypeProgress::Verified
        );
        assert_eq!(
            typed_text_progress(Some("abcd"), Some("abXcd"), "XY", Some((2, 0))),
            TypeProgress::Partial(1)
        );
        assert_eq!(
            typed_text_progress(Some("abcd"), Some("abcd"), "XY", Some((2, 0))),
            TypeProgress::Unverified
        );
        assert_eq!(
            typed_text_progress(Some("🦀old!"), Some("🦀新!"), "新", Some((2, 3))),
            TypeProgress::Verified
        );
        assert_eq!(
            typed_text_progress(Some("🦀old!"), Some("🦀新!"), "新", Some((1, 3))),
            TypeProgress::Unverified
        );
    }

    #[test]
    fn appended_text_verifies_and_a_dropped_tail_reports_confirmed_characters() {
        assert_eq!(
            typed_text_progress(Some(""), Some("hello"), "hello", None),
            TypeProgress::Verified
        );
        for (after, expected) in [
            (Some("abhello"), TypeProgress::Verified),
            (Some("abhel"), TypeProgress::Partial(3)),
            (Some("ab"), TypeProgress::Unverified),
            (None, TypeProgress::Unverified),
        ] {
            assert_eq!(
                typed_text_progress(Some("ab"), after, "hello", Some((2, 0))),
                expected
            );
        }
    }
}
