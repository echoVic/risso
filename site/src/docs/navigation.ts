import type { Locale } from "../shared";

type DocSection = { id: string; title: string; file: string };
type NavGroup = { label: string; items: DocSection[] };

const navEn: NavGroup[] = [
  {
    label: "Get Started",
    items: [
      { id: "overview", title: "Overview", file: "overview" },
      { id: "quickstart", title: "Quickstart", file: "quickstart" },
      { id: "cli-reference", title: "CLI Reference", file: "cli-reference" },
      { id: "configuration", title: "Configuration", file: "configuration" },
    ],
  },
  {
    label: "Core Concepts",
    items: [
      { id: "agent-loop", title: "Agent Loop", file: "agent-loop" },
      { id: "context-window", title: "Context Window", file: "context-window" },
      { id: "prefix-cache", title: "Prefix Cache", file: "prefix-cache" },
      { id: "models", title: "Models", file: "models" },
      { id: "approval-modes", title: "Approval Modes", file: "approval-modes" },
    ],
  },
  {
    label: "Interactive TUI",
    items: [
      { id: "terminal-ui", title: "Terminal UI", file: "terminal-ui" },
      { id: "session-commands", title: "Session Commands", file: "session-commands" },
      { id: "mention-search", title: "Mention Search", file: "mention-search" },
      { id: "side-conversations", title: "Side Conversations", file: "side-conversations" },
      { id: "goal-mode", title: "Goal Mode", file: "goal-mode" },
    ],
  },
  {
    label: "Headless & Automation",
    items: [
      { id: "orca-exec", title: "risso exec", file: "orca-exec" },
      { id: "orca-exec-resume", title: "risso exec resume", file: "orca-exec-resume" },
      { id: "verifier-gate", title: "Verifier Gate", file: "verifier-gate" },
      { id: "jsonl-output", title: "JSONL Output", file: "jsonl-output" },
      { id: "workflows", title: "Workflows", file: "workflows" },
    ],
  },
  {
    label: "Extend",
    items: [
      { id: "skills-plugins", title: "Skills & Plugins", file: "skills-plugins" },
      { id: "mcp-integration", title: "MCP Integration", file: "mcp-integration" },
      { id: "computer-use", title: "Computer Use (macOS)", file: "computer-use" },
    ],
  },
];

const navZh: NavGroup[] = [
  {
    label: "入门",
    items: [
      { id: "overview", title: "概述", file: "overview" },
      { id: "quickstart", title: "快速上手", file: "quickstart" },
      { id: "cli-reference", title: "CLI 参考", file: "cli-reference" },
      { id: "configuration", title: "配置说明", file: "configuration" },
    ],
  },
  {
    label: "核心概念",
    items: [
      { id: "agent-loop", title: "Agent 循环", file: "agent-loop" },
      { id: "context-window", title: "上下文窗口", file: "context-window" },
      { id: "prefix-cache", title: "前缀缓存", file: "prefix-cache" },
      { id: "models", title: "模型选择", file: "models" },
      { id: "approval-modes", title: "审批模式", file: "approval-modes" },
    ],
  },
  {
    label: "交互式 TUI",
    items: [
      { id: "terminal-ui", title: "终端界面", file: "terminal-ui" },
      { id: "session-commands", title: "会话命令", file: "session-commands" },
      { id: "mention-search", title: "Mention 搜索", file: "mention-search" },
      { id: "side-conversations", title: "侧边对话", file: "side-conversations" },
      { id: "goal-mode", title: "Goal 模式", file: "goal-mode" },
    ],
  },
  {
    label: "Headless & 自动化",
    items: [
      { id: "orca-exec", title: "risso exec", file: "orca-exec" },
      { id: "orca-exec-resume", title: "risso exec resume", file: "orca-exec-resume" },
      { id: "verifier-gate", title: "Verifier 门控", file: "verifier-gate" },
      { id: "jsonl-output", title: "JSONL 输出", file: "jsonl-output" },
      { id: "workflows", title: "Workflows 工作流", file: "workflows" },
    ],
  },
  {
    label: "扩展",
    items: [
      { id: "skills-plugins", title: "Skills 与插件", file: "skills-plugins" },
      { id: "mcp-integration", title: "MCP 集成", file: "mcp-integration" },
      { id: "computer-use", title: "Computer Use（macOS）", file: "computer-use" },
    ],
  },
];

export const sectionsByLocale: Record<Locale, NavGroup[]> = { en: navEn, zh: navZh };
