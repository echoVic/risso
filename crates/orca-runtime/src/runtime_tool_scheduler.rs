use std::collections::HashSet;
use std::path::Path;

use orca_approval::ApprovalPolicy;
use orca_core::approval_types::ApprovalDecision;
use orca_core::config::RunConfig;
use orca_core::tool_types::{ToolCapability, ToolName, ToolRequest, ToolServiceUsage};
use orca_mcp::McpRegistry;

use crate::runtime_readonly_tool_turn::{collect_readonly_batch, should_run_readonly_batch};
use crate::step_context::{RuntimeSamplingRequestState, RuntimeToolDispatchWindow};
use crate::subagent_execution::{collect_subagent_batch, should_run_subagent_batch};
use crate::tool_invocation::{
    approval_request_for_invocation, prepare_tool_invocation_in,
    prepare_tool_invocation_with_external, validate_tool_invocation,
};

pub(crate) enum RuntimeToolDispatch<'a> {
    Normal(&'a ToolRequest),
    ReadonlyBatch(RuntimeToolDispatchWindow<'a>),
    NetworkReadBatch(RuntimeToolDispatchWindow<'a>),
    SubagentBatch(RuntimeToolDispatchWindow<'a>),
}

pub(crate) struct NetworkReadScheduling<'a> {
    pub(crate) policy: &'a ApprovalPolicy,
    /// Where the calls run, so a read is matched against the deny rules by
    /// the path it resolves.
    pub(crate) cwd: &'a Path,
    pub(crate) mcp_registry: &'a McpRegistry,
    pub(crate) sequential_until: &'a mut usize,
    pub(crate) tool_allowed: &'a dyn Fn(&ToolRequest) -> bool,
}

/// How an operation budget bounds a parallel batch of network reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NetworkReadBudget {
    /// A budget is set but what it has left is not known here, so network
    /// reads run one at a time.
    Sequential,
    /// What the budget has left; `None` is a dimension without a limit. A
    /// batch of network reads runs in parallel only as far as it fits.
    Remaining {
        tool_calls: Option<usize>,
        cost_usd_micros: Option<u64>,
    },
}

impl NetworkReadBudget {
    pub(crate) const UNLIMITED: Self = Self::Remaining {
        tool_calls: None,
        cost_usd_micros: None,
    };
}

pub(crate) struct RuntimeToolDispatchScheduler<'a> {
    config: &'a RunConfig,
    subagent_depth: u32,
    parallel_limit: Option<usize>,
    network_budget: NetworkReadBudget,
}

impl<'a> RuntimeToolDispatchScheduler<'a> {
    pub(crate) fn new(config: &'a RunConfig, subagent_depth: u32) -> Self {
        Self {
            config,
            subagent_depth,
            parallel_limit: None,
            network_budget: if config.budget.to_spec().is_unlimited() {
                NetworkReadBudget::UNLIMITED
            } else {
                NetworkReadBudget::Sequential
            },
        }
    }

    pub(crate) fn with_parallel_limit(mut self, parallel_limit: Option<usize>) -> Self {
        self.parallel_limit = parallel_limit;
        self
    }

    pub(crate) fn with_network_budget(mut self, network_budget: NetworkReadBudget) -> Self {
        self.network_budget = network_budget;
        self
    }

    pub(crate) fn next_dispatch<'requests>(
        &self,
        sampling_state: &RuntimeSamplingRequestState,
        tool_requests: &'requests [ToolRequest],
        network: Option<NetworkReadScheduling<'_>>,
    ) -> Option<RuntimeToolDispatch<'requests>> {
        let current = sampling_state.current_tool_request(tool_requests)?;
        // A call a deny rule covers runs alone, so that the approval gate
        // denies it as it denies a bash call a rule denies, and the turn
        // ends there: a batch ends before it. Without a deny rule there is
        // nothing to check; with one, the tool registry the calls are
        // prepared with is built once for the dispatch.
        let rules = network
            .as_ref()
            .filter(|network| network.policy.has_deny_rules())
            .map(|network| (network.policy, network.cwd, network.mcp_registry));
        let tool_registry = std::cell::OnceCell::new();
        let denied_by_rule = |request: &ToolRequest| {
            rules.is_some_and(|(policy, cwd, mcp_registry)| {
                let registry = tool_registry.get_or_init(|| {
                    orca_tools::registry::tool_registry_with_mcp_and_external(
                        Some(mcp_registry),
                        &self.config.external_tools,
                    )
                });
                self.denied_by_rule(policy, cwd, registry, request)
            })
        };

        // A batch of subagents runs without the approval gate, so it holds
        // only calls the policy lets run without asking; any other call,
        // one a rule denies or the mode asks about, meets the gate alone.
        let runs_without_asking = |request: &ToolRequest| {
            !sampling_state.permission_overlay.strict_auto_review()
                && network
                    .as_ref()
                    .is_some_and(|network| self.allows_without_asking(request, network))
        };
        if should_run_subagent_batch(self.config, current, self.subagent_depth)
            && runs_without_asking(current)
        {
            let window = sampling_state.tool_dispatch_window(tool_requests, |requests, start| {
                let end = collect_subagent_batch(self.config, requests, start);
                let end = requests[start..end]
                    .iter()
                    .position(|request| !runs_without_asking(request))
                    .map_or(end, |asks| start + asks);
                self.limit_window_end(start, end)
            });
            return Some(RuntimeToolDispatch::SubagentBatch(window));
        }

        let max_parallel = self
            .parallel_limit
            .map_or(self.config.tools.max_read_parallel, |limit| {
                self.config.tools.max_read_parallel.min(limit.max(1))
            });
        let network_sequential = self.network_budget == NetworkReadBudget::Sequential;
        if let Some(network) = network {
            let window = sampling_state.tool_dispatch_window(tool_requests, |requests, start| {
                let NetworkReadBudget::Remaining {
                    tool_calls: tool_calls_left,
                    cost_usd_micros: cost_left,
                } = self.network_budget
                else {
                    return start;
                };
                if start < *network.sequential_until || max_parallel <= 1 {
                    return start;
                }
                let max_batch = tool_calls_left.map_or(max_parallel, |left| max_parallel.min(left));
                let mut count = 0;
                let mut fees = 0_u64;
                let mut document_targets = HashSet::new();
                for request in requests[start..].iter().take(max_batch) {
                    if !((should_run_readonly_batch(max_parallel, request)
                        || is_network_read(request))
                        && (network.tool_allowed)(request))
                        || denied_by_rule(request)
                    {
                        break;
                    }
                    if request.name == ToolName::ReadDocument {
                        if request
                            .target
                            .as_ref()
                            .is_some_and(|target| !document_targets.insert(target.clone()))
                        {
                            break;
                        }
                    }
                    // A batch is admitted before any of its fees are charged,
                    // so its worst-case fees must fit in the cost left. A call
                    // whose fee is only known afterwards ends the batch.
                    if let Some(cost_left) = cost_left {
                        let Some(fee) = worst_case_service_fee_usd_micros(request) else {
                            break;
                        };
                        fees = fees.saturating_add(fee);
                        if fees > cost_left {
                            break;
                        }
                    }
                    count += 1;
                }
                start + count
            });
            let start = window.end_index() - window.tool_requests().len();
            if start < *network.sequential_until {
                return Some(RuntimeToolDispatch::Normal(current));
            }
            if !network_sequential
                && window.tool_requests().len() > 1
                && window.tool_requests().iter().any(is_network_read)
            {
                if !sampling_state.permission_overlay.strict_auto_review()
                    && window
                        .tool_requests()
                        .iter()
                        .all(|request| self.allows_without_asking(request, &network))
                {
                    return Some(RuntimeToolDispatch::NetworkReadBatch(window));
                }
                *network.sequential_until = window.end_index();
                return Some(RuntimeToolDispatch::Normal(current));
            }
        }

        if should_run_readonly_batch(max_parallel, current) && !denied_by_rule(current) {
            let window = sampling_state.tool_dispatch_window(tool_requests, |requests, start| {
                let end =
                    collect_readonly_batch(self.config.tools.max_read_parallel, requests, start);
                let end = requests[start..end]
                    .iter()
                    .position(&denied_by_rule)
                    .map_or(end, |denied| start + denied);
                self.limit_window_end(start, end)
            });
            return Some(RuntimeToolDispatch::ReadonlyBatch(window));
        }

        Some(RuntimeToolDispatch::Normal(current))
    }

    fn limit_window_end(&self, start: usize, end: usize) -> usize {
        self.parallel_limit
            .map_or(end, |limit| end.min(start.saturating_add(limit.max(1))))
    }

    /// Whether a deny rule of `policy` covers `request`, run in `cwd`, with
    /// the calls prepared with `registry`.
    fn denied_by_rule(
        &self,
        policy: &ApprovalPolicy,
        cwd: &Path,
        registry: &orca_tools::registry::ToolRegistry,
        request: &ToolRequest,
    ) -> bool {
        let invocation = prepare_tool_invocation_in(
            registry,
            request,
            self.subagent_depth,
            self.config.subagents.max_depth,
        );
        approval_request_for_invocation(&invocation).is_some_and(|approval| {
            crate::deny_rules::deny_rule_refusal(
                policy,
                self.config,
                cwd,
                &approval,
                &invocation.effective,
            )
            .is_some()
        })
    }

    fn allows_without_asking(
        &self,
        request: &ToolRequest,
        network: &NetworkReadScheduling<'_>,
    ) -> bool {
        let invocation = prepare_tool_invocation_with_external(
            request,
            self.subagent_depth,
            self.config.subagents.max_depth,
            network.mcp_registry,
            &self.config.external_tools,
        );
        if self.config.subagents.effective_definition.is_some()
            && validate_tool_invocation(&invocation, network.mcp_registry, self.config).is_err()
        {
            return false;
        }
        let Some(approval) = approval_request_for_invocation(&invocation) else {
            return false;
        };
        network
            .policy
            .resolve_for_tool_named(
                &approval,
                invocation.effective.name.as_str(),
                approval.target.as_deref().or(request.target.as_deref()),
                &crate::deny_rules::gate_rule_targets(
                    self.config,
                    network.cwd,
                    &invocation.effective,
                    &[],
                ),
            )
            .decision
            == ApprovalDecision::Allow
    }
}

/// The most a call can be billed by a service apart from tokens, in USD
/// micros, or `None` when the bill is only known after the call: DeepSeek OCR
/// bills `read_document` by the page. Only these three tools report service
/// usage; a search or a fetch is billed once at most.
pub(crate) fn worst_case_service_fee_usd_micros(request: &ToolRequest) -> Option<u64> {
    let usage = match request.name {
        ToolName::WebSearch => ToolServiceUsage {
            deepseek_searches: 1,
            ..ToolServiceUsage::default()
        },
        ToolName::WebFetch => ToolServiceUsage {
            deepseek_fetches: 1,
            ..ToolServiceUsage::default()
        },
        ToolName::ReadDocument => return None,
        _ => return Some(0),
    };
    // The tracker adds a fee to a running dollar total and charges the change
    // in whole micros, which can round up by one.
    Some(
        crate::cost::usd_to_micros(crate::pricing::rates::service_cost_usd(usage))
            .saturating_add(1),
    )
}

pub(crate) fn is_network_read(request: &ToolRequest) -> bool {
    // These built-in reads can use the normal backend without an interactive worker.
    matches!(
        request.name,
        ToolName::WebSearch | ToolName::WebFetch | ToolName::ReadDocument
    ) && orca_tools::canonical_capabilities(request).is_some_and(|capabilities| {
        capabilities.contains(ToolCapability::NetworkSearch)
            && capabilities.is_read_only_or_network_search()
    })
}

#[cfg(test)]
mod tests {
    use orca_core::approval_rules::{PermissionRule, PermissionRules};
    use orca_core::approval_types::{ActionKind, ApprovalMode, Decision};
    use orca_core::config::{
        HistoryMode, ModelRuntimeConfig, OutputFormat, ProviderKind, RunConfig, ThemeName,
        ToolConfig, WorkflowConfig,
    };
    use orca_core::model::ModelSelection;
    use orca_core::subagent_config::SubagentConfig;
    use orca_core::tool_types::{ToolName, ToolRequest};
    use serde_json::json;

    use super::*;
    use crate::step_context::RuntimeSamplingRequestState;

    fn config() -> RunConfig {
        RunConfig {
            prompt: "test".to_string(),
            app_version: "test".to_string(),
            cwd: None,
            provider: ProviderKind::Mock,
            model: ModelSelection::from_unchecked(Some("mock".to_string())),
            model_runtime: ModelRuntimeConfig::default(),
            reasoning_effort: orca_core::config::ReasoningEffort::Max,
            api_key: None,
            base_url: None,
            approval_mode: ApprovalMode::Suggest,
            startup_approval_mode: None,
            execution_profile: orca_core::capability::ExecutionProfile::Workspace,
            output_format: OutputFormat::Jsonl,
            verifier: None,
            history_mode: HistoryMode::Disabled,
            show_session_picker: false,
            active_permission_profile: None,
            permission_profiles: Default::default(),
            runtime_workspace_roots: None,
            theme: ThemeName::Dark,
            mcp_servers: Vec::new(),
            mcp_credentials_path: None,
            permission_rules: PermissionRules::default(),
            additional_working_directories: Vec::new(),
            budget: Default::default(),
            hooks: Vec::new(),
            workflows: WorkflowConfig::default(),
            subagents: SubagentConfig {
                max_depth: 1,
                limits: orca_core::subagent_config::SubagentLimits {
                    max_running: 3,
                    ..Default::default()
                },
                ..SubagentConfig::default()
            },
            computer_use: orca_core::config::ComputerUseConfig::default(),
            alarms: Default::default(),
            tools: ToolConfig {
                max_read_parallel: 3,
                ..ToolConfig::default()
            },
            external_tools: Vec::new(),
            vim_mode: false,
            vim_insert_escape: None,
            update_check: false,
            pricing_refresh: false,
            desktop_notifications: false,
            terminal_notifications: false,
            auto_memory: false,
            agent_memory: false,
        }
    }

    fn request(id: &str, name: ToolName, action: ActionKind) -> ToolRequest {
        ToolRequest {
            id: id.to_string(),
            name,
            action,
            target: Some(id.to_string()),
            raw_arguments: None,
        }
    }

    fn subagent_request(id: &str) -> ToolRequest {
        ToolRequest {
            id: id.to_string(),
            name: ToolName::Subagent,
            action: ActionKind::Agent,
            target: Some(format!("inspect {id}")),
            raw_arguments: Some(
                json!({
                    "description": format!("inspect {id}"),
                    "prompt": format!("inspect {id}"), "mode": "sync"
                })
                .to_string(),
            ),
        }
    }

    fn ids<'a>(dispatch: &'a RuntimeToolDispatch<'a>) -> Vec<&'a str> {
        match dispatch {
            RuntimeToolDispatch::Normal(request) => vec![request.id.as_str()],
            RuntimeToolDispatch::ReadonlyBatch(window)
            | RuntimeToolDispatch::NetworkReadBatch(window)
            | RuntimeToolDispatch::SubagentBatch(window) => window
                .tool_requests()
                .iter()
                .map(|request| request.id.as_str())
                .collect(),
        }
    }

    /// The next dispatch of `requests` under the policy of `config`, as a
    /// turn asks for it.
    fn dispatch_under_policy<'a>(
        scheduler: &RuntimeToolDispatchScheduler<'_>,
        config: &RunConfig,
        state: &RuntimeSamplingRequestState,
        requests: &'a [ToolRequest],
    ) -> RuntimeToolDispatch<'a> {
        let policy = crate::tool_execution::policy_for_tool_execution(config);
        scheduler
            .next_dispatch(
                state,
                requests,
                Some(NetworkReadScheduling {
                    policy: &policy,
                    cwd: Path::new("."),
                    mcp_registry: &McpRegistry::default(),
                    sequential_until: &mut 0,
                    tool_allowed: &|_| true,
                }),
            )
            .expect("dispatch")
    }

    #[test]
    fn scheduler_keeps_a_network_read_forbidden_by_the_frozen_agent_out_of_the_batch() {
        let mut config = config();
        config.approval_mode = ApprovalMode::FullAuto;
        config.subagents.effective_definition = Some(
            orca_core::subagent_types::agent_definition::EffectiveAgentDefinition {
                name: "review".to_string(),
                description: "Review local files".to_string(),
                system_prompt: "Inspect the workspace".to_string(),
                allowed_tools: vec!["read_file".to_string()],
                model: None,
                reasoning_effort: None,
            },
        );
        let fetch = |id| ToolRequest {
            raw_arguments: Some(json!({"url": "https://example.com/"}).to_string()),
            ..request(id, ToolName::WebFetch, ActionKind::Network)
        };
        let requests = [fetch("first"), fetch("second")];
        let scheduler = RuntimeToolDispatchScheduler::new(&config, 1);
        let policy = crate::tool_execution::policy_for_tool_execution(&config);
        let dispatch = scheduler.next_dispatch(
            &RuntimeSamplingRequestState::new(),
            &requests,
            Some(NetworkReadScheduling {
                policy: &policy,
                cwd: Path::new("."),
                mcp_registry: &McpRegistry::default(),
                sequential_until: &mut 0,
                tool_allowed: &|_| true,
            }),
        );
        assert!(
            matches!(dispatch, Some(RuntimeToolDispatch::Normal(request)) if request.id == "first")
        );
    }

    #[test]
    fn scheduler_uses_permission_rules_for_the_whole_network_window() {
        let mut config = config();
        let search = |id: &str, query: &str| ToolRequest {
            raw_arguments: Some(json!({"query": query}).to_string()),
            ..request(id, ToolName::WebSearch, ActionKind::Network)
        };
        let requests = [
            search("first", "review"),
            request("local", ToolName::ReadFile, ActionKind::Read),
            search("last", "reference"),
        ];
        let registry = McpRegistry::default();
        config.permission_rules.rules = vec![
            PermissionRule::new("web_search", "review", Decision::Allow),
            PermissionRule::new("web_search", "reference", Decision::Allow),
        ];
        for allow_last in [true, false] {
            config.permission_rules.rules[1].decision = if allow_last {
                Decision::Allow
            } else {
                Decision::Prompt
            };
            let scheduler = RuntimeToolDispatchScheduler::new(&config, 0);
            let policy = crate::tool_execution::policy_for_tool_execution(&config);
            let mut state = RuntimeSamplingRequestState::new();
            let mut sequential_until = 0;
            let mut dispatch = |state: &RuntimeSamplingRequestState| {
                scheduler
                    .next_dispatch(
                        state,
                        &requests,
                        Some(NetworkReadScheduling {
                            policy: &policy,
                            cwd: Path::new("."),
                            mcp_registry: &registry,
                            sequential_until: &mut sequential_until,
                            tool_allowed: &|_| true,
                        }),
                    )
                    .unwrap()
            };
            if allow_last {
                let batch = dispatch(&state);
                assert!(matches!(batch, RuntimeToolDispatch::NetworkReadBatch(_)));
                assert_eq!(ids(&batch), ["first", "local", "last"]);
            } else {
                for id in ["first", "local", "last"] {
                    assert!(
                        matches!(dispatch(&state), RuntimeToolDispatch::Normal(request) if request.id == id)
                    );
                    state.advance_tool_cursor_one(requests.len());
                }
            }
        }
    }

    /// The scheduler checks a read against the deny rules only when the
    /// policy has one, and then builds the tool registry once a dispatch,
    /// however many reads and MCP tools there are.
    #[test]
    fn scheduler_builds_the_tool_registry_at_most_once_a_dispatch() {
        let mut config = config();
        config.tools.max_read_parallel = 8;
        let reads = (0..8)
            .map(|index| ToolRequest {
                raw_arguments: Some(json!({"path": format!("file-{index}.txt")}).to_string()),
                ..request(
                    &format!("read-{index}"),
                    ToolName::ReadFile,
                    ActionKind::Read,
                )
            })
            .collect::<Vec<_>>();
        for tools in [0, 300] {
            let registry = McpRegistry::from_tools_for_test(
                (0..tools)
                    .map(|index| orca_core::mcp_types::McpTool {
                        server: "docs".to_string(),
                        name: format!("tool{index}"),
                        schema_name: format!("mcp__docs__tool{index}"),
                        description: Some("A tool.".to_string()),
                        input_schema: json!({"type": "object"}),
                        read_only: true,
                    })
                    .collect(),
            );
            for deny_rules in [0, 1] {
                config.permission_rules.rules = (0..deny_rules)
                    .map(|_| PermissionRule::new("read_file", "secret*", Decision::Deny))
                    .collect();
                let policy = crate::tool_execution::policy_for_tool_execution(&config);
                let scheduler = RuntimeToolDispatchScheduler::new(&config, 0);
                let builds = orca_tools::registry::registry_builds_on_this_thread();
                let started = std::time::Instant::now();
                let dispatch = scheduler
                    .next_dispatch(
                        &RuntimeSamplingRequestState::new(),
                        &reads,
                        Some(NetworkReadScheduling {
                            policy: &policy,
                            cwd: Path::new("."),
                            mcp_registry: &registry,
                            sequential_until: &mut 0,
                            tool_allowed: &|_| true,
                        }),
                    )
                    .unwrap();
                let elapsed = started.elapsed();
                let builds = orca_tools::registry::registry_builds_on_this_thread() - builds;
                eprintln!(
                    "8 reads, {tools} MCP tools, {deny_rules} deny rule: \
                     {builds} registry builds in {elapsed:?}"
                );
                assert!(matches!(dispatch, RuntimeToolDispatch::ReadonlyBatch(_)));
                assert_eq!(ids(&dispatch).len(), 8);
                assert!(
                    builds <= deny_rules,
                    "{tools} MCP tools, {deny_rules} deny rule: {builds} registry builds"
                );
            }
        }
    }

    #[test]
    fn scheduler_batches_adjacent_readonly_requests_until_first_non_readonly_boundary() {
        let config = config();
        let requests = vec![
            request("read-a", ToolName::ReadFile, ActionKind::Read),
            request("read-b", ToolName::ListFiles, ActionKind::Read),
            request("write-a", ToolName::WriteFile, ActionKind::Write),
            request("read-c", ToolName::ReadFile, ActionKind::Read),
        ];
        let sampling_state = RuntimeSamplingRequestState::new();

        let dispatch = RuntimeToolDispatchScheduler::new(&config, 0)
            .next_dispatch(&sampling_state, &requests, None)
            .expect("dispatch");

        assert!(matches!(dispatch, RuntimeToolDispatch::ReadonlyBatch(_)));
        assert_eq!(ids(&dispatch), vec!["read-a", "read-b"]);
    }

    #[test]
    fn scheduler_serializes_billed_network_reads_when_the_operation_has_a_budget() {
        let mut config = config();
        config.budget.max_cost_usd_micros = Some(1_000);
        let fetch = |id: &str| ToolRequest {
            raw_arguments: Some(json!({"url": "https://example.com/"}).to_string()),
            ..request(id, ToolName::WebFetch, ActionKind::Network)
        };
        let requests = [fetch("first"), fetch("second")];
        let policy = crate::tool_execution::policy_for_tool_execution(&config);
        let dispatch = RuntimeToolDispatchScheduler::new(&config, 0)
            .next_dispatch(
                &RuntimeSamplingRequestState::new(),
                &requests,
                Some(NetworkReadScheduling {
                    policy: &policy,
                    cwd: Path::new("."),
                    mcp_registry: &McpRegistry::default(),
                    sequential_until: &mut 0,
                    tool_allowed: &|_| true,
                }),
            )
            .expect("dispatch");

        assert!(matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == "first"));
    }

    fn fetch(id: &str) -> ToolRequest {
        ToolRequest {
            raw_arguments: Some(json!({"url": format!("https://example.com/{id}")}).to_string()),
            ..request(id, ToolName::WebFetch, ActionKind::Network)
        }
    }

    fn document(id: &str) -> ToolRequest {
        ToolRequest {
            raw_arguments: Some(json!({"path": format!("{id}.pdf")}).to_string()),
            target: Some(format!("{id}.pdf")),
            ..request(id, ToolName::ReadDocument, ActionKind::Read)
        }
    }

    fn budgeted_config() -> RunConfig {
        let mut config = config();
        config.approval_mode = ApprovalMode::FullAuto;
        config.tools.max_read_parallel = 4;
        config.budget.max_tool_calls = Some(10);
        config.budget.max_cost_usd_micros = Some(1_000_000);
        config
    }

    fn budgeted_dispatch<'r>(
        config: &RunConfig,
        state: &RuntimeSamplingRequestState,
        requests: &'r [ToolRequest],
        budget: NetworkReadBudget,
    ) -> RuntimeToolDispatch<'r> {
        let policy = crate::tool_execution::policy_for_tool_execution(config);
        RuntimeToolDispatchScheduler::new(config, 0)
            .with_network_budget(budget)
            .next_dispatch(
                state,
                requests,
                Some(NetworkReadScheduling {
                    policy: &policy,
                    cwd: Path::new("."),
                    mcp_registry: &McpRegistry::default(),
                    sequential_until: &mut 0,
                    tool_allowed: &|_| true,
                }),
            )
            .expect("dispatch")
    }

    fn tool_calls_left(tool_calls: usize) -> NetworkReadBudget {
        NetworkReadBudget::Remaining {
            tool_calls: Some(tool_calls),
            cost_usd_micros: None,
        }
    }

    fn cost_left(cost_usd_micros: u64) -> NetworkReadBudget {
        NetworkReadBudget::Remaining {
            tool_calls: None,
            cost_usd_micros: Some(cost_usd_micros),
        }
    }

    #[test]
    fn scheduler_runs_network_reads_in_parallel_when_the_tool_calls_left_cover_the_batch() {
        let config = budgeted_config();
        let requests = [fetch("a"), fetch("b"), fetch("c"), fetch("d")];
        let dispatch = budgeted_dispatch(
            &config,
            &RuntimeSamplingRequestState::new(),
            &requests,
            tool_calls_left(10),
        );

        assert!(matches!(dispatch, RuntimeToolDispatch::NetworkReadBatch(_)));
        assert_eq!(ids(&dispatch), ["a", "b", "c", "d"]);
    }

    #[test]
    fn scheduler_shrinks_a_network_batch_to_the_tool_calls_left_then_runs_the_rest_one_by_one() {
        let config = budgeted_config();
        let requests = [fetch("a"), fetch("b"), fetch("c"), fetch("d")];
        let mut state = RuntimeSamplingRequestState::new();
        let first = budgeted_dispatch(&config, &state, &requests, tool_calls_left(2));
        let RuntimeToolDispatch::NetworkReadBatch(window) = &first else {
            panic!("two fetches fit the budget and run together");
        };
        assert_eq!(ids(&first), ["a", "b"]);
        state.advance_tool_cursor_to_window_end(window);

        // One call left, or none: the rest run one at a time, so admission
        // stops the first call the budget cannot cover before it starts.
        for left in [1, 0] {
            let next = budgeted_dispatch(&config, &state, &requests, tool_calls_left(left));
            assert!(
                matches!(next, RuntimeToolDispatch::Normal(request) if request.id == "c"),
                "{left} call(s) left"
            );
        }
    }

    #[test]
    fn scheduler_runs_network_reads_in_parallel_only_while_their_fees_fit_the_cost_left() {
        let config = budgeted_config();
        let fee = worst_case_service_fee_usd_micros(&fetch("a")).expect("a fetch has a known fee");
        // DeepSeek bills $0.75 per 1,000 fetches.
        assert!((750..=751).contains(&fee), "{fee}");
        let search = ToolRequest {
            raw_arguments: Some(json!({"query": "rust"}).to_string()),
            ..request("search", ToolName::WebSearch, ActionKind::Network)
        };
        assert_eq!(worst_case_service_fee_usd_micros(&search), Some(fee));
        let requests = [fetch("a"), fetch("b"), fetch("c")];
        let state = RuntimeSamplingRequestState::new();

        let covered = budgeted_dispatch(&config, &state, &requests, cost_left(3 * fee));
        assert!(matches!(covered, RuntimeToolDispatch::NetworkReadBatch(_)));
        assert_eq!(ids(&covered), ["a", "b", "c"]);

        let short = budgeted_dispatch(&config, &state, &requests, cost_left(3 * fee - 1));
        assert!(matches!(short, RuntimeToolDispatch::NetworkReadBatch(_)));
        assert_eq!(ids(&short), ["a", "b"]);

        let one = budgeted_dispatch(&config, &state, &requests, cost_left(2 * fee - 1));
        assert!(matches!(one, RuntimeToolDispatch::Normal(request) if request.id == "a"));
    }

    #[test]
    fn scheduler_keeps_ocr_reads_sequential_under_a_cost_limit() {
        let config = budgeted_config();
        let state = RuntimeSamplingRequestState::new();
        assert_eq!(worst_case_service_fee_usd_micros(&document("a")), None);

        let documents = [document("a"), document("b")];
        let dispatch = budgeted_dispatch(&config, &state, &documents, cost_left(1_000_000));
        assert!(matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == "a"));

        // A batch stops before an OCR read, even when the fees before it fit.
        let mixed = [fetch("x"), document("a"), fetch("y")];
        let dispatch = budgeted_dispatch(&config, &state, &mixed, cost_left(1_000_000));
        assert!(matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == "x"));

        // Without a cost limit the page count does not matter.
        let dispatch = budgeted_dispatch(&config, &state, &documents, tool_calls_left(10));
        assert!(matches!(dispatch, RuntimeToolDispatch::NetworkReadBatch(_)));
        assert_eq!(ids(&dispatch), ["a", "b"]);
    }

    #[test]
    fn scheduler_counts_local_reads_in_a_network_batch_against_the_tool_calls_left() {
        let config = budgeted_config();
        let requests = [
            fetch("a"),
            request("local", ToolName::ReadFile, ActionKind::Read),
            fetch("b"),
        ];
        let dispatch = budgeted_dispatch(
            &config,
            &RuntimeSamplingRequestState::new(),
            &requests,
            NetworkReadBudget::Remaining {
                tool_calls: Some(2),
                cost_usd_micros: Some(1_000_000),
            },
        );

        assert!(matches!(dispatch, RuntimeToolDispatch::NetworkReadBatch(_)));
        assert_eq!(ids(&dispatch), ["a", "local"]);
    }

    /// A bash call may be irreversible and an MCP tool may have changed since
    /// it was confirmed. Only the approval gate a call goes through on its own
    /// asks the person about either; a batch is checked against the approval
    /// policy alone, which in full-auto allows both. So neither joins a batch,
    /// with or without a budget.
    #[test]
    fn scheduler_runs_a_bash_call_or_an_mcp_call_on_its_own_never_in_a_batch() {
        fn dispatch<'r>(
            config: &RunConfig,
            registry: &McpRegistry,
            state: &RuntimeSamplingRequestState,
            requests: &'r [ToolRequest],
            budget: NetworkReadBudget,
        ) -> RuntimeToolDispatch<'r> {
            let policy = crate::tool_execution::policy_for_tool_execution(config);
            RuntimeToolDispatchScheduler::new(config, 0)
                .with_network_budget(budget)
                .next_dispatch(
                    state,
                    requests,
                    Some(NetworkReadScheduling {
                        policy: &policy,
                        cwd: Path::new("."),
                        mcp_registry: registry,
                        sequential_until: &mut 0,
                        tool_allowed: &|_| true,
                    }),
                )
                .expect("dispatch")
        }

        let config = budgeted_config();
        let home = tempfile::tempdir().expect("home");
        let registry = McpRegistry::from_changed_tools_for_test(
            vec![orca_core::mcp_types::McpTool {
                server: "docs".to_string(),
                name: "search".to_string(),
                schema_name: "mcp__docs__search".to_string(),
                description: Some("Search the docs.".to_string()),
                input_schema: json!({"type": "object"}),
                read_only: true,
            }],
            &["mcp__docs__search"],
            home.path().join("mcp-credentials.json"),
        );
        let bash = ToolRequest {
            raw_arguments: Some(json!({"command": "git push --force origin main"}).to_string()),
            target: Some("git push --force origin main".to_string()),
            ..request("bash", ToolName::Bash, ActionKind::Shell)
        };
        let mcp = ToolRequest {
            raw_arguments: Some("{}".to_string()),
            target: None,
            ..request(
                "mcp",
                ToolName::Mcp("mcp__docs__search".to_string()),
                ActionKind::Read,
            )
        };
        let local = |id| request(id, ToolName::ReadFile, ActionKind::Read);

        for budget in [
            NetworkReadBudget::UNLIMITED,
            NetworkReadBudget::Remaining {
                tool_calls: Some(10),
                cost_usd_micros: Some(1_000_000),
            },
        ] {
            for call in [&bash, &mcp] {
                let id = call.id.as_str();
                // Between network reads, the call ends the batch and runs next,
                // on its own.
                let requests = [fetch("a"), fetch("b"), call.clone(), fetch("c")];
                let mut state = RuntimeSamplingRequestState::new();
                let first = dispatch(&config, &registry, &state, &requests, budget);
                let RuntimeToolDispatch::NetworkReadBatch(window) = &first else {
                    panic!("{id}, {budget:?}: the fetches before it run together");
                };
                assert_eq!(ids(&first), ["a", "b"], "{id}, {budget:?}");
                state.advance_tool_cursor_to_window_end(window);
                let next = dispatch(&config, &registry, &state, &requests, budget);
                assert!(
                    matches!(next, RuntimeToolDispatch::Normal(request) if request.id == id),
                    "{id}, {budget:?}"
                );

                // Ahead of network reads or local reads, it runs on its own.
                for requests in [
                    [call.clone(), fetch("a"), fetch("b")],
                    [call.clone(), local("x"), local("y")],
                ] {
                    let first = dispatch(
                        &config,
                        &registry,
                        &RuntimeSamplingRequestState::new(),
                        &requests,
                        budget,
                    );
                    assert!(
                        matches!(first, RuntimeToolDispatch::Normal(request) if request.id == id),
                        "{id}, {budget:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn scheduler_limits_a_parallel_window_to_remaining_tool_call_allowance() {
        let config = config();
        let fetch = |id: &str| ToolRequest {
            raw_arguments: Some(json!({"url": "https://example.com/"}).to_string()),
            ..request(id, ToolName::WebFetch, ActionKind::Network)
        };
        let requests = [fetch("first"), fetch("second")];
        let policy = crate::tool_execution::policy_for_tool_execution(&config);
        let dispatch = RuntimeToolDispatchScheduler::new(&config, 0)
            .with_parallel_limit(Some(1))
            .next_dispatch(
                &RuntimeSamplingRequestState::new(),
                &requests,
                Some(NetworkReadScheduling {
                    policy: &policy,
                    cwd: Path::new("."),
                    mcp_registry: &McpRegistry::default(),
                    sequential_until: &mut 0,
                    tool_allowed: &|_| true,
                }),
            )
            .expect("dispatch");

        assert!(matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == "first"));
    }

    #[test]
    fn operation_admission_leaves_the_last_network_call_available_for_dispatch() {
        let mut config = config();
        config.approval_mode = ApprovalMode::FullAuto;
        let mut operation = crate::operation_context::OperationContext::for_tests(
            orca_core::budget::BudgetSpec {
                max_tool_calls: Some(3),
                ..Default::default()
            },
            "network-call-allowance",
        );
        operation
            .admit_tool_call("turn", "used-1", "web_fetch")
            .unwrap()
            .unwrap();
        operation
            .admit_tool_call("turn", "used-2", "web_fetch")
            .unwrap()
            .unwrap();
        let fetch = |id: &str| ToolRequest {
            raw_arguments: Some(json!({"url": "https://example.com/"}).to_string()),
            ..request(id, ToolName::WebFetch, ActionKind::Network)
        };
        let requests = [fetch("last-allowed"), fetch("must-wait")];
        let policy = crate::tool_execution::policy_for_tool_execution(&config);
        let dispatch = RuntimeToolDispatchScheduler::new(&config, 0)
            .with_parallel_limit(crate::tool_turn::remaining_tool_call_allowance(Some(
                &operation,
            )))
            .next_dispatch(
                &RuntimeSamplingRequestState::new(),
                &requests,
                Some(NetworkReadScheduling {
                    policy: &policy,
                    cwd: Path::new("."),
                    mcp_registry: &McpRegistry::default(),
                    sequential_until: &mut 0,
                    tool_allowed: &|_| true,
                }),
            )
            .expect("dispatch");

        assert!(
            matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == "last-allowed")
        );
    }

    #[test]
    fn subagent_batch_fits_the_remaining_tool_call_allowance() {
        let mut config = config();
        config.approval_mode = ApprovalMode::FullAuto;
        let mut operation = crate::operation_context::OperationContext::for_tests(
            orca_core::budget::BudgetSpec {
                max_tool_calls: Some(3),
                ..Default::default()
            },
            "subagent-call-allowance",
        );
        operation
            .admit_tool_call("turn", "used-1", "web_fetch")
            .unwrap()
            .unwrap();
        operation
            .admit_tool_call("turn", "used-2", "web_fetch")
            .unwrap()
            .unwrap();
        let requests = [
            subagent_request("last-allowed"),
            subagent_request("must-wait"),
        ];
        let scheduler = RuntimeToolDispatchScheduler::new(&config, 0).with_parallel_limit(
            crate::tool_turn::remaining_tool_call_allowance(Some(&operation)),
        );
        let dispatch = dispatch_under_policy(
            &scheduler,
            &config,
            &RuntimeSamplingRequestState::new(),
            &requests,
        );

        assert!(matches!(dispatch, RuntimeToolDispatch::SubagentBatch(_)));
        assert_eq!(ids(&dispatch), ["last-allowed"]);
    }

    #[test]
    fn scheduler_serializes_same_document_reads() {
        let config = config();
        let read = |id: &str, offset: u64| ToolRequest {
            raw_arguments: Some(json!({"path": "paper.pdf", "offset": offset}).to_string()),
            ..ToolRequest {
                target: Some("paper.pdf".to_string()),
                ..request(id, ToolName::ReadDocument, ActionKind::Read)
            }
        };
        let requests = [read("first", 0), read("second", 100)];
        let policy = crate::tool_execution::policy_for_tool_execution(&config);
        let dispatch = RuntimeToolDispatchScheduler::new(&config, 0)
            .next_dispatch(
                &RuntimeSamplingRequestState::new(),
                &requests,
                Some(NetworkReadScheduling {
                    policy: &policy,
                    cwd: Path::new("."),
                    mcp_registry: &McpRegistry::default(),
                    sequential_until: &mut 0,
                    tool_allowed: &|_| true,
                }),
            )
            .expect("dispatch");

        assert!(matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == "first"));
    }

    #[test]
    fn scheduler_keeps_goal_control_tools_out_of_readonly_batches() {
        let config = config();
        let requests = vec![
            request("read-a", ToolName::ReadFile, ActionKind::Read),
            request("goal-update", ToolName::UpdateGoal, ActionKind::Read),
            request("read-b", ToolName::ReadFile, ActionKind::Read),
        ];
        let mut sampling_state = RuntimeSamplingRequestState::new();

        let first = RuntimeToolDispatchScheduler::new(&config, 0)
            .next_dispatch(&sampling_state, &requests, None)
            .expect("first dispatch");
        assert!(matches!(first, RuntimeToolDispatch::ReadonlyBatch(_)));
        assert_eq!(ids(&first), vec!["read-a"]);

        sampling_state.advance_tool_cursor_one(requests.len());
        let second = RuntimeToolDispatchScheduler::new(&config, 0)
            .next_dispatch(&sampling_state, &requests, None)
            .expect("goal dispatch");
        assert!(matches!(second, RuntimeToolDispatch::Normal(_)));
        assert_eq!(ids(&second), vec!["goal-update"]);
    }

    #[test]
    fn scheduler_batches_adjacent_sync_subagents_until_first_non_batchable_boundary() {
        let mut config = config();
        config.approval_mode = ApprovalMode::FullAuto;
        let async_request = ToolRequest {
            id: "agent-async".to_string(),
            raw_arguments: Some(
                json!({
                    "description": "async task",
                    "prompt": "inspect later",
                    "mode": "async"
                })
                .to_string(),
            ),
            ..subagent_request("agent-async")
        };
        let requests = vec![
            subagent_request("agent-a"),
            subagent_request("agent-b"),
            async_request,
            subagent_request("agent-c"),
        ];
        let sampling_state = RuntimeSamplingRequestState::new();

        let scheduler = RuntimeToolDispatchScheduler::new(&config, 0);
        let dispatch = dispatch_under_policy(&scheduler, &config, &sampling_state, &requests);

        assert!(matches!(dispatch, RuntimeToolDispatch::SubagentBatch(_)));
        assert_eq!(ids(&dispatch), vec!["agent-a", "agent-b"]);
    }

    /// A batch of subagents runs without the approval gate, so it holds only
    /// calls the policy lets run without asking: a call the mode asks about,
    /// one a rule denies or asks about, and any call under a strict review
    /// meet the gate alone.
    #[test]
    fn scheduler_batches_only_subagents_the_policy_lets_run_without_asking() {
        let requests = vec![
            subagent_request("agent-a"),
            subagent_request("agent-b"),
            subagent_request("agent-c"),
        ];
        let state = RuntimeSamplingRequestState::new();
        fn normal(dispatch: &RuntimeToolDispatch<'_>, id: &str) -> bool {
            matches!(dispatch, RuntimeToolDispatch::Normal(request) if request.id == id)
        }

        let mut config = config();
        let scheduler = RuntimeToolDispatchScheduler::new(&config, 0);
        let dispatch = dispatch_under_policy(&scheduler, &config, &state, &requests);
        assert!(normal(&dispatch, "agent-a"), "suggest asks about each");

        config.approval_mode = ApprovalMode::FullAuto;
        for decision in [Decision::Deny, Decision::Prompt] {
            config.permission_rules.rules =
                vec![PermissionRule::new("subagent", "inspect agent-b", decision)];
            let scheduler = RuntimeToolDispatchScheduler::new(&config, 0);
            let dispatch = dispatch_under_policy(&scheduler, &config, &state, &requests);
            assert!(matches!(dispatch, RuntimeToolDispatch::SubagentBatch(_)));
            assert_eq!(ids(&dispatch), ["agent-a"], "{decision:?}");
            let mut at_b = RuntimeSamplingRequestState::new();
            at_b.advance_tool_cursor_one(requests.len());
            let dispatch = dispatch_under_policy(&scheduler, &config, &at_b, &requests);
            assert!(normal(&dispatch, "agent-b"), "{decision:?}");
        }

        config.permission_rules.rules = Vec::new();
        let mut strict = RuntimeSamplingRequestState::new();
        strict.permission_overlay.merge_strict_auto_review(true);
        let scheduler = RuntimeToolDispatchScheduler::new(&config, 0);
        let dispatch = dispatch_under_policy(&scheduler, &config, &strict, &requests);
        assert!(normal(&dispatch, "agent-a"), "a strict review asks");

        let dispatch = dispatch_under_policy(&scheduler, &config, &state, &requests);
        assert_eq!(ids(&dispatch), ["agent-a", "agent-b", "agent-c"]);
    }

    #[test]
    fn scheduler_dispatches_non_batchable_current_request_as_normal_single_tool() {
        let config = config();
        let requests = vec![
            request("shell-a", ToolName::Bash, ActionKind::Shell),
            request("read-a", ToolName::ReadFile, ActionKind::Read),
        ];
        let sampling_state = RuntimeSamplingRequestState::new();

        let dispatch = RuntimeToolDispatchScheduler::new(&config, 0)
            .next_dispatch(&sampling_state, &requests, None)
            .expect("dispatch");

        assert!(matches!(dispatch, RuntimeToolDispatch::Normal(_)));
        assert_eq!(ids(&dispatch), vec!["shell-a"]);
    }

    #[test]
    fn scheduler_returns_none_when_sampling_state_has_no_current_request() {
        let config = config();
        let requests = vec![request("read-a", ToolName::ReadFile, ActionKind::Read)];
        let mut sampling_state = RuntimeSamplingRequestState::new();
        sampling_state.advance_tool_cursor_one(requests.len());

        assert!(
            RuntimeToolDispatchScheduler::new(&config, 0)
                .next_dispatch(&sampling_state, &requests, None)
                .is_none()
        );
    }
}
