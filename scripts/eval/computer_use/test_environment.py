import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
from uuid import uuid4

import services
from launch import launch_pane


@unittest.skipUnless(shutil.which('tmux'), 'requires tmux')
class EnvironmentTest(unittest.TestCase):
    def test_failed_handoff_records_evidence_and_allows_next_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            (base / 'ws').mkdir()
            (base / 'home').mkdir()
            with patch.dict(os.environ, {'RISSO_API_KEY': 'fixture-key'}), patch.object(services, 'SOCKET', f'risso-cu-test-{uuid4().hex}'):
                tmux = services.Tmux()
                try:
                    tmux.start()
                    window = tmux.window
                    with patch.object(tmux, 'window', side_effect=lambda name, argv: window(name, ['sh', '-c', 'exit 1'])):
                        with self.assertRaisesRegex(RuntimeError, 'exited before connecting'):
                            launch_pane(tmux, '/unused', base, 'deepseek', base / 'process.json')
                    self.assertNotIn('orca', tmux.call('list-windows', '-F', '#{window_name}').splitlines())
                    self.assertIn('exited before connecting', (base / 'startup-failure.txt').read_text())
                    self.assertTrue((base / 'final-pane.txt').read_text().strip())
                    self.assertIn((base / 'final-pane.txt').read_text(), (base / 'startup-failure.txt').read_text())
                    pane = launch_pane(tmux, '/usr/bin/true', base, 'deepseek', base / 'process.json')
                    deadline = time.monotonic() + 10
                    while not (base / 'process.json').exists() and time.monotonic() < deadline:
                        time.sleep(0.05)
                    self.assertTrue((base / 'process.json').exists(), tmux.call('capture-pane', '-p', '-t', pane))
                    self.assertEqual(tmux.call('list-windows', '-F', '#{window_name}').splitlines().count('orca'), 1)
                finally:
                    tmux.stop()

    def test_live_pane_receives_parent_key_without_inheriting_provider_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            account = base / 'account'
            account.mkdir()
            selected = account / 'selected'
            selected.mkdir()
            (base / 'ws').mkdir()
            (base / 'home').mkdir()
            (selected / 'auth.json').write_text(json.dumps({'DEEPSEEK_API_KEY': 'local-fixture-value'}))
            binary = base / 'mock-binary'
            evidence = base / 'observed.json'
            binary.write_text(
                f'#!{sys.executable}\n'
                'import json, os\n'
                "assert os.environ.get('DEEPSEEK_API_KEY') == 'local-fixture-value'\n"
                "assert 'OPENAI_API_KEY' not in os.environ\n"
                f"with open({str(evidence)!r}, 'w') as output:\n"
                "    json.dump({'home': os.environ['ORCA_HOME']}, output)\n"
            )
            binary.chmod(0o755)
            env = {'HOME': str(account), 'RISSO_HOME': str(selected), 'OPENAI_API_KEY': 'test-openai-value',
                   'ORCA_BASE_URL': 'http://invalid.test', 'PATH': os.environ['PATH']}
            with patch.dict(os.environ, env, clear=True), patch.object(services, 'SOCKET', f'risso-cu-test-{uuid4().hex}'):
                tmux = services.Tmux()
                try:
                    tmux.start()
                    server_env = tmux.call('show-environment', '-g')
                    for name in ('RISSO_HOME', 'OPENAI_API_KEY', 'ORCA_BASE_URL', 'DEEPSEEK_API_KEY'):
                        self.assertNotIn(f'{name}=', server_env)
                    tmux.call('set-environment', '-g', 'OPENAI_API_KEY', 'injected-value')
                    pane = launch_pane(tmux, binary, base, 'deepseek', base / 'process.json')
                    deadline = time.monotonic() + 10
                    while tmux.alive(pane) and time.monotonic() < deadline:
                        time.sleep(0.05)
                    self.assertTrue(evidence.is_file(), tmux.call('capture-pane', '-p', '-t', pane))
                    self.assertEqual(json.loads(evidence.read_text()), {'home': str(base / 'home')})
                    self.assertNotIn('local-fixture-value', tmux.call('show-environment', '-g'))
                finally:
                    tmux.stop()
