"""Offline evaluator-only diagnostics. Never imported by the agent."""

import argparse
from collections import Counter
import json
import math
import os
from pathlib import Path
import re
import warnings
from xml.etree import ElementTree
from zipfile import BadZipFile, ZipFile


AXES = ("location", "content", "structure", "rendering")
TERMINALS = ("DONE", "FAIL", "TIMEOUT", "MAX_STEPS", "ERROR")
OFFICE = {
    ".docx": r"word/document\.xml",
    ".pptx": r"ppt/slides/slide\d+\.xml",
    ".xlsx": r"xl/(workbook|sharedStrings|worksheets/sheet\d+|charts/chart\d+|pivotTables/pivotTable\d+)\.xml",
    **dict.fromkeys((".odt", ".ods", ".odp"), r"content\.xml"),
}


class CohortError(ValueError):
    """A release comparison is not valid for the supplied inputs."""


def identifier(value):
    if not isinstance(value, str) or not re.fullmatch(r"[\w.-]{1,160}", value) or value in (".", ".."):
        raise ValueError("invalid identifier")
    return value


def key(row):
    return identifier(row["domain"]), identifier(row["task_id"])


def rows(path):
    with path.open(encoding="utf-8") as stream:
        for line in stream:
            if line.strip():
                row = json.loads(line)
                if not isinstance(row, dict):
                    raise ValueError("expected object")
                yield row


def local(root, name):
    path = (root / name).resolve()
    path.relative_to(root.resolve())
    if not path.is_file():
        raise FileNotFoundError
    return path


def office(path):
    """Separate document text and cells from structure and native object bindings."""
    content, shape = [], []
    with ZipFile(path) as archive:
        parts = sorted(n for n in archive.namelist() if re.fullmatch(OFFICE[path.suffix.lower()], n))
        if not parts or sum(archive.getinfo(n).file_size for n in parts) > 16 << 20:
            raise ValueError("missing or oversized XML")
        for name in parts:
            data = archive.read(name)
            if b"<!DOCTYPE" in data or b"\x00" in data:
                raise ValueError("unsupported XML")
            shape.append(name)
            native = name.startswith(("xl/charts/", "xl/pivotTables/"))
            attributes = {"r", "ref", "name", "number-columns-repeated", "number-rows-repeated"}
            if native:
                attributes.update(("x", "fld", "subtotal", "showDataAs", "val"))
            for node in ElementTree.fromstring(data).iter():
                attrs = tuple(sorted((k, v) for k, v in node.attrib.items()
                                     if k.split("}")[-1] in attributes))
                shape.append((node.tag, len(node), attrs))
                if native:
                    # Chart series references are bindings, not extra worksheet values.
                    if node.tag.split("}")[-1] == "f":
                        shape.append(node.text)
                    continue
                if node.text and node.text.strip():
                    content.append(node.text)
                for attr, value in node.attrib.items():
                    if attr.split("}")[-1] in ("value", "formula", "date-value", "boolean-value"):
                        content.append(value)
                if node.tail and node.tail.strip():
                    content.append(node.tail)
    return content, shape


def pixels(path):
    from PIL import Image

    with warnings.catch_warnings():
        warnings.simplefilter("error")
        with Image.open(path, formats=("PNG", "JPEG", "WEBP")) as image:
            if image.width * image.height > 16_000_000:
                raise ValueError("oversized render")
            return image.size, image.convert("RGBA").tobytes()


def verdict(actual, expected):
    return "match" if actual == expected else "mismatch"


def file_checks(root, actual, expected, *, include_bytes=False):
    result = {"content": "unknown", "structure": "unknown"}
    if include_bytes:
        result["bytes"] = "unavailable"
    try:
        a, b = local(root, actual), local(root, expected)
        office_pair = a.suffix.lower() == b.suffix.lower() and a.suffix.lower() in OFFICE
        if include_bytes or not office_pair:
            if max(a.stat().st_size, b.stat().st_size) > 32 << 20:
                raise ValueError("oversized file")
            equality = verdict(a.read_bytes(), b.read_bytes())
            if include_bytes:
                result["bytes"] = equality
            if not office_pair:
                result["content"] = equality
        if office_pair:
            ac, ast = office(a)
            bc, bst = office(b)
            result.update(content=verdict(ac, bc), structure=verdict(ast, bst))
    except (OSError, KeyError, ValueError, TypeError, BadZipFile, ElementTree.ParseError, NotImplementedError):
        # Parser errors can include document contents and private paths.
        result.update(content="unavailable", structure="unavailable")
    return result


def compare(evidence, root):
    result = dict.fromkeys(AXES, "unknown")
    if all(isinstance(evidence.get(k), str) and evidence[k]
           for k in ("actual_location", "expected_location")):
        result["location"] = verdict(evidence["actual_location"], evidence["expected_location"])
    if "files" in evidence:
        pair = evidence["files"]
        if not isinstance(pair, dict):
            raise ValueError("invalid file pair")
        result.update(file_checks(root, pair.get("actual"), pair.get("expected")))
    if "renders" in evidence:
        try:
            a, b = (local(root, evidence["renders"][k]) for k in ("actual", "expected"))
            result["rendering"] = verdict(pixels(a), pixels(b))
        except (OSError, KeyError, ValueError, TypeError, ImportError, Warning, NotImplementedError):
            result["rendering"] = "unavailable"
    for axis, override in evidence.get("checks", {}).items():
        if axis not in AXES or override not in ("match", "mismatch", "unknown", "unavailable"):
            raise ValueError("invalid check")
        result[axis] = override
    return result


def inspect_trace(root, name):
    terminal = first = None
    if name is None:
        return "ambiguous", None, None
    try:
        for turn, row in enumerate(rows(local(root, name)), 1):
            terminal = None
            actions = row.get("actions", [])
            outcomes = {o.get("idx", i): o for i, o in enumerate(row.get("outcomes", []))}
            status = row.get("turn_status", row.get("status", ""))
            if (row.get("error") or str(status).startswith("upstream_error")
                    or status in ("session_closed", "interrupted", "empty_turn")):
                first = first or {"turn": turn, "kind": "turn_error"}
            for i, action in enumerate(actions):
                item = outcomes.get(i, {})
                state = item.get("state")
                if item.get("step_error"):
                    kind = "step_error"
                elif state in ("failed", "unknown", "skipped") or item.get("ok") is False:
                    kind = state if state in ("unknown", "skipped") else "failed"
                elif action in ("DONE", "FAIL", "WAIT"):
                    if action != "WAIT" and (not outcomes or state == "control" and item.get("ok") is True):
                        terminal = action
                    if state == "control" and item.get("ok") is True:
                        continue
                    kind = "missing_receipt"
                elif state == "executed" and item.get("ok") is True:
                    continue
                else:
                    kind = "missing_receipt"
                first = first or {"turn": turn, "action": i, "kind": kind}
        return "present", terminal, first
    except FileNotFoundError:
        return "missing", None, None
    except (OSError, ValueError, TypeError, AttributeError):
        return "invalid", None, first


def evaluation(row):
    score = row.get("score")
    if score is not None and (type(score) not in (float, int) or not math.isfinite(score)):
        raise ValueError("invalid score")
    exception = row.get("error_phase") == "evaluation" or row.get("status") in ("eval_error", "evaluator_error", "evaluator_exception") or any(
        row.get(k) for k in ("eval_error", "evaluator_error", "eval_exception", "evaluator_exception")
    )
    error = str(row.get("error") or "")
    if (row.get("blocked") or row.get("status") == "blocked"
            or "_googledrive_setup" in error or "Reference unavailable" in error):
        state = "blocked"
    elif exception:
        state = "evaluator_exception"
    elif (row.get("error") or row.get("error_phase") or row.get("exception") or row.get("status") == "error"
          or score is not None and not 0 <= score <= 1):
        state = "error"
    elif score is None:
        state = "unscored"
    else:
        state = "evaluated"
    return score, state, exception


def decision(terminal, score, infeasible):
    if infeasible is True:
        return {"FAIL": "correct_infeasible", "DONE": "false_done_infeasible"}.get(
            terminal, "infeasible")
    if terminal == "DONE" and score < 1:
        return "false_done"
    if terminal == "FAIL":
        if infeasible is False:
            return "false_fail"
        return "possible_infeasible" if score == 1 else "possible_false_fail"
    return "none"


def manifest_keys(path):
    frozen = json.loads(path.read_text(encoding="utf-8"))
    if isinstance(frozen, dict):
        for domain, ids in frozen.items():
            if not isinstance(ids, list):
                raise ValueError("invalid manifest")
            for task_id in ids:
                yield identifier(domain), identifier(task_id)
    elif isinstance(frozen, list):
        for pair in frozen:
            if not isinstance(pair, list) or len(pair) != 2:
                raise ValueError("expected domain/task pairs")
            yield identifier(pair[0]), identifier(pair[1])
    else:
        raise ValueError("invalid manifest")


def report(results, suite, version, prior=(), manifest=None, evidence=None, *, strict=False):
    identifier(version)

    def suite_rows(path):
        for record in rows(path):
            if record.get("suite", suite) != suite:
                raise ValueError("wrong suite")
            yield record

    best = {}
    historical = set()
    for path in prior:
        if strict and path.samefile(results):
            raise CohortError("current results cannot be a baseline")
        for row in suite_rows(path):
            task = key(row)
            historical.add(task)
            score, state, _ = evaluation(row)
            if state == "evaluated":
                best[task] = max(best.get(task, 0), score)

    current = list(suite_rows(results))
    counts = Counter(map(key, current))
    planned = list(manifest_keys(manifest)) if manifest else []
    if strict:
        if not manifest or not historical:
            raise CohortError("a frozen manifest and prior results are required")
        eligible = {task for task in historical if best.get(task) != 1}
        if len(planned) != len(eligible) or set(planned) != eligible:
            raise CohortError("manifest must contain every previously unfinished task exactly once")
        if len(current) != len(counts) or counts.keys() - eligible:
            raise CohortError("duplicate or unplanned result")
        if any(row.get("version") != version for row in current):
            raise CohortError("missing or mismatched build identifier")
    extras = {}
    if evidence:
        for entry in suite_rows(evidence):
            task = key(entry)
            index = entry.get("attempt", 1)
            if (counts[task] > 1 and "attempt" not in entry or type(index) is not int
                    or not 1 <= index <= max(1, counts[task]) or (task, index) in extras):
                raise ValueError("ambiguous evidence")
            extras[task, index] = entry
    for task in dict.fromkeys(planned):
        if task not in counts:
            current.append({"domain": task[0], "task_id": task[1]})

    seen = Counter()
    for row in current:
        task = domain, task_id = key(row)
        seen[task] += 1
        entry = extras.pop((task, seen[task]), {})
        metadata = dict(row)
        for field in ("blocked", "infeasible", "evaluator_exception"):
            if field in entry:
                if type(entry[field]) is not bool:
                    raise ValueError("invalid flag")
                if field == "infeasible" or entry[field]:
                    metadata[field] = entry[field]
        score, state, exception = evaluation(metadata)
        trace, inferred, first = "not_run", None, None
        if counts[task]:
            default = f"{domain}_{task_id}/trace.jsonl" if counts[task] == 1 else None
            trace, inferred, first = inspect_trace(results.parent, entry.get("trace", default))
        elif state != "blocked":
            state = "untested"
        terminal = next((v.upper() for v in (row.get("terminal"), row.get("terminal_state"),
                                             row.get("status"), entry.get("terminal"), inferred)
                         if isinstance(v, str) and v.upper() in TERMINALS), None)
        if terminal is None and state == "evaluated" and row.get("steps") == row.get("max_steps", 50):
            terminal = "MAX_STEPS"
        axes = compare(entry, evidence.parent if evidence else results.parent)
        label = delta = None
        if state == "evaluated":
            label = decision(terminal, score, metadata.get("infeasible"))
            if task in best:
                delta = score - best[task]
        if not first and state not in ("untested", "blocked"):
            mismatches = [axis for axis in AXES if axes[axis] == "mismatch"]
            if mismatches:
                first = {"kind": "final_output", "axes": mismatches}
            elif state != "evaluated":
                first = {"kind": state}
            elif score < 1:
                first = {"kind": "non_full_score"}
        result = dict(suite=suite, version=version, domain=domain, task_id=task_id,
                      attempt=seen[task] if counts[task] else None, terminal=terminal, trace=trace,
                      state=state, score=score, evaluator_exception=exception, decision=label,
                      prior_best=best.get(task), delta=delta, checks=axes, first_divergence=first)
        if "checkpoints" in entry:
            paths = entry["checkpoints"]
            if not isinstance(paths, dict) or set(paths) != {"initial", "final", "scored"}:
                raise ValueError("expected initial, final and scored checkpoints")
            result["checkpoints"] = {
                f"{start}_to_{end}": file_checks(evidence.parent, paths[start], paths[end], include_bytes=True)
                for start, end in (("initial", "final"), ("final", "scored"))
            }
        yield result
    if extras:
        raise ValueError("unmatched evidence")


def convergence(results, suite, version, prior, manifest, evidence=None):
    """Measure the change in open tasks, not the number of successful commands."""
    records = list(report(results, suite, version, prior, manifest, evidence, strict=True))
    changes = {"new_full": [], "partial_gain": [], "regression": [], "no_valid_prior": []}
    scores = Counter()
    for row in records:
        if row["state"] != "evaluated":
            continue
        score, delta = row["score"], row["delta"]
        if score == 1:
            group = "new_full"
        else:
            scores["partial" if score else "zero"] += 1
            if delta == 0:
                continue
            if delta is None:
                group = "no_valid_prior"
            else:
                group = "partial_gain" if delta > 0 else "regression"
        changes[group].append({k: row[k] for k in ("domain", "task_id", "prior_best", "score")})

    return dict(suite=suite, version=version, planned=len(records),
                recorded=sum(r["attempt"] is not None for r in records),
                states=Counter(r["state"] for r in records),
                zero=scores["zero"], partial=scores["partial"],
                remaining=len(records) - len(changes["new_full"]), **changes)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("--suite", required=True, choices=("osworld", "waa"))
    parser.add_argument("--version", required=True)
    parser.add_argument("--prior", type=Path, action="append", default=[])
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--evidence", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path)
    mode.add_argument("--convergence", action="store_true",
                      help="Print a strict per-build summary against the frozen unfinished set")
    args = vars(parser.parse_args())
    output = args.pop("output")
    summarize = args.pop("convergence")
    try:
        if summarize:
            print(json.dumps(convergence(**args), allow_nan=False))
            return
        records = list(report(**args))
        with open(output, "x", encoding="utf-8",
                  opener=lambda path, flags: os.open(path, flags, 0o600)) as stream:
            for record in records:
                print(json.dumps(record, allow_nan=False), file=stream)
    except CohortError as exc:
        parser.error(str(exc))
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        parser.error("check input schemas, paths and permissions; output must be new")


if __name__ == "__main__":
    main()
