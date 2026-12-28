"""Terminal, unscored receipts for blocked or interrupted private evaluation trials."""

from __future__ import annotations

import json
import os
from pathlib import Path

from resident_model import ServiceError, UsageWindow


def seal_setup_blocker(window: UsageWindow, folder: Path, *,
                       required: tuple[str, ...], forbidden: tuple[str, ...]) -> dict:
    """After an initial guard stops the guest, isolate only a proven missing prerequisite."""
    def metadata(relative):
        path = folder / relative
        try:
            if path.resolve() != path or not path.is_file() or path.stat().st_size > 16 << 10:
                raise ServiceError("invalid setup evidence path")
            data = json.loads(path.read_bytes())
        except (OSError, ValueError) as exc:
            raise ServiceError("unavailable setup evidence") from exc
        if not isinstance(data, dict):
            raise ServiceError("invalid setup evidence")
        return data

    entry = metadata("entry.json")
    lane = entry.get("lane") or f"{entry.get('suite')}-{entry.get('arm')}"
    if (lane != window.lane.meter.stem or entry.get("invocation") != window.lane.invocation
            or type(entry.get("usage_offset")) is not int
            or entry["usage_offset"] != window.start or any(folder.glob("step-*.webp"))
            or any(os.path.lexists(folder / name) for name in
                   ("live.jsonl", "trace.jsonl", "record.json", "meter.json", "final.webp"))):
        raise ServiceError("setup failure is not an untouched trial on this lane")
    state = metadata("evidence/initial/independent.json")
    if (state.get("available") is not True or not required or set(required).intersection(forbidden)
            or any(state.get(k) is not False for k in forbidden)
            or any(type(state.get(k)) is not bool for k in required)
            or all(state[k] for k in required)):
        raise ServiceError("missing prerequisite not established in a safe initial state")
    # HTTP success does not imply that the guest command or its postcondition succeeded.
    proof = window.seal(window.start, [])
    return {"status": "blocked", "score": None, "error_phase": "initial",
            "reason": "missing_prerequisite", "completed_calls": 0, "meter": proof}


def seal_interruption(window: UsageWindow, observed_end: int, settled: list[dict],
                      actor_effort: str) -> dict:
    """Account for one failed actor request after the settled trace, never authorize a replay."""
    if (type(observed_end) is not int or observed_end <= window.start
            or actor_effort not in ("low", "medium", "high")
            or any("error" in call for call in settled)):
        raise ServiceError("invalid interruption boundary")
    with window.lane.meter.open("rb") as stream:
        stream.seek(window.start)
        for _ in settled:
            stream.readline()
        line = stream.readline(1024)
        if stream.tell() != observed_end or not line.endswith(b"\n"):
            raise ServiceError("expected exactly one terminal error after the settled calls")
    try:
        failure = json.loads(line)
    except (UnicodeError, ValueError) as exc:
        raise ServiceError("malformed terminal meter record") from exc
    if (not isinstance(failure, dict) or set(failure) != {"error", "effort", "emitted_command", "ms"}
            or type(failure["ms"]) is not int or failure["ms"] < 0
            or type(failure["emitted_command"]) is not bool
            or failure["effort"] not in (("low", "medium") if actor_effort == "low" else (actor_effort,))):
        raise ServiceError("terminal meter record does not match the actor policy")
    # Legacy pools used 'stream' for both explicit upstream events and pre-send failures.
    if failure["error"] not in ("ws_upstream", "sse_upstream", "ws_receive", "ws_close",
                                "ws_eof", "sse_eof", "ws_timeout", "sse_timeout") and not (
            failure["error"] == "stream" and failure["emitted_command"]):
        raise ServiceError("failure is not an isolated model stream interruption")
    proof = window.seal(observed_end, [*settled, failure])
    return {"state": "unscored", "score": None, "completed_calls": len(settled),
            "failure": failure, "meter": proof}
