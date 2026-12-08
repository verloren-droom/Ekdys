import json
from pathlib import Path
import unittest

from scripts.benchmarks import capacity
from scripts.ekdys_tools.rust_toolchain import cargo_executable


class CapacityTests(unittest.TestCase):
    def test_complete_matrix_keeps_every_repeat_profile_workload_and_separate_security_journeys(self):
        plan = list(capacity.scenarios(3))
        self.assertEqual(len(plan), 30)
        self.assertEqual(sum(s["kind"] == "execution" for s in plan), 18)
        self.assertEqual(sum(s["kind"] == "mixed" for s in plan), 9)
        self.assertEqual([s["kind"] for s in plan[-3:]], ["initialization", "network", "peers"])
        for workload in ("worker", "widget"):
            for profile in ("standard", "stress", "soak"):
                self.assertEqual([s["run"] for s in plan if s.get("workload") == workload and s["profile"] == profile], [1, 2, 3])

    def test_exact_ignored_load_selection_preserves_budgets_and_removes_diagnostic_instrumentation(self):
        binaries = {name: "/synthetic/" + name for name in ("performance", "peers", "ekdys_server")}
        original = {"EKDYS_TEST_REQUEST_TRACE": "1", "EKDYS_TEST_CLIENT_TIMING": "1", "EKDYS_STORAGE_TEST_WORKER": "/synthetic/worker"}
        for scenario in capacity.scenarios(1):
            command, timeout, selected = capacity.invocation(scenario, binaries, original)
            self.assertEqual(selected["EKDYS_STORAGE_TEST_WORKER"], original["EKDYS_STORAGE_TEST_WORKER"])
            self.assertNotIn("EKDYS_TEST_REQUEST_TRACE", selected)
            self.assertNotIn("EKDYS_TEST_CLIENT_TIMING", selected)
            self.assertIn("--test-threads=1", command)
            self.assertEqual(timeout, capacity.TIMEOUTS[scenario["profile"]] if scenario["kind"] == "execution" else 120)
            if scenario["kind"] == "mixed":
                self.assertIn("--ignored", command)
                self.assertIn("--exact", command)
                self.assertEqual(command[-1], capacity.MIXED + scenario["profile"] + "_load")
        self.assertEqual(original["EKDYS_TEST_REQUEST_TRACE"], "1")

    def test_artifact_resolution_refuses_missing_ambiguous_or_non_test_binary_and_recovers(self):
        artifact = {"reason": "compiler-artifact", "target": {"name": "ekdys_server"}, "profile": {"test": True}, "executable": "/synthetic/server-tests"}
        valid = json.dumps(artifact)
        self.assertEqual(cargo_executable(valid, "ekdys_server", test=True), artifact["executable"])
        for output in ("", valid + "\n" + valid, json.dumps({**artifact, "profile": {"test": False}})):
            with self.assertRaises(RuntimeError):
                cargo_executable(output, "ekdys_server", test=True)
        self.assertEqual(cargo_executable("cargo diagnostic\n" + valid, "ekdys_server", test=True), artifact["executable"])

        worker = {**artifact, "target": {"name": "ekdys-worker"}, "profile": {"test": False},
                  "executable": "/custom/cargo/release/ekdys-worker"}
        self.assertEqual(cargo_executable(valid + "\n" + json.dumps(worker), "ekdys-worker", test=False),
                         worker["executable"])

    def test_failed_accounting_and_shutdown_remain_visible_and_damaged_output_is_not_accepted(self):
        output = '\n'.join('mixed_data_load_observation ' + json.dumps(item) for item in (
            {"profile": "standard", "clients": []},
            {"stage": "accounting", "failures": ["mixed_latency_max"]},
            {"stage": "shutdown", "passed": False, "failures": ["mixed_latency_max"]},
        ))
        observations = capacity.observations(output)
        self.assertEqual(observations[-1]["failures"], ["mixed_latency_max"])
        self.assertFalse(observations[-1]["passed"])
        with self.assertRaises(ValueError):
            capacity.observations(output + '\nmixed_data_load_observation {')
        self.assertEqual(capacity.observations("initialization_observation {\"passed\":true}"), [{"passed": True}])

    def test_sixteen_initializations_plus_completion_are_required_and_failure_is_not_replaced(self):
        from copy import deepcopy
        attempts = [{"attempt": n, "planned_attempts": 16, "passed": True} for n in range(1, 17)]
        summary = {"stage": "complete", "planned_attempts": 16, "observed_attempts": 16, "passed": True}
        result = {"exit_code": 0, "failure": None, "diagnostic": "test result: ok. 1 passed;",
                  "observations": attempts + [summary], "cases": []}
        scenario = {"kind": "initialization"}
        self.assertIsNone(capacity.stage_failure(scenario, result))
        for changed in (attempts, attempts[:-1] + [summary], attempts[:-1] + [attempts[0], summary]):
            self.assertIsNotNone(capacity.stage_failure(scenario, {**result, "observations": changed}))
        broken = deepcopy(result)
        broken["observations"][0]["passed"] = False
        self.assertIsNotNone(capacity.stage_failure(scenario, broken))
        self.assertEqual(capacity.stage_failure(scenario, {**result, "exit_code": 101}), "test process exited with code 101")
        self.assertEqual(capacity.stage_failure(scenario, {**result, "failure": "resource sampling failed"}), "resource sampling failed")
        self.assertIsNotNone(capacity.stage_failure(scenario, {**result, "diagnostic": "test result: ok. 0 passed;"}))

    def test_consumer_identity_includes_bindings_and_sdk_while_document_changes_do_not_drift(self):
        import tempfile
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name in ("binding.mjs", "sdk.ts", "contract.md"):
                (root / name).write_text("original")
            with patch.object(capacity, "ROOT", root), patch.object(capacity, "run_command", return_value="binding.mjs\0sdk.ts\0contract.md\0"):
                first = capacity.consumer_sources({})
                self.assertEqual(set(first), {"binding.mjs", "sdk.ts"})
                (root / "contract.md").write_text("updated")
                self.assertEqual(capacity.consumer_sources({}), first)
                (root / "binding.mjs").write_text("changed")
                self.assertNotEqual(capacity.consumer_sources({}), first)


if __name__ == "__main__":
    unittest.main()
