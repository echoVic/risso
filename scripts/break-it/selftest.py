"""Exercise both commands without building Risso."""

from pathlib import Path
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent


class BreakIt(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def test_classify(self):
        cases = self.root / "03-demo.md"
        cases.write_text("| CMD-E-003 | run |\n| CMD-I-001 | result |\n| CMD-U-002 | store |\n")
        fates = self.root / "fates.tsv"
        fates.write_text("store\tkeep:CMD-U-002\nlegacy\tdelete\nreroute\tother:turn\n")
        (self.root / "index.md").write_text("| a.patch | file | lost output |\n")
        out = self.root / "results"
        out.mkdir()
        for patch in ("a", "b"):
            (self.root / f"{patch}.patch").touch()
            (out / f"{patch}.done").touch()
        (out / "a.custom.log").write_text(
            "  \033[31mFAIL\033[0m [0.2s] ( 1/3) cli::e2e commands::cmd_e_003_run\n"
            "FAIL [0.2s] cli::interface cmd_i_001_result\n"
            "FAIL [0.2s] cli tests::legacy\n"
        )
        (out / "b.old.log").write_text(
            "FAIL [0.1s] cli harness_check\nFAIL [0.1s] cli cmd_e_999_unlisted\n"
            "FAIL [0.1s] cli reroute\nFAIL [0.1s] cli tests::store\n"
        )
        command = ["python3", "-I", HERE / "classify.py", self.root, "--lists", cases, "--fates", fates]
        totals = subprocess.check_output(command, text=True)
        summary = out / "summary.md"
        rows = summary.read_text().splitlines()[2:]
        self.assertEqual(
            rows,
            [
                "| a | lost output | CMD-E-003, CMD-I-001 | — | legacy | — | — | — | "
                "caught by E/I cases |",
                "| b |  | — | CMD-U-002:store | — | turn:reroute | harness_check | "
                "cmd_e_999_unlisted | caught only by unit subjects |",
            ],
        )
        self.assertIn("caught by E/I cases 1; caught only by unit subjects 1; uncaught 0", totals)

        # A failure to build another suite invalidates the catch for this patch.
        (out / "b.lib.log").write_text("error[E0425]: missing function\n")
        totals = subprocess.check_output(command, text=True)
        self.assertIn("caught only by unit subjects 0; uncaught 0; build failed 1", totals)
        self.assertTrue(summary.read_text().splitlines()[-1].endswith("| build failed |"))

    def test_refuse_dirty_worktree(self):
        tree = self.root / "worktree"
        subprocess.run(["git", "init", "-q", tree], check=True)
        suites = self.root / "suites.tsv"
        suites.write_text("new\t--test e2e\n")
        (tree / "edit").write_text("local change")
        result = subprocess.run(
            [HERE / "run.sh", tree, self.root, suites, "baseline"], capture_output=True, text=True
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dirty worktree", result.stderr)
        self.assertFalse((self.root / "results").exists())


if __name__ == "__main__":
    unittest.main()
