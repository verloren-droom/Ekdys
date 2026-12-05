import ipaddress
import json
from pathlib import Path
import tempfile
import unittest

from acceptance import PUBLIC_ACCOUNT_FIELDS, publish_connection, valid_sources


class AcceptanceConfigTest(unittest.TestCase):
    def test_only_public_connection_fields_leave_the_fixture(self):
        account = dict.fromkeys(PUBLIC_ACCOUNT_FIELDS, "fixture")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "login.json"
            publish_connection(path, {**account, "unpublished": "internal", "registration_port": "1234"})
            self.assertEqual(json.loads(path.read_text()), {"formatVersion": 1, "account": account})

    def test_test_listeners_have_explicit_local_sources(self):
        address = ipaddress.IPv4Address
        for local in ("0.0.0.0", "224.0.0.1", "8.8.8.8"):
            self.assertFalse(valid_sources(address(local), None))
        self.assertTrue(valid_sources(address("127.0.0.1"), None))
        local = address("192.168.1.5")
        self.assertTrue(valid_sources(local, address("192.168.1.3")))
        for other in (local, address("10.0.1.4"), address("8.8.8.8")):
            self.assertFalse(valid_sources(local, other))
