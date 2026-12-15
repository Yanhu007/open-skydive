# OSWorld / OSWorld 2.0 / WindowsAgentArena Adapter for `open-skydive`

This lightweight Python adapter lets you benchmark `open-skydive` (`skydive-server` + `skydive-copilot` + `skydive-guardian`) directly on:

- **[OSWorld-Verified](https://github.com/xlang-ai/OSWorld)** (369 Ubuntu desktop tasks)
- **[OSWorld 2.0](https://github.com/xlang-ai/OSWorld-V2)** (108 long-horizon workflows)
- **[WindowsAgentArena (WAA)](https://github.com/microsoft/WindowsAgentArena)** (154 Windows 11 VM tasks)

## Quick Start

1. Start `skydive-server` with your GitHub Copilot token:
   ```powershell
   $env:SKYDIVE_COPILOT_TOKEN = "<your-copilot-token>"
   cargo run --release -p skydive-server --bin skydive-server -- --bind 127.0.0.1:19420
   ```
2. Install the WebSocket dependency in your OSWorld / WAA Python environment:
   ```bash
   pip install "websockets>=12"
   ```
3. Wire `OpenSkydiveOSWorldAgent` into the OSWorld / WAA runner:
   ```python
   from skydive_osworld_agent import OpenSkydiveOSWorldAgent

   agent = OpenSkydiveOSWorldAgent(
       server_ws_url="ws://127.0.0.1:19420/v1/skylink",
       screen_width=1920,
       screen_height=1080,
   )
   ```

## Unit Tests

```bash
python -m unittest discover -s benchmarks/osworld_adapter -v
```
