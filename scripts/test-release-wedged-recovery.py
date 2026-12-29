"""Mocked tests for the wedged startup job handling in run-release-sequence.sh --monitor."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / ".agents/skills/publish-release/scripts/run-release-sequence.sh"

# Stands in for gh. The run finishes after the first monitoring pass unless recovery changes its state.
FAKE_GH = """
import json, os, sys
from pathlib import Path

work = Path(os.environ["FAKE_GH_DIR"])
scenario = json.loads((work / "scenario.json").read_text())
state_file = work / "state.json"
state = json.loads(state_file.read_text()) if state_file.exists() else {"reads": 0, "phase": "running"}
args = sys.argv[1:]
with (work / "calls.log").open("a") as log:
    log.write(" ".join(args) + "\\n")

if args[0] == "run":
    state["phase"] = "cancelled" if args[1] == "cancel" else "rerun"
    state["reads"] = 0
    state_file.write_text(json.dumps(state))
    sys.exit(0)

endpoint = next(arg for arg in args[1:] if arg.startswith("repos/"))
for name in ("approvals", "pending_deployments"):
    if endpoint.endswith("/" + name):
        if scenario[name] is None:
            sys.exit(1)
        print(json.dumps(scenario[name]))
        sys.exit(0)
if "/jobs?" in endpoint:
    print(json.dumps({"jobs": scenario["jobs"]}))
    sys.exit(0)

state["reads"] += 1
state_file.write_text(json.dumps(state))
if state["phase"] == "cancelled":
    print("completed\\tcancelled\\t1")
elif state["phase"] == "rerun":
    if "html_url" in " ".join(args):
        print("completed\\tsuccess\\thttps://example.invalid/run\\t2")
    else:
        print("in_progress\\tn/a\\t2")
elif state["reads"] == 1:
    print("in_progress\\tn/a\\thttps://example.invalid/run\\t1")
else:
    print("completed\\tsuccess\\thttps://example.invalid/run\\t1")
"""


def job(job_id, name, status="completed", conclusion="success", seconds=60):
    return {
        "id": job_id,
        "name": name,
        "status": status,
        "conclusion": conclusion if status == "completed" else None,
        "run_attempt": 1,
        "created_at": "2020-01-01T00:00:00Z",
        "started_at": "2020-01-01T00:00:00Z",
        "completed_at": f"2020-01-01T00:{seconds // 60:02}:{seconds % 60:02}Z" if status == "completed" else None,
        "html_url": f"https://example.invalid/job/{job_id}",
        "steps": [],
    }


FINISHED = job(1, "Windows package (x64)")
WEDGED = job(2, "Windows package (arm64)", status="in_progress")


class WedgedRecoveryTests(unittest.TestCase):
    def monitor(self, *, auto=True, jobs=(FINISHED, WEDGED), approvals=(), pending=()):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        root = Path(work.name)
        (root / "scenario.json").write_text(json.dumps({
            "jobs": list(jobs),
            "approvals": None if approvals is None else list(approvals),
            "pending_deployments": None if pending is None else list(pending),
        }))
        gh = root / "gh"
        gh.write_text(f"#!{sys.executable}\n{FAKE_GH}")
        gh.chmod(0o755)

        source = SCRIPT.read_text(encoding="utf-8")
        functions = source[source.index("find_wedged_jobs() {"):source.index("wait_for_release() {")]
        harness = "\n".join((
            "set -euo pipefail",
            "require_cmd() { command -v \"$1\" >/dev/null; }",
            "sleep() { :; }",
            "WEDGED_JOB_TIMEOUT=600 WEDGED_SIBLING_MAX_SEC=120 MAX_WEDGED_RERUNS=2",
            f"AUTO_RECOVER_WEDGED_JOB={int(auto)}",
            functions,
            "monitor_release_run 7 1 example/repo",
        ))
        result = subprocess.run(
            ["bash", "-c", harness], capture_output=True, text=True, timeout=60, cwd=root,
            env={**os.environ, "PATH": f"{root}{os.pathsep}{os.environ['PATH']}", "FAKE_GH_DIR": str(root)},
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = (root / "calls.log").read_text().splitlines()
        return result.stderr, [call for call in calls if call.startswith("run ")]

    def test_default_only_warns(self):
        warning, commands = self.monitor(auto=False)
        self.assertEqual(commands, [])
        for text in ("Windows package (arm64) (ID 2)", "https://example.invalid/job/2",
                     "gh run cancel 7 --repo example/repo", "gh run rerun --job 2 --repo example/repo"):
            self.assertIn(text, warning)

    def test_opt_in_recovers_the_only_active_job(self):
        _, commands = self.monitor()
        self.assertEqual(commands, ["run cancel 7 --repo example/repo", "run rerun --job 2 --repo example/repo"])

    def test_two_wedged_candidates_block_recovery(self):
        second = [job(3, "Linux (x64)"), job(4, "Linux (arm64)", status="in_progress")]
        warning, commands = self.monitor(jobs=[FINISHED, WEDGED, *second])
        self.assertEqual(commands, [])
        self.assertIn("(ID 4)", warning)

    def test_another_active_job_blocks_recovery(self):
        _, commands = self.monitor(jobs=[FINISHED, WEDGED, job(3, "Prepare", status="queued")])
        self.assertEqual(commands, [])

    def test_failed_signing_job_blocks_recovery(self):
        for conclusion in ("failure", "cancelled", "timed_out", "startup_failure"):
            with self.subTest(conclusion=conclusion):
                signing = job(3, "macOS package (arm64)", conclusion=conclusion)
                _, commands = self.monitor(jobs=[FINISHED, WEDGED, signing])
                self.assertEqual(commands, [])

    def test_rejected_approval_blocks_recovery(self):
        warning, commands = self.monitor(approvals=[{"state": "rejected"}])
        self.assertEqual(commands, [])
        self.assertIn("deployment review history", warning)

    def test_pending_deployment_blocks_recovery(self):
        warning, commands = self.monitor(pending=[{"environment": {"name": "windows-signing"}}])
        self.assertEqual(commands, [])
        self.assertIn("pending deployments", warning)

    def test_unavailable_lookups_block_recovery(self):
        for lookup in ({"approvals": None}, {"pending": None}):
            with self.subTest(lookup=lookup):
                warning, commands = self.monitor(**lookup)
                self.assertEqual(commands, [])
                self.assertIn("auto-recovery blocked", warning)


if __name__ == "__main__":
    unittest.main()
