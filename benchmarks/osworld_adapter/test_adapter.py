"""Unit tests for the OSWorld / OSWorld 2.0 / WAA Python adapter."""

import unittest

from skydive_osworld_agent import (
    FRAME_CONTROL_JSON,
    FRAME_SCREEN_WEBP,
    OpenSkydiveOSWorldAgent,
    SkyLinkV1Codec,
    dsl_command_to_pyautogui,
)


class TestOSWorldAdapter(unittest.TestCase):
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
        self.assertEqual(
            dsl_command_to_pyautogui(
                {"kind": "hotkey", "keys": ["win", "r"]},
                1920,
                1080,
            ),
            "pyautogui.hotkey('win', 'r')",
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
        self.assertIn("xdotool", cjk_linux)
        self.assertIn("深圳 福田区", cjk_linux)
        cjk_win = dsl_command_to_pyautogui({"kind": "text", "content": "Let’s go"}, target_os="windows") or ""
        self.assertNotIn("pyautogui.write(", cjk_win)
        self.assertIn("Set-Clipboard", cjk_win)
        self.assertIn("Let’s go", cjk_win)
        # Press with '+' chord must translate to hotkey.
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "press", "key": "win+r"}),
            "pyautogui.hotkey('win', 'r')",
        )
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
