"""Universal OSWorld / OSWorld 2.0 / WindowsAgentArena (WAA) Python Agent adapter for open-skydive.

Bridges OSWorld/WAA `DesktopEnv` observations (`obs["screenshot"]`) to a running `skydive-server`
over `SkyLink v1` binary WebSocket multiplexing (`/v1/skylink`) and translates streamed
`CommandBody` AST items 1-to-1 into OSWorld `pyautogui` action strings.
"""

from __future__ import annotations

import json
import re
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
    "plus": "+",
    "minus": "-",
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


def _key_action(keys: List[str]) -> str:
    """Validate the whole chord against the guest backend before pressing a modifier."""
    if not keys or any(not k for k in keys):
        raise ValueError("missing keyboard key")
    method = "press" if len(keys) == 1 else "hotkey"
    args = ", ".join(repr(k) for k in keys)
    return (
        f"all(pyautogui.isValidKey(_key) for _key in {keys!r}) or "
        "(_ for _ in ()).throw(ValueError('unsupported_keyboard_key')); "
        f"pyautogui.{method}({args})"
    )


# Runs inside the X11 guest. Only the text argument varies, never the program.
_LINUX_PASTE = """\
def _paste_text(value):
    import shutil, subprocess, time
    from Xlib.display import Display

    display = Display()
    try:
        focus = display.get_input_focus().focus
        if not getattr(focus, 'id', None):
            raise RuntimeError('paste_focus_unavailable')
        window = focus
        for _ in range(16):
            wm_class = window.get_wm_class()
            if wm_class or window == display.screen().root:
                break
            window = window.query_tree().parent
        # Ctrl+V quotes the next character in a terminal rather than pasting.
        terminals = ('gnome-terminal', 'gnome-terminal-server', 'org.gnome.console',
                     'xfce4-terminal', 'mate-terminal', 'konsole', 'tilix', 'terminator')
        terminal = any(name.casefold() in terminals for name in wm_class or ())

        def paste():
            if display.get_input_focus().focus != focus:
                raise RuntimeError('paste_focus_changed')
            pyautogui.hotkey(*(('ctrl', 'shift', 'v') if terminal else ('ctrl', 'v')))

        if shutil.which('xclip'):
            command = ['xclip', '-selection', 'clipboard']
        elif shutil.which('xsel'):
            command = ['xsel', '--clipboard', '--input']
        elif shutil.which('xdotool'):
            subprocess.run(['xdotool', 'type', '--clearmodifiers', '--delay', '12', '--', value], check=True)
            return
        else:
            command = None
        if command:
            if subprocess.run(command, input=value.encode('utf-8')).returncode:
                raise RuntimeError('clipboard_write_failed')
            time.sleep(0.100)
            paste()
            return

        import gi
        gi.require_version('Gdk', '3.0')
        gi.require_version('Gtk', '3.0')
        from gi.repository import Gdk, GLib, Gtk

        def serve(ms):
            loop = GLib.MainLoop()
            GLib.timeout_add(ms, loop.quit)
            loop.run()

        def supply(widget, data, info, stamp):
            nonlocal requested
            if data.set_text(value, -1):
                requested = True

        requested = False
        owner = Gtk.Invisible()
        try:
            owner.realize()
            owner.connect('selection-get', supply)
            selection = Gdk.SELECTION_CLIPBOARD
            for name in ('UTF8_STRING', 'text/plain;charset=utf-8', 'text/plain', 'STRING'):
                Gtk.selection_add_target(owner, selection, Gdk.Atom.intern(name, False), 0)
            if not Gtk.selection_owner_set(owner, selection, Gdk.CURRENT_TIME):
                raise RuntimeError('clipboard_write_failed')
            # Serve target discovery before the shortcut. A prefetch is not a paste.
            serve(150)
            if Gdk.selection_owner_get(selection) != owner.get_window():
                raise RuntimeError('clipboard_write_failed')
            requested = False
            paste()
            serve(500)
            if not requested or display.get_input_focus().focus != focus:
                raise RuntimeError('paste_unconfirmed')
        finally:
            owner.destroy()
    finally:
        display.close()

_paste_text(_s)
"""


def _emit_text_segment(segment: str, target_os: str) -> str:
    """Emits `pyautogui.write` for pure ASCII, or a checked Unicode-safe snippet for non-ASCII."""
    if segment.isascii():
        # Speed up long literals without changing clipboard contents or the
        # settlement wait between actions. Separators remain explicit keys.
        if len(segment) >= 160 and segment.isprintable():
            if target_os.lower() == "windows":
                # Short sleeps round up to a full system tick on Windows.
                # Keep PyAutoGUI's normal pause between bounded bursts.
                burst = 16
                return "; ".join(
                    f"pyautogui.write({segment[start:start + burst]!r}, interval=0)"
                    for start in range(0, len(segment), burst)
                )
            return f"pyautogui.write({segment!r}, interval=0.002)"
        return f"pyautogui.write({segment!r}, interval=0.01)"
    if target_os.lower() == "windows":
        return (
            "_r=__import__('subprocess').run(['powershell', '-NoProfile', '-Command', "
            "'[Console]::InputEncoding=[Text.Encoding]::UTF8; $s=[Console]::In.ReadToEnd(); "
            f"Set-Clipboard -Value $s'], input={segment!r}.encode('utf-8'), check=False); "
            "(_r.returncode == 0 or (_ for _ in ()).throw(RuntimeError('clipboard_write_failed'))); "
            "time.sleep(0.100); pyautogui.hotkey('ctrl', 'v')"
        )
    return f"_s={segment!r}; exec({_LINUX_PASTE!r})"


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
        dx = int(cmd.get("dx", 0))
        scroll_parts: List[str] = []
        if dy != 0 or dx == 0:
            scroll_parts.append(f"pyautogui.scroll({dy})")
        if dx != 0:
            scroll_parts.append(f"pyautogui.hscroll({dx})")
        return "; ".join(scroll_parts)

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
        if "+" in raw_key and raw_key != "+":
            return _key_action([_map_key(k) for k in raw_key.split("+")])
        return _key_action([_map_key(raw_key)])

    if kind == "hotkey":
        keys = [_map_key(str(k)) for k in cmd.get("keys", [])]
        if len(keys) < 2:
            raise ValueError("a keyboard shortcut requires multiple keys")
        return _key_action(keys)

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


def checked_guest_step(env: Any, action: str, outcome: Dict[str, Any]) -> Tuple[Any, bool]:
    """Observe the controller response discarded by synchronous DesktopEnv.step."""
    controller = env.controller
    execute = controller.execute_python_command
    outcome.update(state="unknown", ok=False)

    def measured(command: str) -> Any:
        start = time.monotonic()
        try:
            reply = execute(command)
        finally:
            outcome["exec_ms"] = int((time.monotonic() - start) * 1000)
        if isinstance(reply, dict) and type(reply.get("returncode")) is int:
            code = reply["returncode"]
            outcome["returncode"] = code
            if code != 0:
                error = str(reply.get("error", ""))
                if "unsupported_keyboard_key" in command and "ValueError: unsupported_keyboard_key" in error:
                    outcome.update(state="failed", error="unsupported_keyboard_key; no keys sent; use separate valid DSL lines")
                elif "_paste_text" in command and "RuntimeError: paste_unconfirmed" in error:
                    outcome.update(state="unknown", error="paste_unconfirmed; inspect the destination before retrying")
                elif "_paste_text" in command and "RuntimeError: paste_focus_" in error:
                    outcome.update(state="failed", error="paste_focus_lost; check the focused target before continuing")
                else:
                    outcome.update(state="failed", error=f"guest_exit_{code}; inspect partial effects")
            elif reply.get("status") == "success":
                outcome.update(state="executed", ok=True)
        return reply

    # Only wrap this instance during this action; reset and evaluator calls are unrelated.
    had_override = "execute_python_command" in vars(controller)
    controller.execute_python_command = measured
    try:
        obs, _, term, _ = env.step(action, pause=2.0)
    finally:
        if had_override:
            controller.execute_python_command = execute
        else:
            del controller.execute_python_command
    if outcome["state"] == "unknown":
        outcome["error"] = "guest_result_unknown; inspect the screen before retrying"
    return obs, term


class OpenSkydiveOSWorldAgent:
    """Drop-in agent implementing OSWorld / OSWorld 2.0 / WAA `reset()` and `predict(instruction, obs)`."""

    def __init__(
        self,
        server_ws_url: str = "ws://127.0.0.1:19420/v1/skylink",
        screen_width: int = 1920,
        screen_height: int = 1080,
        auto_approve_sandbox: bool = False,
        target_os: str = "linux",
        max_steps: int = 50,
        expected_model: Optional[str] = None,
    ) -> None:
        if type(max_steps) is not int or not 1 <= max_steps <= 0xFFFFFFFF:
            raise ValueError("max_steps must be a positive 32-bit integer")
        self.max_steps = max_steps
        self.expected_model = expected_model
        self.server_model: Optional[str] = None
        self.last_model_calls: List[Dict[str, str]] = []
        self.server_ws_url = server_ws_url
        self.screen_width = screen_width
        self.screen_height = screen_height
        self.auto_approve_sandbox = auto_approve_sandbox
        self.target_os = target_os
        self._ws: Any = None
        self._step_seq = 0
        self._goal_submitted = False
        self._pending_batch_error: Optional[str] = None
        self._last_batch_seq: int = 0
        self._last_command_ids: List[str] = []
        self._pending_command_results: List[Dict[str, Any]] = []
        self._recorded_outcomes: Dict[str, Dict[str, Any]] = {}
        self._last_settled_in_ms: int = 100
        self._last_actions_sig: Optional[Tuple[str, ...]] = None
        self._repeat_action_count: int = 0
        self.last_safety_events: List[Dict[str, Any]] = []
        self.last_command_ids: List[str] = []
        self.last_turn_status: str = "ok"
        self.last_outcome_signals: List[str] = []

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
            self.server_model = None
            self.last_model_calls = []
        self._step_seq = 0
        self._goal_submitted = False
        self._pending_batch_error = None
        self._last_batch_seq = 0
        self._last_command_ids = []
        self._pending_command_results = []
        self._recorded_outcomes = {}
        self._last_settled_in_ms = 100
        self._last_actions_sig = None
        self._repeat_action_count = 0
        self.last_command_ids = []
        self.last_turn_status = "ok"
        self.last_outcome_signals = []

    def record_action_outcome(
        self,
        action_index: int,
        ok: bool,
        exec_ms: int = 0,
        error: Optional[str] = None,
    ) -> None:
        """Records the real guest execution outcome for one action emitted by the last `predict()`."""
        if 0 <= action_index < len(self._last_command_ids):
            cmd_id = self._last_command_ids[action_index]
        else:
            # A local WAIT on an empty turn has no server command to acknowledge.
            if not self._last_command_ids and action_index == 0:
                return
            raise IndexError("action index outside the dispatched batch")
        entry: Dict[str, Any] = {
            "command_id": cmd_id,
            "ok": bool(ok),
            "timing": {"queued_ms": 0, "exec_ms": max(0, int(exec_ms))},
        }
        if error is not None:
            entry["error"] = str(error)
        self._recorded_outcomes[cmd_id] = entry

    def record_batch_settled(self, settled_in_ms: int) -> None:
        """Records the real wall-clock settlement duration (ms) for the last executed batch."""
        self._last_settled_in_ms = max(0, int(settled_in_ms))

    def execute_batch(self, env: Any, obs: Dict[str, Any], actions: List[str],
                      trace: Dict[str, Any], timeout: int = 0) -> Tuple[Dict[str, Any], bool]:
        """Run synchronously, retaining diagnostics even when the task must abort."""
        import signal

        self._require_settled_prediction()
        start = time.monotonic()
        outcomes = trace["outcomes"] = [
            {"idx": i, "state": "skipped", "ok": False}
            for i in range(len(actions))
        ]
        trace.update(actions=actions, turn_status=self.last_turn_status, safety=self.last_safety_events,
                     outcome_signals=self.last_outcome_signals, server_model=self.server_model,
                     max_steps=self.max_steps, model_calls=self.last_model_calls)
        try:
            for i, action in enumerate(actions):
                item = outcomes[i]
                if i < len(self.last_command_ids):
                    item["command_id"] = self.last_command_ids[i]
                if timeout:
                    signal.alarm(timeout)
                try:
                    if action in ("DONE", "FAIL", "WAIT"):
                        if action != "DONE":
                            obs, _, _, _ = env.step(action, pause=0.5 if action == "FAIL" else 1.5)
                        item.update(state="control", ok=True, kind=action)
                        return obs, action != "WAIT"
                    obs, term = checked_guest_step(env, action, item)
                    for _ in range(2):
                        if obs and obs.get("screenshot"):
                            break
                        obs, _, _, _ = env.step("WAIT", pause=1.5)
                    if not obs or not obs.get("screenshot"):
                        raise RuntimeError("guest screenshot lost during step")
                except Exception as exc:
                    item.update(step_error=type(exc).__name__)
                    raise
                finally:
                    if timeout:
                        signal.alarm(0)
                self.record_action_outcome(i, item["ok"], item.get("exec_ms", 0), item.get("error"))
                if term or not item["ok"]:
                    return obs, term
            return obs, False
        finally:
            trace["settled_in_ms"] = int((time.monotonic() - start) * 1000)
            self.record_batch_settled(trace["settled_in_ms"])

    def _ensure_connected(self) -> None:
        if self._ws is not None:
            return
        try:
            from websockets.sync.client import connect  # type: ignore[import-not-found]
        except ImportError as exc:
            raise RuntimeError(
                "Install `websockets>=12` (`pip install websockets`) to connect OpenSkydiveOSWorldAgent"
            ) from exc
        ws = connect(self.server_ws_url, max_size=16 * 1024 * 1024)
        try:
            frame_type, _, payload = SkyLinkV1Codec.decode_envelope(ws.recv())
            hello = json.loads(payload)
            if (frame_type != FRAME_CONTROL_JSON or not isinstance(hello, dict)
                    or hello.get("type") != "session.created"):
                raise RuntimeError("Expected a SkyLink session.created handshake")
            model = hello.get("model")
            if not isinstance(model, str) or not re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", model):
                raise RuntimeError("Invalid SkyLink model identifier")
            if self.expected_model is not None and self.expected_model != model:
                raise RuntimeError("SkyLink model differs from the requested evaluation model")
            self.server_model = model
            self._ws = ws
        finally:
            if self._ws is None:
                ws.close()

    def _require_settled_prediction(self) -> None:
        if self.last_turn_status not in ("ok", "empty_turn"):
            raise RuntimeError("SkyLink turn interrupted; stop the trial and reset before a new task")

    def predict(self, instruction: str, obs: Dict[str, Any]) -> Tuple[str, List[str]]:
        """Runs one observation -> action batch turn via `skydive-server /v1/skylink`."""
        self._require_settled_prediction()
        if self._step_seq >= self.max_steps:
            raise RuntimeError("Observation budget exhausted; evaluate the current state")
        self._ensure_connected()
        self._step_seq += 1
        # Only a complete telemetry frame releases the buffered commands to the guest.
        self.last_turn_status = "interrupted"
        self.last_command_ids = []
        self.last_model_calls = []
        self.last_outcome_signals = []
        self.last_safety_events = []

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
                        "max_steps": self.max_steps,
                    }
                )
            )
        else:
            prev_err = self._pending_batch_error
            self._pending_batch_error = None
            results_payload: List[Dict[str, Any]] = list(self._pending_command_results)
            self._pending_command_results = []
            recorded = self._recorded_outcomes
            self._recorded_outcomes = {}
            if recorded:
                for cmd_id in self._last_command_ids:
                    if cmd_id in recorded:
                        results_payload.append(recorded[cmd_id])
                for cmd_id, entry in recorded.items():
                    if cmd_id not in self._last_command_ids:
                        results_payload.append(entry)
            aborted = False
            for cmd_id in self._last_command_ids:
                if cmd_id in recorded:
                    aborted |= not recorded[cmd_id]["ok"]
                elif not aborted:
                    results_payload.append({
                        "command_id": cmd_id, "ok": False,
                        "error": "missing_guest_receipt; verify before retrying",
                        "timing": {"queued_ms": 0, "exec_ms": 0},
                    })
            if prev_err and not any(r.get("error") == prev_err for r in results_payload):
                results_payload.append({
                    "command_id": f"adapter-{self._step_seq}", "ok": False,
                    "error": prev_err, "timing": {"queued_ms": 0, "exec_ms": 0},
                })

            batch_seq_to_send = (
                self._last_batch_seq if self._last_batch_seq > 0 else self._step_seq - 1
            )
            settled_ms = self._last_settled_in_ms
            self._last_settled_in_ms = 100
            self._ws.send(
                SkyLinkV1Codec.encode_control_json(
                    {
                        "type": "computer.command.results",
                        "batch_seq": batch_seq_to_send,
                        "settled_in_ms": settled_ms,
                        "results": results_payload,
                    }
                )
            )

        actions: List[str] = []
        action_cmd_ids: List[str] = []
        raw_commands: List[Dict[str, Any]] = []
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
                if isinstance(ev.get("batch_seq"), int):
                    self._last_batch_seq = int(ev["batch_seq"])
                for upd in ev.get("updates", []):
                    cmd = upd.get("command")
                    cmd_id = str(upd.get("id") or f"cmd-{self._step_seq}-{len(raw_commands)}")
                    if batch_aborted:
                        if upd.get("op") == "ready" and isinstance(cmd, dict):
                            self._pending_command_results.append(
                                {
                                    "command_id": cmd_id,
                                    "ok": False,
                                    "error": "skipped_after_invalid_action",
                                    "timing": {"queued_ms": 0, "exec_ms": 0},
                                }
                            )
                        continue
                    if upd.get("op") == "ready" and isinstance(cmd, dict):
                        raw_commands.append(cmd)
                        cmd_kind = cmd.get("kind")
                        if cmd_kind in ("focus_app", "verify_uia", "inspect"):
                            err_msg = (
                                f"`{cmd_kind}` is unavailable in remote screen-only mode; "
                                "use direct mouse/keyboard actions (click window/taskbar, hotkeys) "
                                "or verify visually from the screenshot"
                            )
                            self._pending_batch_error = err_msg
                            self._pending_command_results.append(
                                {
                                    "command_id": cmd_id,
                                    "ok": False,
                                    "error": err_msg,
                                    "timing": {"queued_ms": 0, "exec_ms": 0},
                                }
                            )
                            continue
                        if cmd_kind == "confirm" and self.auto_approve_sandbox:
                            err_msg = (
                                "`confirm` is not needed in autonomous sandbox mode; "
                                "emit direct mouse/keyboard actions to inspect or complete the goal"
                            )
                            self._pending_batch_error = err_msg
                            self._pending_command_results.append(
                                {
                                    "command_id": cmd_id,
                                    "ok": False,
                                    "error": err_msg,
                                    "timing": {"queued_ms": 0, "exec_ms": 0},
                                }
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
                                action_cmd_ids.append(cmd_id)
                        except ValueError as exc:
                            err_msg = str(exc)
                            if cmd_kind in ("click", "move", "drag"):
                                err_msg += "; emit STRICTLY normalized [0, 1000] coordinates"
                            self._pending_batch_error = err_msg
                            self._pending_command_results.append(
                                {
                                    "command_id": cmd_id,
                                    "ok": False,
                                    "error": err_msg,
                                    "timing": {"queued_ms": 0, "exec_ms": 0},
                                }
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
            elif ev_type == "error":
                self.last_turn_status = "upstream_error"
                break
            elif ev_type == "session.closed":
                self.last_turn_status = "session_closed"
                break
            elif ev_type == "telemetry.frame":
                self.last_outcome_signals = ev.get("outcome_signals", [])
                for call in ev.get("model_calls", []):
                    if (not isinstance(call, dict)
                            or call.get("role") not in ("actor", "completion", "delivery", "destination")
                            or call.get("effort") not in ("low", "medium", "high", "minimal")):
                        raise RuntimeError("Invalid SkyLink model call metadata")
                    self.last_model_calls.append({"role": call["role"], "effort": call["effort"]})
                self.last_turn_status = "ok"
                break

        self._require_settled_prediction()
        self._last_command_ids = action_cmd_ids
        self.last_command_ids = list(action_cmd_ids)

        if not actions:
            self.last_turn_status = "empty_turn"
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
