use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobMatcher, GlobSetBuilder};
use orca_core::tool_types::{ToolRequest, ToolResult, ToolResultKind, truncate_output};
use serde::Deserialize;

use crate::{
    ResolvedWorkspacePath, resolve_workspace_read_path,
    workspace_ignore::{
        IgnoreReads, WorkspaceIgnores, global_excludes_path, in_git_directory, is_git_directory,
    },
    workspace_read::{listing_entry, open_directory, open_root},
};

#[derive(Deserialize)]
pub(crate) struct GlobArgs {
    pattern: Option<String>,
    query: Option<String>,
    mode: Option<GlobMode>,
    path: Option<String>,
    head_limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum GlobMode {
    Glob,
    Fuzzy,
}

const MAX_FUZZY_VISITS: usize = 10_000;
const MAX_FUZZY_MATCHES: usize = 200;
const DEFAULT_GLOB_HEAD_LIMIT: usize = 500;
const MAX_HIDDEN_NAME_EXPANSIONS: usize = 64;

pub fn execute(request: &ToolRequest, cwd: &Path, max_bytes: usize) -> ToolResult {
    execute_or_cancel(request, cwd, max_bytes, || false)
}

/// Like [`execute`], but stops walking once `should_cancel` says so.
pub fn execute_or_cancel(
    request: &ToolRequest,
    cwd: &Path,
    max_bytes: usize,
    should_cancel: impl Fn() -> bool,
) -> ToolResult {
    let should_cancel = &should_cancel as &dyn Fn() -> bool;
    let no_matches = || {
        ToolResult::completed_kind(
            request,
            "(no matches)".to_string(),
            false,
            ToolResultKind::NoMatches,
        )
    };
    let args = match parse_args(request) {
        Ok(args) => args,
        Err(error) => return ToolResult::failed(request, error, None),
    };
    let base = args.path.as_deref().unwrap_or(".");
    let resolved = match resolve_workspace_read_path(cwd, Some(base)) {
        Ok(path) => path,
        Err(error) => return ToolResult::failed(request, error, None),
    };
    if in_git_directory(&resolved) {
        return no_matches();
    }
    let Some(is_directory) = listing_entry(&resolved.root, &resolved.path) else {
        return no_matches();
    };

    let matches = if matches!(args.mode, Some(GlobMode::Fuzzy)) {
        let query = args
            .query
            .as_deref()
            .expect("fuzzy mode requires parsed query");
        fuzzy_matches(cwd, &resolved, query.trim(), should_cancel)
    } else {
        let pattern = args
            .pattern
            .as_deref()
            .expect("glob mode requires parsed pattern");
        let matcher = match build_matcher(pattern) {
            Ok(matcher) => matcher,
            Err(error) => return ToolResult::failed(request, error, None),
        };
        if is_directory {
            match_tree(cwd, &resolved, pattern, &matcher, should_cancel)
        } else {
            Ok(match_file(cwd, &resolved.path, &matcher))
        }
    };
    let matches = match matches {
        Ok(matches) => matches,
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
            return ToolResult::cancelled(request, "glob was cancelled", None);
        }
        Err(error) => return ToolResult::failed(request, error.to_string(), None),
    };
    if matches.is_empty() {
        return no_matches();
    }

    let output = match paginate_output(&resolved, matches, &args) {
        Ok(output) => output,
        Err(error) => return ToolResult::failed(request, error.to_string(), None),
    };
    let (output, truncated) = truncate_output(output, max_bytes);
    ToolResult::completed_kind(
        request,
        output,
        truncated,
        if truncated {
            ToolResultKind::Truncated
        } else {
            ToolResultKind::Success
        },
    )
}

fn parse_args(request: &ToolRequest) -> Result<GlobArgs, String> {
    let raw = request
        .raw_arguments
        .as_deref()
        .ok_or_else(|| "missing glob arguments JSON".to_string())?;
    let args: GlobArgs = serde_json::from_str(raw)
        .map_err(|error| format!("invalid glob arguments JSON: {error}"))?;
    let mode = args.mode.unwrap_or(GlobMode::Glob);
    match mode {
        GlobMode::Glob => {
            if args
                .pattern
                .as_deref()
                .is_none_or(|pattern| pattern.trim().is_empty())
            {
                return Err("missing required glob argument: pattern".to_string());
            }
        }
        GlobMode::Fuzzy => {
            if args
                .query
                .as_deref()
                .is_none_or(|query| query.trim().is_empty())
            {
                return Err("missing required glob fuzzy argument: query".to_string());
            }
        }
    }
    Ok(args)
}

fn fuzzy_matches(
    cwd: &Path,
    resolved: &ResolvedWorkspacePath,
    query: &str,
    should_cancel: &dyn Fn() -> bool,
) -> io::Result<Vec<(String, PathBuf)>> {
    let mut matches = Vec::new();
    let mut visited = 0;
    walk_listing(resolved, &[], should_cancel, |relative, is_directory| {
        let path = resolved.path.join(relative);
        let candidate = relative_to_workspace(cwd, &path);
        let candidate = if is_directory {
            format!("{candidate}/")
        } else {
            candidate
        };
        if let Some(score) = fuzzy_score(&candidate, query) {
            matches.push((score, candidate, path));
        }
        visited += 1;
        visited < MAX_FUZZY_VISITS
    })?;
    matches.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.len().cmp(&right.1.len()))
            .then_with(|| left.1.cmp(&right.1))
    });
    matches.dedup_by(|left, right| left.1 == right.1);
    Ok(matches
        .into_iter()
        .take(MAX_FUZZY_MATCHES)
        .map(|(_, label, path)| (label, path))
        .collect())
}

fn paginate_output(
    resolved: &ResolvedWorkspacePath,
    lines: Vec<(String, PathBuf)>,
    args: &GlobArgs,
) -> std::io::Result<String> {
    let total = lines.len();
    let offset = args.offset.unwrap_or(0);
    let limit = match args.head_limit {
        Some(0) => usize::MAX,
        Some(limit) => limit,
        None => DEFAULT_GLOB_HEAD_LIMIT,
    };
    let next_offset = (total.saturating_sub(offset) > limit).then(|| offset + limit);

    #[cfg(all(test, unix))]
    crate::workspace_read::listing_test::before_emission();
    open_root(&resolved.root)?;
    let mut output = lines
        .into_iter()
        .skip(offset)
        .take(limit)
        .filter_map(|(label, path)| listing_entry(&resolved.root, &path).map(|_| label))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(next_offset) = next_offset {
        let notice = if offset == 0 {
            format!("[Showing first {limit} results; use offset={next_offset} to continue]")
        } else {
            let end = next_offset.min(total);
            format!(
                "[Showing results {}-{} of {total}; use offset={next_offset} to continue]",
                offset + 1,
                end
            )
        };
        if output.is_empty() {
            output = notice;
        } else {
            output.push('\n');
            output.push_str(&notice);
        }
    }
    Ok(output)
}

fn build_matcher(pattern: &str) -> Result<globset::GlobSet, String> {
    let mut builder = GlobSetBuilder::new();
    let glob = Glob::new(pattern).map_err(|error| format!("invalid glob pattern: {error}"))?;
    builder.add(glob);
    builder
        .build()
        .map_err(|error| format!("invalid glob pattern: {error}"))
}

// The full pattern has already been validated by globset. Expand only for
// identifying dot components, since an alternative can contain a separator.
fn expand_hidden_patterns(pattern: &str) -> Option<Vec<String>> {
    if !pattern.contains('{') {
        return None;
    }
    let mut current = vec![String::new()];
    let mut stack = Vec::new();
    let mut chars = pattern.char_indices().peekable();
    let mut start = 0;
    while let Some((index, ch)) = chars.next() {
        match ch {
            '\\' if !std::path::is_separator('\\') => {
                chars.next();
                continue;
            }
            '[' => {
                // A leading ']' after the optional negation is a class member.
                chars.next_if(|(_, c)| matches!(c, '!' | '^'));
                chars.next();
                chars.find(|(_, c)| *c == ']');
                continue;
            }
            '{' | '}' => {}
            ',' if !stack.is_empty() => {}
            _ => continue,
        }
        for prefix in &mut current {
            prefix.push_str(&pattern[start..index]);
        }
        start = index + 1;
        if ch == '{' {
            stack.push((current, Vec::new()));
            current = vec![String::new()];
            continue;
        }
        let (_, alternatives) = stack.last_mut()?;
        // globset ignores empty alternatives by default.
        alternatives.extend(current.drain(..).filter(|s| !s.is_empty()));
        if alternatives.len() > MAX_HIDDEN_NAME_EXPANSIONS {
            return None;
        }
        if ch == ',' {
            current.push(String::new());
            continue;
        }
        let (prefixes, alternatives) = stack.pop()?;
        if alternatives.is_empty() {
            current = prefixes;
            continue;
        }
        if prefixes.len() == 1 && prefixes[0].is_empty() {
            current = alternatives;
            continue;
        }
        if prefixes.len() * alternatives.len() > MAX_HIDDEN_NAME_EXPANSIONS {
            return None;
        }
        for prefix in prefixes {
            for suffix in &alternatives {
                current.push(format!("{prefix}{suffix}"));
            }
        }
    }
    for prefix in &mut current {
        prefix.push_str(&pattern[start..]);
    }
    Some(current)
}

fn match_tree(
    cwd: &Path,
    resolved: &ResolvedWorkspacePath,
    pattern: &str,
    matcher: &globset::GlobSet,
    should_cancel: &dyn Fn() -> bool,
) -> io::Result<Vec<(String, PathBuf)>> {
    // The full glob can match across folders. Only a dot-prefixed component
    // matching the entry's own name opts it into the walk.
    let patterns = expand_hidden_patterns(pattern).unwrap_or_else(|| vec![pattern.to_owned()]);
    let parts: BTreeSet<_> = patterns
        .iter()
        .flat_map(|pattern| pattern.split(std::path::is_separator))
        .filter(|part| part.starts_with('.'))
        .collect();
    let named_hidden: Vec<_> = parts
        .into_iter()
        .filter_map(|part| Glob::new(part).ok())
        .map(|part| part.compile_matcher())
        .collect();
    let mut matches = Vec::new();
    walk_listing(resolved, &named_hidden, should_cancel, |relative, _| {
        if matcher.is_match(relative) {
            let path = resolved.path.join(relative);
            matches.push((relative_to_workspace(cwd, &path), path));
        }
        true
    })?;
    matches.sort();
    matches.dedup();
    Ok(matches)
}

fn match_file(cwd: &Path, path: &Path, matcher: &globset::GlobSet) -> Vec<(String, PathBuf)> {
    let name = path.file_name().map(PathBuf::from).unwrap_or_default();
    if matcher.is_match(name) {
        vec![(relative_to_workspace(cwd, path), path.to_owned())]
    } else {
        Vec::new()
    }
}

fn walk_listing(
    resolved: &ResolvedWorkspacePath,
    named_hidden: &[GlobMatcher],
    should_cancel: &dyn Fn() -> bool,
    mut visit: impl FnMut(&Path, bool) -> bool,
) -> io::Result<()> {
    let reads = IgnoreReads::new(should_cancel);
    let global = global_excludes_path(&resolved.root, &reads);
    let ignores = WorkspaceIgnores::new(
        &resolved.root,
        &resolved.canonical,
        global.as_deref(),
        &reads,
    );
    reads.check()?;
    let mut rules = Vec::new();
    let mut directories = vec![(PathBuf::new(), 0)];
    while let Some((relative, depth)) = directories.pop() {
        if should_cancel() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let directory = resolved.canonical.join(&relative);
        let Ok(handle) = open_directory(&resolved.root, &directory) else {
            continue;
        };
        // Depth-first traversal keeps the common ancestors' rules on the stack.
        rules.truncate(depth);
        rules.push(ignores.directory(&directory, &handle, &reads));
        reads.check()?;
        let Ok(entries) = handle.read_entries() else {
            continue;
        };
        for entry in entries {
            if should_cancel() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let name = entry.name;
            if is_git_directory(&name) {
                continue;
            }
            let child = relative.join(&name);
            let path = resolved.path.join(&child);
            let Some(is_directory) = listing_entry(&resolved.root, &path) else {
                continue;
            };
            let hidden = entry.hidden && !named_hidden.iter().any(|part| part.is_match(&name));
            if ignores.entry_ignored(&directory.join(name), is_directory, hidden, &rules) {
                continue;
            }
            if !visit(&child, is_directory) {
                return Ok(());
            }
            if is_directory {
                // A directory replaced with a link will fail the next verified open.
                directories.push((child, depth + 1));
            }
        }
    }
    Ok(())
}

fn fuzzy_score(candidate: &str, query: &str) -> Option<usize> {
    let candidate_lower = candidate.to_lowercase();
    let query_lower = query.to_lowercase();
    if candidate_lower.contains(&query_lower) {
        return candidate_lower.find(&query_lower);
    }
    subsequence_score(&candidate_lower, &query_lower)
}

fn subsequence_score(candidate: &str, query: &str) -> Option<usize> {
    let mut score = 0;
    let mut last_match = 0;
    let mut chars = candidate.char_indices();
    for query_char in query.chars() {
        let mut matched = None;
        for (index, candidate_char) in chars.by_ref() {
            if candidate_char == query_char {
                matched = Some(index);
                break;
            }
        }
        let index = matched?;
        score += index.saturating_sub(last_match);
        last_match = index + query_char.len_utf8();
    }
    Some(score)
}

fn relative_to_workspace(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::workspace_tempdir as tempdir;
    use orca_core::approval_types::ActionKind;
    use orca_core::tool_types::{ToolName, ToolStatus};

    use super::*;

    fn listing(root: &Path, args: &serde_json::Value) -> String {
        let request = ToolRequest {
            id: "glob".into(),
            name: ToolName::Glob,
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some(args.to_string()),
        };
        let result = execute(&request, root, 4096);
        assert_eq!(result.status, ToolStatus::Completed, "{args}: {result:?}");
        result.output.unwrap()
    }

    #[test]
    fn glob_prunes_git_even_when_named_or_reincluded_or_used_as_the_base() {
        let workspace = tempdir().unwrap();
        let root = workspace.path();
        fs::create_dir_all(root.join("src/.git/objects")).unwrap();
        fs::write(root.join("src/.git/objects/file"), "").unwrap();
        fs::write(root.join(".ignore"), "!.git\n").unwrap();
        for args in [
            serde_json::json!({"pattern": "**/.git/**"}),
            serde_json::json!({"pattern": "*", "path": "src/.git/objects"}),
            serde_json::json!({"pattern": "*", "path": "src/.git/objects/file"}),
            serde_json::json!({"mode": "fuzzy", "query": "file", "path": "src/.git"}),
        ] {
            assert_eq!(listing(root, &args), "(no matches)", "{args}");
        }
    }

    #[test]
    fn glob_named_hidden_components_in_brace_alternatives() {
        let workspace = tempdir().unwrap();
        let root = workspace.path();
        fs::create_dir(root.join(".github")).unwrap();
        fs::write(root.join(".github/ci.yml"), "").unwrap();
        fs::write(root.join(".github/.secret"), "").unwrap();
        for pattern in [
            ".github{/**,/foo}",
            "{.github,src}/**",
            "{src,{docs,.git{hub,lab}}}/**",
            ".git{[h,{]ub,lab}/**",
        ] {
            assert_eq!(
                listing(root, &serde_json::json!({"pattern": pattern})),
                ".github/ci.yml",
                "{pattern}"
            );
        }
    }

    #[test]
    fn glob_limits_hidden_name_expansion_and_falls_back_to_literal_components() {
        let workspace = tempdir().unwrap();
        let root = workspace.path();
        for folder in [".github", "src"] {
            fs::create_dir(root.join(folder)).unwrap();
            for name in ["aaaaa", "aaaaaa", "aaaaaaa"] {
                fs::write(root.join(folder).join(name), "").unwrap();
            }
        }
        let matches = |base: &str, pairs| {
            let pattern = format!("{base}/{}", "{a,b}".repeat(pairs));
            listing(root, &serde_json::json!({"pattern": pattern}))
        };
        // 64 expansions are allowed. At 128 the full glob still matches,
        // but only dot components visible without expansion open hidden names.
        assert_eq!(matches("{.github,src}", 5), ".github/aaaaa\nsrc/aaaaa");
        assert_eq!(matches("{.github,src}", 6), "src/aaaaaa");
        assert_eq!(matches(".github", 7), ".github/aaaaaaa");
    }

    #[test]
    fn glob_only_opens_hidden_names_matching_a_dot_component_or_reincluded() {
        let workspace = tempdir().unwrap();
        let root = workspace.path();
        fs::create_dir(root.join(".github")).unwrap();
        for name in ["ci.yml", ".secret.yml", ".keep.yml", ".ignored.yml"] {
            fs::write(root.join(".github").join(name), "").unwrap();
        }
        fs::write(root.join(".ignore"), "!.keep.yml\n.ignored.yml\n").unwrap();
        for (pattern, expected) in [
            ("*.yml", "(no matches)"),
            (".git*/**", ".github/.keep.yml\n.github/ci.yml"),
            (".github/.*", ".github/.keep.yml\n.github/.secret.yml"),
        ] {
            assert_eq!(
                listing(root, &serde_json::json!({"pattern": pattern})),
                expected,
                "{pattern}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn glob_filters_the_windows_hidden_attribute_unless_reincluded() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        let workspace = tempdir().unwrap();
        let root = workspace.path();
        for name in ["sample-hidden.txt", "sample-keep.txt"] {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .attributes(FILE_ATTRIBUTE_HIDDEN)
                .open(root.join(name))
                .unwrap();
        }
        fs::write(root.join("sample-show.txt"), "").unwrap();
        fs::write(root.join(".ignore"), "!sample-keep.txt\n").unwrap();

        for args in [
            serde_json::json!({"pattern": "*.txt"}),
            serde_json::json!({"mode": "fuzzy", "query": "sample"}),
        ] {
            assert_eq!(
                listing(root, &args),
                "sample-keep.txt\nsample-show.txt",
                "{args}"
            );
        }
    }

    #[test]
    fn glob_both_modes_inherit_ignore_rules_and_prune_ignored_directories() {
        let workspace = tempdir().unwrap();
        let root = workspace.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("src/build")).unwrap();
        fs::write(root.join(".gitignore"), "build/\n*.rs\n").unwrap();
        fs::write(root.join("src/.ignore"), "!.keep.rs\n").unwrap();
        for name in ["src/build/.keep.rs", "src/keep.rs", "src/.keep.rs"] {
            fs::write(root.join(name), "").unwrap();
        }
        for args in [
            serde_json::json!({"pattern": "*.rs", "path": "src"}),
            serde_json::json!({"mode": "fuzzy", "query": "keep", "path": "src"}),
        ] {
            assert_eq!(listing(root, &args), "src/.keep.rs", "{args}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn glob_rechecks_selected_entries_before_emission() {
        let workspace = tempdir().unwrap();
        let neighbor = tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        let sub = root.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("notes.txt"), "original").unwrap();
        fs::write(root.join("keep.txt"), "inside").unwrap();
        fs::write(neighbor.path().join("notes.txt"), "outside").unwrap();
        let outside = neighbor.path().to_owned();
        let old = root.join("old");
        crate::workspace_read::listing_test::BEFORE_EMISSION.with(|hook| {
            hook.replace(Some(Box::new(move || {
                fs::rename(&sub, old).unwrap();
                crate::tests::symlink(outside, sub).unwrap();
            })));
        });
        let request = ToolRequest {
            id: "glob-page".into(),
            name: ToolName::Glob,
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some(r#"{"pattern":"**/*.txt","head_limit":2}"#.into()),
        };
        let result = execute(&request, &root, 4096);
        assert_eq!(result.output.as_deref(), Some("keep.txt"));
    }

    #[test]
    fn a_walk_told_to_stop_is_cancelled() {
        let cwd = tempdir().expect("temp workspace");
        fs::write(cwd.path().join("a.txt"), "hello").expect("write match");
        for arguments in [
            serde_json::json!({ "pattern": "*.txt" }),
            serde_json::json!({ "mode": "fuzzy", "query": "a" }),
        ] {
            let request = ToolRequest {
                id: "glob-cancel".to_string(),
                name: ToolName::Glob,
                action: ActionKind::Read,
                target: None,
                raw_arguments: Some(arguments.to_string()),
            };

            let result = execute_or_cancel(&request, cwd.path(), 100_000, || true);

            assert_eq!(result.status, ToolStatus::Cancelled, "{arguments}");
            assert_eq!(result.error.as_deref(), Some("glob was cancelled"));
        }
    }
}
