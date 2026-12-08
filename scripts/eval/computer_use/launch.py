"""Exec wrapper: credentials never enter tmux commands, files or evidence."""
import json
import os
from pathlib import Path
import socket
import sys
import tempfile
import time


# The pane runs this script with Python's isolated (-I) mode.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from source_home import api_key, isolated_env, source_home


def environment(base, provider, key=None):
    env = isolated_env()
    env.update(ORCA_HOME=str(base / 'home'), TERM='xterm-256color')
    if provider == 'mock':
        env['DEEPSEEK_API_KEY'] = 'mock-no-network'
    elif provider == 'deepseek' and key:
        env['DEEPSEEK_API_KEY'] = key
    else:
        raise ValueError('Unsupported provider or missing harness credential')
    return env


def launch_pane(tmux, binary, base, provider, pid_file):
    argv = [sys.executable, '-I', Path(__file__).resolve(), binary, base, provider, pid_file]
    if provider == 'mock':
        return tmux.window('orca', argv)
    key = api_key()
    if not key:
        raise RuntimeError(f"Set a DeepSeek API key or add it to {source_home() / 'auth.json'}")
    # Use a one-shot socket in a 0700 directory. tmux receives only its path.
    with tempfile.TemporaryDirectory(prefix='risso-key-', dir='/tmp') as directory:
        address = str(Path(directory) / 'key.sock')
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(address)
            listener.listen(1)
            listener.settimeout(0.1)
            pane = tmux.window('orca', [*argv, address])
            try:
                deadline = time.monotonic() + 15
                while True:
                    try:
                        connection, _ = listener.accept()
                        break
                    except socket.timeout:
                        if not tmux.alive(pane):
                            raise RuntimeError('Credential launcher exited before connecting')
                        if time.monotonic() >= deadline:
                            raise TimeoutError('Credential launcher did not connect within 15 seconds')
                with connection:
                    connection.settimeout(5)
                    connection.sendall(key.encode('utf-8'))
            except Exception as error:
                capture = tmux.call('capture-pane', '-p', '-t', pane, check=False)
                (pid_file.parent / 'startup-failure.txt').write_text(f'{error}\n{capture}')
                (pid_file.parent / 'final-pane.txt').write_text(capture)
                tmux.call('kill-window', '-t', pane.rsplit('.', 1)[0], check=False)
                raise
    return pane


def main():
    binary, base, provider, pid_file, *handoff = sys.argv[1:]
    base = Path(base)
    key = None
    if provider == 'deepseek':
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(15)
            connection.connect(handoff[0])
            with connection.makefile(encoding='utf-8') as stream:
                key = stream.read()
    env = environment(base, provider, key)
    Path(pid_file).write_text(json.dumps({'pid': os.getpid(), 'provider': provider}))
    os.chdir(base / 'ws')
    os.execve(binary, [binary, '--provider', provider, '--model', 'auto', '--mode', 'auto-edit', '--cwd', str(base / 'ws')], env)


if __name__ == '__main__':
    main()
