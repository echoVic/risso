/// The transcript heading for a memory tool call, if its displayed fields are present.
pub fn memory_row(tool: &str, raw_arguments: &str, succeeded: bool) -> Option<String> {
    use serde_json::Value;

    match tool {
        "memory_write" if succeeded => {
            let args: Value = serde_json::from_str(raw_arguments).ok()?;
            let name = args.get("name")?.as_str()?;
            let verb = match args.get("action")?.as_str()? {
                "create" => "Remembered",
                "update" => "Updated",
                "delete" => return Some(format!("Forgot {name}")),
                _ => return None,
            };
            let description = args.get("description")?.as_str()?;
            Some(format!("{verb} {name} · {description}"))
        }
        "memory_read" => {
            let args: Value = serde_json::from_str(raw_arguments).ok()?;
            let args = args.as_object()?;
            if args.len() != 1 {
                return None;
            }
            if let Some(names) = args.get("names") {
                let names = names.as_array()?;
                if !(1..=10).contains(&names.len()) {
                    return None;
                }
                let names = names
                    .iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()?;
                Some(format!("Read memory {}", names.join(", ")))
            } else {
                let query = args.get("query")?.as_str()?;
                // A query without keywords is refused, like an empty one.
                (!query.trim().is_empty()).then(|| format!(r#"Searched memory "{query}""#))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::memory_row;

    #[test]
    fn memory_row_create_preserves_description_and_ignores_other_fields() {
        for args in [
            r#"{"action":"create","name":"release","description":"发布 · 先测试"}"#,
            r#"{"action":"create","name":"release","description":"发布 · 先测试","type":"feedback","body":"longer","project":"none","extra":true}"#,
        ] {
            assert_eq!(
                memory_row("memory_write", args, true).as_deref(),
                Some("Remembered release · 发布 · 先测试")
            );
        }
    }

    #[test]
    fn memory_row_update_and_delete() {
        for (args, expected) in [
            (
                r#"{"action":"update","name":"language","description":"Reply in Chinese"}"#,
                "Updated language · Reply in Chinese",
            ),
            (r#"{"action":"delete","name":"old"}"#, "Forgot old"),
        ] {
            assert_eq!(
                memory_row("memory_write", args, true).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn memory_row_failed_write_uses_ordinary_row() {
        let args = r#"{"action":"create","name":"release","description":"Check CI"}"#;
        assert_eq!(memory_row("memory_write", args, false), None);
    }

    #[test]
    fn memory_row_read_names_and_query() {
        for (args, expected) in [
            (
                r#"{"names":["release","language"]}"#,
                "Read memory release, language",
            ),
            (r#"{"query":"发布"}"#, r#"Searched memory "发布""#),
        ] {
            assert_eq!(
                memory_row("memory_read", args, true).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn memory_row_malformed_or_unrelated_call_uses_ordinary_row() {
        for (tool, args) in [
            ("memory_write", "invalid JSON"),
            ("memory_write", r#"{"action":"create","name":"release"}"#),
            ("memory_write", r#"{"action":"delete"}"#),
            ("memory_write", r#"{"name":"release"}"#),
            ("memory_write", r#"{"action":"rename","name":"release"}"#),
            ("memory_read", r#"{"query":"release","extra":1}"#),
            ("memory_read", r#"{"names":["release"],"query":"release"}"#),
            ("memory_read", r#"{"names":[]}"#),
            ("memory_read", r#"{"names":["a",5]}"#),
            (
                "memory_read",
                r#"{"names":["a","b","c","d","e","f","g","h","i","j","k"]}"#,
            ),
            ("memory_read", r#"{"query":""}"#),
            // No keywords: memory_read refuses the query, so there was no search.
            ("memory_read", r#"{"query":"   "}"#),
            ("memory_read", r#"{"query":" \t\n "}"#),
            ("other", r#"{"action":"delete","name":"old"}"#),
        ] {
            assert_eq!(memory_row(tool, args, true), None, "{tool} {args}");
        }
    }
}
