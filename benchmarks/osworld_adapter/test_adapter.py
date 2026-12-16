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
        # Multi-line text must split on newlines into write + press('enter') for X11 reliability.
        self.assertEqual(
            dsl_command_to_pyautogui({"kind": "text", "content": "line1\nline2"}),
            "pyautogui.write('line1', interval=0.01); pyautogui.press('enter'); pyautogui.write('line2', interval=0.01)",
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


if __name__ == "__main__":
    unittest.main()
