#[cfg(unix)]
mod acp_daemon;
mod agent_loop_contract;
mod cli_architecture_contract;
#[cfg(target_os = "macos")]
mod computer_use_driver;
mod dependency_architecture_contract;
mod doctor_cli_contract;
mod exec_jsonl;
mod exec_jsonl_coalescing_contract;
mod exec_tool_requested_contract;
mod history_contract;
#[cfg(unix)]
mod home_claim_contract;
mod jsonl_surface_differential;
#[cfg(unix)]
mod mcp_cli_contract;
mod pricing_contract;
mod provider_contract;
mod public_docs_contract;
#[cfg(unix)]
mod signal_contract;
mod verification_contract;
