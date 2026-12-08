"""Exec wrapper: credentials never enter tmux commands, files or evidence."""
import json
import os
from pathlib import Path
import sys


# The pane runs this script with Python's isolated (-I) mode.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from source_home import api_key, isolated_env, source_home


def environment(base, provider):
    env = isolated_env()
    env.update(ORCA_HOME=str(base / 'home'), TERM='xterm-256color')
    if provider == 'mock':
        env['DEEPSEEK_API_KEY'] = 'mock-no-network'
    elif provider == 'deepseek':
        key = api_key()
        if not key:
            raise RuntimeError(f"Set a DeepSeek API key or add it to {source_home() / 'auth.json'}")
        env['DEEPSEEK_API_KEY'] = key
    else:
        raise ValueError('Unsupported harness provider')
    return env


def main():
    binary, base, provider, pid_file = sys.argv[1:]
    base = Path(base)
    env = environment(base, provider)
    Path(pid_file).write_text(json.dumps({'pid': os.getpid(), 'provider': provider}))
    os.chdir(base / 'ws')
    os.execve(binary, [binary, '--provider', provider, '--model', 'auto', '--mode', 'auto-edit', '--cwd', str(base / 'ws')], env)


if __name__ == '__main__':
    main()
