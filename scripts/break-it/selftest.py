"""Exercise both commands without building Risso."""

import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent


class BreakIt(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

        cases = self.root / "03-demo.md"
        cases.write_text("| CMD-E-003 | run |\n| CMD-I-001 | result |\n| CMD-U-002 | store |\n")
        self.fates = self.root / "fates.tsv"
        self.command = ["python3", "-I", HERE / "classify.py", self.root, "--lists", cases]
        self.out = self.root / "results"
        self.summary = self.out / "summary.md"

    def patch(self, name):
        self.out.mkdir(exist_ok=True)
        (self.root / f"{name}.patch").touch()
        (self.out / f"{name}.done").touch()

    def test_classify(self):
        self.fates.write_text("tests::store\tkeep:CMD-U-002\nlegacy\tdelete\nreroute\tother:turn\n")
        (self.root / "index.md").write_text("| a.patch | file | lost output |\n")
        self.patch("a")
        self.patch("b")
        (self.out / "a.custom.log").write_text(
            "  \033[31mFAIL\033[0m [0.2s] ( 1/3) cli::e2e commands::cmd_e_003_run\n"
            "FAIL [0.2s] cli::interface cmd_i_001_result\n"
            "FAIL [0.2s] cli tests::legacy\n"
            "    /usr/bin/sandbox-exec could not compile and run the probe policy\n"
            "error[E0425]: output from a failing test\n"
        )
        (self.out / "a.custom.rc").write_text("100\n")
        (self.out / "b.old.log").write_text(
            "FAIL [0.1s] cli harness_check\nFAIL [0.1s] cli cmd_e_999_unlisted\n"
            "FAIL [0.1s] cli reroute\nFAIL [0.1s] cli tests::store\n"
            "    error: could not compile dummy\n"
        )
        command = [*self.command, "--fates", self.fates]
        totals = subprocess.check_output(command, text=True)
        rows = self.summary.read_text().splitlines()[2:]
        self.assertEqual(
            rows,
            [
                "| a | lost output | CMD-E-003, CMD-I-001 | — | legacy | — | — | — | "
                "caught by E/I cases |  |",
                "| b |  | — | CMD-U-002:store | — | turn:reroute | harness_check | "
                "cmd_e_999_unlisted | caught only by unit subjects |  |",
            ],
        )
        self.assertIn("caught by E/I cases 1; caught only by unit subjects 1; uncaught 0", totals)

        # A failure to build another suite invalidates the catch for this patch.
        (self.out / "b.lib.log").touch()
        (self.out / "b.lib.rc").write_text("101\n")
        totals = subprocess.check_output(command, text=True)
        self.assertIn("caught only by unit subjects 0; uncaught 0; build failed 1", totals)
        self.assertIn("| build failed | build failed in lib |", self.summary.read_text())

        # Older logs have only Cargo's diagnostics, without an exit code.
        (self.out / "b.lib.rc").unlink()
        (self.out / "b.lib.log").write_text("error[E0425]: missing function\n")
        (self.out / "a.lib.log").write_text("error: could not compile demo\n")
        self.assertIn("build failed 2", subprocess.check_output(command, text=True))

    def test_unexpected_results(self):
        self.patch("a")
        for code in (4, 104, 102, 96, 137, 100):
            (self.out / f"a.s{code}.log").touch()
            (self.out / f"a.s{code}.rc").write_text(str(code))
        totals = subprocess.check_output(self.command, text=True)
        self.assertIn("uncaught 0", totals)
        self.assertIn("unexpected suites 6", totals)
        for report in (self.summary.read_text(), totals):
            self.assertIn("s137 unexpected exit 137", report)
            self.assertIn("s100 exit 100 without a parsed failure", report)

    def test_baseline(self):
        self.patch("a")
        failure = "FAIL [0.1s] cli commands::cmd_e_003_run\n"
        (self.out / "baseline.new.log").write_text(failure)
        (self.out / "a.new.log").write_text(failure)
        (self.out / "a.new.rc").write_text("100")
        totals = subprocess.check_output(self.command, text=True)
        self.assertIn("uncaught 1", totals)
        self.assertIn("baseline failures 1", totals)
        self.assertIn("also failed in baseline: cli commands::cmd_e_003_run", self.summary.read_text())
        (self.out / "a.new.log").write_text(failure.replace("cli ", "other "))
        self.assertIn("caught by E/I cases 1", subprocess.check_output(self.command, text=True))

    def test_invalid_fates(self):
        for rows, reason in [
            ("old\tdelete\n# comment\nold\tother:turn", "old on lines 1 and 3"),
            ("old\tkeep:CMD-E-003", "CMD-E-003 is not a listed U row"),
            ("old\tkeep:CMD-U-999", "CMD-U-999 is not a listed U row"),
        ]:
            self.fates.write_text(rows)
            result = subprocess.run([*self.command, "--fates", self.fates], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(reason, result.stderr)


class Runner(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.tree = self.root / "worktree"
        subprocess.run(["git", "init", "-q", self.tree], check=True)
        self.tracked = self.tree / "tracked"
        self.tracked.write_text("original\n")
        git = ["git", "-C", self.tree]
        subprocess.run([*git, "add", "tracked"], check=True)
        subprocess.run([
            *git, "-c", "user.name=Fixture", "-c", "user.email=test@example.org",
            "commit", "-qm", "fixture", "--no-gpg-sign",
        ], check=True)
        subprocess.run([*git, "checkout", "-q", "--detach"], check=True)
        self.suites = self.root / "suites.tsv"
        self.suites.write_text("new\t--test e2e\n")
        self.command = [HERE / "run.sh", self.tree, self.root, self.suites]
        self.env = dict(os.environ, PATH=str(self.root) + os.pathsep + os.environ["PATH"])
        self.cargo = self.root / "cargo"
        self.cargo.write_text("#!/bin/sh\ncat tracked existing/new/added\n")
        self.cargo.chmod(0o755)

    def test_refuse_dirty_worktree(self):
        (self.tree / "edit").write_text("local change")
        result = subprocess.run([*self.command, "baseline"], env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dirty worktree", result.stderr)
        self.assertFalse((self.root / "results").exists())

    def test_refuse_branch(self):
        subprocess.run(["git", "-C", self.tree, "checkout", "-qb", "live"], check=True)
        result = subprocess.run(self.command, capture_output=True, text=True, env=self.env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("detached worktree", result.stderr)

    def test_bad_quote(self):
        self.suites.write_text("# comment\nnew\t-E 'test(a)\n")
        result = subprocess.run(self.command, capture_output=True, text=True, env=self.env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("line 2", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_apply_and_restore(self):
        existing = self.tree / "existing"
        existing.mkdir()
        (self.root / "a.patch").write_text(
            "--- a/tracked\n+++ b/tracked\n@@ -1 +1 @@\n-original\n+changed\n"
            "--- /dev/null\n+++ b/existing/new/added\n@@ -0,0 +1 @@\n+created\n"
        )
        subprocess.run(self.command, env=self.env, check=True, capture_output=True)
        self.assertEqual((self.root / "results/a.new.log").read_text(), "changed\ncreated\n")
        self.assertEqual(self.tracked.read_text(), "original\n")
        self.assertEqual(list(existing.iterdir()), [])

    def test_termination_stops_the_suite_before_restoring(self):
        (self.root / "a.patch").write_text(
            "--- a/tracked\n+++ b/tracked\n@@ -1 +1 @@\n-original\n+changed\n"
        )
        # The leader exits immediately. The child must still see the patch
        # and lock a second later, just before it leaves the group.
        self.cargo.write_text("""#!/usr/bin/env python3
import os
from pathlib import Path
import signal
import time

def report(sig):
    print(signal.Signals(sig).name, Path("tracked").read_text().strip(),
          Path(".git/break-it.lock").is_dir(), flush=True)

def leader_stop(sig, frame):
    report(sig)
    os._exit(0)

def child_stop(sig, frame):
    time.sleep(1)
    report(sig)
    os._exit(0)

signals = (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)
for sig in signals:
    signal.signal(sig, leader_stop)
if os.fork() == 0:
    for sig in signals:
        signal.signal(sig, child_stop)
    os.write(int(os.environ["READY_FD"]), str(os.getpgrp()).encode())
signal.pause()
""")
        for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            with self.subTest(signal=sig):
                self.interrupt_suite(sig)

    def interrupt_suite(self, sig):
        read_fd, ready_fd = os.pipe()
        group = None
        runner = subprocess.Popen(
            [*self.command, "a"], env=dict(self.env, READY_FD=str(ready_fd)),
            pass_fds=(ready_fd,), start_new_session=True,
        )
        os.close(ready_fd)
        try:
            self.assertTrue(select.select([read_fd], [], [], 10)[0], "suite never started")
            group = int(os.read(read_fd, 32))
            runner.send_signal(sig)
            self.assertEqual(runner.wait(timeout=10), 128 + sig)
            with self.assertRaises(ProcessLookupError):
                os.killpg(group, 0)
            group = None
            log = self.root / "results/a.new.log"
            self.assertEqual(log.read_text().splitlines(), [f"{sig.name} changed True"] * 2)
            self.assertEqual(self.tracked.read_text(), "original\n")
            self.assertFalse((self.tree / ".git/break-it.lock").exists())
            self.assertFalse((self.root / "results/a.done").exists())
        finally:
            os.close(read_fd)
            if runner.poll() is None:
                runner.kill()
                runner.wait()
            if group is not None:
                try:
                    os.killpg(group, signal.SIGKILL)
                except ProcessLookupError:
                    pass


if __name__ == "__main__":
    unittest.main()
