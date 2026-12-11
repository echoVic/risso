"""
External (non-installed) Harbor adapter for Orca.

Use this when Orca is already built and available on PATH,
or when you want to point to a local debug build.

Usage:
    harbor run -d "terminal-bench/terminal-bench-2" \
        --agent-import-path "orca_external:OrcaExternalAgent" \
        -k 5

Environment variables:
    ORCA_BIN        Path to orca binary (default: "orca")
    RISSO_API_KEY   DeepSeek API key (also accepts ORCA_API_KEY or DEEPSEEK_API_KEY)
    ORCA_BASE_URL   API base URL (default: https://api.deepseek.com)
    ORCA_MODEL      Model name (default: deepseek-flash)
"""

import os
import shlex
import sys
from pathlib import Path

from harbor.agents.base import BaseAgent
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext


# Harbor also loads these adapters directly from terminal_bench/.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts" / "eval"))
from source_home import api_key


def _load_api_key() -> str:
    return api_key() or ""


class OrcaExternalAgent(BaseAgent):
    """Runs Orca headlessly via exec against the Harbor environment."""

    @staticmethod
    def name() -> str:
        return "orca"

    def version(self) -> str | None:
        return None

    async def setup(self, environment: BaseEnvironment) -> None:
        pass

    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        orca_bin = os.environ.get("ORCA_BIN", "orca")

        # The instruction travels in a variable, not in the command line, where
        # a task's `pkill -f` could match it and kill the run (issue #126); the
        # shell unsets it so Orca and its tools do not inherit it. The key
        # takes the same path (#178): out of every argv, where a task listing
        # processes would see it, and handed to orca alone, whose own tools
        # never inherit it.
        cmd = (
            'orca_instruction="$ORCA_INSTRUCTION"; unset ORCA_INSTRUCTION; '
            'orca_key="$DEEPSEEK_API_KEY"; unset DEEPSEEK_API_KEY; '
            "printf '%s' \"$orca_instruction\" |"
            ' DEEPSEEK_API_KEY="$orca_key"'
            f" {shlex.quote(orca_bin)} exec"
            f" --mode full-auto"
            f" --output-format jsonl"
        )

        result = await environment.exec(
            cmd,
            env={"ORCA_INSTRUCTION": instruction, "DEEPSEEK_API_KEY": _load_api_key()},
        )
