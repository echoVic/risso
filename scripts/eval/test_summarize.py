"""Unit tests for the Harbor run summary.

Run with: python3 -m unittest scripts/eval/test_summarize.py
"""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import summarize  # noqa: E402

SCRIPT = Path(__file__).resolve().parent / "summarize.py"


def write_trial(run_dir, name, reward, usage):
    trial = run_dir / name
    (trial / "agent").mkdir(parents=True)
    result = {"task_name": name.split("__")[0], "verifier_result": {"rewards": {"reward": reward}}}
    (trial / "result.json").write_text(json.dumps(result), encoding="utf-8")
    if usage is not None:
        metadata = {"exit_code": 0, "usage": usage}
        (trial / "agent" / "execution_metadata.json").write_text(json.dumps(metadata), encoding="utf-8")


def usage(input_tokens, output_tokens, cost_usd_micros, cache_tokens=0):
    return {
        "turns": 3,
        "input_tokens": input_tokens,
        "output_tokens": output_tokens,
        "cache_tokens": cache_tokens,
        "cost_usd_micros": cost_usd_micros,
    }


class SolvedTaskCostTest(unittest.TestCase):
    def trials(self, rows):
        with tempfile.TemporaryDirectory() as tmp:
            run_dir = Path(tmp)
            for name, reward, counters in rows:
                write_trial(run_dir, name, reward, counters)
            return [summarize.read_trial(path) for path in summarize.discover_trials(run_dir)]

    def test_each_trial_keeps_its_token_and_cost_counters(self):
        (trial,) = self.trials([("fix-git__a", 1.0, usage(1000, 200, 120000, cache_tokens=800))])
        self.assertEqual(trial["input_tokens"], 1000)
        self.assertEqual(trial["output_tokens"], 200)
        self.assertEqual(trial["cache_tokens"], 800)
        self.assertEqual(trial["cost_usd_micros"], 120000)

    def test_tokens_and_cost_of_all_trials_are_divided_by_the_solved_ones(self):
        totals = summarize.summarize(
            self.trials(
                [
                    ("fix-git__a", 1.0, usage(1000, 200, 120000)),
                    ("build-pmars__b", 1.0, usage(3000, 400, 340000)),
                    # A failed trial's spend still counts toward the solved ones.
                    ("qemu-alpine__c", 0.0, usage(500, 100, 60000)),
                ]
            )
        )
        self.assertEqual(totals["passed"], 2)
        self.assertEqual(totals["tokens_per_solved_task"], 2600)
        self.assertEqual(totals["cost_per_solved_task"], 0.26)

    def test_nothing_solved_gives_null_not_a_division_error(self):
        totals = summarize.summarize(
            self.trials(
                [
                    ("fix-git__a", 0.0, usage(1000, 200, 120000)),
                    ("build-pmars__b", None, usage(10, 20, 30)),
                ]
            )
        )
        self.assertEqual(totals["passed"], 0)
        self.assertIsNone(totals["tokens_per_solved_task"])
        self.assertIsNone(totals["cost_per_solved_task"])
        self.assertIsNone(summarize.summarize([])["tokens_per_solved_task"])

    def test_a_run_without_recorded_usage_gives_null_rather_than_zero(self):
        totals = summarize.summarize(self.trials([("fix-git__a", 1.0, None)]))
        self.assertEqual(totals["passed"], 1)
        self.assertIsNone(totals["tokens_per_solved_task"])
        self.assertIsNone(totals["cost_per_solved_task"])

    def test_a_trial_without_usage_adds_nothing_to_the_others(self):
        totals = summarize.summarize(
            self.trials(
                [
                    ("fix-git__a", 1.0, usage(1000, 200, 120000)),
                    ("build-pmars__b", 0.0, None),
                    ("qemu-alpine__c", 0.0, {"input_tokens": True, "output_tokens": "9"}),
                ]
            )
        )
        self.assertEqual(totals["tokens_per_solved_task"], 1200)
        self.assertEqual(totals["cost_per_solved_task"], 0.12)

    def test_the_summary_file_shows_them_next_to_the_pass_rate(self):
        with tempfile.TemporaryDirectory() as tmp:
            run_dir = Path(tmp) / "run"
            write_trial(run_dir, "fix-git__a", 1.0, usage(1000, 200, 120000))
            write_trial(run_dir, "build-pmars__b", 0.0, usage(3000, 400, 340000))
            out = Path(tmp) / "summary.json"
            subprocess.run(
                [sys.executable, str(SCRIPT), str(run_dir), "--out", str(out)],
                check=True,
                capture_output=True,
                text=True,
            )
            totals = json.loads(out.read_text(encoding="utf-8"))["totals"]
        keys = list(totals)
        position = keys.index("pass_rate_of_all_trials")
        self.assertEqual(
            keys[position + 1 : position + 3], ["tokens_per_solved_task", "cost_per_solved_task"]
        )
        self.assertEqual(totals["tokens_per_solved_task"], 4600)
        self.assertEqual(totals["cost_per_solved_task"], 0.46)


if __name__ == "__main__":
    unittest.main()
