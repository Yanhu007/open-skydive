(() => {
  const statusDot = document.getElementById("status-dot");
  const statusLabel = document.getElementById("status-label");
  const steerInput = document.getElementById("steer-input");
  const speedSelect = document.getElementById("speed-select");
  const pauseBtn = document.getElementById("pause-btn");
  const stopBtn = document.getElementById("stop-btn");

  let paused = false;
  let hasActiveGoal = false;

  const invoke = (cmd, payload) => {
    if (window.__TAURI__ && window.__TAURI__.core) {
      return window.__TAURI__.core.invoke(cmd, payload);
    }
    return Promise.resolve();
  };

  steerInput.addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    const text = steerInput.value.trim();
    if (!text) return;
    const steer = hasActiveGoal;
    hasActiveGoal = true;
    statusLabel.textContent = steer ? `Steering: ${text}` : text;
    steerInput.value = "";
    invoke("submit_instruction", {
      text,
      steer,
      speed: speedSelect.value,
    });
  });

  speedSelect.addEventListener("change", () => {
    invoke("set_cursor_speed", { speed: speedSelect.value });
  });

  pauseBtn.addEventListener("click", () => {
    paused = !paused;
    statusDot.classList.toggle("paused", paused);
    pauseBtn.textContent = paused ? "Resume" : "Pause";
    statusLabel.textContent = paused ? "Paused" : "Running";
    invoke(paused ? "pause_session" : "resume_session", {});
  });

  stopBtn.addEventListener("click", () => {
    paused = false;
    hasActiveGoal = false;
    statusDot.classList.remove("paused");
    pauseBtn.textContent = "Pause";
    statusLabel.textContent = "Stopped";
    invoke("stop_session", {});
  });
})();
