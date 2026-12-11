"""Resolve host credentials and strip host provider settings from eval children."""

from __future__ import annotations

import json
import os
from pathlib import Path


def source_home() -> Path:
    override = os.environ.get("RISSO_HOME", os.environ.get("ORCA_HOME", ""))
    if override.strip():
        return Path(override)
    current = Path.home() / ".risso"
    legacy = current.with_name(".orca")
    if current.is_dir() and any(
        (current / marker).is_file() for marker in (".risso-home", "migrated-from-orca.json")
    ):
        return current
    if legacy.is_dir() and (
        not legacy.is_symlink() or os.path.realpath(legacy) != os.path.realpath(current)
    ):
        return legacy
    return current


def env_api_key() -> str | None:
    for name in ("RISSO_API_KEY", "ORCA_API_KEY", "DEEPSEEK_API_KEY"):
        if (value := os.environ.get(name)) and value.strip():
            return value
    return None


def api_key_from_home(home: Path) -> str | None:
    try:
        auth = json.loads((home / "auth.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    key = auth.get("DEEPSEEK_API_KEY") if isinstance(auth, dict) else None
    return key if isinstance(key, str) and key.strip() else None


def api_key() -> str | None:
    return env_api_key() or api_key_from_home(source_home())


def isolated_env() -> dict[str, str]:
    return {
        key: value
        for key, value in os.environ.items()
        if not key.startswith(("RISSO_", "ORCA_", "DEEPSEEK_", "OPENAI_", "ANTHROPIC_"))
        and key != "NODE_OPTIONS"
    }


if __name__ == "__main__":
    print(source_home())
