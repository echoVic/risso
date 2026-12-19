//! Shared redaction for diagnostics and persisted text.

pub fn redact_sensitive_text(value: &str) -> String {
    redact_standalone_secret_tokens(&redact_keyed_secret_values(value))
}

fn redact_keyed_secret_values(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = String::with_capacity(value.len());
    let mut cursor = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'=' && bytes[index] != b':' {
            index += 1;
            continue;
        }

        let key_end = bytes[..index].trim_ascii_end().len();
        let Some(key_start) = key_start_before_delimiter(bytes, key_end) else {
            index += 1;
            continue;
        };
        let key = trim_key_candidate(&value[key_start..key_end]);
        if !is_sensitive_key(key) {
            index += 1;
            continue;
        }

        let mut value_start = index + 1;
        while value_start < bytes.len() && bytes[value_start].is_ascii_whitespace() {
            value_start += 1;
        }
        let quote = (value_start < bytes.len()
            && (bytes[value_start] == b'"' || bytes[value_start] == b'\''))
            .then(|| bytes[value_start]);
        let content_start = if quote.is_some() {
            value_start + 1
        } else {
            value_start
        };
        let content_end = if let Some(quote) = quote {
            quoted_value_end(bytes, content_start, quote)
        } else {
            let url_query = key_is_in_url_query(&value[..key_start]);
            let end = unquoted_value_end(bytes, content_start, url_query);
            let scheme = &value[content_start..end];
            if key.to_ascii_lowercase().contains("authorization")
                && (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic"))
            {
                let mut credential_start = end;
                while matches!(bytes.get(credential_start), Some(b' ' | b'\t')) {
                    credential_start += 1;
                }
                let credential_end = unquoted_value_end(bytes, credential_start, url_query);
                if credential_end > credential_start {
                    credential_end
                } else {
                    end
                }
            } else {
                end
            }
        };
        if content_start == content_end {
            index += 1;
            continue;
        }

        output.push_str(&value[cursor..content_start]);
        output.push_str("<redacted>");
        if quote.is_some() && content_end < bytes.len() {
            output.push(bytes[content_end] as char);
            cursor = content_end + 1;
            index = cursor;
        } else {
            cursor = content_end;
            index = cursor;
        }
    }
    output.push_str(&value[cursor..]);
    output
}

fn key_start_before_delimiter(bytes: &[u8], delimiter_index: usize) -> Option<usize> {
    let mut start = delimiter_index;
    while start > 0 {
        let previous = bytes[start - 1];
        if previous.is_ascii_whitespace()
            || matches!(previous, b'{' | b'[' | b',' | b';' | b'(' | b'?' | b'&')
        {
            break;
        }
        if matches!(previous, b':' | b'=') {
            return None;
        }
        start -= 1;
    }
    Some(start)
}

fn trim_key_candidate(key: &str) -> &str {
    key.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '{' | '[' | ','))
}

pub(super) fn is_sensitive_key(key: &str) -> bool {
    // A key is a config, env, or JSON name. A path or a code span before a
    // colon (`auth/token.py`: …) is prose naming a file, not a credential.
    if key.is_empty()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'$'))
    {
        return false;
    }
    let key = key.to_ascii_lowercase();
    key.contains("api_key")
        || key.contains("api-key")
        || key.contains("apikey")
        || key.contains("token")
        || key.contains("password")
        || key.contains("secret")
        || key.contains("authorization")
}

fn quoted_value_end(bytes: &[u8], mut index: usize, quote: u8) -> usize {
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == quote {
            return index;
        }
        index += 1;
    }
    index
}

fn key_is_in_url_query(prefix: &str) -> bool {
    let token = prefix
        .rsplit(|ch: char| {
            ch.is_whitespace() || matches!(ch, '\"' | '\'' | '{' | '[' | '(' | ',' | ';')
        })
        .next()
        .unwrap_or(prefix);
    let Some(scheme_end) = token.find("://") else {
        return false;
    };
    let Some(query_start) = token.find('?') else {
        return false;
    };
    scheme_end < query_start && !token.contains('#')
}

fn unquoted_value_end(bytes: &[u8], mut index: usize, url_query: bool) -> usize {
    while let Some(&byte) = bytes.get(index) {
        if byte.is_ascii_whitespace()
            || matches!(byte, b',' | b'}' | b']' | b';')
            || (url_query && matches!(byte, b'&' | b'#'))
        {
            break;
        }
        index += 1;
    }
    index
}

fn redact_standalone_secret_tokens(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut token = String::new();
    for ch in value.chars() {
        if is_secret_token_boundary(ch) {
            push_redacted_token(&mut output, &mut token);
            output.push(ch);
        } else {
            token.push(ch);
        }
    }
    push_redacted_token(&mut output, &mut token);
    output
}

fn is_secret_token_boundary(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '{' | '}' | '[' | ']' | ',' | ':')
}

fn push_redacted_token(output: &mut String, token: &mut String) {
    if token.is_empty() {
        return;
    }
    if looks_like_standalone_secret(token) {
        output.push_str("<redacted>");
    } else {
        push_with_credentials_redacted(output, token);
    }
    token.clear();
}

/// Bytes that continue a word around a credential. Anything else, including
/// CJK text and full-width punctuation, is a boundary.
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_base64url_byte(byte: u8) -> bool {
    is_word_byte(byte)
}

fn is_upper_or_digit(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

fn is_slack_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-'
}

fn is_github_pat_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

enum CredentialLength {
    AtLeast(usize),
    /// The tail has exactly this many bytes and is not followed by a byte of
    /// the second class.
    Exactly(usize, fn(u8) -> bool),
}

struct CredentialFormat {
    prefix: &'static str,
    tail: fn(u8) -> bool,
    length: CredentialLength,
}

const CREDENTIAL_FORMATS: &[CredentialFormat] = {
    use CredentialLength::{AtLeast, Exactly};
    const fn format(
        prefix: &'static str,
        tail: fn(u8) -> bool,
        length: CredentialLength,
    ) -> CredentialFormat {
        CredentialFormat {
            prefix,
            tail,
            length,
        }
    }
    let alnum: fn(u8) -> bool = |byte| byte.is_ascii_alphanumeric();
    &[
        format("ghp_", alnum, AtLeast(30)),
        format("gho_", alnum, AtLeast(30)),
        format("ghu_", alnum, AtLeast(30)),
        format("ghs_", alnum, AtLeast(30)),
        format("ghr_", alnum, AtLeast(30)),
        format("github_pat_", is_github_pat_byte, AtLeast(20)),
        format("glpat-", is_word_byte, AtLeast(20)),
        format("xoxb-", is_slack_byte, AtLeast(10)),
        format("xoxp-", is_slack_byte, AtLeast(10)),
        format("xoxa-", is_slack_byte, AtLeast(10)),
        format("xoxr-", is_slack_byte, AtLeast(10)),
        format("xoxs-", is_slack_byte, AtLeast(10)),
        format("AKIA", is_upper_or_digit, Exactly(16, alnum)),
        format("ASIA", is_upper_or_digit, Exactly(16, alnum)),
        format("AIza", is_word_byte, Exactly(35, is_word_byte)),
        format("hf_", alnum, AtLeast(30)),
        format("npm_", alnum, Exactly(36, alnum)),
    ]
};

const JWT_PART_MIN: usize = 10;
/// The payload of a token whose claims are `{}`. It is shorter than
/// `JWT_PART_MIN` but still marks a signed token.
const JWT_EMPTY_CLAIMS: &[u8] = b"e30";

/// Copies `token`, replacing each well-known credential that starts at a word
/// boundary with `<redacted>`. Every attempt only reads word bytes and at most
/// three dot-separated parts, so the scan stays linear in the token.
fn push_with_credentials_redacted(output: &mut String, token: &str) {
    let bytes = token.as_bytes();
    let mut cursor = 0;
    let mut index = 0;
    while index < bytes.len() {
        let at_boundary = index == 0 || !is_word_byte(bytes[index - 1]);
        if at_boundary && let Some(end) = credential_end(bytes, index) {
            output.push_str(&token[cursor..index]);
            output.push_str("<redacted>");
            cursor = end;
            index = end;
        } else {
            index += 1;
        }
    }
    output.push_str(&token[cursor..]);
}

fn run_end(bytes: &[u8], start: usize, class: fn(u8) -> bool) -> usize {
    start
        + bytes[start..]
            .iter()
            .take_while(|&&byte| class(byte))
            .count()
}

fn credential_end(bytes: &[u8], start: usize) -> Option<usize> {
    let rest = &bytes[start..];
    if rest.starts_with(b"eyJ") {
        return jwt_end(bytes, start);
    }
    let format = CREDENTIAL_FORMATS
        .iter()
        .find(|format| rest.starts_with(format.prefix.as_bytes()))?;
    let tail_start = start + format.prefix.len();
    match format.length {
        CredentialLength::AtLeast(min) => {
            let end = run_end(bytes, tail_start, format.tail);
            (end - tail_start >= min).then_some(end)
        }
        CredentialLength::Exactly(length, followed_by) => {
            let end = tail_start + length;
            let tail = bytes.get(tail_start..end)?;
            (tail.iter().all(|&byte| (format.tail)(byte))
                && !bytes.get(end).is_some_and(|&byte| followed_by(byte)))
            .then_some(end)
        }
    }
}

fn jwt_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut end = start;
    for part in 0..3 {
        if part > 0 {
            if bytes.get(end) != Some(&b'.') {
                return None;
            }
            end += 1;
        }
        let part_end = run_end(bytes, end, is_base64url_byte);
        let empty_claims = part == 1 && &bytes[end..part_end] == JWT_EMPTY_CLAIMS;
        if part_end - end < JWT_PART_MIN && !empty_claims {
            return None;
        }
        end = part_end;
    }
    Some(end)
}

fn looks_like_standalone_secret(token: &str) -> bool {
    let trimmed = token.trim_matches(|ch: char| {
        matches!(
            ch,
            '.' | ';' | ')' | '(' | '<' | '>' | '`' | '"' | '\'' | '='
        )
    });
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("sk-")
        || (trimmed.len() >= 16
            && lower.contains("secret")
            && (lower.contains("token")
                || lower.contains("password")
                || lower.contains("key")
                || lower.contains("test")))
}

#[cfg(test)]
mod tests {
    use super::redact_sensitive_text;

    #[test]
    fn redaction_handles_long_punctuation_without_rescanning_it() {
        let input = ":".repeat(65_536);
        let started = std::time::Instant::now();
        assert_eq!(redact_sensitive_text(&input), input);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn diagnostic_redaction_covers_unquoted_authorization_values() {
        for scheme in ["Bearer", "bAsIc"] {
            let input = format!("Authorization: {scheme}\topaque-demo-value; next=visible");
            assert_eq!(
                redact_sensitive_text(&input),
                "Authorization: <redacted>; next=visible"
            );
        }
    }

    #[test]
    fn diagnostic_redaction_covers_api_key_headers() {
        assert_eq!(
            redact_sensitive_text(&format!("X-API-Key: {}", "opaque-example")),
            "X-API-Key: <redacted>"
        );
    }

    /// One sample of each well-known credential format. They are assembled at
    /// run time from short pieces so the source holds no complete credential.
    fn credentials() -> Vec<String> {
        let alnum = |n: usize| "A1b2C3d4".repeat(8)[..n].to_owned();
        let upper = |n: usize| "Q7".repeat(8)[..n].to_owned();
        let base64url = |n: usize| "aZ0_-".repeat(10)[..n].to_owned();
        let mut samples: Vec<String> = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "hf_", "npm_"]
            .iter()
            .map(|prefix| format!("{prefix}{}", alnum(36)))
            .collect();
        samples.extend([
            format!("ghp_{}", alnum(30)),
            format!("hf_{}", alnum(30)),
            format!("github_pat_{}_{}", alnum(11), alnum(11)),
            format!("glpat-{}", base64url(20)),
            ["xoxb", "xoxp", "xoxa", "xoxr", "xoxs"]
                .map(|prefix| format!("{prefix}-{}-{}", alnum(5), alnum(4)))
                .join(" "),
            format!("AKIA{}", upper(16)),
            format!("ASIA{}", upper(16)),
            format!("AIza{}", base64url(35)),
            format!("eyJ{}.eyJ{}.{}", alnum(7), base64url(12), base64url(10)),
            // A signed token with no claims: `{}` encodes as `e30`.
            format!("eyJ{}.e30.{}", alnum(7), base64url(10)),
        ]);
        samples
    }

    fn redacted(sample: &str) -> String {
        sample
            .split(' ')
            .map(|_| "<redacted>")
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn well_known_credentials_are_redacted_on_their_own() {
        for (index, sample) in credentials().iter().enumerate() {
            assert_eq!(
                redact_sensitive_text(&format!("use {sample} today")),
                format!("use {} today", redacted(sample)),
                "sample {index}"
            );
            assert_eq!(
                redact_sensitive_text(sample),
                redacted(sample),
                "sample {index}"
            );
        }
    }

    #[test]
    fn credentials_glued_to_cjk_keep_the_surrounding_text() {
        for (index, sample) in credentials().iter().enumerate() {
            if sample.contains(' ') {
                continue;
            }
            for (before, after) in [("token是", "的"), ("（", "）"), ("部署：", "。")] {
                assert_eq!(
                    redact_sensitive_text(&format!("{before}{sample}{after}")),
                    format!("{before}<redacted>{after}"),
                    "sample {index}"
                );
            }
        }
        let note = format!("- 部署机器的 token 是 ghp_{}", "Xy9".repeat(12));
        assert_eq!(
            redact_sensitive_text(&note),
            "- 部署机器的 token 是 <redacted>"
        );
    }

    #[test]
    fn credential_shaped_identifiers_are_left_alone() {
        let upper16 = "Q7".repeat(8);
        let short_jwt = ["eyJ", &"a".repeat(12), ".", "demo", ".", &"b".repeat(12)].concat();
        let plain_base64 = format!("{0}.{0}.{0}", "dGVzdGluZy1kYXRh");
        for (index, text) in [
            "hf_hub_download".to_owned(),
            "npm_config_cache".to_owned(),
            "ghp_".to_owned(),
            "ghp_short".to_owned(),
            format!("ghp_{}", "a".repeat(29)),
            "github_pat_example".to_owned(),
            "glpat-short".to_owned(),
            "xoxb-short".to_owned(),
            format!("BAKIA{upper16}"),
            format!("x_AKIA{upper16}"),
            format!("AKIA{upper16}X"),
            format!("AKIA{upper16}x"),
            format!("AKIA{}", &upper16[..15]),
            format!("AIza{}", "b".repeat(34)),
            format!("AIza{}", "b".repeat(36)),
            format!("npm_{}", "c".repeat(35)),
            format!("npm_{}", "c".repeat(37)),
            format!("myhf_{}", "d".repeat(34)),
            short_jwt,
            plain_base64,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(redact_sensitive_text(&text), text, "sample {index}");
            let prose = format!("请看 {text} 的说明");
            assert_eq!(redact_sensitive_text(&prose), prose, "sample {index}");
        }
    }

    #[test]
    fn credential_scan_stays_linear_on_long_tokens() {
        let jwt_like = format!("eyJ{}.", "a".repeat(12));
        for input in [
            "是ghp_".repeat(16_384),
            jwt_like.repeat(65_536 / jwt_like.len()),
            format!("（{}", "eyJ".repeat(21_845)),
            "a".repeat(65_536),
        ] {
            let started = std::time::Instant::now();
            redact_sensitive_text(&input);
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
        }
    }

    #[test]
    fn diagnostic_redaction_covers_json_keys_with_whitespace_before_colon() {
        assert_eq!(
            redact_sensitive_text("{\"api_key\" \t: \"opaque-demo-value\"}"),
            "{\"api_key\" \t: \"<redacted>\"}"
        );
    }
}
