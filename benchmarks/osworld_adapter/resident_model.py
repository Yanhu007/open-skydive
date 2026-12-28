"""Attach Linux evaluation workers to an existing, private, metered SkyLink service.

The service owns authentication and the append-only meters. A worker borrows one
policy lane and accounts only for the interval it actually consumed.
"""

from __future__ import annotations

from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import stat
import struct
import subprocess
import tempfile
from typing import Iterator


class ServiceError(RuntimeError):
    """The registered service or its usage stream is not safe to reuse."""


def _private(path, kind):
    info = path.lstat()
    if (not kind(info.st_mode) or info.st_uid != os.getuid()
            or info.st_mode & 0o077 or path.resolve() != path):
        raise ServiceError("expected a private, owner-controlled service path")
    return info


def _unit(name):
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.@-]{0,120}", name):
        raise ServiceError("invalid service unit")
    output = subprocess.check_output(
        ["systemctl", "--user", "show", name,
         "--property=ActiveState,MainPID,InvocationID,WorkingDirectory"],
        text=True, timeout=10,
    )
    return dict(line.split("=", 1) for line in output.splitlines())


@contextmanager
def _connect(endpoint, pid):
    _private(endpoint, stat.S_ISSOCK)
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(5)
        sock.connect(str(endpoint))
        peer = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
        actual_pid, uid, _ = struct.unpack("3i", peer)
        if (actual_pid, uid) != (pid, os.getuid()):
            raise ServiceError("unexpected model service peer")
        yield sock


def _health(endpoint, pid):
    with _connect(endpoint, pid) as sock:
        sock.sendall(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        with sock.makefile("rb") as response:
            data = response.read(4096)
        if not data.startswith(b"HTTP/1.1 200 ") or not data.endswith(b"\r\n\r\nok"):
            raise ServiceError("model service health check failed")


@dataclass(frozen=True)
class Lane:
    endpoint: Path
    meter: Path
    invocation: str


def _service_root(spec, server_sha256):
    info = _unit(spec["unit"])
    if (info.get("ActiveState") != "active" or info.get("InvocationID") != spec["invocation"]
            or not re.fullmatch(r"[a-f0-9]{32}", spec["invocation"])
            or info.get("MainPID") != str(spec["pid"]) or type(spec["pid"]) is not int or spec["pid"] <= 1):
        raise ServiceError("registered service is stopped or has been replaced")
    root = Path(info["WorkingDirectory"])
    _private(root, stat.S_ISDIR)
    server = root / "server"
    _private(server, stat.S_ISREG)
    if (Path(f"/proc/{spec['pid']}/exe").resolve(strict=True) != server
            or spec["server_sha256"] != server_sha256
            or hashlib.sha256(server.read_bytes()).hexdigest() != server_sha256):
        raise ServiceError("model service build mismatch")
    return root


def _profile_dir(root, profile):
    if not isinstance(profile, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,32}", profile):
        raise ServiceError("invalid pool profile")
    _private(root / "profiles", stat.S_ISDIR)
    return root / "profiles" / profile


def register_profile(registry: Path, *, unit: str, invocation: str, server_sha256: str,
                     profile: str, lanes: list[dict]) -> None:
    """Add immutable lanes to a running pool, or attest a previously created profile."""
    _private(registry.parent, stat.S_ISDIR)
    if os.path.lexists(registry):
        raise ServiceError("registry already exists; resolve the pinned service instead")
    spec = dict(unit=unit, pid=int(_unit(unit)["MainPID"]), invocation=invocation,
                server_sha256=server_sha256, profile=profile)
    root = _service_root(spec, server_sha256)
    folder = _profile_dir(root, profile)
    if not 1 <= len(lanes) <= 16:
        raise ServiceError("expected a bounded list of policy lanes")
    names = set()
    for row in lanes:
        if (set(row) != {"lane", "model", "actor_effort", "review_effort", "check_window"}
                or not re.fullmatch(r"[a-zA-Z0-9_-]{1,32}", row["lane"]) or row["lane"] in names
                or not re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", row["model"])
                or any(row[k] not in ("low", "medium", "high") for k in ("actor_effort", "review_effort"))
                or type(row["check_window"]) is not int or not 1 <= row["check_window"] < 2**32):
            raise ServiceError("invalid or duplicate pool policy")
        names.add(row["lane"])
    request = json.dumps(dict(profile=profile, lanes=lanes), separators=(",", ":")).encode()
    if len(request) > 8192:
        raise ServiceError("pool control request too large")
    # A lost reply is not a reason to reissue a write. An existing manifest must match exactly.
    if not os.path.lexists(folder):
        with _connect(root / "control.sock", spec["pid"]) as control:
            control.sendall(request)
            control.shutdown(socket.SHUT_WR)
            with control.makefile("rb") as response:
                if response.read(64) != b"ready\n":
                    raise ServiceError("profile creation not confirmed; inspect the service manifest")
    _private(folder, stat.S_ISDIR)
    manifest = folder / "lanes.json"
    _private(manifest, stat.S_ISREG)
    raw = manifest.read_bytes()
    if json.loads(raw) != lanes:
        raise ServiceError("existing profile has a different policy")
    spec["lanes_sha256"] = hashlib.sha256(raw).hexdigest()
    for row in lanes:
        _binding(folder, spec, row["lane"], row)
    if _service_root(spec, server_sha256) != root:
        raise ServiceError("service changed during registration")
    with tempfile.NamedTemporaryFile(mode="w", dir=registry.parent) as f:
        json.dump(spec, f, sort_keys=True, separators=(",", ":"))
        f.write("\n")
        f.flush()
        os.fsync(f.fileno())
        os.link(f.name, registry)


def _binding(root, spec, lane, policy):
    manifest = root / "lanes.json"
    _private(manifest, stat.S_ISREG)
    raw = manifest.read_bytes()
    if hashlib.sha256(raw).hexdigest() != spec["lanes_sha256"]:
        raise ServiceError("model service lane manifest changed")
    if not re.fullmatch(r"[a-zA-Z0-9_-]{1,60}", lane):
        raise ServiceError("invalid lane")
    matches = [row for row in json.loads(raw) if row["lane"] == lane]
    expected = {k: policy[k] for k in ("model", "actor_effort", "review_effort", "check_window")}
    if matches != [dict(expected, lane=lane)]:
        raise ServiceError("no matching model policy; do not substitute another lane")
    endpoint = root / "links" / (lane + ".sock")
    meter = root / "usage" / (lane + ".jsonl")
    _private(endpoint.parent, stat.S_ISDIR)
    _private(meter.parent, stat.S_ISDIR)
    _private(meter, stat.S_ISREG)
    _health(endpoint, spec["pid"])
    return Lane(endpoint, meter, spec["invocation"])


def resolve(registry: Path, lane: str, server_sha256: str, policy: dict) -> Lane:
    """Verify the pinned service instance, build and policy without requesting a token."""
    _private(registry.parent, stat.S_ISDIR)
    _private(registry, stat.S_ISREG)
    spec = json.loads(registry.read_bytes())
    root = _service_root(spec, server_sha256)
    if "profile" in spec:
        root = _profile_dir(root, spec["profile"])
        _private(root, stat.S_ISDIR)
    return _binding(root, spec, lane, policy)


@dataclass
class UsageWindow:
    lane: Lane
    start: int
    end: int | None = None

    def seal(self, observed_end: int, calls: list[dict]) -> dict:
        """Match the worker's ordered usage receipts to the exact bytes for this run."""
        if self.end is not None or type(observed_end) is not int or observed_end < self.start:
            raise ServiceError("invalid or already sealed usage interval")
        with self.lane.meter.open("rb") as f:
            if f.seek(0, os.SEEK_END) != observed_end:
                raise ServiceError("unaccounted model usage")
            f.seek(self.start)
            data = f.read(observed_end - self.start)
        if (len(data) != observed_end - self.start or (data and not data.endswith(b"\n"))
                or [json.loads(line) for line in data.splitlines()] != calls):
            raise ServiceError("model usage does not match this run")
        self.end = observed_end
        return {"invocation": self.lane.invocation, "start": self.start, "end": self.end,
                "calls": len(calls), "sha256": hashlib.sha256(data).hexdigest()}


@contextmanager
def reserve(registry: Path, lane: str, server_sha256: str, policy: dict) -> Iterator[UsageWindow]:
    """Hold an exclusive lane for a run. Closing it never stops the model service."""
    import fcntl

    binding = resolve(registry, lane, server_sha256, policy)
    with binding.meter.open("rb") as stream:
        try:
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise ServiceError("model lane is already in use") from exc
        # Workers adopted while already running predate this lock protocol.
        for unit in json.loads(registry.read_bytes()).get("initial_consumers", {}).get(lane, []):
            if _unit(unit).get("ActiveState") != "inactive":
                raise ServiceError("initial evaluation still owns this lane")
        offset = stream.seek(0, os.SEEK_END)
        if offset:
            stream.seek(offset - 1)
            if stream.read(1) != b"\n":
                raise ServiceError("incomplete prior usage record")
        window = UsageWindow(binding, offset)
        yield window
        if window.end is None or stream.seek(0, os.SEEK_END) != window.end:
            raise ServiceError("usage interval was not sealed or changed after sealing")
        if (not os.path.samestat(os.fstat(stream.fileno()), binding.meter.stat())
                or resolve(registry, lane, server_sha256, policy) != binding):
            raise ServiceError("service or meter changed during evaluation")
