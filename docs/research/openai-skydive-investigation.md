# OpenAI Skydive Technical Investigation & Feasibility Report

<!-- Last verified: 2026-12-17 -->

## 1. Executive Summary

On **December 14, 2026**, OpenAI launched **Skydive** inside the ChatGPT desktop app for macOS—a real-time, voice-and-text Computer Use interface powered by **GPT-6.1 Terra**. OpenAI reports **17× faster reaction times** on the Default tier (**26× faster** on the Pro 500 Fastest tier) compared with prior ChatGPT Computer Use, reducing median **OSWorld 2.1** task completion time from **~11 minutes to ~2 minutes**.

We investigated three questions to guide our next-generation Computer Use strategy:
1. **Can we obtain the Skydive executable and integrate it via a local gateway (like our prior Codex Computer Use integration)?**
2. **Is any part of Skydive open-source?**
3. **How is Skydive architected under the hood, and why are its speed and UX dramatically better than turn-based Computer Use?**

| Question | Finding | Evidence & Implication |
| --- | --- | --- |
| **Executable availability** | **Available on macOS (`arm64` & `x64`); absent on Windows** | Official `2026-12-14` macOS installers (`26.1212.21740`) on `persistent.oaistatic.com/codex-app-prod/` bundle `ChatGPT.app/Contents/Resources/Skydive.app` (`v26.1213.1002518`, 74 entries). The `2026-12-14` Windows MSIX (`26.1212.2500.0`) contains **0** Skydive files. |
| **Direct integration via local Copilot gateway (Codex CU pattern)** | **Not feasible (blocked by architecture, auth, OS, and licensing)** | Prior Codex CU worked because `codex app-server` spoke standard HTTP `/responses` and accepted a `127.0.0.1` loopback gateway backed by GitHub Copilot. `Skydive.app` bypasses `/responses` entirely and connects directly to OpenAI's proprietary WebRTC video endpoint (`https://chatgpt.com/realtime/sd`), requires a ChatGPT Pro / Business Premium OAuth token, exposes no SDK/MCP/task interface, requires **macOS 26.0+**, and is proprietary. |
| **Official source code** | **Closed-source** | `Skydive` (18.2 MB) and `SkydiveHelper` (255 KB) are stripped/compiled native Swift Mach-O binaries. No official SDK, npm package, or GitHub repository exists. Unaffiliated community reverse-engineering notes (`OttoOps/opendyv`, `Wangnov/skydive-cli`) corroborate our binary inspection. |
| **Why performance & UX are so strong** | **End-to-end architectural shift** | Replaces sequential `request screenshot -> PNG upload -> full LLM turn -> 1 action -> sleep` polling with: (1) continuous hardware screen capture + WebRTC streaming to `gpt-6.1-terra`, (2) streaming/batched DataChannel commands, (3) two-tier synchronous safety probes, (4) shared virtual cursor + focus-steal suppression + instant physical-input yield, and (5) GPU-accelerated screen ink/annotations. |

**Strategic Decision**: Build **`open-skydive`**—a clean-room, cross-platform (**macOS + Windows**) Rust + Tauri v2 client/server/MCP engine powered by **GitHub Copilot API (`gpt-6.1-terra` over `/responses`)** that matches and surpasses Skydive's speed and cooperative UX while exposing first-class **MCP** and **Host RPC** interfaces for Codex, Claude, DeepSeek Harness, and custom desktop hosts.

---

## 2. Official Release Facts & References

- **Product Name**: **Skydive** (Bundle ID: `com.openai.sky.dive`; helper Bundle ID: `com.openai.sky.dive.agent`).
- **Release Date**: December 14, 2026.
- **Underlying Model**: **GPT-6.1 Terra** (`gpt-6.1-terra`), OpenAI's high-throughput visual reasoning and computer-use frontier model ($1 / 1M input tokens, **$0.05 / 1M cached input tokens [95% discount]**, $5 / 1M output tokens on standard API).
- **Reported Performance**:
  - **17× faster** visual-to-click reaction latency on `Default` speed; **26× faster** on `Fastest` speed (Pro 500) relative to existing ChatGPT Computer Use running the same `gpt-6.1-terra` model.
  - **~2 minutes per task** on [OSWorld 2.1](https://osworld-v2.xlang.ai/) vs. **~11 minutes** previously (> 5× end-to-end speedup at comparable accuracy; human median reported at 1.6 hours).
- **Rollout & Entitlements**:
  - macOS ChatGPT desktop app only at launch; Windows announced as "coming soon".
  - Requires ChatGPT **Pro 100 / 200 / 500** (outside EEA, UK, Switzerland) or **ChatGPT Business Premium** globally. Draws from shared ChatGPT Work / Codex usage quotas (5h to 25h/week on Default; 2.7h/week on Pro 500 Fastest).
- **Primary Sources**:
  - Announcement: [Meet Skydive (OpenAI, Dec 14, 2026)](https://openai.com/index/meet-skydive/)
  - Model & Safety Addendum: [GPT-6.1 Terra System Card — Section 10: Skydive](https://deploymentsafety.openai.com/gpt-6-1-terra/skydive)
  - Model Capabilities: [Introducing GPT-6.1 Terra](https://openai.com/index/introducing-gpt-6-1-terra/)
  - Product & Help Docs: [Skydive Feature Docs](https://learn.chatgpt.com/docs/features/skydive), [Using Skydive on your Mac](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac)

---

## 3. Official Installer & Binary Inspection (`2026-12-14` Feeds)

We inspected the ZIP/MSIX central directories and application metadata published on OpenAI's official desktop release feed (`https://persistent.oaistatic.com/codex-app-prod/`) on December 14, 2026:

| Platform Target | Official Version (`2026-12-14`) | Package Size | Skydive Payload |
| --- | --- | ---: | --- |
| `darwin-arm64` | `26.1212.21740` (Sparkle `41015`) | 718,284,712 B | **Present** (`ChatGPT.app/Contents/Resources/Skydive.app`, 74 entries; ~30.4 MB larger than Dec 13 build `26.1209.41427`) |
| `darwin-x64` | `26.1212.21740` (Sparkle `41015`) | 745,866,403 B | **Present** (`ChatGPT.app/Contents/Resources/Skydive.app`, 74 entries) |
| `win32-x64` | `26.1212.2500.0` | 776,081,764 B | **Absent** (0 Skydive entries; ships only legacy `app/resources/cua_node/@oai/sky`) |
| `win32-arm64` | `26.1212.2500.0` | — | **Absent** (Windows Skydive not yet released) |

### 3.1 Coexistence with Legacy `@oai/sky` (`Codex Computer Use.app`)

Inside `ChatGPT.app` on macOS, `Skydive.app` is **not** an upgrade to `cua_node/lib/node_modules/@oai/sky/Codex Computer Use.app` (`SkyComputerUseService`). Both ship side by side as separate runtimes:
- Legacy turn-based agentic CUA remains under `Contents/Resources/cua_node/` (Node `24.24.0-cua.1` + `@oai/sky` + `SkyComputerUseService`).
- Real-time interactive Skydive lives under `Contents/Resources/Skydive.app/`.

### 3.2 `Skydive.app` Bundle Layout & `Info.plist` Metadata

```text
ChatGPT.app/Contents/Resources/Skydive.app/
├── Contents/Info.plist
│     CFBundleIdentifier:         com.openai.sky.dive
│     CFBundleShortVersionString: 26.1213.1002518
│     LSMinimumSystemVersion:     26.0
│     SkydiveCommitSHA:           8669f6d18f21afd95f8c96c3555a3cce6f89c687
│     SkydiveSupportsBackgroundLaunch / HostReturn / SettingsHelper / WorkspaceLaunch: true
├── Contents/MacOS/Skydive                              # 18,232,896 B Mach-O executable
├── Contents/Frameworks/LiveKitWebRTC.framework/        # 12,366,912 B WebRTC media & DataChannel engine
├── Contents/Library/LaunchAgents/SkydiveHelper.plist   # MachService: com.openai.sky.dive.agent
├── Contents/SharedSupport/SkydiveHelper.app/           # 255,040 B LSUIElement hotkey & XPC agent
└── Contents/Resources/
    ├── SubmittedInk.metallib                           # Compiled Metal ink library (12.6 KB)
    ├── LICENSES/Inkwash.txt                            # MIT license (Copyright 2026 Jonathan Whitaker)
    ├── Package_SkyPermissions.bundle/                  # System Settings TCC onboarding assets
    └── Skydive_Skydive.bundle/
        ├── Shaders/BlossomSurface.metal                # 15.5 KB Metal surface/aura shader
        ├── Shaders/DockMotionBlur.metal                # 1.4 KB motion blur shader
        ├── CUACursor.tiff / LauncherCursor.png         # Dedicated virtual agent cursor assets
        ├── VoiceSounds/{start.caf, end.caf}            # 48 kHz AAC UI cues
        └── DeadAir.m4a / PracticeVideo.mp4 / SkydiveWelcome.mov
```

### 3.3 Internal Swift Modules & Linked System Frameworks

Static inspection of Objective-C/Swift type metadata and Mach-O load commands in `Skydive` (`99` load commands, `82` linked dylibs/frameworks) reveals **17 internal Swift modules**:

| Module | Role | Key Observed Symbols / Frameworks |
| --- | --- | --- |
| `Skydive` / `SkyUI` / `Animation` | Floating launcher pill, session state machine, Metal blossom/ink overlays, Guardian confirmation cards | `SwiftUI`, `AppKit`, `Metal`, `MetalKit`, `DesktopDrawingOverlay`, `BlossomMotion`, `GuardianCard`, `ClickPausePill` |
| `DesktopCapture` | Continuous low-overhead screen & audio capture + hardware H.264 Annex-B encoding | `ScreenCaptureKit` (`SCStream`, `SCContentFilter`), `IOSurface`, `VideoToolbox` (`VTCompressionSession`), `H264AnnexBSamples`, `fpsCap`, `forceKeyFrame` |
| `SkydiveTransceiver` | WebRTC signaling, media track binding, and ordered DataChannel framing | `LiveKitWebRTC` (`LKRTCVideoEncoderH264`, `LKRTCDataChannel`), `https+skydive-v1://chatgpt.com/realtime/sd` |
| `DesktopControl` | Synthetic input injection, dual-cursor rendering, physical-input yield, and focus protection | `CoreGraphics` (`CGEventTap`, `CGEventSource`), `IOKit` (`IOHIDMouse`), `VirtualCursor`, `SharedControlCursors`, `PhysicalInputMonitor`, `SystemFocusStealPreventer`, `SyntheticAppFocusEnforcer`, `InkMotion` |
| `AccessibilitySupport` | Frontmost app tracking, focused element observation, and on-demand AX tree snapshots | `ApplicationServices` (`AXUIElement`), `SystemFrontmostApplicationTracker`, `SystemFocusedUIElementObserver`, `UIElementTreeInvalidationMonitor`, `AccessibilityTreePresentation` |
| `SkyPermissions` | Interactive macOS TCC permission guide attached next to System Settings | `SystemSettingsAccessoryWindow`, `PermissionGuideArrowWindow`, `DraggableApplicationView` |
| `Logging` / `Statsig` / `SQLite` / `TOML` | Codex OAuth identity bridge, feature flags, local sealed task memory, and telemetry | `CodexAppServerIdentityConnection`, `LightweightCodeRequirements` (`2DC432GLL2`), `SecCodeCopyGuestWithAttributes` |

---

## 4. Extracted Wire Protocol, Runtime Flow & Deeper Binary Findings

Cross-referencing static binary inspection of `Skydive` (`v26.1213.1002518`) with clean-room protocol documentation from community projects ([OttoOps/opendyv](https://github.com/OttoOps/opendyv), [Wangnov/skydive-cli](https://github.com/Wangnov/skydive-cli)) establishes both the verified wire flow and key internal design patterns (while keeping a strict epistemic boundary between verified binary symbols / live protocol observations and unverified server-side runtime frequencies):

1. **Three-Process Host Topology & Lifecycle**:
   - **Electron Host (`ChatGPT.app`)**: Extracts the bundled `Skydive.app` `CDHash`, syncs to `~/.codex/skydive/Skydive.app` with `--verify --deep --strict`, and hosts a local Unix Domain Socket (`/tmp/codex-skydive-*/settings.sock`) authenticated with a one-time token for NDJSON control messages. Settings UI controls (toggles, sliders) are rendered dynamically from a schema fetched from the native binary rather than hardcoded in Electron. Upgrades send `update-if-idle`, retire the old helper via `--retire-agent`, and atomically swap bundles.
   - **Sandboxed Hotkey LaunchAgent (`SkydiveHelper.app`, 255 KB)**: Registers global Carbon hotkeys (including temporary Spotlight / input-source shortcut borrowing with clean restoration on exit), wakes `Skydive.app` on demand, and verifies peer code signature and version over XPC.
   - **Core Engine (`Skydive.app`, 18.2 MB)**: Hardened Runtime without App Sandbox so it can request Screen Recording and Accessibility permissions directly.
2. **Identity & Entitlement Discovery**:
   - Spawns `codex app-server` (`initialize` -> `account/read` / `account/login/start`) or reads `~/.codex/auth.json` to obtain a **ChatGPT OAuth `accessToken` and `accountId`**.
   - Queries `GET https://chatgpt.com/backend-api/tbo/primary` (routing node `aeonId` / `dot_id`) and `GET https://chatgpt.com/backend-api/wham/usage` (polling usage roughly once per minute; auto-pauses at 50% of 5-hour or weekly quota until user confirmation).
3. **WebRTC Session Signaling & 0-RTT Pre-Warming**:
   - Sends `POST https://chatgpt.com/realtime/sd` (`Content-Type: application/json`, `<= 10 MiB` total; `session` bootstrap `<= 8 MiB`, `state_snapshot <= 7 MiB`, `context <= 32 KiB`) with `session.type = "skydive"`, nested `session.computer` capabilities, and `transport: { type: "webrtc", dcid: 0, sdp: "..." }`; receives `{ session: { id }, transport: { type: "answer", sdp } }` (verified live by `opendyv`).
   - Reduces connect latency via `WebRTC-ForceDtls13`, `WebRTC-IceHandshakeDtls`, and `WebRTC-Sctp-Snap` (piggybacking DTLS 1.3 onto ICE), plus `WebRTCReservation` pre-warmed tickets (`sdp`, DTLS certs, `answer`, `sessionID`, `dotID`) persisted encrypted in local SQLite (`rtc_reservation`); expired reservations fail fast with `STUN BINDING` rejection and fall back transparently to `POST /realtime/sd`.
4. **Continuous Media, Pre-Negotiated DataChannel & 12-Stage Timing**:
   - **Upstream Video**: Track `"screen"`, hardware-encoded **H.264 Annex-B** frames (zero-B-frame IPPP baseline) from `ScreenCaptureKit`. Each frame embeds its capture timestamp (`input_video_capture_ntp_ms`) in H.264 SEI metadata; the server echoes it on commands so `AVASTiming` decomposes end-to-end latency across 12 spans (`inputPreparation` -> `videoQueueToSend` -> `sendToFirstToken` -> `firstToken` -> `betweenTokens` -> `submitToAccepted` -> `acceptedToReady` -> `submitToReady` -> `captureToReady` -> `readyToStart` -> `waitToInject` -> `execution`) and uploads via `telemetry.report`.
   - **Upstream/Downstream Audio**: **Opus** (48 kHz stereo PCM).
   - **Control DataChannel**: Pre-negotiated out-of-band (`negotiated = true`, `id = 0`, `ordered = true`, `label = ""`), max message size `64 KiB` UTF-8 JSON (larger state updates, history pages, and up to `8 MiB` attachments use sequential non-interleaved chunking).
5. **Vision-First + Deep AX-Hybrid Perception & Multi-Display Fence**:
   - **`MultiDisplayComposition` + `DisplayFrameFence`**: Composes the pointer's active display at high resolution alongside secondary displays compressed into a side thumbnail strip in the same video frame; clicking a thumbnail switches the active display. Switching displays increments a frame generation fence so local execution drops stale-coordinate actions (`StaleDisplayInput`) instead of misclicking on the newly switched display.
   - **`AXEnablementAssertion` + `ComputerUseCore` AX Compaction/Diff**: Explicitly enables lazy accessibility trees in Electron/Chromium processes, applies a 9-pass structural compaction pipeline (associating titles/labels to controls, flattening layout containers, pruning invisible subtrees, compacting links to Markdown), and computes incremental AX diffs—sharing the same Swift `ComputerUseCore` module compiled to Wasm with Codex browser automation (`cua_repl`). *(Epistemic boundary: binary inspection confirms these client code paths exist; runtime invocation frequency during live video sessions is unverified without dynamic ablation.)*
6. **Streaming Command Lifecycle, Input Guards & Local Encrypted VFS**:
   - Server emits `computer.commands` (`begin`, `delta`, `ready`, `cancelled`), two-tier safety checks (`computer.safety.started` -> `finished`), and confirmations (`confirm` / `confirm.cancel`).
   - Client supports 4 macOS input backends (`CGEvent`, `CGEventPointerLock`, `IOHIDPostEvent`, `IOHIDManager`) with IOHID acceleration-curve interpolation (`TimedPointerMove`), `PeriodSubstitutionGuard` (preventing double-space-to-period during automated typing), `SecureInputFocus` (blocking injection under macOS Secure Input), `SystemFocusStealPreventer`, lightweight pre-click `ClickPacing`, and `InkTracking` (moving desktop annotations with target windows).
   - Task state and long-horizon memory live in local SQLite (`user_version=4`) with optimistic-lock `state`/`pending` tables, encrypted VFS `files` (`list`/`read`/`write`/`append`/`search`/`patch` on `task*/notes.md`, `memory.md`, `preferences.md`), and `history_blobs` (`<= 8 MiB`) served on demand via `memory.history.request` / `memory.attachment.request`.
   - Binary internals also contain a TLS-fingerprint-paired `RemoteDesktop` subsystem (`RemoteDesktopPairing`, `RemoteDesktopPeer`, `RemoteInputExecutor`, H.264/H.265 — unverified as user-facing in launch builds), `SoftLink` (runtime SipHash matching of private `WindowServerSPI`/`AccessibilitySPI` symbols from `__LINKEDIT`), and compile-time `__oslogstring` hash obfuscation.

---

## 5. Why `Skydive.app` Cannot Be Repurposed Like Legacy Codex Computer Use

In previous Codex Computer Use integrations, OpenAI's signed native helper could be driven via a local loopback gateway because `codex app-server` used standard OpenAI `/responses` HTTP calls, allowing an invocation-local `127.0.0.1` gateway to authenticate against **GitHub Copilot API** instead of OpenAI consumer accounts.

That strategy **cannot** work for `Skydive.app` due to five hard technical and legal barriers:

1. **Incompatible Upstream Protocol**: `Skydive.app` does not call `/responses`; it negotiates a stateful WebRTC session (`H.264` RTP + `Opus` RTP + SCTP DataChannel) with `https://chatgpt.com/realtime/sd`. GitHub Copilot API (`https://api.githubcopilot.com`) exposes HTTP/2 SSE `/responses` and `/chat/completions`, not OpenAI's proprietary `realtime/sd` WebRTC media server.
2. **Consumer Subscription Lock-In**: Signaling and `/backend-api/tbo/primary` require a ChatGPT Pro or Business Premium OAuth token and enforce ChatGPT consumer/workspace quota gates.
3. **Closed End-User GUI (No Headless/MCP/SDK Surface)**: `Skydive.app` is a standalone interactive GUI app, and `SkydiveHelper` enforces Apple code-signing requirements (`certificate leaf[subject.OU] = "2DC432GLL2"`). Third-party wrappers like `Wangnov/skydive-cli` merely scrape and poke `Skydive.app`'s UI via macOS Accessibility—fragile, macOS-only, and still tied to a personal ChatGPT Pro login.
4. **OS Floor & Platform Gap**: `Skydive.app` requires **macOS 26.0+** (`LSMinimumSystemVersion = 26.0`) and does not exist on Windows.
5. **Proprietary Redistribution Prohibition**: OpenAI's Terms of Use prohibit unauthorized reverse-engineering for competing commercial distribution or repackaging of proprietary desktop binaries.

---

## 6. Key Engineering Takeaways for `open-skydive`

Analyzing *why* Skydive feels 10×+ faster and dramatically more pleasant reveals two realities: (a) part of OpenAI's peak 170–200 ms reaction ceiling comes from **co-designing the server-side full-duplex micro-turn inference loop and RL harness with `gpt-6.1-terra`**, which cannot be replicated purely on the client over turn-based `/responses`; yet (b) **the majority of practical end-to-end speedup and cooperative UX gains come from client/orchestrator systems engineering that we can fully implement—and extend cross-platform—on top of GitHub Copilot's `gpt-6.1-terra` (`ws:/responses` + HTTP/2 `/responses`) API**:

1. **Zero-Cold-Start GPU Capture + Visual Settlement Detection** eliminates fixed `1000–2000 ms` post-action sleeps and `200–400 ms` per-step screenshot spawn overhead.
2. **Line-Streamed Single-Line Action DSL + Persistent `ws:/responses` + `none` Reasoning Effort** starts executing actions on the first `\n` token (~5–8 output tokens), overlapping LLM generation with cursor animation, OS fast-paths (`open_app`, `focus_app`, `open_uri`, `verify_uia`), and UI reaction.
3. **Append-Only Text Prefix + Tail Temporal Vision Bundle + Local VFS Memory** hits `gpt-6.1-terra`'s 95%-discounted KV cache on every step while giving the model crisp un-subsampled WebP frames, `2×` cursor crops, and long-horizon retrievable notes (`notes.md`/`memory.md`) without losing early task context on compaction.
4. **Vision-First + Deep Native AX/UIA Hybrid (Matching & Surpassing Upstream)**: Rather than treating upstream as pixel-only, `open-skydive` adopts both proactive AX activation for Electron/Chromium (`AXManualAccessibility` / `IUIAutomation`) + compacted incremental AX/UIA diffs **and** `< 1 ms` magnetic click-target snapping + IME-immune instant Unicode text injection across macOS and Windows.
5. **Multi-Display Safety, Real-Desktop Guards & 12-Stage Telemetry**: Incorporating `MultiDisplayComposition` + `DisplayFrameFence` (`StaleFrame` gating), `SecureInputFocus` + `PeriodSubstitutionGuard` + lightweight `ClickPacing`, `InkTracking`, and fine-grained `AVASTiming`-style stage spans directly closes reliability gaps in multi-monitor and real-world desktop environments.
6. **Deliberate Clean-Room Exclusions**: `open-skydive` explicitly **rejects** closed-source obfuscation and private-OS coupling observed in `Skydive.app`—namely runtime SipHash private-SPI binding (`SoftLink` into `WindowServerSPI`/`AccessibilitySPI`), compile-time `__oslogstring` hash obfuscation, and macOS 26-only API lock-in—to preserve MIT clean-room transparency and macOS/Windows maintainability.
