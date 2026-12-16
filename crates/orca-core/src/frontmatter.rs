//! YAML front matter shared by Markdown-based file formats.

use serde::{Serialize, de::DeserializeOwned};

pub fn split(content: &str) -> Result<(&str, &str), String> {
    let rest = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))
        .ok_or("agent definition must start with a YAML frontmatter delimiter")?;
    // Only delimiters are scanned as lines. All frontmatter syntax is parsed by YAML.
    let end = rest
        .split_inclusive('\n')
        .scan(0, |offset, line| {
            let current = *offset;
            *offset += line.len();
            Some((current, line))
        })
        .find(|(_, line)| line.trim_end_matches(['\r', '\n']) == "---")
        .ok_or("agent definition is missing its closing frontmatter delimiter")?;
    Ok((&rest[..end.0], &rest[end.0 + end.1.len()..]))
}

pub fn parse<T: DeserializeOwned>(yaml: &str) -> Result<T, String> {
    serde_yaml_ng::from_str(yaml).map_err(|error| error.to_string())
}

pub fn render<T: Serialize>(header: &T, body: &str) -> Result<String, String> {
    let yaml = serde_yaml_ng::to_string(header).map_err(|error| error.to_string())?;
    let body = body.replace("\r\n", "\n");
    Ok(format!("---\n{yaml}---\n{body}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[test]
    fn splits_lf_and_crlf_at_delimiter_lines() {
        for ending in ["\n", "\r\n"] {
            let header = format!("name: x{ending}");
            let body = format!("---inside{ending}end");
            let text = format!("---{ending}{header}---{ending}{body}");
            assert_eq!(split(&text).unwrap(), (header.as_str(), body.as_str()));
        }
    }

    #[test]
    fn rejects_missing_opening_delimiter() {
        assert!(split("name: x\n---\nbody").is_err());
    }

    #[test]
    fn rejects_missing_closing_delimiter() {
        assert!(split("---\nname: x\n---inside\nbody").is_err());
    }

    #[test]
    fn yaml_descriptions_round_trip_with_markdown_body() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Header {
            description: String,
        }
        for description in ["Note: x", "hash # kept", "[a]", "中文说明"] {
            let header = Header {
                description: description.into(),
            };
            let file = render(&header, "one\r\ntwo").unwrap();
            let (yaml, body) = split(&file).unwrap();
            assert_eq!(parse::<Header>(yaml).unwrap(), header);
            assert_eq!(body, "one\ntwo\n");
        }
    }
}
