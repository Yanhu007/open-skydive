"""Unit tests for the OSWorld / OSWorld 2.0 / WAA Python adapter."""

import unittest

from skydive_osworld_agent import (
    FRAME_CONTROL_JSON,
    FRAME_SCREEN_WEBP,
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
        # Overlay annotations must return None (no OS mutation).
        self.assertIsNone(
            dsl_command_to_pyautogui({"kind": "circle", "center": {"x": 100, "y": 100}, "radius": 20})
        )
        # Out-of-bounds raw pixel coordinates must be rejected.
        with self.assertRaises(ValueError):
            dsl_command_to_pyautogui(
                {"kind": "click", "button": "left", "point": {"x": 1062, "y": 881}}
            )


if __name__ == "__main__":
    unittest.main()
