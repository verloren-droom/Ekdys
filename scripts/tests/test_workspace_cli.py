"""Check workspace argument handling and command dispatch with stubs."""
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts import ROOT
from scripts.checks import workspace
from scripts.ekdys_tools.processes import cleanup_process_group
from scripts.tests.toolchain_fixture import installed_toolchain


@unittest.skipUnless(os.name == "posix", "CLI fixture requires POSIX process groups")
class CheckCliTests(unittest.TestCase):
    def invoke(self, arguments, environment):
        with subprocess.Popen(
            [sys.executable, "-W", "error::ResourceWarning",
             "-m", "scripts.checks.workspace", *arguments],
            cwd=ROOT, env=environment, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True, start_new_session=True,
        ) as process:
            try:
                stdout, stderr = process.communicate(timeout=5)
            finally:
                leftovers = cleanup_process_group(process)
        return (process.returncode, stdout, stderr, leftovers,
                process.stdout.closed, process.stderr.closed)

    def test_help_and_invalid_arguments_do_not_start_checks_and_normal_invocation_recovers(self):
        observations = []
        with tempfile.TemporaryDirectory(prefix="ekdys-check-cli-test-") as temporary:
            directory = Path(temporary)
            marker = directory / "commands.jsonl"
            installed_toolchain(directory,
                "import json, os, sys\n"
                "with open(os.environ['EKDYS_CHECK_CLI_MARKER'], 'a') as output:\n"
                "    output.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                "raise SystemExit(7)\n"
            )
            environment = {**os.environ, "PATH": str(directory),
                           "EKDYS_CHECK_CLI_MARKER": str(marker)}
            # Only the first synthetic command can run. It always fails, so no
            # Cargo/npm/product checks or network are reached by this fixture.
            for arguments in ([], ["--help"], ["--unknown-check-option"],
                              ["unexpected-target"], []):
                result = self.invoke(arguments, environment)
                commands = [json.loads(line) for line in marker.read_text().splitlines()]
                observations.append((arguments, result, commands))

        # Every invocation and its pipes are closed before any business check.
        self.assertFalse(directory.exists())
        for arguments, result, _commands in observations:
            with self.subTest(arguments=arguments):
                self.assertFalse(result[3], "the CLI left owned descendants")
                self.assertTrue(result[4])
                self.assertTrue(result[5])
                self.assertNotIn("ResourceWarning", result[2])
        self.assertEqual(observations[0][0], [])
        self.assertEqual(observations[0][1][0], 1)
        self.assertIn("check failed with exit code 7", observations[0][1][2])
        self.assertEqual(observations[0][2], [["fmt", "--all", "--check"]])

        help_result = observations[1][1]
        self.assertEqual(help_result[0], 0, "--help must end before dispatching a check")
        self.assertIn("usage:", help_result[1])
        self.assertEqual(help_result[2], "")
        for arguments, result, commands in observations[1:4]:
            with self.subTest(arguments=arguments):
                self.assertEqual(commands, observations[0][2],
                                 "argument handling must not create a check process")
                if arguments != ["--help"]:
                    self.assertEqual(result[0], 2)
                    self.assertIn("unrecognized arguments:", result[2])
        self.assertEqual(observations[4][1][0], 1)
        self.assertIn("check failed with exit code 7", observations[4][1][2])
        self.assertEqual(observations[4][2], observations[0][2] * 2)

    def test_default_plan_stops_at_failure_then_a_new_invocation_runs_the_complete_plan(self):
        selected_environment = {"CARGO": "/synthetic/toolchain/bin/cargo"}

        def run(side_effect=None):
            output, errors = io.StringIO(), io.StringIO()
            with patch.object(sys, "argv", ["workspace.py"]), \
                    patch.object(workspace.signal, "signal"), \
                    patch.object(workspace, "rust_environment", return_value=selected_environment), \
                    patch.object(workspace, "run_command", side_effect=side_effect) as command, \
                    redirect_stdout(output), redirect_stderr(errors):
                code = workspace.main()
            return code, command.call_args_list, output.getvalue(), errors.getvalue()

        initial = run()
        failed = run([None, None, RuntimeError("synthetic tool failure")])
        recovered = run()
        self.assertEqual(initial[0], 0)
        self.assertIn("Workspace checks passed", initial[2])
        self.assertEqual(len(initial[1]), 18)
        self.assertEqual(initial[1][0].args[0], [selected_environment["CARGO"], "fmt", "--all", "--check"])
        self.assertEqual(initial[1][-1].args[0], [sys.executable, "-m", "scripts.checks.docs"])
        commands = [call.args[0] for call in initial[1]]
        build_fixtures = commands.index(["npm", "--prefix", "sdk/ts", "run", "build:fixtures"])
        self.assertEqual(commands[build_fixtures + 1:build_fixtures + 4], [
            ["npm", "--prefix", "sdk/ts", "run", "test:built"],
            ["node", "--test", "apps/ekdys-client/tool/localize.test.mjs"],
            [sys.executable, "-m", "scripts.ekdys_tools.client_localization", "--check"],
        ])
        self.assertLess(build_fixtures, commands.index([
            selected_environment["CARGO"], "clippy", "--workspace", "--all-targets",
            "--locked", "--offline", "--", "-D", "warnings",
        ]))
        self.assertLess(build_fixtures, commands.index(["node", "plugins/build.mjs"]))
        suite = [selected_environment["CARGO"], "test", "--workspace", "--locked", "--offline"]
        run_tests = commands.index([*suite, "--tests"])
        self.assertLess(
            commands.index([selected_environment["CARGO"], "build", "--workspace", "--locked", "--offline"]),
            run_tests,
        )
        self.assertEqual(commands[run_tests - 1], [*suite, "--no-run"])
        self.assertEqual(initial[1][run_tests].kwargs["alongside"], [*suite, "--doc"])
        self.assertEqual(initial[1][run_tests - 1].kwargs["timeout"], 600)
        self.assertNotIn("timeout", initial[1][run_tests].kwargs)
        self.assertEqual(workspace.CHECK_TIMEOUT_SECONDS, 180)
        self.assertEqual(failed[0], 1)
        self.assertEqual(failed[1], initial[1][:3])
        self.assertNotIn("Workspace checks passed", failed[2])
        self.assertEqual(failed[3], "synthetic tool failure\n")
        self.assertEqual(recovered[0], 0)
        self.assertEqual(recovered[1], initial[1])
        self.assertEqual(recovered[3], "")


if __name__ == "__main__":
    unittest.main()
