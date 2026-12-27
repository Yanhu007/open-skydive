"""Run boundaries for the evaluator's private model service."""

import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import MagicMock, patch

import resident_model as service
from trial_guard import seal_interruption, seal_setup_blocker


@unittest.skipUnless(importlib.util.find_spec("fcntl"), "private Unix evaluation host")
class TestPoolRegistration(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        (self.root / "profiles").mkdir(mode=0o700)
        self.options = dict(unit="pool", invocation="a" * 32, server_sha256="binary", profile="c50")
        self.lanes = [dict(lane=effort, model="model", actor_effort=effort,
                           review_effort="low", check_window=50) for effort in ("low", "medium", "high")]
        self.registry = self.root / "service.json"
        for attr, value in [("_unit", {"MainPID": "42"}), ("_service_root", self.root), ("_health", None)]:
            stub = patch.object(service, attr, return_value=value)
            stub.start()
            self.addCleanup(stub.stop)

    def publish(self, request):
        data = json.loads(request)
        profile = self.root / "profiles" / data["profile"]
        profile.mkdir(mode=0o700)
        (profile / "links").mkdir(mode=0o700)
        (profile / "usage").mkdir(mode=0o700)
        for row in data["lanes"]:
            (profile / "usage" / (row["lane"] + ".jsonl")).touch(mode=0o600)
        manifest = profile / "lanes.json"
        manifest.touch(mode=0o600)
        manifest.write_text(json.dumps(data["lanes"]))

    def test_new_profile_is_once_only_and_reuse_checks_the_actor(self):
        with patch.object(service, "_connect") as connect:
            sock = MagicMock()
            connect.return_value.__enter__.return_value = sock
            sock.sendall.side_effect = self.publish
            sock.makefile.return_value = io.BytesIO(b"ready\n")
            service.register_profile(self.registry, lanes=self.lanes, **self.options)
            with self.assertRaisesRegex(service.ServiceError, "already exists"):
                service.register_profile(self.registry, lanes=self.lanes, **self.options)
            for row in self.lanes:
                lane = service.resolve(self.registry, row["lane"], "binary", row)
                self.assertEqual(lane.endpoint.parent, self.root / "profiles/c50/links")
            with self.assertRaisesRegex(service.ServiceError, "no matching"):
                service.resolve(self.registry, "high", "binary", self.lanes[0])
            with self.assertRaisesRegex(service.ServiceError, "different policy"):
                service.register_profile(self.root / "second.json", lanes=self.lanes[:1], **self.options)
            sock.sendall.assert_called_once()

    def test_uncertain_reply_can_be_attested_without_sending_a_second_write(self):
        with patch.object(service, "_connect") as connect:
            sock = connect.return_value.__enter__.return_value
            sock.sendall.side_effect = self.publish
            sock.makefile.return_value = io.BytesIO(b"")
            with self.assertRaisesRegex(service.ServiceError, "not confirmed"):
                service.register_profile(self.registry, lanes=self.lanes, **self.options)
            self.assertFalse(self.registry.exists())
            service.register_profile(self.registry, lanes=self.lanes, **self.options)
            sock.sendall.assert_called_once()

    def test_rejects_unsafe_profiles_before_connecting(self):
        with patch.object(service, "_connect") as connect:
            for profile, lanes in [("../other", self.lanes), ("pool", self.lanes * 2),
                                   ("pool", [dict(self.lanes[0], token="forbidden")])]:
                with self.assertRaises(service.ServiceError):
                    service.register_profile(self.registry, lanes=lanes, **dict(self.options, profile=profile))
            connect.assert_not_called()


@unittest.skipUnless(importlib.util.find_spec("fcntl"), "private Unix evaluation host")
class TestResidentModel(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.registry = root / "service.json"
        self.registry.write_text("{}")
        self.meter = root / "usage.jsonl"
        self.meter.touch()
        self.lane = service.Lane(root / "private.sock", self.meter, "original")
        resolver = patch.object(service, "resolve", return_value=self.lane)
        self.resolve = resolver.start()
        self.addCleanup(resolver.stop)

    def borrow(self):
        return service.reserve(self.registry, "lane", "binary", {})

    def emit(self, item):
        with self.meter.open("ab") as f:
            f.write(json.dumps(item).encode() + b"\n")
            return f.tell()

    def test_next_job_keeps_service_but_never_counts_the_previous_calls(self):
        first, second = {"input": 55}, {"input": 21}
        with self.borrow() as job:
            end = self.emit(first)
            receipt = job.seal(end, [first])
        previous = self.meter.read_bytes()
        with self.borrow() as job:
            self.assertEqual(job.start, end)
            end = self.emit(second)
            with self.assertRaisesRegex(service.ServiceError, "does not match"):
                job.seal(end, [first, second])
            current = job.seal(end, [second])
        self.assertEqual(current["invocation"], receipt["invocation"])
        self.assertEqual(current["start"], receipt["end"])
        self.assertEqual(current["calls"], 1)
        self.assertEqual(self.meter.read_bytes()[:len(previous)], previous)

    def test_interruption_receipt_excludes_unknown_cost_and_skips_the_whole_interval(self):
        settled = {"effort": "high", "input": 13}
        error = {"effort": "high", "error": "stream", "emitted_command": True, "ms": 12}
        self.emit({"input": 99})
        with self.borrow() as job:
            self.emit(settled)
            end = self.emit(error)
            receipt = seal_interruption(job, end, [settled], "high")
        self.assertIsNone(receipt["score"])
        self.assertEqual(receipt["completed_calls"], 1)
        self.assertEqual(receipt["failure"], error)
        with self.borrow() as next_job:
            self.assertEqual(next_job.start, end)
            next_job.seal(end, [])

    def test_confirmed_missing_prerequisite_is_unscored_and_consumes_no_calls(self):
        folder = self.registry.parent
        (folder / "entry.json").write_text(json.dumps(dict(lane="usage", invocation="original", usage_offset=0)))
        initial = folder / "evidence" / "initial"
        initial.mkdir(parents=True)
        state = initial / "independent.json"
        state.write_text(json.dumps(dict(available=True, occupied=False, ready=False)))
        with self.borrow() as job:
            receipt = seal_setup_blocker(job, folder, required=("ready",), forbidden=("occupied",))
        self.assertEqual(receipt["status"], "blocked")
        self.assertIsNone(receipt["score"])
        self.assertEqual(receipt["meter"]["calls"], 0)
        with self.borrow() as job:
            job.seal(0, [])

    def test_setup_blocker_requires_safe_scope_known_absence_and_no_started_observation(self):
        folder = self.registry.parent
        entry = folder / "entry.json"
        entry.write_text(json.dumps(dict(lane="usage", invocation="original", usage_offset=0)))
        initial = folder / "evidence" / "initial"
        initial.mkdir(parents=True)
        state = initial / "independent.json"
        absent = dict(available=True, occupied=False, ready=False)
        with self.borrow() as job:
            def blocked():
                return seal_setup_blocker(job, folder, required=("ready",), forbidden=("occupied",))

            for observed in (dict(absent, available=False), dict(absent, occupied=True),
                             dict(absent, ready=True), dict(absent, ready=0), {"available": True}):
                state.write_text(json.dumps(observed))
                with self.assertRaises(service.ServiceError):
                    blocked()
            state.write_text(json.dumps(absent))
            entry.write_text(json.dumps(dict(lane="other", invocation="original", usage_offset=0)))
            with self.assertRaises(service.ServiceError):
                blocked()
            entry.write_text(json.dumps(dict(lane="usage", invocation="original", usage_offset=0)))
            frame = folder / "step-01.webp"
            frame.touch()
            with self.assertRaises(service.ServiceError):
                blocked()
            frame.unlink()
            event = {"input": 7}
            end = self.emit(event)
            with self.assertRaises(service.ServiceError):
                blocked()
            job.seal(end, [event])

    def test_unsafe_failure_or_unattributed_usage_does_not_advance_the_lane(self):
        failure = {"effort": "medium", "error": "ws_close", "emitted_command": True, "ms": 1}
        for extra, tail in [
            ([], dict(failure, error="auth")), ([], dict(failure, error="api")),
            ([], dict(failure, error="stream", emitted_command=False)),
            ([], dict(failure, effort="low")), ([], dict(failure, detail="private")),
            ([{"input": 2}], failure), ([failure], failure),
        ]:
            with self.subTest(extra=extra, tail=tail), self.assertRaises(service.ServiceError):
                with self.borrow() as job:
                    for event in extra:
                        self.emit(event)
                    seal_interruption(job, self.emit(tail), [], "medium")
        with self.assertRaisesRegex(service.ServiceError, "does not match"):
            with self.borrow() as job:
                self.emit({"input": 12})
                seal_interruption(job, self.emit(failure), [{"input": 11}], "medium")

    def test_busy_lane_and_unfinished_accounting_do_not_look_successful(self):
        with self.assertRaisesRegex(service.ServiceError, "not sealed"):
            with self.borrow():
                with self.assertRaisesRegex(service.ServiceError, "already in use"):
                    with self.borrow():
                        self.fail("overlapping consumers")
        self.registry.write_text('{"initial_consumers":{"lane":["prior-worker"]}}')
        with patch.object(service, "_unit", return_value={"ActiveState": "active"}):
            with self.assertRaisesRegex(service.ServiceError, "still owns"):
                with self.borrow():
                    self.fail("existing worker was not protected")

    def test_partial_usage_and_service_replacement_stop_the_run(self):
        self.meter.write_bytes(b'{"input":')
        with self.assertRaisesRegex(service.ServiceError, "incomplete"):
            with self.borrow():
                self.fail("partial usage accepted")
        self.meter.write_bytes(b'{"input":1}\n')
        self.resolve.side_effect = [self.lane, service.Lane(self.lane.endpoint, self.meter, "new")]
        with self.assertRaisesRegex(service.ServiceError, "changed during"):
            with self.borrow() as job:
                job.seal(job.start, [])
