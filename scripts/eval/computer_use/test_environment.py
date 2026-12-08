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
