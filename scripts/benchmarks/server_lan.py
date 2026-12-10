"""Measure two real authenticated server sessions on the default private IPv4 listener."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import datetime, timezone
import json
import math
import os
from pathlib import Path
import platform
import resource
import signal
import ssl
import tempfile
import time

from scripts import ROOT
from scripts.benchmarks.execution import sample_tree
from scripts.ekdys_tools import server_client, server_fixture
from scripts.ekdys_tools.checksums import file_sha256
from scripts.ekdys_tools.processes import exit_on_signal


PERIOD = 0.1
DELIVERY_OFFSET = 0.025
SAMPLE_EVERY = 10
LATENCY_BUDGET_MS = 25
SUBJECTS = ("subject:1", "subject:2")
PACKAGES = (server_fixture.REFERENCE_APPLICATION_PACKAGE, server_fixture.REFERENCE_EXTENSION_PACKAGE)


def latency(samples):
    if not samples:
        return {"count": 0}
    ordered = sorted(samples)
    return {
        "count": len(ordered),
        **{name: round(ordered[math.ceil(len(ordered) * fraction) - 1] / 1e6, 3)
           for name, fraction in (("p50_ms", .5), ("p99_ms", .99), ("max_ms", 1))},
    }


def wait_for_arrival(scheduled):
    remaining = scheduled - time.monotonic_ns()
    if remaining > 0:
        time.sleep(remaining / 1e9)


def measure(server, worker, directory, rounds, report):
    address = server_fixture.default_lan_address()
    server_fixture.certificates(directory, address)
    credentials = directory / "credentials.json"
    material = server_fixture.create_credentials_file(credentials, server, subjects=SUBJECTS)
    tokens, trust, control = material
    server_fixture.initialize_credentials_checkpoint(
        server, credentials, directory / "checkpoint/current.json", trust, control.configuration_hash,
    )
    config = server_fixture.write_lan_startup_config(
        directory, worker, PACKAGES, trust, control.configuration_hash, address,
    )
    context = ssl.create_default_context(cafile=str(directory / "ca.pem"))
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    child_cpu_before = resource.getrusage(resource.RUSAGE_CHILDREN)
    with ExitStack() as stack:
        process = server_fixture.ServerProcess(
            server, worker, directory, bootstrap_credentials=material,
            startup_config=config, expected_address=address,
        )
        stack.callback(process.close)
        process.control("stop extension")
        sessions = []
        for token in tokens:
            started = time.monotonic_ns()
            cookie = server_client.login(process.origin, context, token)
            session = server_client.WebSocket(process.origin, context, cookie)
            stack.callback(session.close)
            sessions.append(session)
            report["login_and_upgrade_ns"].append(time.monotonic_ns() - started)
        report["rss_samples"].append(sample_tree(process.process.pid, 0))
        baseline = process.metrics()
        arrivals = time.monotonic_ns()
        period_ns = int(PERIOD * 1e9)
        with ThreadPoolExecutor(max_workers=len(sessions)) as pool:
            for index in range(rounds):
                scheduled = arrivals + period_ns * index
                wait_for_arrival(scheduled)
                report["rounds_attempted"] += 1
                payload = index.to_bytes(4, "big")

                def ping(session):
                    session.ping(payload)
                    return time.monotonic_ns() - scheduled

                pending = [pool.submit(ping, session) for session in sessions]
                for completed in pending:
                    report["ping_ns"].append(completed.result())
                # The two session owners stay connected. Alternate the writer
                # so each client sends and receives through the same server.
                delivery_arrival = scheduled + int(DELIVERY_OFFSET * 1e9)
                wait_for_arrival(delivery_arrival)
                side = index % len(sessions)
                sender, peer = sessions[side], sessions[1 - side]
                started = time.monotonic_ns()
                request_id = sender.snapshot["requestFloor"] + 1
                text = f"synthetic message {index}"
                sender.send({
                    "version": 1, "kind": "input", "id": request_id,
                    "revision": sender.snapshot["revision"],
                    "inputRevision": sender.snapshot["inputRevision"],
                    "action": "send", "value": text,
                })
                submitted = time.monotonic_ns()
                receipt = sender.read_json()
                acknowledged = time.monotonic_ns()
                sent = sender.receive_snapshot()
                received = peer.receive_snapshot()
                if (receipt.get("kind"), receipt.get("id"), receipt.get("status"), receipt.get("code")) != (
                    "result", request_id, "accepted", "memory_accepted"
                ) or sent["requestFloor"] != request_id or sent["revision"] != received["revision"] or (
                    sent["view"] != received["view"]
                    or sent["view"]["items"][-1]["text"] != f"{SUBJECTS[side]}: {text}"
                ):
                    raise RuntimeError("lan_benchmark_delivery_mismatch")
                report["delivery_by_sender"][side].append({
                    "round": index + 1,
                    "dispatch_delay_ns": started - delivery_arrival,
                    "submitted_ns": submitted - delivery_arrival,
                    "acknowledged_ns": acknowledged - delivery_arrival,
                    "delivered_ns": time.monotonic_ns() - delivery_arrival,
                })
                if (index + 1) % SAMPLE_EVERY == 0:
                    report["rss_samples"].append(sample_tree(
                        process.process.pid, (time.monotonic_ns() - arrivals) / 1e9,
                    ))
        metrics = process.metrics()
        report["server_timings"] = {
            "application_execution": metrics["application_execution"],
            "dispatch": metrics["pipeline"]["dispatch"],
            "fanout": metrics["pipeline"]["fanout"],
            "actor_queue_wait": metrics["actor_queue"]["wait"],
            "outbound_queue_wait": metrics["outbound_queue"]["wait"],
            "network_write": metrics["network"]["data_write"],
        }
        report["worker_executions"] = process.executions()
        report["server_input_enqueued"] = metrics["network"]["input_enqueued"] - baseline["network"]["input_enqueued"]
        report["elapsed_seconds"] = (time.monotonic_ns() - arrivals) / 1e9
        if report["server_input_enqueued"] != rounds:
            raise RuntimeError("lan_benchmark_request_count_mismatch")
        for session in sessions:
            session.close()
        process.shutdown()
    child_cpu_after = resource.getrusage(resource.RUSAGE_CHILDREN)
    report["child_cpu_seconds"] = round(
        child_cpu_after.ru_utime - child_cpu_before.ru_utime
        + child_cpu_after.ru_stime - child_cpu_before.ru_stime, 6,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, default=ROOT / "target/release")
    parser.add_argument("--rounds", type=int, default=120, metavar="10..6000")
    parser.add_argument("--report", type=Path, required=True, help="new JSON report path")
    args = parser.parse_args()
    if not 10 <= args.rounds <= 6000:
        parser.error("--rounds must be in 10..6000")
    server, worker = (args.bin_dir.resolve() / name for name in ("ekdys-server", "ekdys-worker"))
    if not all(path.is_file() and os.access(path, os.X_OK) for path in (server, worker)):
        parser.error("--bin-dir must contain executable ekdys-server and ekdys-worker")
    if args.report.exists():
        parser.error("--report must be a new path")
    signal.signal(signal.SIGTERM, exit_on_signal)
    report = {
        "schema_version": 1, "started_utc": datetime.now(timezone.utc).isoformat(),
        "environment": {"os": platform.platform(), "logical_cpus": os.cpu_count(),
                        "python": platform.python_version(), "tls": ssl.OPENSSL_VERSION},
        "sha256": {path.name: file_sha256(path) for path in (
            server, worker, Path(__file__), Path(server_client.__file__),
            Path(server_fixture.__file__),
        )},
        "rounds_planned": args.rounds, "rounds_attempted": 0, "period_seconds": PERIOD,
        "delivery_offset_seconds": DELIVERY_OFFSET,
        "delivery_max_budget_ms": LATENCY_BUDGET_MS, "failure": None,
        "login_and_upgrade_ns": [], "ping_ns": [], "delivery_by_sender": [[], []], "rss_samples": [],
    }
    with args.report.open("x", encoding="utf-8") as output:
        try:
            with tempfile.TemporaryDirectory(prefix="ekdys-lan-benchmark-") as path:
                measure(server, worker, Path(path).resolve(), args.rounds, report)
            if (len(report["ping_ns"]) != 2 * args.rounds
                    or sum(map(len, report["delivery_by_sender"])) != args.rounds):
                raise RuntimeError("lan_benchmark_incomplete")
            if any(sample["delivered_ns"] > LATENCY_BUDGET_MS * 1e6
                   for samples in report["delivery_by_sender"] for sample in samples):
                report["failure"] = "lan_benchmark_delivery_budget_exceeded"
        except (OSError, AssertionError, ValueError, RuntimeError, KeyError, TypeError) as error:
            report["failure"] = type(error).__name__ + ": " + str(error)
        except BaseException as error:
            report["failure"] = type(error).__name__
            raise
        finally:
            report["summary"] = {
                "login_and_upgrade": latency(report["login_and_upgrade_ns"]),
                "ping": latency(report["ping_ns"]),
                "delivery_by_sender": [
                    latency([sample["delivered_ns"] for sample in samples])
                    for samples in report["delivery_by_sender"]
                ],
                "peak_sampled_tree_rss_kib": max(
                    (sample["tree_rss_kib"] for sample in report["rss_samples"]), default=None,
                ),
            }
            json.dump(report, output, indent=2)
            output.write("\n")
    print(json.dumps({"summary": report["summary"], "failure": report["failure"]}))
    return int(report["failure"] is not None)


if __name__ == "__main__":
    raise SystemExit(main())
