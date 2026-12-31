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
  const approvalBanner = document.getElementById("approval-banner");
  const approvalReason = document.getElementById("approval-reason");
  const approveSession = document.getElementById("approve-session");

  const SPEEDS = [
    { value: "deliberate", badge: "0.5×", title: "Deliberate" },
    { value: "balanced", badge: "1×", title: "Balanced" },
    { value: "fast", badge: "2×", title: "Fast" },
  ];
  let speedIndex = 1;
  let paused = false;
  let taskId = null;
  let checkId = null;
  let voiceListening = false;

  function setVoiceListening(active) {
    voiceListening = Boolean(active);
    voiceBtn.classList.toggle("icon-btn-voice-active", voiceListening);
    voiceBtn.title = voiceListening
      ? "Voice listening active (Ctrl/Cmd + D to stop)"
      : "Toggle voice mode (Ctrl/Cmd + D)";
    if (voiceListening) {
      setStatus("running", "Listening...");
    } else if (!taskId) {
      setStatus("ready", "Ready");
    }
  }

  voiceBtn.addEventListener("click", () => {
    invoke("toggle_voice", {}).catch(showError);
  });

  const invoke = (cmd, payload) => {
    if (window.__TAURI__ && window.__TAURI__.core) {
      return window.__TAURI__.core.invoke(cmd, payload);
    }
    return Promise.reject(new Error("Desktop bridge unavailable"));
  };

  function setStatus(state, text) {
    statusDot.dataset.state = state;
    statusDot.title = text;
    statusLabel.textContent = text;
    statusLabel.title = text;
  }

  const showError = (error) => setStatus("stopped", String(error));

  function dismissApproval() {
    checkId = null;
    approvalBanner.classList.add("hidden");
    approvalReason.textContent = "";
    approvalReason.title = "";
  }

  async function decide(approved, scope) {
    if (!taskId || !checkId) return;
    const id = checkId;
    const task = taskId;
    try {
      await invoke("approve_safety_check", { taskId: task, checkId: id, approved, scope });
      if (task === taskId && (!checkId || id === checkId)) {
        dismissApproval();
        setStatus(approved ? "running" : "stopped", approved ? "Running" : "Cancelled");
      }
    } catch (error) {
      if (task === taskId && checkId === id) showError(error);
    }
  }

  document.getElementById("approve-once").addEventListener("click", () => decide(true, "once"));
  approveSession.addEventListener("click", () => decide(true, "session"));
  document.getElementById("decline-action").addEventListener("click", () => decide(false, "once"));

  function syncPauseButton() {
    pauseIcon.classList.toggle("hidden", paused);
    playIcon.classList.toggle("hidden", !paused);
    pauseBtn.title = paused ? "Resume session" : "Pause session";
    pauseBtn.setAttribute("aria-label", paused ? "Resume session" : "Pause session");
  }

  async function submitCurrentInput() {
    const text = steerInput.value.trim();
    if (!text || sendBtn.disabled) return;
    sendBtn.disabled = true;
    try {
      await invoke("submit_instruction", { text, taskId, speed: SPEEDS[speedIndex].value });
      if (steerInput.value.trim() === text) steerInput.value = "";
      paused = false;
      syncPauseButton();
      if (taskId) setStatus("running", "Running");
    } catch (error) {
      showError(error);
    } finally {
      sendBtn.disabled = false;
    }
  }

  steerInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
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
    invoke("set_cursor_speed", { speed: next.value }).catch(showError);
  });

  pauseBtn.addEventListener("click", async () => {
    if (!taskId) return;
    const id = taskId;
    const next = !paused;
    try {
      await invoke(next ? "pause_session" : "resume_session", { taskId: id });
      if (id !== taskId) return;
      paused = next;
      syncPauseButton();
      setStatus(paused ? "paused" : "running", paused ? "Paused" : "Running");
    } catch (error) {
      showError(error);
    }
  });

  stopBtn.addEventListener("click", () => {
    invoke("stop_session", { taskId }).catch(showError);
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
      if (ev.kind === "task_started") {
        dismissApproval();
        taskId = ev.task_id;
        paused = false;
        syncPauseButton();
        setStatus("running", "Running");
      } else if (ev.kind === "task_finished") {
        if (taskId && ev.task_id !== taskId) return;
        dismissApproval();
        taskId = null;
        paused = false;
        syncPauseButton();
        setStatus(ev.title.startsWith("Completed") ? "ready" : "stopped", ev.title);
      } else if (ev.kind === "guardian_prompt" && taskId) {
        checkId = ev.check_id;
        approveSession.classList.toggle("hidden", Boolean(ev.once_only));
        approvalReason.textContent = ev.explanation;
        approvalReason.title = ev.explanation;
        approvalBanner.classList.remove("hidden");
        setStatus("paused", "Approval required");
      } else if (ev.kind === "guardian_dismissed" || ev.kind === "clear_overlay") {
        dismissApproval();
      } else if (ev.kind === "status_label") {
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
      } else if (ev.kind === "voice_preview") {
        if (!paused && !checkId) {
          setStatus("running", ev.text ? `Hearing: ${ev.text}` : taskId ? "Running" : "Listening...");
        }
      } else if (ev.kind === "voice_error") {
        showError(ev.message);
      }
    },
  };

  if (window.__TAURI__ && window.__TAURI__.event) {
    window.__TAURI__.event.listen("skydive-ui-event", (event) => {
      window.__SKYDIVE_HUD__.applyUiEvent(event.payload);
    });
  }
})();
