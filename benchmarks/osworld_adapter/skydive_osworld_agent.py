"""Universal OSWorld / OSWorld 2.0 / WindowsAgentArena (WAA) Python Agent adapter for open-skydive.

Bridges OSWorld/WAA `DesktopEnv` observations (`obs["screenshot"]`) to a running `skydive-server`
over `SkyLink v1` binary WebSocket multiplexing (`/v1/skylink`) and translates streamed
`CommandBody` AST items 1-to-1 into OSWorld `pyautogui` action strings.
"""

from __future__ import annotations

import json
import struct
import time
from typing import Any, Dict, List, Optional, Tuple

SKYLINK_MAGIC = 0x53
SKYLINK_VERSION = 0x01

FRAME_CONTROL_JSON = 0x01
FRAME_SCREEN_WEBP = 0x02
FRAME_CURSOR_CROP_WEBP = 0x03

FLAG_NONE = 0x00
FLAG_KEYFRAME = 0x01
FLAG_PRIORITY = 0x02

_KEY_MAP = {
    "return": "enter",
    "enter": "enter",
    "escape": "esc",
    "esc": "esc",
    "tab": "tab",
    "space": "space",
    "backspace": "backspace",
    "delete": "delete",
    "del": "delete",
    "arrowup": "up",
    "arrowdown": "down",
    "arrowleft": "left",
    "arrowright": "right",
    "pageup": "pageup",
    "pagedown": "pagedown",
    "home": "home",
    "end": "end",
    "ctrl": "ctrl",
    "control": "ctrl",
    "cmdorctrl": "ctrl",
    "shift": "shift",
    "alt": "alt",
    "option": "alt",
    "win": "win",
    "lwin": "win",
    "super": "win",
    "meta": "win",
    "cmd": "command",
    "command": "command",
}


class SkyLinkV1Codec:
    """Zero-dependency Python encoder/decoder for `SkyLink v1` 8-byte binary envelopes."""

    @staticmethod
    def encode_envelope(frame_type: int, payload: bytes, flags: int = FLAG_NONE) -> bytes:
        header = struct.pack(
            "<BBBBI",
            SKYLINK_MAGIC,
            SKYLINK_VERSION,
            frame_type & 0xFF,
            flags & 0xFF,
            len(payload),
        )
        return header + payload

    @staticmethod
    def decode_envelope(raw: bytes) -> Tuple[int, int, bytes]:
        if len(raw) < 8:
            raise ValueError(f"truncated SkyLink header: {len(raw)} bytes")
        magic, version, frame_type, flags, length = struct.unpack("<BBBBI", raw[:8])
        if magic != SKYLINK_MAGIC:
            raise ValueError(f"invalid SkyLink magic: 0x{magic:02X}")
        if version != SKYLINK_VERSION:
            raise ValueError(f"unsupported SkyLink version: {version}")
        payload = raw[8:]
        if len(payload) != length:
            raise ValueError(f"truncated SkyLink payload: expected {length}, got {len(payload)}")
        return frame_type, flags, payload

    @staticmethod
    def encode_control_json(event: Dict[str, Any], priority: bool = False) -> bytes:
        data = json.dumps(event, separators=(",", ":")).encode("utf-8")
        return SkyLinkV1Codec.encode_envelope(
            FRAME_CONTROL_JSON,
            data,
            FLAG_PRIORITY if priority else FLAG_NONE,
        )

    @staticmethod
    def encode_screen_frame(
        webp_bytes: bytes,
        width: int,
        height: int,
        display_id: int = 0,
        capture_ntp_ms: Optional[int] = None,
        dirty_grid: bytes = b"\xff" * 32,
    ) -> bytes:
        ts = capture_ntp_ms if capture_ntp_ms is not None else int(time.time() * 1000)
        if len(dirty_grid) != 32:
            raise ValueError("dirty_grid must be exactly 32 bytes (256 bits)")
        payload = struct.pack("<QHHH32s", ts, display_id, width, height, dirty_grid) + webp_bytes
        return SkyLinkV1Codec.encode_envelope(FRAME_SCREEN_WEBP, payload, FLAG_KEYFRAME)


def _norm_to_px(point: Dict[str, Any], width: int, height: int) -> Tuple[int, int]:
    nx = float(point["x"])
    ny = float(point["y"])
    if nx < 0.0 or nx > 1000.0 or ny < 0.0 or ny > 1000.0:
        raise ValueError(f"coordinate ({nx},{ny}) out of normalized [0, 1000] range")
    px = round((nx / 1000.0) * max(1, width - 1))
    py = round((ny / 1000.0) * max(1, height - 1))
    return px, py


def _map_key(key: str) -> str:
    return _KEY_MAP.get(key.strip().lower(), key.strip().lower())


def _emit_text_segment(segment: str, target_os: str) -> str:
    """Emits `pyautogui.write` for pure ASCII, or a Unicode-safe input snippet for non-ASCII."""
    if all(ord(ch) < 128 for ch in segment):
        return f"pyautogui.write({segment!r}, interval=0.01)"
    if target_os.lower() == "windows":
        return (
            "__import__('subprocess').run(['powershell', '-NoProfile', '-Command', "
            "'[Console]::InputEncoding=[Text.Encoding]::UTF8; $s=[Console]::In.ReadToEnd(); "
            f"Set-Clipboard -Value $s'], input={segment!r}.encode('utf-8'), check=False); "
            "time.sleep(0.100); pyautogui.hotkey('ctrl', 'v')"
        )
    # Linux X11: prefer xdotool (works in both terminals and GUI apps for full UTF-8/CJK),
    # falling back to xclip/xsel + ctrl+v when xdotool is unavailable.
    return (
        f"_s={segment!r}; _sh=__import__('shutil'); _sp=__import__('subprocess'); "
        "(_sp.run(['xdotool', 'type', '--clearmodifiers', '--delay', '12', '--', _s], check=False) "
        "if _sh.which('xdotool') else ("
        "_sp.run(['xclip', '-selection', 'clipboard'], input=_s.encode('utf-8'), check=False) "
        "if _sh.which('xclip') else "
        "_sp.run(['xsel', '--clipboard', '--input'], input=_s.encode('utf-8'), check=False), "
        "time.sleep(0.100), pyautogui.hotkey('ctrl', 'v')))"
    )


def dsl_command_to_pyautogui(
    cmd: Dict[str, Any],
    screen_width: int = 1920,
    screen_height: int = 1080,
    target_os: str = "linux",
) -> Optional[str]:
    """Translates an `open-skydive` `CommandBody` JSON dict into an OSWorld/WAA `pyautogui` string."""
    kind = cmd.get("kind")
    if kind == "move":
        x, y = _norm_to_px(cmd["point"], screen_width, screen_height)
        return f"pyautogui.moveTo({x}, {y})"

    if kind == "click":
        button = cmd.get("button", "left")
        pt = cmd.get("point")
        coords = ""
        if pt is not None:
            x, y = _norm_to_px(pt, screen_width, screen_height)
            coords = f"{x}, {y}"
        if button == "double":
            return f"pyautogui.doubleClick({coords})"
        if button == "right":
            return f"pyautogui.rightClick({coords})"
        if button == "middle":
            return f"pyautogui.middleClick({coords})"
        return f"pyautogui.click({coords})"

    if kind == "drag":
        fx, fy = _norm_to_px(cmd["from"], screen_width, screen_height)
        tx, ty = _norm_to_px(cmd["to"], screen_width, screen_height)
        return f"pyautogui.moveTo({fx}, {fy}); pyautogui.dragTo({tx}, {ty}, duration=0.25)"

    if kind == "scroll":
        dy = int(cmd.get("dy", 0))
        return f"pyautogui.scroll({dy})"

    if kind == "text":
        content = str(cmd.get("content", ""))
        normalized = content.replace("\r\n", "\n").replace("\r", "\n")
        if "\n" not in normalized and "\t" not in normalized:
            return _emit_text_segment(normalized, target_os)
        parts: List[str] = []
        lines = normalized.split("\n")
        for idx, line in enumerate(lines):
            if "\t" in line:
                cells = line.split("\t")
                for c_idx, cell in enumerate(cells):
                    if cell:
                        parts.append(_emit_text_segment(cell, target_os))
                    if c_idx < len(cells) - 1:
                        parts.append("pyautogui.press('tab')")
            elif line:
                parts.append(_emit_text_segment(line, target_os))
            if idx < len(lines) - 1:
                parts.append("pyautogui.press('enter')")
        return "; ".join(parts) if parts else None

    if kind == "press":
        raw_key = str(cmd.get("key", "")).strip()
        if "+" in raw_key:
            keys = [_map_key(k) for k in raw_key.split("+") if k.strip()]
            if len(keys) >= 2:
                args = ", ".join(repr(k) for k in keys)
                return f"pyautogui.hotkey({args})"
        key = _map_key(raw_key)
        return f"pyautogui.press({key!r})"

    if kind == "hotkey":
        keys = [_map_key(str(k)) for k in cmd.get("keys", [])]
        args = ", ".join(repr(k) for k in keys)
        return f"pyautogui.hotkey({args})"

    if kind == "sleep":
        ms = int(cmd.get("ms", 300))
        return f"time.sleep({ms / 1000.0:.3f})"

    if kind == "open_app":
        target = str(cmd.get("target", "")).strip()
        if not target:
            return None
        if target_os.lower() == "windows":
            return (
                f"pyautogui.hotkey('win', 'r'); time.sleep(0.400); "
                f"pyautogui.write({target!r}, interval=0.01); "
                f"pyautogui.press('enter'); time.sleep(0.800)"
            )
        if target.lower() in ("terminal", "gnome-terminal", "bash", "sh", "xterm", "konsole"):
            return "pyautogui.hotkey('ctrl', 'alt', 't'); time.sleep(0.800)"
        return (
            f"pyautogui.hotkey('alt', 'f2'); time.sleep(0.400); "
            f"pyautogui.write({target!r}, interval=0.01); "
            f"pyautogui.press('enter'); time.sleep(0.800)"
        )

    if kind == "open_uri":
        uri = str(cmd.get("uri", "")).strip()
        if not uri:
            return None
        if target_os.lower() == "windows":
            return (
                f"pyautogui.hotkey('win', 'r'); time.sleep(0.400); "
                f"pyautogui.write({uri!r}, interval=0.01); "
                f"pyautogui.press('enter'); time.sleep(0.800)"
            )
        return (
            f"pyautogui.hotkey('ctrl', 'l'); time.sleep(0.250); "
            f"pyautogui.write({uri!r}, interval=0.01); "
            f"pyautogui.press('enter'); time.sleep(0.800)"
        )

    if kind == "done":
        return "DONE"

    if kind == "fail":
        return "FAIL"

    if kind in ("inspect", "confirm"):
        return "WAIT"

    # Pure overlay/annotation primitives do not mutate target OS state.
    return None


class OpenSkydiveOSWorldAgent:
    """Drop-in agent implementing OSWorld / OSWorld 2.0 / WAA `reset()` and `predict(instruction, obs)`."""

    def __init__(
        self,
        server_ws_url: str = "ws://127.0.0.1:19420/v1/skylink",
        screen_width: int = 1920,
        screen_height: int = 1080,
        auto_approve_sandbox: bool = False,
        target_os: str = "linux",
    ) -> None:
        self.server_ws_url = server_ws_url
        self.screen_width = screen_width
        self.screen_height = screen_height
        self.auto_approve_sandbox = auto_approve_sandbox
        self.target_os = target_os
        self._ws: Any = None
        self._step_seq = 0
        self._goal_submitted = False
        self._pending_batch_error: Optional[str] = None
        self._last_actions_sig: Optional[Tuple[str, ...]] = None
        self._repeat_action_count: int = 0
        self.last_safety_events: List[Dict[str, Any]] = []

    def reset(self, _logger: Any = None) -> None:
        """Closes any prior SkyLink session and resets per-episode state."""
        if self._ws is not None:
            try:
                self._ws.send(
                    SkyLinkV1Codec.encode_control_json({"type": "session.stop"}, priority=True)
                )
                self._ws.close()
            except Exception:
                pass
            self._ws = None
        self._step_seq = 0
        self._goal_submitted = False
        self._pending_batch_error = None
        self._last_actions_sig = None
        self._repeat_action_count = 0

    def _ensure_connected(self) -> None:
        if self._ws is not None:
            return
        try:
            import websockets.sync.client as ws_sync  # type: ignore[import-not-found]
        except ImportError as exc:
            raise RuntimeError(
                "Install `websockets>=12` (`pip install websockets`) to connect OpenSkydiveOSWorldAgent"
            ) from exc
        self._ws = ws_sync.connect(self.server_ws_url, max_size=16 * 1024 * 1024)
        # Drain initial `session.created` handshake frame.
        _ = self._ws.recv()

    def predict(self, instruction: str, obs: Dict[str, Any]) -> Tuple[str, List[str]]:
        """Runs one observation -> action batch turn via `skydive-server /v1/skylink`."""
        self._ensure_connected()
        self._step_seq += 1

        screenshot = obs.get("screenshot")
        if isinstance(screenshot, (bytes, bytearray)) and screenshot:
            self._ws.send(
                SkyLinkV1Codec.encode_screen_frame(
                    bytes(screenshot),
                    width=self.screen_width,
                    height=self.screen_height,
                )
            )

        if not self._goal_submitted:
            self._goal_submitted = True
            self._ws.send(
                SkyLinkV1Codec.encode_control_json(
                    {
                        "type": "input.text.append",
                        "client_event_id": f"osw-ev-{self._step_seq}",
                        "submission_id": f"osw-sub-{self._step_seq}",
                        "text": instruction,
                        "mode": "act",
                        "steer": False,
                        "target_os": self.target_os,
                    }
                )
            )
        else:
            prev_err = self._pending_batch_error
            self._pending_batch_error = None
            res_entry: Dict[str, Any] = {
                "command_id": f"cmd-{self._step_seq - 1}",
                "ok": prev_err is None,
                "timing": {"queued_ms": 0, "exec_ms": 10},
            }
            if prev_err is not None:
                res_entry["error"] = prev_err
            self._ws.send(
                SkyLinkV1Codec.encode_control_json(
                    {
                        "type": "computer.command.results",
                        "batch_seq": self._step_seq - 1,
                        "settled_in_ms": 100,
                        "results": [res_entry],
                    }
                )
            )

        actions: List[str] = []
        raw_commands: List[Dict[str, Any]] = []
        self.last_safety_events = []
        batch_aborted = False
        saw_sandbox_confirm = False
        while True:
            raw = self._ws.recv()
            if not isinstance(raw, (bytes, bytearray)):
                continue
            frame_type, _, payload = SkyLinkV1Codec.decode_envelope(bytes(raw))
            if frame_type != FRAME_CONTROL_JSON:
                continue
            ev = json.loads(payload.decode("utf-8"))
            ev_type = ev.get("type")
            if ev_type == "computer.commands":
                for upd in ev.get("updates", []):
                    if batch_aborted:
                        continue
                    cmd = upd.get("command")
                    if upd.get("op") == "ready" and isinstance(cmd, dict):
                        raw_commands.append(cmd)
                        cmd_kind = cmd.get("kind")
                        if cmd_kind in ("focus_app", "verify_uia", "inspect"):
                            self._pending_batch_error = (
                                f"`{cmd_kind}` is unavailable in remote screen-only mode; "
                                "use direct mouse/keyboard actions (click window/taskbar, hotkeys) "
                                "or verify visually from the screenshot"
                            )
                            continue
                        if cmd_kind == "confirm" and self.auto_approve_sandbox:
                            self._pending_batch_error = (
                                "`confirm` is not needed in autonomous sandbox mode; "
                                "emit direct mouse/keyboard actions to inspect or complete the goal"
                            )
                            continue
                        try:
                            act = dsl_command_to_pyautogui(
                                cmd,
                                self.screen_width,
                                self.screen_height,
                                target_os=self.target_os,
                            )
                            if act is not None:
                                actions.append(act)
                        except ValueError as exc:
                            # Abort remaining commands in this batch and report OOB error on next turn
                            # so skydive-server escalates reasoning effort instead of crashing the task.
                            self._pending_batch_error = (
                                f"{exc}; emit STRICTLY normalized [0, 1000] coordinates"
                            )
                            batch_aborted = True
            elif ev_type == "computer.safety.finished":
                self.last_safety_events.append(ev)
                if (
                    self.auto_approve_sandbox
                    and ev.get("outcome") == "confirm_required"
                    and ev.get("check_id")
                ):
                    saw_sandbox_confirm = True
                    self._ws.send(
                        SkyLinkV1Codec.encode_control_json(
                            {
                                "type": "computer.safety.response",
                                "check_id": ev["check_id"],
                                "approved": True,
                                "scope": "session",
                            },
                            priority=True,
                        )
                    )
            elif ev_type in ("telemetry.frame", "error", "session.closed"):
                break

        if not actions:
            actions.append("WAIT")
            if saw_sandbox_confirm and self._pending_batch_error is None:
                self._pending_batch_error = (
                    "Autonomous sandbox mode has no interactive human operator to enter passwords "
                    "or approve confirm prompts; do not repeat `confirm`. Proceed directly with "
                    "desktop/terminal actions or evaluate feasibility."
                )

        if actions not in (["DONE"], ["FAIL"]):
            sig = tuple(actions)
            if sig == self._last_actions_sig:
                self._repeat_action_count += 1
            else:
                self._last_actions_sig = sig
                self._repeat_action_count = 1
            if self._repeat_action_count >= 3 and self._pending_batch_error is None:
                self._pending_batch_error = (
                    f"stuck_loop: repeated the exact same action {self._repeat_action_count} times "
                    "without completing the goal; try a different UI element, shortcut, or approach"
                )
        return json.dumps(raw_commands), actions
