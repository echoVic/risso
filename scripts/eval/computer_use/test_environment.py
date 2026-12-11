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


PANE_START_TIMEOUT = 30
PANE_EVIDENCE_TIMEOUT = 10


@unittest.skipUnless(shutil.which('tmux'), 'requires tmux')
class EnvironmentTest(unittest.TestCase):
    def wait_for_pane_file(self, tmux, pane, path, timeout):
        deadline = time.monotonic() + timeout
        while not path.is_file():
            if time.monotonic() >= deadline:
                state = 'running' if tmux.alive(pane) else 'exited'
                capture = tmux.call('capture-pane', '-p', '-t', pane, check=False)
                self.fail(f'{path.name} missing after {timeout}s (pane {state})\n{capture or "(empty pane)"}')
            time.sleep(0.05)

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
                    process = base / 'process.json'
                    pane = launch_pane(tmux, '/usr/bin/true', base, 'deepseek', process)
                    self.wait_for_pane_file(tmux, pane, process, PANE_START_TIMEOUT)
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
            ready = base / 'mock-started'
            evidence = base / 'observed.json'
            pending_evidence = evidence.with_suffix('.pending')
            binary.write_text(
                f'#!{sys.executable}\n'
                'import json, os\n'
                f"open({str(ready)!r}, 'w').close()\n"
                f"with open({str(pending_evidence)!r}, 'w') as output:\n"
                "    json.dump({\n"
                "        'home': os.environ['ORCA_HOME'],\n"
                "        'received_key': os.environ.get('DEEPSEEK_API_KEY') == 'local-fixture-value',\n"
                "        'inherited_openai': 'OPENAI_API_KEY' in os.environ,\n"
                "        'inherited_base_url': 'ORCA_BASE_URL' in os.environ,\n"
                "    }, output)\n"
                f"os.replace({str(pending_evidence)!r}, {str(evidence)!r})\n"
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
                    self.wait_for_pane_file(tmux, pane, ready, PANE_START_TIMEOUT)
                    self.wait_for_pane_file(tmux, pane, evidence, PANE_EVIDENCE_TIMEOUT)
                    self.assertEqual(json.loads(evidence.read_text()), {
                        'home': str(base / 'home'),
                        'received_key': True,
                        'inherited_openai': False,
                        'inherited_base_url': False,
                    })
                    self.assertNotIn('local-fixture-value', tmux.call('show-environment', '-g'))
                finally:
                    tmux.stop()
