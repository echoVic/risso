use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::approval_types::Decision;
use crate::mcp_types::{canonical_mcp_name, mcp_tool_server};
use crate::tool_types::ToolName;

/// Reserved Workflow target for inline code. `None` is matched as an empty
/// string and would newly match an explicit empty permission pattern. This
/// marker is excluded from every pattern rule, including `*` and `**`; only
/// whole-tool rules can authorize inline code without a workflow path.
pub const INLINE_WORKFLOW_TARGET: &str = "<inline workflow>";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PermissionRule {
    pub tool: String,
    /// The glob a call's target must match. Without one (no `pattern` in the
    /// config), the rule covers every call of the tool, whatever its target
    /// and whether or not it has one: every path, nested or absolute, and
    /// every command. That is not the glob `*`, which in a path stays within
    /// one directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    pub decision: Decision,
}

impl PermissionRule {
    /// A rule for the calls of `tool` whose target matches `pattern`.
    pub fn new(tool: impl Into<String>, pattern: impl Into<String>, decision: Decision) -> Self {
        Self {
            tool: tool.into(),
            pattern: Some(pattern.into()),
            decision,
        }
    }

    /// A rule for every call of `tool`, as a config rule without a
    /// `pattern` is.
    pub fn whole_tool(tool: impl Into<String>, decision: Decision) -> Self {
        Self {
            tool: tool.into(),
            pattern: None,
            decision,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct PermissionRules {
    #[serde(default)]
    pub rules: Vec<PermissionRule>,
}

#[derive(Clone, Debug, Default)]
pub struct CompiledPermissionRules {
    rules: Vec<CompiledPermissionRule>,
}

#[derive(Clone, Debug)]
struct CompiledPermissionRule {
    tool: String,
    /// `None` covers every target.
    pattern: Option<CompiledGlob>,
    decision: Decision,
}

#[derive(Clone, Debug)]
struct CompiledGlob {
    pattern: Vec<u8>,
    target: GlobTarget,
}

/// What a rule's pattern is matched against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GlobTarget {
    /// A path: `*` and `?` stop at `/`, and `**` crosses directories.
    Path,
    /// A command line: `*` and `?` match any character, `/` included, so a
    /// rule still matches a command whose arguments are paths.
    Command,
}

impl CompiledPermissionRules {
    pub fn from_rules(rules: PermissionRules) -> Self {
        Self {
            rules: rules
                .rules
                .into_iter()
                .map(CompiledPermissionRule::new)
                .collect(),
        }
    }

    /// Whether any of the rules denies.
    pub fn has_deny_rule(&self) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.decision == Decision::Deny)
    }

    pub fn matching_decision(&self, tool: &str, target: Option<&str>) -> Option<Decision> {
        self.rules
            .iter()
            .filter(|rule| rule.matches(tool, target))
            .map(|rule| rule.decision)
            .max()
    }

    /// The strictest of the deny and prompt rules that match `name`, a name
    /// Risso found for what a call to `tool` reaches, such as the path a
    /// read resolves to. It is matched as the file system would find the
    /// file: without regard to ASCII case on macOS and Windows, and on
    /// Windows with a `\` as `/` and `\\?\C:\` as `C:\`. A name that is an
    /// absolute path is matched only by a pattern written as one:
    /// `**/vault/**` is about the folders in the workspace, not those the
    /// workspace is in.
    pub fn strictest_for_name(&self, tool: &str, name: &str) -> Option<Decision> {
        self.rules
            .iter()
            .filter(|rule| {
                rule.decision != Decision::Allow
                    && rule.matches_tool(tool)
                    && rule
                        .pattern
                        .as_ref()
                        .is_none_or(|pattern| pattern.matches_name(name))
            })
            .map(|rule| rule.decision)
            .max()
    }
}

impl CompiledPermissionRule {
    fn new(rule: PermissionRule) -> Self {
        // `bash` is the only tool that starts a process, and its target is
        // the command line; every other target is a path or a name.
        let target = if rule.tool == "bash" {
            GlobTarget::Command
        } else {
            GlobTarget::Path
        };
        Self {
            tool: canonical_rule_tool(&rule.tool).into_owned(),
            pattern: rule
                .pattern
                .map(|pattern| CompiledGlob::new(pattern, target)),
            decision: rule.decision,
        }
    }

    /// A call without a target is matched as an empty one, so a pattern
    /// such as `src/**` never matches it.
    fn matches(&self, tool: &str, target: Option<&str>) -> bool {
        let computer = (tool == "computer")
            .then_some(target)
            .flatten()
            .map(crate::computer_apps::ComputerTarget::parse);
        if self.decision == Decision::Allow
            && let Some(computer) = &computer
        {
            // One of the user's existing windows is a boundary of its own: only
            // an allow naming that exact window covers it, never an app,
            // wildcard or whole-tool allow. Stricter than password entry on
            // purpose: the user chose to approve their windows one by one.
            // An exact window allow never preapproves password entry in it.
            if computer.window.is_some() {
                return !computer.secure
                    && self.matches_tool(tool)
                    && self.pattern.as_ref().is_some_and(|pattern| {
                        target.is_some_and(|target| pattern.pattern == target.as_bytes())
                    });
            }
            // Command-running apps need an allow naming that exact app.
            if crate::computer_apps::runs_commands(&computer.app)
                && self
                    .pattern
                    .as_ref()
                    .is_none_or(|pattern| pattern.pattern != computer.app.as_bytes())
            {
                return false;
            }
            // App approval never preapproves password entry. Only an explicit
            // whole-tool allow also covers the separate secure-input target.
            if computer.secure && self.pattern.is_some() {
                return false;
            }
        }
        self.matches_tool(tool)
            && self.pattern.as_ref().is_none_or(|pattern| {
                if tool == "Workflow" && target == Some(INLINE_WORKFLOW_TARGET) {
                    return false;
                }
                pattern.matches(target.unwrap_or(""))
                    // App denies and prompts also cover the app's secure-input
                    // and existing-window subtargets. Window denies/prompts
                    // also cover password entry in that same window.
                    || computer.as_ref().is_some_and(|computer| {
                        matches!(self.decision, Decision::Deny | Decision::Prompt)
                            && (computer.secure || computer.window.is_some())
                            && (pattern.matches(&computer.app)
                                || (computer.secure
                                    && target
                                        .and_then(|target| target.strip_suffix("#secure"))
                                        .is_some_and(|window| pattern.matches(window))))
                    })
            })
    }

    /// A rule's `tool`, in canonical form, matches a call's tool name either
    /// literally, or, for a server-level rule (`mcp__<server>` or
    /// `mcp__<server>__*`), when the call is for a tool on that server.
    /// A deny or prompt rule also matches the other names of its tool
    /// ([`one_tool_name`]); an allow rule keeps to the name it gives.
    fn matches_tool(&self, tool: &str) -> bool {
        if self.tool == tool {
            return true;
        }
        if self.decision != Decision::Allow && one_tool_name(&self.tool) == one_tool_name(tool) {
            return true;
        }
        mcp_server_rule_name(&self.tool).is_some_and(|server| mcp_tool_server(tool) == Some(server))
    }
}

/// The one name of the tool `tool` names: `glob` for `list_files`, which
/// the tool registry registers as an alias of `glob`, and for any other
/// spelling [`ToolName::plain`] reads as a built-in tool, that tool's name,
/// such as `Workflow` for `workflow`. Any other name is returned as it is.
fn one_tool_name(tool: &str) -> Cow<'_, str> {
    if tool == "list_files" {
        return Cow::Borrowed("glob");
    }
    match ToolName::plain(tool) {
        ToolName::External(_) => Cow::Borrowed(tool),
        name if name.as_str() == tool => Cow::Borrowed(tool),
        name => Cow::Owned(name.as_str().to_owned()),
    }
}

/// `tool`, a rule's tool name, with the server and tool segments of an
/// `mcp__…` name in the canonical form Orca names MCP tools with (see
/// [`canonical_mcp_name`]): `mcp__GitHub__deleteRepo` is
/// `mcp__github__deleterepo`, and the server rules `mcp__My-Server` and
/// `mcp__My-Server__*` are `mcp__my_server` and `mcp__my_server__*`. The
/// server segment ends at the first `__`. Any other name is returned as it
/// is.
pub(crate) fn canonical_rule_tool(tool: &str) -> Cow<'_, str> {
    let Some(rest) = tool.strip_prefix("mcp__") else {
        return Cow::Borrowed(tool);
    };
    Cow::Owned(match rest.split_once("__") {
        None => format!("mcp__{}", canonical_mcp_name(rest)),
        Some((server, "*")) => format!("mcp__{}__*", canonical_mcp_name(server)),
        Some((server, local)) => format!(
            "mcp__{}__{}",
            canonical_mcp_name(server),
            canonical_mcp_name(local)
        ),
    })
}

/// Returns `Some(server)` when `rule_tool` names an entire MCP server,
/// written as `mcp__<server>` (no further tool segment) or as
/// `mcp__<server>__*` (every tool on that server). Any other rule tool name,
/// including a specific `mcp__<server>__<tool>`, returns `None` so it is
/// matched literally instead.
fn mcp_server_rule_name(rule_tool: &str) -> Option<&str> {
    let rest = rule_tool.strip_prefix("mcp__")?;
    if let Some(server) = rest.strip_suffix("__*") {
        return (!server.is_empty()).then_some(server);
    }
    (!rest.is_empty() && !rest.contains("__")).then_some(rest)
}

impl CompiledGlob {
    fn new(pattern: String, target: GlobTarget) -> Self {
        Self {
            pattern: pattern.into_bytes(),
            target,
        }
    }

    /// As [`Self::matches`], for a name ([`CompiledPermissionRules::strictest_for_name`]).
    fn matches_name(&self, name: &str) -> bool {
        let folded = |text: &[u8]| {
            let text = text
                .iter()
                .map(|byte| match byte {
                    b'\\' if cfg!(windows) => b'/',
                    byte if cfg!(any(windows, target_os = "macos")) => byte.to_ascii_lowercase(),
                    byte => *byte,
                })
                .collect::<Vec<_>>();
            // The prefix of a resolved Windows path names no folder.
            if !cfg!(windows) {
                text
            } else if let Some(share) = text.strip_prefix(b"//?/unc/") {
                [b"//", share].concat()
            } else if let Some(path) = text.strip_prefix(b"//?/") {
                path.to_vec()
            } else {
                text
            }
        };
        let is_absolute = |path: &[u8]| {
            path.first() == Some(&b'/')
                || (cfg!(windows)
                    && path.len() > 1
                    && path[0].is_ascii_alphabetic()
                    && path[1] == b':')
        };
        let (pattern, name) = (folded(&self.pattern), folded(name.as_bytes()));
        (is_absolute(&pattern) || !is_absolute(&name)) && glob_matches(&pattern, &name, self.target)
    }

    fn matches(&self, value: &str) -> bool {
        #[cfg(windows)]
        {
            // Windows command names and filesystem paths are case-insensitive.
            // Fold ASCII here because permission patterns are command-line
            // syntax, while preserving byte-level glob semantics elsewhere.
            // In a path `\` is between two folders, as `/` is.
            let folded = |text: &[u8]| {
                text.iter()
                    .map(|byte| match byte {
                        b'\\' if self.target == GlobTarget::Path => b'/',
                        byte => byte.to_ascii_lowercase(),
                    })
                    .collect::<Vec<_>>()
            };
            return glob_matches(
                &folded(&self.pattern),
                &folded(value.as_bytes()),
                self.target,
            );
        }
        #[cfg(not(windows))]
        {
            glob_matches(&self.pattern, value.as_bytes(), self.target)
        }
    }
}

fn glob_matches(pattern: &[u8], value: &[u8], target: GlobTarget) -> bool {
    glob_match(pattern, 0, value, 0, target)
}

fn glob_match(
    pattern: &[u8],
    mut p: usize,
    value: &[u8],
    mut v: usize,
    target: GlobTarget,
) -> bool {
    while p < pattern.len() && v < value.len() {
        match pattern[p] {
            b'*' => {
                // Check for ** (matches across directory separators)
                if p + 1 < pattern.len() && pattern[p + 1] == b'*' {
                    let next_p = if p + 2 < pattern.len() && pattern[p + 2] == b'/' {
                        p + 3
                    } else {
                        p + 2
                    };
                    // ** matches zero or more path segments
                    for i in v..=value.len() {
                        if glob_match(pattern, next_p, value, i, target) {
                            return true;
                        }
                    }
                    return false;
                }
                // In a path, a single * does not match /
                p += 1;
                for i in v..=value.len() {
                    if target == GlobTarget::Path && i > v && value[i - 1] == b'/' {
                        break;
                    }
                    if glob_match(pattern, p, value, i, target) {
                        return true;
                    }
                }
                return false;
            }
            b'?' => {
                if target == GlobTarget::Path && value[v] == b'/' {
                    return false;
                }
                let char_len = match value[v] {
                    b if b < 0x80 => 1,
                    b if b < 0xE0 => 2,
                    b if b < 0xF0 => 3,
                    _ => 4,
                };
                p += 1;
                v += char_len.min(value.len() - v);
            }
            c => {
                if c != value[v] {
                    return false;
                }
                p += 1;
                v += 1;
            }
        }
    }

    while p < pattern.len() && pattern[p] == b'*' {
        if p + 1 < pattern.len() && pattern[p + 1] == b'*' {
            p += 2;
            if p < pattern.len() && pattern[p] == b'/' {
                p += 1;
            }
        } else {
            p += 1;
        }
    }

    p == pattern.len() && v == value.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval_types::Decision;

    #[test]
    fn a_deny_or_prompt_rule_holds_for_every_name_of_its_tool() {
        // `list_files` is an alias of `glob`; `workflow`, `workflow_draft`
        // and `workflow_draft_action` are other spellings of `Workflow`,
        // `WorkflowDraft` and `WorkflowDraftAction`.
        for (rule_tool, call_tool) in [
            ("glob", "list_files"),
            ("list_files", "glob"),
            ("workflow", "Workflow"),
            ("workflow_draft", "WorkflowDraft"),
            ("workflow_draft_action", "WorkflowDraftAction"),
        ] {
            for decision in [Decision::Deny, Decision::Prompt] {
                let rules = CompiledPermissionRules::from_rules(PermissionRules {
                    rules: vec![PermissionRule::whole_tool(rule_tool, decision)],
                });
                assert_eq!(
                    rules.matching_decision(call_tool, Some(".")),
                    Some(decision),
                    "{rule_tool} {decision:?} for {call_tool}"
                );
            }
            // An allow rule keeps to the name it gives.
            let rules = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::whole_tool(rule_tool, Decision::Allow)],
            });
            assert_eq!(rules.matching_decision(call_tool, Some(".")), None);
        }
        let rules = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![PermissionRule::whole_tool("glob", Decision::Deny)],
        });
        assert_eq!(rules.matching_decision("grep", Some(".")), None);
    }

    #[test]
    fn a_name_of_what_a_call_reaches_meets_deny_and_prompt_rules_only() {
        let decision_for = |pattern: &str, decision, name: &str| {
            CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new("write_file", pattern, decision)],
            })
            .strictest_for_name("write_file", name)
        };
        for decision in [Decision::Deny, Decision::Prompt] {
            assert_eq!(decision_for(".env*", decision, ".env"), Some(decision));
            assert_eq!(
                decision_for("/work/vault/**", decision, "/work/vault/key.txt"),
                Some(decision)
            );
            // A relative pattern is not about the folders above the
            // workspace, which only an absolute name holds.
            assert_eq!(
                decision_for("**/vault/**", decision, "/work/vault/project/main.rs"),
                None
            );
            assert_eq!(
                decision_for("**/vault/**", decision, "vault/key.txt"),
                Some(decision)
            );
            // The file system finds `.env` by `.ENV` on macOS and Windows.
            assert_eq!(
                decision_for(".env*", decision, ".ENV"),
                cfg!(any(windows, target_os = "macos")).then_some(decision)
            );
            assert_eq!(
                decision_for(r"vault\**", decision, "vault/key.txt"),
                cfg!(windows).then_some(decision)
            );
            assert_eq!(
                decision_for(r"C:\work\vault\**", decision, "c:/work/vault/key.txt"),
                cfg!(windows).then_some(decision)
            );
        }
        assert_eq!(decision_for("**", Decision::Allow, "notes.txt"), None);
    }

    #[test]
    fn compiled_permission_rule_matches_tool_and_glob_pattern() {
        let rule =
            CompiledPermissionRule::new(PermissionRule::new("bash", "cargo *", Decision::Allow));

        assert!(rule.matches("bash", Some("cargo test")));
        assert!(!rule.matches("bash", Some("npm test")));
        assert!(!rule.matches("edit", Some("cargo test")));
        assert!(!rule.matches("bash", None));
    }

    #[test]
    fn command_running_apps_require_an_exact_bundle_id_allow() {
        for app in [
            "com.apple.Terminal",
            "com.microsoft.VSCode",
            "com.jetbrains.intellij",
        ] {
            let exact = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new("computer", app, Decision::Allow)],
            });
            assert_eq!(
                exact.matching_decision("computer", Some(app)),
                Some(Decision::Allow)
            );
            assert_eq!(
                exact.matching_decision("computer", Some(&format!("{app}#secure"))),
                None
            );
        }
        for rule in [
            PermissionRule::new("computer", "*", Decision::Allow),
            PermissionRule::new("computer", "com.apple.*", Decision::Allow),
            PermissionRule::whole_tool("computer", Decision::Allow),
        ] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![rule.clone()],
            });
            for app in [
                "com.apple.Terminal",
                "com.microsoft.VSCode",
                "com.jetbrains.intellij",
                "COM.APPLE.TERMINAL",
            ] {
                for target in [app.to_owned(), format!("{app}#secure")] {
                    assert_eq!(
                        compiled.matching_decision("computer", Some(&target)),
                        None,
                        "{rule:?}: {target}"
                    );
                }
            }
            assert_eq!(
                compiled.matching_decision("computer", Some("com.apple.TextEdit")),
                Some(Decision::Allow)
            );
        }
    }

    #[test]
    fn command_running_app_allows_match_bundle_ids_byte_for_byte() {
        for pattern in [
            "com.apple.Termina?",
            "com.jetbrains.*",
            "com.todesktop.*",
            "com.apple.Terminal*",
            "com.apple.terminal",
        ] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new("computer", pattern, Decision::Allow)],
            });
            for app in [
                "com.apple.Terminal",
                "com.jetbrains.intellij",
                "com.todesktop.cursor",
            ] {
                assert_eq!(
                    compiled.matching_decision("computer", Some(app)),
                    None,
                    "{pattern}: {app}"
                );
            }
        }
    }

    #[test]
    fn wildcard_denies_and_prompts_still_match_command_running_apps() {
        for decision in [Decision::Deny, Decision::Prompt] {
            for pattern in ["*", "com.apple.*", "com.apple.Termina?"] {
                let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                    rules: vec![PermissionRule::new("computer", pattern, decision)],
                });
                for target in ["com.apple.Terminal", "com.apple.Terminal#secure"] {
                    assert_eq!(
                        compiled.matching_decision("computer", Some(target)),
                        Some(decision),
                        "{pattern}: {target}"
                    );
                }
            }
        }
    }

    #[test]
    fn patterned_computer_allows_never_preapprove_secure_input() {
        for pattern in [
            "com.apple.Safari",
            "com.apple.Safari#secure",
            "com.apple.*",
            "com.apple.Safar?#secure",
            "*#secure",
            "*",
            "**",
        ] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new("computer", pattern, Decision::Allow)],
            });
            assert_eq!(
                compiled.matching_decision("computer", Some("com.apple.Safari#secure")),
                None,
                "pattern {pattern:?} must not approve secure input"
            );
        }
    }

    #[test]
    fn whole_computer_allows_cover_secure_input_and_patterned_denies_still_win() {
        let whole_allow = PermissionRule::whole_tool("computer", Decision::Allow);
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![whole_allow.clone()],
        });
        assert_eq!(
            compiled.matching_decision("computer", Some("com.apple.Safari#secure")),
            Some(Decision::Allow)
        );
        for pattern in ["com.apple.*", "com.apple.Safari#secure", "*"] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![
                    whole_allow.clone(),
                    PermissionRule::new("computer", pattern, Decision::Deny),
                ],
            });
            assert_eq!(
                compiled.matching_decision("computer", Some("com.apple.Safari#secure")),
                Some(Decision::Deny),
                "deny pattern {pattern:?} must still cover secure input"
            );
        }
    }

    #[test]
    fn denied_app_bundles_still_deny_secure_input() {
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![
                PermissionRule::whole_tool("computer", Decision::Allow),
                PermissionRule::new("computer", "com.apple.Safari", Decision::Deny),
            ],
        });
        assert_eq!(
            compiled.matching_decision("computer", Some("com.apple.Safari#secure")),
            Some(Decision::Deny)
        );
        assert_eq!(
            compiled.matching_decision("computer", Some("com.apple.Safari")),
            Some(Decision::Deny)
        );
        assert_eq!(
            compiled.matching_decision("computer", Some("com.apple.TextEdit#secure")),
            Some(Decision::Allow)
        );
        let unrelated_tool = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![PermissionRule::new(
                "read_file",
                "credentials",
                Decision::Deny,
            )],
        });
        assert_eq!(
            unrelated_tool.matching_decision("read_file", Some("credentials#secure")),
            None
        );
    }

    #[test]
    fn secure_input_rule_exclusion_preserves_other_matching() {
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![
                PermissionRule::new("computer", "com.apple.*", Decision::Allow),
                PermissionRule::new("read_file", "*", Decision::Allow),
            ],
        });
        assert_eq!(
            compiled.matching_decision("computer", Some("com.apple.Safari")),
            Some(Decision::Allow)
        );
        assert_eq!(
            compiled.matching_decision("read_file", Some("credentials#secure")),
            Some(Decision::Allow)
        );
        let prompt = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![PermissionRule::new(
                "computer",
                "com.apple.*",
                Decision::Prompt,
            )],
        });
        assert_eq!(
            prompt.matching_decision("computer", Some("com.apple.Safari#secure")),
            Some(Decision::Prompt)
        );
    }

    #[test]
    fn window_denies_and_prompts_cover_only_that_windows_password_fields() {
        for decision in [Decision::Deny, Decision::Prompt] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new(
                    "computer",
                    "com.apple.finder#window:7",
                    decision,
                )],
            });
            assert_eq!(
                compiled.matching_decision("computer", Some("com.apple.finder#window:7#secure")),
                Some(decision)
            );
            for target in [
                "com.apple.finder#window:8",
                "com.apple.finder#window:8#secure",
            ] {
                assert_eq!(compiled.matching_decision("computer", Some(target)), None);
            }
        }
    }

    #[test]
    fn only_an_exact_window_allow_covers_one_of_the_users_windows() {
        let compile = |rules: Vec<PermissionRule>| {
            CompiledPermissionRules::from_rules(PermissionRules { rules })
        };
        let window = Some("com.apple.finder#window:7");
        for allow in [
            PermissionRule::whole_tool("computer", Decision::Allow),
            PermissionRule::new("computer", "com.apple.finder", Decision::Allow),
            PermissionRule::new("computer", "com.apple.*", Decision::Allow),
            PermissionRule::new("computer", "*", Decision::Allow),
            PermissionRule::new("computer", "com.apple.finder#window:*", Decision::Allow),
        ] {
            assert_eq!(
                compile(vec![allow.clone()]).matching_decision("computer", window),
                None,
                "{allow:?}"
            );
        }
        let exact = compile(vec![PermissionRule::new(
            "computer",
            "com.apple.finder#window:7",
            Decision::Allow,
        )]);
        assert_eq!(
            exact.matching_decision("computer", window),
            Some(Decision::Allow)
        );
        for other in [
            "com.apple.finder#window:8",
            "com.apple.finder#window:7#secure",
            "com.apple.finder",
        ] {
            assert_eq!(
                exact.matching_decision("computer", Some(other)),
                None,
                "{other}"
            );
        }
        let exact_secure = compile(vec![PermissionRule::new(
            "computer",
            "com.apple.finder#window:7#secure",
            Decision::Allow,
        )]);
        assert_eq!(
            exact_secure.matching_decision("computer", Some("com.apple.finder#window:7#secure")),
            None
        );
        for decision in [Decision::Deny, Decision::Prompt] {
            let app = compile(vec![PermissionRule::new(
                "computer",
                "com.apple.finder",
                decision,
            )]);
            for target in [
                "com.apple.finder#window:7",
                "com.apple.finder#window:7#secure",
            ] {
                assert_eq!(
                    app.matching_decision("computer", Some(target)),
                    Some(decision),
                    "{decision:?} {target}"
                );
            }
        }
        // A terminal's window also needs an allow for that exact window.
        let terminal = compile(vec![PermissionRule::new(
            "computer",
            "com.apple.Terminal",
            Decision::Allow,
        )]);
        assert_eq!(
            terminal.matching_decision("computer", Some("com.apple.Terminal#window:3")),
            None
        );
    }

    #[test]
    fn compiled_permission_rules_cache_globs_for_runtime_matching() {
        let rules = PermissionRules {
            rules: vec![
                PermissionRule::new("bash", "cargo *", Decision::Allow),
                PermissionRule::new("bash", "rm -rf *", Decision::Deny),
            ],
        };

        let compiled = CompiledPermissionRules::from_rules(rules);

        assert_eq!(
            compiled.matching_decision("bash", Some("cargo test")),
            Some(Decision::Allow)
        );
        assert_eq!(
            compiled.matching_decision("bash", Some("rm -rf target")),
            Some(Decision::Deny)
        );
        assert_eq!(compiled.matching_decision("bash", Some("npm test")), None);
    }

    #[test]
    fn compiled_permission_rules_return_strictest_matching_decision() {
        let rules = PermissionRules {
            rules: vec![
                PermissionRule::new("bash", "cargo *", Decision::Allow),
                PermissionRule::new("bash", "cargo publish *", Decision::Prompt),
                PermissionRule::new("bash", "cargo publish secret*", Decision::Deny),
            ],
        };

        let compiled = CompiledPermissionRules::from_rules(rules);

        assert_eq!(
            compiled.matching_decision("bash", Some("cargo publish secret-crate")),
            Some(Decision::Deny)
        );
        assert_eq!(
            compiled.matching_decision("bash", Some("cargo publish public-crate")),
            Some(Decision::Prompt)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_compiled_rules_match_command_case_insensitively() {
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![PermissionRule::new("bash", "cargo *", Decision::Allow)],
        });

        assert_eq!(
            compiled.matching_decision("bash", Some("Cargo test")),
            Some(Decision::Allow)
        );
    }

    /// A Windows path with the prefix a resolved one has, `\\?\`, names the
    /// same file as one without it, in a rule and in what a call reaches.
    #[cfg(windows)]
    #[test]
    fn windows_name_rules_do_not_mind_the_prefix_of_a_resolved_path() {
        for (pattern, name) in [
            (r"\\?\C:\work\secret.txt", "C:/work/secret.txt"),
            (r"C:\work\**", r"\\?\c:\work\deep\secret.txt"),
            (r"\\?\UNC\nas\share\**", "//nas/share/secret.txt"),
        ] {
            let rules = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new("read_file", pattern, Decision::Deny)],
            });
            assert_eq!(
                rules.strictest_for_name("read_file", name),
                Some(Decision::Deny),
                "{pattern} for {name}"
            );
            // A relative rule still leaves an absolute name alone.
            let rules = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new("read_file", "**", Decision::Deny)],
            });
            assert_eq!(rules.strictest_for_name("read_file", name), None, "{name}");
        }
    }

    /// On Windows `\` is between two folders as `/` is, in a rule for a path
    /// and in the path a call gives; `*` crosses neither. In a command line
    /// it is a character like any other.
    #[cfg(windows)]
    #[test]
    fn windows_path_rules_read_a_backslash_as_a_slash() {
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![
                PermissionRule::new("write_file", r"src\**", Decision::Allow),
                PermissionRule::new("edit", "src/*", Decision::Allow),
                PermissionRule::new("bash", r"type src\*", Decision::Allow),
            ],
        });

        for (tool, target, decision) in [
            ("write_file", "src/a.rs", Some(Decision::Allow)),
            ("write_file", r"src\deep\a.rs", Some(Decision::Allow)),
            ("edit", r"src\a.rs", Some(Decision::Allow)),
            ("edit", r"src\deep\a.rs", None),
            ("bash", r"type src\a.rs", Some(Decision::Allow)),
            ("bash", "type src/a.rs", None),
        ] {
            assert_eq!(
                compiled.matching_decision(tool, Some(target)),
                decision,
                "{tool} {target}"
            );
        }
    }

    #[test]
    fn bash_rule_wildcards_span_slashes_in_the_command() {
        // A command line is not a path: a deny rule must still catch a
        // command whose arguments contain `/`, and `git push *` covers a
        // branch name with a slash in it.
        let deny =
            CompiledPermissionRule::new(PermissionRule::new("bash", "rm -rf *", Decision::Deny));
        assert!(deny.matches("bash", Some("rm -rf /tmp/build")));
        let allow =
            CompiledPermissionRule::new(PermissionRule::new("bash", "git push *", Decision::Allow));
        assert!(allow.matches("bash", Some("git push origin feature/login")));
        let one_char = CompiledPermissionRule::new(PermissionRule::new(
            "bash",
            "cat ?etc/hosts",
            Decision::Deny,
        ));
        assert!(one_char.matches("bash", Some("cat /etc/hosts")));
        assert!(!allow.matches("bash", Some("git pull origin feature/login")));
    }

    #[test]
    fn path_rule_star_stays_within_one_directory() {
        let rule = CompiledPermissionRule::new(PermissionRule::new(
            "write_file",
            "src/*",
            Decision::Allow,
        ));
        assert!(rule.matches("write_file", Some("src/main.rs")));
        assert!(!rule.matches("write_file", Some("src/nested/main.rs")));
    }

    #[test]
    fn glob_single_star_does_not_match_path_separator() {
        assert!(glob_matches(b"src/*", b"src/main.rs", GlobTarget::Path));
        assert!(!glob_matches(
            b"src/*",
            b"src/nested/main.rs",
            GlobTarget::Path
        ));
    }

    #[test]
    fn glob_double_star_matches_across_directories() {
        assert!(glob_matches(b"/etc/**", b"/etc/passwd", GlobTarget::Path));
        assert!(glob_matches(
            b"/etc/**",
            b"/etc/ssh/config",
            GlobTarget::Path
        ));
        assert!(glob_matches(
            b"/etc/**",
            b"/etc/deep/nested/path",
            GlobTarget::Path
        ));
        assert!(!glob_matches(b"/etc/**", b"/usr/bin/env", GlobTarget::Path));
        assert!(glob_matches(
            b"src/**/*.rs",
            b"src/foo/bar.rs",
            GlobTarget::Path
        ));
        assert!(glob_matches(
            b"src/**/*.rs",
            b"src/a/b/c.rs",
            GlobTarget::Path
        ));
    }

    #[test]
    fn a_rule_without_a_pattern_matches_a_call_without_a_target() {
        let rule: PermissionRule = toml::from_str(
            r#"
tool = "mcp__github__create_issue"
decision = "allow"
"#,
        )
        .expect("rule without a pattern");
        let compiled = CompiledPermissionRules::from_rules(PermissionRules { rules: vec![rule] });

        assert_eq!(
            compiled.matching_decision("mcp__github__create_issue", None),
            Some(Decision::Allow)
        );
    }

    fn rules_from_toml(source: &str) -> CompiledPermissionRules {
        let rules: PermissionRules = toml::from_str(source).expect("permission rules");
        CompiledPermissionRules::from_rules(rules)
    }

    #[test]
    fn a_deny_rule_without_a_pattern_covers_nested_and_absolute_paths() {
        let compiled = rules_from_toml(
            r#"
[[rules]]
tool = "write_file"
decision = "deny"
"#,
        );

        for target in [
            "main.rs",
            "src/main.rs",
            "src/nested/main.rs",
            "/Users/x/a.rs",
        ] {
            assert_eq!(
                compiled.matching_decision("write_file", Some(target)),
                Some(Decision::Deny),
                "{target}"
            );
        }
        assert_eq!(
            compiled.matching_decision("write_file", None),
            Some(Decision::Deny)
        );
        assert_eq!(compiled.matching_decision("edit", Some("main.rs")), None);
    }

    #[test]
    fn a_bash_allow_rule_without_a_pattern_allows_every_command() {
        let compiled = rules_from_toml(
            r#"
[[rules]]
tool = "bash"
decision = "allow"
"#,
        );

        for command in [
            "cargo test",
            "rm -rf /tmp/build",
            "git push origin feature/x",
        ] {
            assert_eq!(
                compiled.matching_decision("bash", Some(command)),
                Some(Decision::Allow),
                "{command}"
            );
        }
    }

    #[test]
    fn an_explicit_star_keeps_its_glob_meaning() {
        let compiled = rules_from_toml(
            r#"
[[rules]]
tool = "write_file"
pattern = "*"
decision = "deny"
"#,
        );

        assert_eq!(
            compiled.matching_decision("write_file", Some("main.rs")),
            Some(Decision::Deny)
        );
        assert_eq!(
            compiled.matching_decision("write_file", Some("src/main.rs")),
            None
        );
        assert_eq!(
            compiled.matching_decision("write_file", Some("/Users/x/a.rs")),
            None
        );
    }

    #[test]
    fn a_rule_keeps_its_pattern_or_its_absence_when_saved_and_loaded() {
        let rules: PermissionRules = toml::from_str(
            r#"
[[rules]]
tool = "bash"
decision = "allow"

[[rules]]
tool = "write_file"
pattern = "*"
decision = "deny"
"#,
        )
        .expect("permission rules");
        assert_eq!(
            rules.rules,
            [
                PermissionRule::whole_tool("bash", Decision::Allow),
                PermissionRule::new("write_file", "*", Decision::Deny),
            ]
        );

        let saved = serde_json::to_value(&rules).expect("serialize the rules");
        assert_eq!(
            saved,
            serde_json::json!({"rules": [
                {"tool": "bash", "decision": "allow"},
                {"tool": "write_file", "pattern": "*", "decision": "deny"},
            ]})
        );
        let loaded: PermissionRules = serde_json::from_value(saved).expect("load the rules");
        assert_eq!(loaded, rules);
    }

    #[test]
    fn a_rule_with_a_specific_pattern_does_not_match_a_call_without_a_target() {
        let rule: PermissionRule = toml::from_str(
            r#"
tool = "mcp__github__create_issue"
pattern = "src/**"
decision = "allow"
"#,
        )
        .expect("rule with a specific pattern");
        let compiled = CompiledPermissionRules::from_rules(PermissionRules { rules: vec![rule] });

        assert_eq!(
            compiled.matching_decision("mcp__github__create_issue", None),
            None
        );
    }

    #[test]
    fn a_server_rule_matches_only_that_servers_tools() {
        for rule_tool in ["mcp__github__*", "mcp__github"] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::new(rule_tool, "*", Decision::Allow)],
            });

            for tool in ["mcp__github__create_issue", "mcp__github__list"] {
                assert_eq!(
                    compiled.matching_decision(tool, None),
                    Some(Decision::Allow),
                    "{rule_tool} should match {tool}"
                );
            }
            for tool in ["mcp__githubx__tool", "mcp__gitlab__x", "bash"] {
                assert_eq!(
                    compiled.matching_decision(tool, None),
                    None,
                    "{rule_tool} should not match {tool}"
                );
            }
        }
    }

    #[test]
    fn mcp_rule_tool_names_take_the_canonical_form() {
        for (written, canonical) in [
            ("mcp__GitHub__deleteRepo", "mcp__github__deleterepo"),
            (
                "mcp__My-Server__search.repos",
                "mcp__my_server__search_repos",
            ),
            ("mcp__My-Server__*", "mcp__my_server__*"),
            ("mcp__My-Server", "mcp__my_server"),
            ("mcp__github__create_issue", "mcp__github__create_issue"),
            ("bash", "bash"),
            ("write_file", "write_file"),
            ("Bash", "Bash"),
        ] {
            assert_eq!(canonical_rule_tool(written), canonical, "{written}");
        }
    }

    /// How the runtime asks about a call to the MCP tool `tool`: its target
    /// is the tool's own name.
    fn mcp_decision(compiled: &CompiledPermissionRules, tool: &str) -> Option<Decision> {
        compiled.matching_decision(tool, Some(tool))
    }

    #[test]
    fn a_deny_rule_matches_an_mcp_tool_however_its_name_is_spelled() {
        // Orca names the tools of server `My-Server` `mcp__my_server__…`,
        // lowercased, with other characters turned into `_`.
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![
                PermissionRule::whole_tool("mcp__My-Server__*", Decision::Allow),
                PermissionRule::whole_tool("mcp__My-Server__deleteRepo", Decision::Deny),
                PermissionRule::whole_tool("mcp__My-Server__drop-table", Decision::Deny),
            ],
        });

        assert_eq!(
            mcp_decision(&compiled, "mcp__my_server__deleterepo"),
            Some(Decision::Deny)
        );
        assert_eq!(
            mcp_decision(&compiled, "mcp__my_server__drop_table"),
            Some(Decision::Deny)
        );
        assert_eq!(
            mcp_decision(&compiled, "mcp__my_server__list_repos"),
            Some(Decision::Allow)
        );
        assert_eq!(mcp_decision(&compiled, "mcp__other__deleterepo"), None);
    }

    #[test]
    fn a_server_rule_written_with_the_config_name_matches_its_tools() {
        for rule_tool in [
            "mcp__GitHub",
            "mcp__GitHub__*",
            "mcp__My-Server",
            "mcp__My-Server__*",
        ] {
            let compiled = CompiledPermissionRules::from_rules(PermissionRules {
                rules: vec![PermissionRule::whole_tool(rule_tool, Decision::Allow)],
            });
            let tool = if rule_tool.contains("GitHub") {
                "mcp__github__create_issue"
            } else {
                "mcp__my_server__create_issue"
            };

            assert_eq!(
                mcp_decision(&compiled, tool),
                Some(Decision::Allow),
                "{rule_tool} should match {tool}"
            );
            assert_eq!(
                mcp_decision(&compiled, "mcp__gitlab__create_issue"),
                None,
                "{rule_tool}"
            );
        }
    }

    #[test]
    fn deny_still_wins_over_a_server_allow() {
        let compiled = CompiledPermissionRules::from_rules(PermissionRules {
            rules: vec![
                PermissionRule::new("mcp__github__*", "*", Decision::Allow),
                PermissionRule::new("mcp__github__delete_repo", "*", Decision::Deny),
            ],
        });

        assert_eq!(
            compiled.matching_decision("mcp__github__delete_repo", None),
            Some(Decision::Deny)
        );
    }
}
