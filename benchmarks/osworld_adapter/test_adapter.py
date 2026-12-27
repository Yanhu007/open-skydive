"""Unit tests for the OSWorld / OSWorld 2.0 / WAA Python adapter."""

import json
import sys
import unittest
from unittest.mock import Mock, patch

from skydive_osworld_agent import (
    FRAME_CONTROL_JSON,
    FRAME_SCREEN_WEBP,
    OpenSkydiveOSWorldAgent,
    SkyLinkV1Codec,
    dsl_command_to_pyautogui,
)


class TestOSWorldAdapter(unittest.TestCase):
    def test_interruption_never_releases_or_replays_a_partial_batch(self):
        command = SkyLinkV1Codec.encode_control_json({
            "type": "computer.commands", "batch_seq": 1,
            "updates": [{"op": "ready", "id": "partial", "command": {"kind": "done"}}],
        })
        for end in ({"type": "error", "message": "private detail"},
                    {"type": "session.closed"}, ConnectionError("disconnected")):
            with self.subTest(end=type(end).__name__):
                agent = OpenSkydiveOSWorldAgent()
                ws = agent._ws = Mock()
                ws.recv.side_effect = [command, end if isinstance(end, Exception)
                                       else SkyLinkV1Codec.encode_control_json(end)]
                with self.assertRaises((RuntimeError, ConnectionError)) as raised:
                    agent.predict("goal", {})
                self.assertNotIn("private", str(raised.exception))
                self.assertEqual(agent.last_command_ids, [])
                env = Mock()
                with self.assertRaisesRegex(RuntimeError, "interrupted"):
                    agent.execute_batch(env, {}, ["DONE"], {})
                env.step.assert_not_called()
                with self.assertRaisesRegex(RuntimeError, "interrupted"):
                    agent.predict("goal", {})
                ws.send.assert_called_once()
                agent.reset()
                agent._ws = Mock()
                agent._ws.recv.return_value = SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame"})
                self.assertEqual(agent.predict("different task", {})[1], ["WAIT"])

    def test_model_mismatch_stops_before_submitting_screens_or_goals(self):
        ws = Mock()
        ws.recv.return_value = SkyLinkV1Codec.encode_control_json(
            {"type": "session.created", "model": "unexpected"}
        )
        module = Mock()
        module.connect.return_value = ws
        agent = OpenSkydiveOSWorldAgent(expected_model="candidate")
        with patch.dict(sys.modules, {"websockets.sync.client": module}), \
                self.assertRaisesRegex(RuntimeError, "model differs"):
            agent.predict("goal", {"screenshot": b"frame"})
        ws.send.assert_not_called()
        ws.close.assert_called_once()
        self.assertIsNone(agent._ws)

    def test_advertised_budget_limits_observations_not_model_calls(self):
        agent = OpenSkydiveOSWorldAgent(max_steps=100, expected_model="candidate")
        calls = [{"role": "actor", "effort": "low"}, {"role": "completion", "effort": "high"},
                 {"role": "actor", "effort": "medium"}]
        ws = Mock()
        ws.recv.side_effect = [
            SkyLinkV1Codec.encode_control_json({"type": "session.created", "model": "candidate"}),
            SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame", "model_calls": calls}),
            *[SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame"})] * 99,
        ]
        module = Mock()
        module.connect.return_value = ws
        env = Mock()
        env.step.return_value = ({}, 0, False, {})
        first = {}
        with patch.dict(sys.modules, {"websockets.sync.client": module}):
            for step in range(agent.max_steps):
                _, actions = agent.predict("goal", {})
                trace = {} if step else first
                agent.execute_batch(env, {}, actions, trace)
            with self.assertRaisesRegex(RuntimeError, "budget exhausted"):
                agent.predict("goal", {})
        self.assertEqual(ws.send.call_count, 100)
        goal = json.loads(SkyLinkV1Codec.decode_envelope(ws.send.call_args_list[0].args[0])[2])
        self.assertEqual(goal["max_steps"], 100)
        self.assertEqual(first["model_calls"], calls)
        self.assertEqual(first["server_model"], "candidate")
        self.assertEqual(trace["model_calls"], [])
        agent.reset()
        self.assertIsNone(agent.server_model)

    def test_x11_paste_uses_focused_window_class_and_serves_gtk_before_and_after(self):
        text = "深圳 '福田区' ☕"
        for app, keys in [("Gnome-terminal", ("ctrl", "shift", "v")), ("Editor", ("ctrl", "v"))]:
            with self.subTest(app=app):
                keyboard = Mock()
                self.run_gtk_input(keyboard, text, app)
                keyboard.hotkey.assert_called_once_with(*keys)

    def run_gtk_input(self, keyboard, text, app, *, lost=False, stale=False, requested=True, moved=False):
        command = dsl_command_to_pyautogui({"kind": "text", "content": text})
        display, gtk, gdk, glib = Mock(), Mock(), Mock(), Mock()
        connection = display.Display.return_value
        child = Mock()
        child.get_wm_class.return_value = None
        child.query_tree.return_value.parent.get_wm_class.return_value = ("app", app)
        connection.get_input_focus.side_effect = [
            Mock(focus=child), Mock(focus=Mock() if lost else child), Mock(focus=Mock() if moved else child),
        ]
        owner = gtk.Invisible.return_value
        gdk.selection_owner_get.return_value = Mock() if stale else owner.get_window()
        data = Mock()
        calls = []

        def serve():
            # Clipboard managers may prefetch text before the actual paste.
            calls.append(keyboard.hotkey.called)
            if not keyboard.hotkey.called or requested:
                owner.connect.call_args.args[1](owner, data, 0, 0)
                data.set_text.assert_called_with(text, -1)

        glib.MainLoop.return_value.run.side_effect = serve
        with patch("shutil.which", return_value=None), patch.dict("sys.modules", {
            "Xlib": Mock(), "Xlib.display": display, "gi": Mock(),
            "gi.repository": Mock(Gtk=gtk, Gdk=gdk, GLib=glib),
        }):
            try:
                exec(command, {"pyautogui": keyboard})
            finally:
                owner.destroy.assert_called_once()
                connection.close.assert_called_once()
        self.assertEqual(calls, [False, True])

    def test_unstable_or_unrequested_paste_cannot_release_dependent_enter(self):
        for option, reason in [("lost", "paste_focus_changed"), ("stale", "clipboard_write_failed"),
                               ("requested", "paste_unconfirmed"), ("moved", "paste_unconfirmed")]:
            with self.subTest(option=option):
                keyboard = Mock()
                with self.assertRaisesRegex(RuntimeError, reason):
                    self.run_gtk_input(keyboard, "输入", "Editor", **{option: option != "requested"})
                self.assertEqual(keyboard.hotkey.call_count, int(option in ("requested", "moved")))

        agent = OpenSkydiveOSWorldAgent()
        agent.last_command_ids = agent._last_command_ids = ["text", "enter"]
        env = Mock()
        env.controller.execute_python_command = Mock(return_value={
            "returncode": 1, "error": "private input\nRuntimeError: paste_unconfirmed",
        })

        def step(action, pause):
            env.controller.execute_python_command(action)
            return {"screenshot": b"fresh"}, 0, False, {}

        env.step.side_effect = step
        trace = {}
        text = dsl_command_to_pyautogui({"kind": "text", "content": "输入"})
        agent.execute_batch(env, {}, [text, "pyautogui.press('enter')"], trace)
        env.step.assert_called_once()
        self.assertEqual([o["state"] for o in trace["outcomes"]], ["unknown", "skipped"])
        self.assertNotIn("private input", str(agent._recorded_outcomes))
        self.assertFalse(agent._recorded_outcomes["text"]["ok"])

    def test_long_literals_preserve_quotes_and_explicit_field_boundaries(self):
        text = "aB'\"\\!?" * 30
        for platform in ("windows", "linux"):
            keyboard = Mock()
            command = dsl_command_to_pyautogui(
                {"kind": "text", "content": text + "\tend\n"}, target_os=platform,
            )
            exec(command, {"pyautogui": keyboard})
            inserted = "".join(c.args[0] if c[0] == "write" else {"tab": "\t", "enter": "\n"}[c.args[0]]
                               for c in keyboard.method_calls)
            self.assertEqual(inserted, text + "\tend\n")
            *bulk, short = keyboard.write.call_args_list
            self.assertTrue(all(c.kwargs["interval"] < short.kwargs["interval"] for c in bulk))

    def test_guest_receipts_stop_at_failed_or_unknown_execution(self):
        for reply, state in [
            ({"status": "success", "returncode": 1}, "failed"),
            (None, "unknown"),
            ({"status": "success"}, "unknown"),
        ]:
            agent = OpenSkydiveOSWorldAgent()
            agent.last_command_ids = agent._last_command_ids = ["a", "b", "c"]
            env = Mock()
            execute = Mock(side_effect=[{"status": "success", "returncode": 0}, reply])
            env.controller.execute_python_command = execute

            def step(action, pause):
                env.controller.execute_python_command(action)
                return {"screenshot": b"fresh"}, 0, False, {}

            env.step.side_effect = step
            trace = {}
            obs, done = agent.execute_batch(env, {}, ["first", "second", "third"], trace)
            self.assertFalse(done)
            self.assertEqual(obs["screenshot"], b"fresh")
            self.assertEqual([o["state"] for o in trace["outcomes"]], ["executed", state, "skipped"])
            self.assertEqual(execute.call_count, 2)
            self.assertIs(env.controller.execute_python_command, execute)
            self.assertFalse(agent._recorded_outcomes["b"]["ok"])
            self.assertNotIn("c", agent._recorded_outcomes)

    def test_missing_receipt_never_reports_success(self):
        agent = OpenSkydiveOSWorldAgent()
        agent._ws = Mock()
        agent._ws.recv.return_value = SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame"})
        agent._goal_submitted = True
        agent._last_command_ids = ["a", "b"]
        agent.record_action_outcome(0, True, 23)
        agent.predict("test", {})
        data = SkyLinkV1Codec.decode_envelope(agent._ws.send.call_args.args[0])[2]
        a, b = json.loads(data)["results"]
        self.assertTrue(a["ok"])
        self.assertFalse(b["ok"])
        self.assertIn("missing_guest_receipt", b["error"])

    def test_guard_decisions_reach_the_matching_trace_only(self):
        agent = OpenSkydiveOSWorldAgent()
        agent._ws = Mock()
        signals = ["incomplete", "terminal_held", "recovery_action"]
        agent._ws.recv.side_effect = [
            SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame", "outcome_signals": signals}),
            SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame"}),
        ]
        env = Mock()
        env.step.return_value = ({}, 0, False, {})
        first = {}
        for trace in (first, {}):
            _, actions = agent.predict("test", {})
            agent.execute_batch(env, {}, actions, trace)
        self.assertEqual(first["outcome_signals"], signals)
        self.assertEqual(trace["outcome_signals"], [])

    def test_skylink_envelope_roundtrip(self) -> None:
        raw = SkyLinkV1Codec.encode_control_json({"type": "session.pause"}, priority=True)
        ftype, flags, payload = SkyLinkV1Codec.decode_envelope(raw)
        self.assertEqual(ftype, FRAME_CONTROL_JSON)
        self.assertEqual(flags, 0x02)
        self.assertIn(b"session.pause", payload)

        frame = SkyLinkV1Codec.encode_screen_frame(b"RIFF\x00\x00\x00\x00WEBP", 1920, 1080)
        ftype2, _, payload2 = SkyLinkV1Codec.decode_envelope(frame)
        self.assertEqual(ftype2, FRAME_SCREEN_WEBP)
        self.assertTrue(payload2.endswith(b"WEBP"))

    def test_dsl_command_to_pyautogui_translations(self) -> None:
        self.assertEqual(
            dsl_command_to_pyautogui(
                {"kind": "click", "button": "left", "point": {"x": 500, "y": 500}},
                1920,
                1080,
            ),
            "pyautogui.click(960, 540)",
        )
        self.assertIn(
            "pyautogui.hotkey('win', 'r')",
            dsl_command_to_pyautogui(
                {"kind": "hotkey", "keys": ["win", "r"]},
                1920,
                1080,
            ),
        )
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "done", "summary": "ok"}),
            "DONE",
        )
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "fail", "reason": "impossible"}),
            "FAIL",
        )
        # Multi-line text must split on newlines and tabs into write + press('enter'/'tab').
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "text", "content": "line1\nline2"}),
            "pyautogui.write('line1', interval=0.01); pyautogui.press('enter'); pyautogui.write('line2', interval=0.01)",
        )
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "text", "content": "A\t=SUM(B2:B5)"}),
            "pyautogui.write('A', interval=0.01); pyautogui.press('tab'); pyautogui.write('=SUM(B2:B5)', interval=0.01)",
        )
        # Non-ASCII / CJK / typographic characters must NOT use pyautogui.write (which drops them).
        cjk_linux = dsl_command_to_pyautogui({"kind": "text", "content": "深圳 福田区"}, target_os="linux") or ""
        self.assertNotIn("pyautogui.write(", cjk_linux)
        self.assertIn("xclip", cjk_linux)
        self.assertIn("clipboard_write_failed", cjk_linux)
        self.assertIn("深圳 福田区", cjk_linux)
        cjk_win = dsl_command_to_pyautogui({"kind": "text", "content": "Let’s go"}, target_os="windows") or ""
        self.assertNotIn("pyautogui.write(", cjk_win)
        self.assertIn("Set-Clipboard", cjk_win)
        self.assertIn("clipboard_write_failed", cjk_win)
        self.assertIn("Let’s go", cjk_win)
        # Scroll must preserve horizontal dx via hscroll.
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "scroll", "dy": 0, "dx": 4}),
            "pyautogui.hscroll(4)",
        )
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "scroll", "dy": -3, "dx": 2}),
            "pyautogui.scroll(-3); pyautogui.hscroll(2)",
        )
        # Press with '+' chord must translate to hotkey.
        self.assertIn("pyautogui.hotkey('win', 'r')",
                      dsl_command_to_pyautogui({"kind": "press", "key": "win+r"}))
        # open_app and open_uri translate into OS-appropriate launch sequences.
        self.assertIn(
            "pyautogui.hotkey('win', 'r')",
            dsl_command_to_pyautogui({"kind": "open_app", "target": "notepad"}, target_os="windows") or "",
        )
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "open_app", "target": "terminal"}, target_os="linux"),
            "pyautogui.hotkey('ctrl', 'alt', 't'); time.sleep(0.800)",
        )
        self.assertIn(
            "pyautogui.hotkey('ctrl', 'l')",
            dsl_command_to_pyautogui({"kind": "open_uri", "uri": "https://example.com"}, target_os="linux") or "",
        )
        # Overlay annotations must return None (no OS mutation).
        self.assertIsNone(
            dsl_command_to_pyautogui({"kind": "circle", "center": {"x": 100, "y": 100}, "radius": 20})
        )
        # Out-of-bounds raw pixel coordinates must be rejected.
        with self.assertRaises(ValueError):
            dsl_command_to_pyautogui(
                {"kind": "click", "button": "left", "point": {"x": 1062, "y": 881}}
            )

    def test_unknown_chord_is_not_executed_and_cancels_dependent_input(self):
        agent = OpenSkydiveOSWorldAgent()
        agent.last_command_ids = agent._last_command_ids = ["first", "second"]
        keyboard = Mock()
        keyboard.isValidKey.side_effect = lambda k: k in {"ctrl", "shift", "end", "down"}
        cmd = dsl_command_to_pyautogui({"kind": "hotkey", "keys": ["ctrl", "EndInspect"]})
        env = Mock()

        def execute(command):
            try:
                exec(command, {"pyautogui": keyboard})
            except ValueError as exc:
                return {"status": "success", "returncode": 1, "error": f"ValueError: {exc}"}
            return {"status": "success", "returncode": 0}

        env.controller.execute_python_command = execute

        def step(action, pause):
            env.controller.execute_python_command(action)
            return {"screenshot": b"fresh"}, 0, False, {}

        env.step.side_effect = step
        trace = {}
        agent.execute_batch(env, {}, [cmd, "pyautogui.press('enter')"], trace)
        self.assertEqual([o["state"] for o in trace["outcomes"]], ["failed", "skipped"])
        self.assertIn("unsupported_keyboard_key", agent._recorded_outcomes["first"]["error"])
        keyboard.hotkey.assert_not_called()
        keyboard.press.assert_not_called()
        valid = dsl_command_to_pyautogui({"kind": "press", "key": "control+shift+ArrowDown"})
        self.assertEqual(execute(valid)["returncode"], 0)
        keyboard.hotkey.assert_called_once_with("ctrl", "shift", "down")

    def test_agent_recovers_from_oob_batch_without_crashing(self) -> None:
        class FakeWs:
            def __init__(self) -> None:
                self.sent = []
                self.incoming = [
                    SkyLinkV1Codec.encode_control_json(
                        {
                            "type": "computer.commands",
                            "batch_seq": 1,
                            "updates": [
                                {
                                    "id": "cmd-1",
                                    "op": "ready",
                                    "command": {
                                        "kind": "click",
                                        "button": "left",
                                        "point": {"x": 1528, "y": 673},
                                    },
                                },
                                {
                                    "id": "cmd-2",
                                    "op": "ready",
                                    "command": {"kind": "text", "content": "should-not-run"},
                                },
                            ],
                        }
                    ),
                    SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame", "frame_id": 1}),
                    SkyLinkV1Codec.encode_control_json(
                        {
                            "type": "computer.commands",
                            "batch_seq": 2,
                            "updates": [
                                {
                                    "id": "cmd-3",
                                    "op": "ready",
                                    "command": {"kind": "done", "summary": "recovered"},
                                }
                            ],
                        }
                    ),
                    SkyLinkV1Codec.encode_control_json({"type": "telemetry.frame", "frame_id": 2}),
                ]

            def send(self, data: bytes) -> None:
                self.sent.append(data)

            def recv(self) -> bytes:
                return self.incoming.pop(0)

            def close(self) -> None:
                pass

        agent = OpenSkydiveOSWorldAgent()
        fake = FakeWs()
        agent._ws = fake

        _, actions1 = agent.predict("test goal", {"screenshot": b"RIFF\x00\x00\x00\x00WEBP"})
        self.assertEqual(actions1, ["WAIT"])
        self.assertIsNotNone(agent._pending_batch_error)

        _, actions2 = agent.predict("test goal", {"screenshot": b"RIFF\x00\x00\x00\x00WEBP"})
        self.assertEqual(actions2, ["DONE"])
        self.assertIsNone(agent._pending_batch_error)
        # Verify the second turn reported ok=False with an OOB error message.
        last_ctrl = [
            SkyLinkV1Codec.decode_envelope(m)[2].decode("utf-8")
            for m in fake.sent
            if SkyLinkV1Codec.decode_envelope(m)[0] == FRAME_CONTROL_JSON
        ][-1]
        self.assertIn('"ok":false', last_ctrl)
        self.assertIn("normalized [0, 1000]", last_ctrl)

    def test_agent_flags_unsupported_focus_app_and_stuck_loops(self) -> None:
        class FakeWs:
            def __init__(self, turns: list) -> None:
                self.sent = []
                self.incoming = []
                for idx, cmds in enumerate(turns, start=1):
                    self.incoming.append(
                        SkyLinkV1Codec.encode_control_json(
                            {
                                "type": "computer.commands",
                                "batch_seq": idx,
                                "updates": [
                                    {"id": f"cmd-{idx}", "op": "ready", "command": c}
                                    for c in cmds
                                ],
                            }
                        )
                    )
                    self.incoming.append(
                        SkyLinkV1Codec.encode_control_json(
                            {"type": "telemetry.frame", "frame_id": idx}
                        )
                    )

            def send(self, data: bytes) -> None:
                self.sent.append(data)

            def recv(self) -> bytes:
                return self.incoming.pop(0)

            def close(self) -> None:
                pass

        # 1. focus_app and sandbox confirm must set _pending_batch_error rather than silent ok.
        agent = OpenSkydiveOSWorldAgent(target_os="windows", auto_approve_sandbox=True)
        agent._ws = FakeWs(
            [
                [{"kind": "focus_app", "title": "Calc"}],
                [{"kind": "confirm", "reason": "show desktop"}],
            ]
        )
        _, actions = agent.predict("goal", {"screenshot": b"RIFF\x00\x00\x00\x00WEBP"})
        self.assertEqual(actions, ["WAIT"])
        self.assertIn("focus_app", agent._pending_batch_error or "")
        _, actions_c = agent.predict("goal", {"screenshot": b"RIFF\x00\x00\x00\x00WEBP"})
        self.assertEqual(actions_c, ["WAIT"])
        self.assertIn("confirm", agent._pending_batch_error or "")

        # 2. Repeating the exact same action 3 times must trigger stuck_loop feedback.
        agent2 = OpenSkydiveOSWorldAgent(target_os="linux")
        click = {"kind": "click", "button": "left", "point": {"x": 500, "y": 500}}
        agent2._ws = FakeWs([[click], [click], [click]])
        for _ in range(2):
            agent2.predict("goal", {"screenshot": b"RIFF\x00\x00\x00\x00WEBP"})
            self.assertIsNone(agent2._pending_batch_error)
        agent2.predict("goal", {"screenshot": b"RIFF\x00\x00\x00\x00WEBP"})
        self.assertIn("stuck_loop", agent2._pending_batch_error or "")


if __name__ == "__main__":
    unittest.main()
