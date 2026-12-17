(() => {
  const statusDot = document.getElementById("status-dot");
  const statusLabel = document.getElementById("status-label");
  const steerInput = document.getElementById("steer-input");
  const sendBtn = document.getElementById("send-btn");
  const voiceBtn = document.getElementById("voice-btn");
  const speedBtn = document.getElementById("speed-btn");
  const speedLabel = document.getElementById("speed-label");
  const pauseBtn = document.getElementById("pause-btn");
  const pauseIcon = document.getElementById("pause-icon");
  const playIcon = document.getElementById("play-icon");
  const stopBtn = document.getElementById("stop-btn");

  const SPEEDS = [
    { value: "deliberate", badge: "0.5×", title: "Deliberate" },
    { value: "balanced", badge: "1×", title: "Balanced" },
    { value: "fast", badge: "2×", title: "Fast" },
  ];
  let speedIndex = 1;
  let paused = false;
  let hasActiveGoal = false;
  let voiceListening = false;

  function setVoiceListening(active) {
    voiceListening = Boolean(active);
    voiceBtn.classList.toggle("icon-btn-voice-active", voiceListening);
    voiceBtn.title = voiceListening
      ? "Voice listening active (Ctrl/Cmd + D to stop)"
      : "Toggle voice mode (Ctrl/Cmd + D)";
    if (voiceListening) {
      setStatus("running", "Listening...");
    } else if (!hasActiveGoal) {
      setStatus("ready", "Ready");
    }
  }

  voiceBtn.addEventListener("click", () => {
    setVoiceListening(!voiceListening);
  });

  const invoke = (cmd, payload) => {
    if (window.__TAURI__ && window.__TAURI__.core) {
      return window.__TAURI__.core.invoke(cmd, payload);
    }
    return Promise.resolve();
  };

  function setStatus(state, text) {
    statusDot.dataset.state = state;
    statusDot.title = text;
    statusLabel.textContent = text;
  }

  function syncPauseButton() {
    pauseIcon.classList.toggle("hidden", paused);
    playIcon.classList.toggle("hidden", !paused);
    pauseBtn.title = paused ? "Resume session" : "Pause session";
    pauseBtn.setAttribute("aria-label", paused ? "Resume session" : "Pause session");
  }

  function submitCurrentInput() {
    const text = steerInput.value.trim();
    if (!text) return;
    const steer = hasActiveGoal;
    hasActiveGoal = true;
    paused = false;
    syncPauseButton();
    setStatus("running", steer ? `Steer: ${text}` : text);
    steerInput.value = "";
    invoke("submit_instruction", {
      text,
      steer,
      speed: SPEEDS[speedIndex].value,
    });
  }

  steerInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      submitCurrentInput();
    }
  });

  sendBtn.addEventListener("click", submitCurrentInput);

  speedBtn.addEventListener("click", () => {
    speedIndex = (speedIndex + 1) % SPEEDS.length;
    const next = SPEEDS[speedIndex];
    speedBtn.dataset.speed = next.value;
    speedLabel.textContent = next.badge;
    speedBtn.title = `Cursor speed: ${next.title} (click to cycle)`;
    invoke("set_cursor_speed", { speed: next.value });
  });

  pauseBtn.addEventListener("click", () => {
    paused = !paused;
    syncPauseButton();
    setStatus(paused ? "paused" : "running", paused ? "Paused" : "Running");
    invoke(paused ? "pause_session" : "resume_session", {});
  });

  stopBtn.addEventListener("click", () => {
    paused = false;
    hasActiveGoal = false;
    syncPauseButton();
    setStatus("stopped", "Stopped");
    invoke("stop_session", {});
  });

  const authBanner = document.getElementById("device-auth-banner");
  const authCodeEl = document.getElementById("device-user-code");
  const copyCodeBtn = document.getElementById("copy-code-btn");
  const openAuthBtn = document.getElementById("open-auth-url-btn");
  let currentAuthUri = "";

  copyCodeBtn.addEventListener("click", () => {
    const code = authCodeEl.textContent || "";
    if (code && navigator.clipboard) {
      navigator.clipboard.writeText(code).catch(() => {});
    }
  });

  openAuthBtn.addEventListener("click", () => {
    if (currentAuthUri) {
      window.open(currentAuthUri, "_blank", "noopener,noreferrer");
    }
  });

  window.__SKYDIVE_HUD__ = {
    applyUiEvent(ev) {
      if (!ev || !ev.kind) return;
      if (ev.kind === "status_label") {
        const lower = (ev.title || "").toLowerCase();
        const state = lower.includes("done") || lower.includes("ready")
          ? "ready"
          : lower.includes("stop") || lower.includes("abort")
            ? "stopped"
            : "running";
        setStatus(state, ev.title);
      } else if (ev.kind === "human_yield") {
        paused = !ev.aborted;
        syncPauseButton();
        setStatus(
          ev.aborted ? "stopped" : "paused",
          ev.aborted ? "Aborted (2×Esc)" : "Paused — human input",
        );
      } else if (ev.kind === "device_code_prompt") {
        currentAuthUri = ev.verification_uri || "";
        authCodeEl.textContent = ev.user_code || "";
        authBanner.classList.remove("hidden");
      } else if (ev.kind === "voice_mode_toggled") {
        setVoiceListening(ev.listening);
      }
    },
  };

  if (window.__TAURI__ && window.__TAURI__.event) {
    window.__TAURI__.event.listen("skydive-ui-event", (event) => {
      window.__SKYDIVE_HUD__.applyUiEvent(event.payload);
    });
  }
})();
