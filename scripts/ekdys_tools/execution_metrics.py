"""Validate bounded, content-free parent and worker execution observations."""

import json


MAX_COUNTER = (1 << 64) - 1
MAX_REQUEST_ID = (1 << 53) - 1
MAX_CONTROL_LINE_BYTES = 4096
TIME_FIELDS = (
    "elapsed_us", "prepared_us", "launch_wait_started_us", "launch_admitted_us",
    "spawn_started_us", "spawn_finished_us",
    "request_finished_us", "response_first_byte_us", "response_complete_us",
    "response_eof_us", "worker_exited_us", "validation_finished_us", "cleanup_finished_us",
)
LAUNCH_FIELDS = {"launch_wait_started_us", "launch_admitted_us"}
WORKER_TIME_FIELDS = ("request_read_us", "limits_applied_us", "evaluation_finished_us")
REPORT_FIELDS = {*TIME_FIELDS, "idle_wait_count", "idle_wait_us", "worker"}
SAMPLE_FIELDS = {"kind", "subject", "request_id", "error", "report"}
KINDS = {"initialization", "client", "extension", "application_invocation"}


def _require(condition):
    if not condition:
        raise ValueError("invalid_execution_observation")


def _counter(value):
    return type(value) is int and 0 <= value <= MAX_COUNTER


def _unique_fields(pairs):
    result = dict(pairs)
    _require(len(result) == len(pairs))
    return result


def _validate_report(report, success):
    _require(type(report) is dict and set(report) == REPORT_FIELDS)
    elapsed = report["elapsed_us"]
    _require(_counter(elapsed))
    for name in TIME_FIELDS:
        value = report[name]
        _require(value is None or _counter(value) and value <= elapsed)
        if success and name not in LAUNCH_FIELDS:
            _require(value is not None)
    for name in ("idle_wait_count", "idle_wait_us"):
        _require(_counter(report[name]))
    _require(report["idle_wait_us"] <= elapsed)
    _require(report["idle_wait_count"] != 0 or report["idle_wait_us"] == 0)

    def follows(name, *earlier):
        value = report[name]
        if value is not None:
            _require(all(report[prior] is not None and report[prior] <= value for prior in earlier))

    follows("launch_wait_started_us", "prepared_us")
    follows("launch_admitted_us", "launch_wait_started_us")
    follows("spawn_started_us", "prepared_us")
    if report["launch_wait_started_us"] is not None and report["spawn_started_us"] is not None:
        follows("spawn_started_us", "launch_admitted_us")
    follows("spawn_finished_us", "spawn_started_us")
    for name in ("request_finished_us", "response_first_byte_us", "response_eof_us", "worker_exited_us"):
        follows(name, "spawn_finished_us")
    follows("response_complete_us", "response_first_byte_us")
    # EOF and child exit are independent observations; neither orders the other.
    if report["response_eof_us"] is not None:
        for prior in ("response_first_byte_us", "response_complete_us"):
            if report[prior] is not None:
                follows("response_eof_us", prior)
    # Decoding can return a protocol error for a truncated frame, so a complete
    # frame is not required merely because validation finished.
    follows("validation_finished_us", "request_finished_us", "response_eof_us", "worker_exited_us")
    if report["cleanup_finished_us"] is not None:
        follows("cleanup_finished_us", "spawn_finished_us")
        for prior in TIME_FIELDS[1:-1]:
            if report[prior] is not None:
                follows("cleanup_finished_us", prior)
    if report["idle_wait_count"]:
        _require(report["spawn_finished_us"] is not None)
    worker = report["worker"]
    if worker is not None:
        _require(report["response_complete_us"] is not None and report["validation_finished_us"] is not None)
        _require(type(worker) is dict and set(worker) == set(WORKER_TIME_FIELDS))
        _require(all(_counter(worker[name]) for name in WORKER_TIME_FIELDS))
        _require(worker["limits_applied_us"] <= worker["request_read_us"] <= worker["evaluation_finished_us"])
        # Worker cumulative times use an independent process-local origin. Do
        # not compare them with parent elapsed/stages or subtract the clocks.


def _subject_id(value):
    if type(value) is not str or len(value) > 64 or not value.startswith("subject:"):
        return False
    suffix = value[len("subject:"):]
    alphanumeric = lambda char: "a" <= char <= "z" or "0" <= char <= "9"
    return bool(suffix) and alphanumeric(suffix[0]) and all(
        alphanumeric(char) or char in ".-" for char in suffix)


def parse_executions(raw):
    """Reject malformed control data with one static code and no content echo."""
    try:
        _require(type(raw) is str)
        framed = raw if raw.endswith("\n") else raw + "\n"
        _require(len(framed.encode("utf-8")) <= MAX_CONTROL_LINE_BYTES)
        value = json.loads(raw, object_pairs_hook=_unique_fields)
        _require(type(value) is dict and set(value) == {"observed", "samples"})
        _require(_counter(value["observed"]))
        samples = value["samples"]
        _require(type(samples) is list and len(samples) == 3)
        previous = MAX_COUNTER
        ended = False
        client_requests = set()
        present = 0
        for sample in samples:
            if sample is None:
                ended = True
                continue
            _require(not ended)
            _require(type(sample) is dict and set(sample) == SAMPLE_FIELDS)
            _require(type(sample["kind"]) is str and sample["kind"] in KINDS)
            if sample["kind"] == "client":
                _require(_subject_id(sample["subject"]))
                _require(type(sample["request_id"]) is int and 1 <= sample["request_id"] <= MAX_REQUEST_ID)
                key = (sample["subject"], sample["request_id"])
                _require(key not in client_requests)
                client_requests.add(key)
            else:
                _require(sample["subject"] is None and sample["request_id"] is None)
            error = sample["error"]
            _require(error is None or type(error) is str and 1 <= len(error) <= 64
                     and all("a" <= char <= "z" or "0" <= char <= "9" or char == "_" for char in error))
            _validate_report(sample["report"], error is None)
            elapsed = sample["report"]["elapsed_us"]
            _require(elapsed <= previous)
            previous = elapsed
            present += 1
        _require(value["observed"] >= present)
        return value
    except (ValueError, TypeError, UnicodeError, RecursionError):
        raise RuntimeError("server_executions_invalid") from None


def correlate_executions(diagnostics, before, after, *, subject):
    """Associate only retained executions of this load's exact client requests."""
    if after["observed"] < before["observed"]:
        raise RuntimeError("server_executions_invalid")
    previous = {(sample["subject"], sample["request_id"]) for sample in before["samples"]
                if sample is not None and sample["kind"] == "client"}
    retained = {(sample["subject"], sample["request_id"]): sample for sample in after["samples"]
                if sample is not None and sample["kind"] == "client"
                and (sample["subject"], sample["request_id"]) not in previous}
    return {
        **diagnostics,
        "execution_sample_semantics": (
            "process lifetime slowest executor calls, not load-window peaks or committed operations; "
            "exact authenticated subject and request ID; pre-load retained calls excluded; "
            "null means no matching retained sample; executor time excludes queue and network observation; "
            "worker times use a separate process-local origin and cannot be subtracted from parent times"
        ),
        "slowest": [{**sample, "executor_sample": retained.get((subject, sample["request_id"]))}
                    for sample in diagnostics["slowest"]],
    }
