"""Local synthetic fixtures only; no guest, server or evaluator required."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import unittest
from uuid import uuid4
from zipfile import ZipFile

import diagnostics


class DiagnosticsTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(__file__).parent / (".diagnostics-" + uuid4().hex)
        self.root.mkdir(mode=0o700)
        self.addCleanup(shutil.rmtree, self.root)
        self.task = {"domain": "clock", "task_id": "12345678-a"}

    def write(self, name, *rows):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
        return path

    def test_cli_keeps_partial_and_first_receipt_and_redacts(self):
        results = self.write("results.jsonl", dict(self.task, score=0.625, instruction="private"))
        original = results.read_bytes()
        prior = self.write("prior", dict(self.task, score=0.5), dict(self.task, score=0.25),
                           dict(self.task, score=1, eval_error="private"),
                           dict(self.task, score=1, task_id="12345678-b"),
                           dict(self.task, score=1, domain="other"))
        self.write("clock_12345678-a/trace.jsonl",
                   {"actions": ["private", "private"], "outcomes": [
                       {"idx": 0, "state": "executed", "ok": True},
                       {"idx": 1, "state": "unknown", "ok": False, "error": "private"}]},
                   {"actions": ["DONE"], "outcomes": [{"state": "control", "ok": True}]})
        output = self.root / "report"
        cmd = [sys.executable, diagnostics.__file__, results, "--suite", "waa", "--version",
               "build42", "--prior", prior, "--output", output]
        run = subprocess.run(cmd, capture_output=True, check=True)
        self.assertEqual(run.stdout + run.stderr, b"")
        self.assertNotIn(b"private", output.read_bytes())
        record, = diagnostics.rows(output)
        self.assertEqual(record["first_divergence"], {"turn": 1, "action": 1, "kind": "unknown"})
        self.assertEqual(record["decision"], "false_done")
        self.assertEqual((record["score"], record["prior_best"], record["delta"]), (0.625, 0.5, 0.125))
        self.assertEqual(record["version"], "build42")
        cmd[-1] = results
        self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
        self.assertEqual(results.read_bytes(), original)

    def test_manifest_and_repeated_attempts(self):
        failed = dict(self.task, terminal="FAIL", score=0)
        results = self.write("results.jsonl", failed, dict(failed, score=1),
                             dict(failed, eval_exception="private", score=0.25), failed)
        evidence = self.write("sidecar", dict(self.task, attempt=1, infeasible=False),
                              dict(self.task, attempt=2, infeasible=True),
                              dict(self.task, task_id="blocked", blocked=True))
        manifest = self.write("manifest", {"clock": ["12345678-a", "blocked", "new"]})
        records = list(diagnostics.report(results, "osworld", "v", evidence=evidence, manifest=manifest))
        self.assertEqual([r["decision"] for r in records],
                         ["false_fail", "correct_infeasible", None, "possible_false_fail", None, None])
        self.assertEqual([r["state"] for r in records],
                         ["evaluated", "evaluated", "evaluator_exception", "evaluated", "blocked", "untested"])
        self.assertEqual(records[2]["score"], 0.25)
        self.assertTrue(records[2]["evaluator_exception"])
        self.assertNotIn("private", json.dumps(records))
        self.assertEqual(records[1]["trace"], "ambiguous")
        self.assertEqual(records[1]["attempt"], 2)

    def test_skipped_terminal_and_missing_receipt(self):
        results = self.write("results.jsonl", dict(self.task, score=0))
        self.write("clock_12345678-a/trace.jsonl", {
            "actions": ["private", "DONE"], "outcomes": [{"idx": 1, "state": "skipped", "ok": False}]})
        record, = diagnostics.report(results, "waa", "v")
        self.assertIsNone(record["terminal"])
        self.assertEqual(record["first_divergence"]["kind"], "missing_receipt")

    def test_runner_manifest_and_evaluation_errors_are_not_agent_failures(self):
        manifest = self.write("manifest", [["clock", name] for name in ("a", "b", "c", "d")])
        results = self.write("results.jsonl",
                             dict(self.task, task_id="a", score=0, error_phase="evaluation",
                                  error="private", terminal="DONE"),
                             dict(self.task, task_id="b", score=0, error="Reference unavailable"),
                             dict(self.task, task_id="c", score=0, steps=50))
        a, b, c, d = diagnostics.report(results, "waa", "build", manifest=manifest)
        self.assertEqual((a["state"], a["decision"]), ("evaluator_exception", None))
        self.assertEqual(b["state"], "blocked")
        self.assertEqual(c["terminal"], "MAX_STEPS")
        self.assertEqual(d["state"], "untested")

    def test_only_valid_new_full_scores_reduce_the_frozen_backlog(self):
        def record(name, score, **kwargs):
            return dict(domain="clock", task_id=name, score=score, version="build", **kwargs)

        ids = ["12345678-a", "12345678-b", "lower", "error", "blocked", "pending", "unknown"]
        manifest = self.write("queue", [["clock", name] for name in ids])
        prior = self.write("prior", *(record(name, 0) for name in ids[:-1]),
                           record("lower", 0.75), record("old_pass", 1),
                           record("unknown", 0, error_phase="setup"))
        results = self.write("current", record(ids[0], 1), record(ids[1], 0.99999, terminal="DONE"),
                             record("lower", 0.5), record("error", 1, error_phase="evaluation"),
                             record("blocked", 0, blocked=True), record("unknown", 0.5))
        out = subprocess.check_output([sys.executable, diagnostics.__file__, results,
                                       "--suite", "waa", "--version", "build", "--prior", prior,
                                       "--manifest", manifest, "--convergence"])
        summary = json.loads(out)
        self.assertEqual((summary["planned"], summary["recorded"], summary["remaining"]), (7, 6, 6))
        self.assertEqual(summary["states"], {"evaluated": 4, "blocked": 1,
                                             "evaluator_exception": 1, "untested": 1})
        self.assertEqual([x["task_id"] for x in summary["new_full"]], [ids[0]])
        self.assertEqual([x["task_id"] for x in summary["partial_gain"]], [ids[1]])
        self.assertEqual(summary["regression"][0]["prior_best"], 0.75)
        self.assertEqual(summary["no_valid_prior"][0]["task_id"], "unknown")

    def test_convergence_rejects_incomparable_attempts_and_incomplete_scope(self):
        prior = self.write("prior", dict(self.task, score=0), dict(self.task, task_id="full", score=1))
        q = [self.task["task_id"]]
        row = dict(self.task, score=1, version="build")
        for queue, attempts in [
            ([], [row]), (q * 2, [row]), (q + ["full"], [row]), (q, [row, row]),
            (q, [dict(row, version="older")]), (q, [dict(self.task, score=1)]),
            (q, [dict(row, task_id="unplanned")]),
        ]:
            with self.subTest(queue=queue, attempts=attempts), self.assertRaises(diagnostics.CohortError):
                diagnostics.convergence(self.write("current", *attempts), "waa", "build",
                                        [prior], self.write("queue", {"clock": queue}))

    def test_office_and_evaluator_axes_are_independent(self):
        for name, body in (("a", "<p>private</p>"), ("b", "<table><p>private</p></table>"),
                           ("c", "<p>changed</p>")):
            with ZipFile(self.root / (name + ".docx"), "w") as archive:
                archive.writestr("word/document.xml", f"<document>{body}</document>")
        entry = dict(self.task, actual_location="private", expected_location="other",
                     files={"actual": "a.docx", "expected": "b.docx"}, checks={"rendering": "match"})
        results = self.write("results.jsonl", dict(self.task, score=0.8))
        record, = diagnostics.report(results, "waa", "v", evidence=self.write("evidence", entry))
        self.assertEqual(record["checks"], {"location": "mismatch", "content": "match",
                                           "structure": "mismatch", "rendering": "match"})
        self.assertEqual(record["first_divergence"]["axes"], ["location", "structure"])
        self.assertNotIn("private", json.dumps(record))
        entry["files"]["expected"] = "c.docx"
        checks = diagnostics.compare(entry, self.root)
        self.assertEqual((checks["content"], checks["structure"]), ("mismatch", "match"))
        entry["files"]["expected"] = "../test_diagnostics.py"
        self.assertEqual(diagnostics.compare(entry, self.root)["content"], "unavailable")

    def test_workbook_objects_and_their_bindings_are_not_cell_contents(self):
        def workbook(name, parts):
            with ZipFile(self.root / name, "w") as book:
                book.writestr("xl/worksheets/sheet1.xml", '<sheet><c r="A1"><v>7</v></c></sheet>')
                for path, xml in parts.items():
                    book.writestr(path, xml)

        chart = "xl/charts/chart1.xml"
        pivot = "xl/pivotTables/pivotTable1.xml"
        objects = {chart: '<chart><barDir val="bar"/><f>Private!$B$2:$B$9</f></chart>',
                   pivot: '<pivotTableDefinition><rowFields><field x="1"/></rowFields></pivotTableDefinition>'}
        workbook("expected.xlsx", objects)
        for parts in ({chart: objects[chart]}, {pivot: objects[pivot]},
                      {**objects, chart: objects[chart].replace("$B$9", "$B$8")},
                      {**objects, pivot: objects[pivot].replace('x="1"', 'x="2"')}):
            with self.subTest(parts=parts):
                workbook("actual.xlsx", parts)
                entry = {"files": {"actual": "actual.xlsx", "expected": "expected.xlsx"}}
                checks = diagnostics.compare(entry, self.root)
                self.assertEqual(checks["content"], "match")
                self.assertEqual(checks["structure"], "mismatch")
                self.assertNotIn("Private", json.dumps(checks))

    def test_scoring_time_change_is_not_credited_to_the_actor(self):
        for name, value, metadata in [("first", 0, "original"), ("final", 0, "resaved"),
                                      ("scored", 1, "updated")]:
            with ZipFile(self.root / (name + ".xlsx"), "w") as book:
                book.writestr("xl/worksheets/sheet1.xml", f'<sheet><c r="A1"><v>{value}</v></c></sheet>')
                book.writestr("docProps/core.xml", metadata)
        paths = {"initial": "first.xlsx", "final": "final.xlsx", "scored": "scored.xlsx"}
        evidence = self.write("proof", dict(self.task, checkpoints=paths))
        results = self.write("results", dict(self.task, score=0, terminal="DONE"))
        row, = diagnostics.report(results, "waa", "v", evidence=evidence)
        self.assertEqual(row["checkpoints"]["initial_to_final"],
                         {"bytes": "mismatch", "content": "match", "structure": "match"})
        self.assertEqual(row["checkpoints"]["final_to_scored"]["content"], "mismatch")
        self.assertEqual(row["score"], 0)
        self.assertNotIn("final.xlsx", json.dumps(row))
        paths["scored"] = "../outside.xlsx"
        evidence = self.write("proof", dict(self.task, checkpoints=paths))
        row, = diagnostics.report(results, "waa", "v", evidence=evidence)
        self.assertEqual(row["checkpoints"]["final_to_scored"]["bytes"], "unavailable")
        self.assertEqual(row["checkpoints"]["initial_to_final"]["content"], "match")
