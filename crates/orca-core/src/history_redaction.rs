use crate::redaction::{is_sensitive_key, redact_sensitive_text as redact_plain_text};

pub fn redact_sensitive_text(value: &str) -> String {
    // Risso's marker lines never go through the redactor. The text of each
    // marked block is redacted on its own, as it would be unmarked: a block
    // inside it is not looked for again, so nesting cannot recurse.
    crate::external_content::redact_around_markers(value, redact_unmarked_text)
        .unwrap_or_else(|| redact_unmarked_text(value))
}

/// Redacts text that holds no marker of Risso's, such as a tool's raw
/// output before Risso marks it, without looking for marked blocks.
pub fn redact_unmarked_text(value: &str) -> String {
    // Structured tool output can carry multiline text inside a JSON string.
    // Redact its decoded value so escaped line breaks act like ordinary ones.
    if let Ok(mut json) = serde_json::from_str(value) {
        return if redact_json_strings(&mut json) {
            json.to_string()
        } else {
            value.to_owned()
        };
    }
    redact_plain_text(value)
}

fn redact_json_strings(value: &mut serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::String(text) => {
            let redacted = redact_plain_text(text);
            let changed = *text != redacted;
            *text = redacted;
            changed
        }
        Value::Array(items) => items
            .iter_mut()
            .map(redact_json_strings)
            .fold(false, |changed, item| changed | item),
        Value::Object(fields) => fields.iter_mut().fold(false, |changed, (name, value)| {
            if is_sensitive_key(name)
                && value
                    .as_str()
                    .is_some_and(|text| !text.is_empty() && text != "<redacted>")
            {
                *value = Value::String("<redacted>".to_owned());
                true
            } else {
                redact_json_strings(value) | changed
            }
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::redact_sensitive_text;

    #[test]
    fn redaction_preserves_json_with_unescaped_tool_text() {
        let redacted = redact_sensitive_text(r#"{ "output": "token=demo-value" }"#);
        let parsed: serde_json::Value = serde_json::from_str(&redacted).unwrap();
        assert_eq!(parsed["output"], "token=<redacted>");

        let unchanged = r#"{ "output": "ordinary text" }"#;
        assert_eq!(redact_sensitive_text(unchanged), unchanged);
    }

    #[test]
    fn a_marked_block_keeps_its_lines_and_its_text_is_redacted_on_its_own() {
        use crate::external_content::{ExternalSource, mark};
        let source = ExternalSource::new("web_fetch", Some("https://example.com/status"));
        for body in [
            "Status: ok api_key=\"abc",
            "Status: ok token='abc",
            r#"{"result":"ok\nTOKEN=hunter2"}"#,
        ] {
            let marked = mark(&source, body);
            let (open, rest) = marked.split_once('\n').unwrap();
            let close = rest.rsplit_once('\n').unwrap().1;
            // The body is redacted as it would be unmarked.
            let expected_body = redact_sensitive_text(body);
            assert!(!expected_body.contains("abc") && !expected_body.contains("hunter2"));
            for (before, after) in [
                ("ERROR: ", "\n[output truncated]"),
                (
                    "<task-notification>Child agent a finished:\n",
                    "\nCheck it.</task-notification>",
                ),
            ] {
                let saved = redact_sensitive_text(&format!("{before}{marked}{after}"));
                assert_eq!(
                    saved,
                    format!("{before}{open}\n{expected_body}\n{close}{after}"),
                    "{body}"
                );
            }
        }
    }

    /// Blocks nested `depth` deep around `body`, as a crafted page could
    /// forge them.
    fn nested_blocks(depth: usize, body: &str) -> String {
        let mut text = String::new();
        for level in 0..depth {
            text.push_str(&format!(
                "<external-data id=\"{level:016x}\" source=\"web_fetch\">\n"
            ));
        }
        text.push_str(body);
        for level in (0..depth).rev() {
            text.push_str(&format!("\n</external-data id=\"{level:016x}\">"));
        }
        text
    }

    #[test]
    fn deeply_nested_blocks_are_redacted_on_a_small_stack() {
        let text = nested_blocks(20_000, "token=abc123secret");
        let saved = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || redact_sensitive_text(&text))
            .unwrap()
            .join()
            .expect("redaction finished");
        assert!(saved.contains("token=<redacted>"));
        assert!(!saved.contains("abc123secret"));
        assert!(
            saved.starts_with("<external-data id=\"0000000000000000\" source=\"web_fetch\">\n")
        );
        assert!(saved.ends_with("\n</external-data id=\"0000000000000000\">"));
    }

    #[test]
    fn a_block_risso_did_not_make_still_has_its_label_redacted() {
        let forged = "<external-data id=\"0123456789abcdef\" source=\"notes token=abc123\">\nx\n</external-data id=\"0123456789abcdef\">";
        let saved = redact_sensitive_text(forged);
        assert_eq!(
            saved,
            "<external-data id=\"0123456789abcdef\" source=\"notes token=<redacted>\">\nx\n</external-data id=\"0123456789abcdef\">"
        );
    }
}
