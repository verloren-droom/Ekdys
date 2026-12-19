from contextlib import redirect_stderr
import io
import ipaddress
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import acceptance
import prepare
from acceptance import PUBLIC_ACCOUNT_FIELDS, publish_connection, service_connection, valid_sources


class AcceptanceConfigTest(unittest.TestCase):
    def test_only_public_connection_fields_leave_the_fixture(self):
        account = dict.fromkeys(PUBLIC_ACCOUNT_FIELDS, "fixture")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "login.json"
            publish_connection(path, {**account, "unpublished": "internal", "registration_port": "1234"})
            self.assertEqual(json.loads(path.read_text()), {"formatVersion": 1, "account": account})

    def test_resolved_connections_only_use_the_selected_route_and_preserve_trust(self):
        shared = {"origin": "https://192.168.1.5:8400", "roots": "test"}
        route = {"registration_port": "8401", "registration_authority": "registration"}
        admin = {"origin": "https://192.168.1.5:8402", "account_authority": "admin", "account_role": "administrator"}
        discovered = {"profile": json.dumps(shared), "services": {
            "registration": {"fields": route, "connectionSha256": "first"},
            "administrator": {"fields": admin, "connectionSha256": "second"},
        }}
        for name, fields, digest in (("registration", route, "first"), ("administrator", admin, "second")):
            result = service_connection(discovered, name)
            self.assertEqual(json.loads(result["profile"]), {**shared, **fields})
            self.assertEqual(result["connectionSha256"], digest)
        route["roots"] = "other"
        with self.assertRaisesRegex(RuntimeError, "fixture_service_fields_invalid"):
            service_connection(discovered, "registration")

    def test_test_listeners_have_explicit_local_sources(self):
        address = ipaddress.IPv4Address
        for local in ("0.0.0.0", "224.0.0.1", "8.8.8.8"):
            self.assertFalse(valid_sources(address(local), None))
        self.assertFalse(valid_sources(address("127.0.0.1"), None))
        local = address("192.168.1.5")
        self.assertTrue(valid_sources(local, address("192.168.1.3")))
        for other in (local, address("10.0.1.4"), address("8.8.8.8")):
            self.assertFalse(valid_sources(local, other))


class FixtureBuildTest(unittest.TestCase):
    def setUp(self):
        environment = patch.object(prepare, "storage_environment", return_value=({"CARGO": "cargo"}, {}))
        self.environment = self.enterContext(environment)
        self.build = self.enterContext(patch.object(prepare, "_build"))

    def test_chat_only_skips_the_cli_startup_test_and_native_probe(self):
        directory, startup = prepare.build_service("node", None, accounts=False)
        self.environment.assert_called_once_with(prepare.DEFAULT_SQLCIPHER)
        self.assertIsNone(startup)
        self.assertEqual(directory, prepare.ROOT / "target/product-storage/debug")
        self.assertEqual(self.build.call_count, 2)
        node, cargo = (call.args[0] for call in self.build.call_args_list)
        self.assertEqual(node, ["node", "plugins/build.mjs", "chat-ts"])
        self.assertIn("ekdys-server/sqlcipher", cargo)
        self.assertIn("ekdys-worker", cargo)
        self.assertNotIn("ekdys-cli", cargo)

    def test_only_a_unique_startup_test_from_this_build_is_accepted(self):
        def artifact(name, test):
            return json.dumps({"reason": "compiler-artifact", "target": {"name": name},
                               "profile": {"test": test}, "executable": "/current/" + name})

        irrelevant = [artifact("startup", False), artifact("other", True)]
        for count in (0, 1, 2):
            with self.subTest(count=count):
                self.build.return_value = "\n".join([*irrelevant, *[artifact("startup", True)] * count])
                if count != 1:
                    with self.assertRaisesRegex(RuntimeError, "one Cargo executable"):
                        prepare.build_service("node", Path("native"), accounts=True)
                else:
                    bins, startup = prepare.build_service("node", Path("native"), accounts=True)
                    self.assertEqual(bins.name, "release")
                    self.assertEqual(startup, Path("/current/startup"))
                    self.environment.assert_called_with(Path("native"))
                    self.assertIn("ekdys-cli", self.build.call_args_list[-2].args[0])
                    self.assertIn("--release", self.build.call_args_list[-2].args[0])
                    self.assertIn("--release", self.build.call_args.args[0])
                    self.assertIn("--no-run", self.build.call_args.args[0])

    def test_mixed_or_partial_artifact_selection_fails_before_starting(self):
        for paths in (["--bin-dir", "bin"], ["--startup-test", "test"],
                      ["--bin-dir", "bin", "--startup-test", "test", "--sqlcipher-prefix", "native"]):
            with self.subTest(paths=paths), patch("sys.argv", ["acceptance", "preflight", "new", *paths]):
                with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
                    acceptance.main()
                self.assertEqual(error.exception.code, 2)
        self.build.assert_not_called()
