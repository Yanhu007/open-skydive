(() => {
  const canvas = document.getElementById("overlay-canvas");
  const ctx = canvas.getContext("2d");

  const state = {
    cursor: {
      x: 500,
      y: 500,
      vx: 0,
      vy: 0,
      targetX: 500,
      targetY: 500,
      visible: true,
      speed: "balanced",
      trail: [],
    },
    annotations: [],
    clickPacing: null,
    permissionGuide: null,
    nextAnnotationId: 1,
    activeCheckId: null,
  };

  function resize() {
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.floor(window.innerWidth * dpr);
    canvas.height = Math.floor(window.innerHeight * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  window.addEventListener("resize", resize);
  resize();

  const toPxX = (nx) => (nx / 1000) * window.innerWidth;
  const toPxY = (ny) => (ny / 1000) * window.innerHeight;

  function drawAnnotation(item, t) {
    ctx.save();
    const color = item.color || "#22D3EE";
    ctx.strokeStyle = color;
    ctx.fillStyle = color;
    ctx.lineWidth = 2.5;

    if (item.kind === "box") {
      const x = toPxX(item.rect.x1);
      const y = toPxY(item.rect.y1);
      const w = toPxX(item.rect.x2) - x;
      const h = toPxY(item.rect.y2) - y;
      ctx.shadowColor = color;
      ctx.shadowBlur = 12;
      ctx.strokeRect(x, y, w, h);
    } else if (item.kind === "circle") {
      const cx = toPxX(item.center.x);
      const cy = toPxY(item.center.y);
      const pulse = 1 + 0.06 * Math.sin(t / 180);
      ctx.beginPath();
      ctx.arc(cx, cy, item.radius * pulse, 0, Math.PI * 2);
      ctx.shadowColor = color;
      ctx.shadowBlur = 14;
      ctx.stroke();
    } else if (item.kind === "line" || item.kind === "arrow") {
      const x1 = toPxX(item.from.x);
      const y1 = toPxY(item.from.y);
      const x2 = toPxX(item.to.x);
      const y2 = toPxY(item.to.y);
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.stroke();
      if (item.kind === "arrow") {
        const angle = Math.atan2(y2 - y1, x2 - x1);
        const head = 10;
        ctx.beginPath();
        ctx.moveTo(x2, y2);
        ctx.lineTo(x2 - head * Math.cos(angle - 0.45), y2 - head * Math.sin(angle - 0.45));
        ctx.lineTo(x2 - head * Math.cos(angle + 0.45), y2 - head * Math.sin(angle + 0.45));
        ctx.closePath();
        ctx.fill();
      }
    } else if (item.kind === "ink" && Array.isArray(item.points) && item.points.length >= 2) {
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.lineWidth = item.tool === "highlighter" ? 14 : item.tool === "marker" ? 6 : 3;
      ctx.globalAlpha = item.tool === "highlighter" ? 0.35 : 1.0;
      ctx.beginPath();
      ctx.moveTo(toPxX(item.points[0].x), toPxY(item.points[0].y));
      for (let i = 1; i < item.points.length; i++) {
        ctx.lineTo(toPxX(item.points[i].x), toPxY(item.points[i].y));
      }
      ctx.stroke();
    } else if (item.kind === "platter" || (item.kind === "label" && item.at)) {
      const px = toPxX(item.at.x);
      const py = toPxY(item.at.y);
      const text = item.markdown || item.title || "";
      ctx.font = "600 13px -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif";
      const padX = 10;
      const metrics = ctx.measureText(text);
      const boxW = Math.min(340, metrics.width + padX * 2);
      const boxH = 30;
      ctx.fillStyle = item.bg_color || "rgba(15, 23, 42, 0.90)";
      ctx.fillRect(px, py, boxW, boxH);
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.5;
      ctx.strokeRect(px, py, boxW, boxH);
      ctx.fillStyle = item.text_color || "#F8FAFC";
      ctx.fillText(text, px + padX, py + 19);
    }
    ctx.restore();
  }

  function frame(now) {
    const dpr = window.devicePixelRatio || 1;
    const expectedW = Math.floor(window.innerWidth * dpr);
    const expectedH = Math.floor(window.innerHeight * dpr);
    if (expectedW > 0 && expectedH > 0 && (canvas.width !== expectedW || canvas.height !== expectedH)) {
      resize();
    }
    ctx.clearRect(0, 0, window.innerWidth, window.innerHeight);

    for (const item of state.annotations) {
      drawAnnotation(item, now);
    }

    if (state.permissionGuide) {
      const g = state.permissionGuide;
      const x1 = toPxX(g.arrow_from.x);
      const y1 = toPxY(g.arrow_from.y);
      const x2 = toPxX(g.target_anchor.x);
      const y2 = toPxY(g.target_anchor.y);
      ctx.save();
      ctx.strokeStyle = "#38BDF8";
      ctx.fillStyle = "#38BDF8";
      ctx.lineWidth = 3;
      ctx.shadowColor = "#38BDF8";
      ctx.shadowBlur = 12;
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.stroke();
      const angle = Math.atan2(y2 - y1, x2 - x1);
      ctx.beginPath();
      ctx.moveTo(x2, y2);
      ctx.lineTo(x2 - 12 * Math.cos(angle - 0.45), y2 - 12 * Math.sin(angle - 0.45));
      ctx.lineTo(x2 - 12 * Math.cos(angle + 0.45), y2 - 12 * Math.sin(angle + 0.45));
      ctx.closePath();
      ctx.fill();
      ctx.font = "600 13px -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif";
      const label = `${g.title}: ${g.instruction}`;
      const bw = Math.min(360, ctx.measureText(label).width + 20);
      const bx = Math.min(window.innerWidth - bw - 12, Math.max(12, x1 - bw * 0.5));
      const by = Math.max(54, y1 - 38);
      ctx.fillStyle = "rgba(15, 23, 42, 0.94)";
      ctx.fillRect(bx, by, bw, 32);
      ctx.strokeRect(bx, by, bw, 32);
      ctx.fillStyle = "#E0F2FE";
      ctx.fillText(label, bx + 10, by + 20, bw - 20);
      ctx.restore();
    }

    if (state.clickPacing) {
      const elapsed = now - state.clickPacing.startedAt;
      const frac = Math.min(1, Math.max(0, elapsed / state.clickPacing.durationMs));
      if (frac >= 1) {
        state.clickPacing = null;
      } else {
        const cx = toPxX(state.clickPacing.x);
        const cy = toPxY(state.clickPacing.y);
        ctx.save();
        ctx.beginPath();
        ctx.arc(cx, cy, 22, -Math.PI / 2, -Math.PI / 2 + Math.PI * 2 * (1 - frac));
        ctx.strokeStyle = "#F59E0B";
        ctx.lineWidth = 3.5;
        ctx.shadowColor = "#F59E0B";
        ctx.shadowBlur = 12;
        ctx.stroke();
        const badgeText = `${state.clickPacing.label || "Confirm"} · move to cancel`;
        ctx.font = "600 12px -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif";
        const tw = ctx.measureText(badgeText).width;
        ctx.fillStyle = "rgba(15, 23, 42, 0.92)";
        ctx.fillRect(cx + 26, cy - 13, tw + 16, 26);
        ctx.strokeStyle = "#F59E0B";
        ctx.lineWidth = 1.25;
        ctx.strokeRect(cx + 26, cy - 13, tw + 16, 26);
        ctx.fillStyle = "#FEF3C7";
        ctx.fillText(badgeText, cx + 34, cy + 4);
        ctx.restore();
      }
    }

    if (state.cursor.visible) {
      // Critically damped spring physics for 60/120fps virtual cursor glide.
      const stiffness =
        state.cursor.speed === "fast" ? 0.45 : state.cursor.speed === "deliberate" ? 0.1 : 0.22;
      const damping = state.cursor.speed === "fast" ? 0.6 : 0.72;
      state.cursor.vx = (state.cursor.vx + (state.cursor.targetX - state.cursor.x) * stiffness) * damping;
      state.cursor.vy = (state.cursor.vy + (state.cursor.targetY - state.cursor.y) * stiffness) * damping;
      state.cursor.x += state.cursor.vx;
      state.cursor.y += state.cursor.vy;

      const px = toPxX(state.cursor.x);
      const py = toPxY(state.cursor.y);
      const speedMag = Math.hypot(state.cursor.vx, state.cursor.vy);

      state.cursor.trail.push({ x: px, y: py, t: now });
      while (state.cursor.trail.length > 14 || (state.cursor.trail.length > 1 && now - state.cursor.trail[0].t > 180)) {
        state.cursor.trail.shift();
      }

      if (speedMag > 0.35 && state.cursor.trail.length >= 2) {
        ctx.save();
        ctx.lineCap = "round";
        for (let i = 1; i < state.cursor.trail.length; i++) {
          const prev = state.cursor.trail[i - 1];
          const curr = state.cursor.trail[i];
          const frac = i / state.cursor.trail.length;
          ctx.strokeStyle = `rgba(56, 189, 248, ${(frac * 0.42).toFixed(3)})`;
          ctx.lineWidth = 1.5 + frac * 2.5;
          ctx.beginPath();
          ctx.moveTo(prev.x, prev.y);
          ctx.lineTo(curr.x, curr.y);
          ctx.stroke();
        }
        ctx.restore();
      }

      // Soft breathing halo centered precisely on the cursor tip.
      const pulse = 0.5 + 0.5 * Math.sin(now / 420);
      ctx.save();
      ctx.beginPath();
      ctx.arc(px, py, 8 + pulse * 4 + Math.min(5, speedMag * 0.45), 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(56, 189, 248, ${(0.22 + pulse * 0.22).toFixed(3)})`;
      ctx.lineWidth = 1.5;
      ctx.stroke();

      // Crisp glowing virtual pointer.
      ctx.shadowColor = "rgba(34, 211, 238, 0.85)";
      ctx.shadowBlur = 14;
      ctx.beginPath();
      ctx.moveTo(px, py);
      ctx.lineTo(px + 15, py + 11.5);
      ctx.lineTo(px + 7.8, py + 12.6);
      ctx.lineTo(px + 10.6, py + 20.5);
      ctx.lineTo(px + 6.8, py + 21.8);
      ctx.lineTo(px + 3.8, py + 13.8);
      ctx.lineTo(px, py + 18);
      ctx.closePath();
      ctx.fillStyle = "#38BDF8";
      ctx.fill();
      ctx.lineWidth = 1.75;
      ctx.strokeStyle = "#F8FAFC";
      ctx.stroke();

      // Compact floating name pill beside cursor.
      const pillX = px + 18;
      const pillY = py + 14;
      const pillW = 54;
      const pillH = 19;
      ctx.shadowBlur = 8;
      ctx.shadowColor = "rgba(0, 0, 0, 0.35)";
      ctx.fillStyle = "rgba(15, 23, 42, 0.9)";
      ctx.beginPath();
      ctx.roundRect(pillX, pillY, pillW, pillH, 9.5);
      ctx.fill();
      ctx.strokeStyle = "rgba(56, 189, 248, 0.45)";
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.shadowBlur = 0;
      ctx.font = "600 10.5px 'Segoe UI Variable', -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif";
      ctx.fillStyle = "#E0F2FE";
      ctx.fillText("Skydive", pillX + 8, pillY + 13);
      ctx.restore();
    }

    requestAnimationFrame(frame);
  }

  const guardianCard = document.getElementById("guardian-card");
  const guardianReason = document.getElementById("guardian-reason");
  const invoke = (cmd, payload) => {
    if (window.__TAURI__ && window.__TAURI__.core) {
      return window.__TAURI__.core.invoke(cmd, payload);
    }
    return Promise.resolve();
  };

  let taskId = null;
  function resolveGuardian(approved, scope) {
    if (!state.activeCheckId) return;
    const checkId = state.activeCheckId;
    state.activeCheckId = null;
    guardianCard.classList.add("hidden");
    invoke("approve_safety_check", { taskId, checkId, approved, scope })
      .catch((error) => console.error("Approval was not delivered", error));
  }

  document.getElementById("guardian-approve-once").addEventListener("click", () => resolveGuardian(true, "once"));
  document.getElementById("guardian-approve-session").addEventListener("click", () => resolveGuardian(true, "session"));
  document.getElementById("guardian-cancel").addEventListener("click", () => resolveGuardian(false, "once"));

  window.__SKYDIVE_OVERLAY__ = {
    moveCursor(x, y, speed) {
      state.cursor.visible = true;
      state.cursor.targetX = x;
      state.cursor.targetY = y;
      if (speed) state.cursor.speed = speed;
    },
    pushAnnotation(annotation, explicitId) {
      const id = explicitId ?? state.nextAnnotationId++;
      state.annotations.push({ ...annotation, _id: id });
      return id;
    },
    updateAnnotation(id, annotation) {
      const idx = state.annotations.findIndex((a) => a._id === id);
      if (idx >= 0) {
        state.annotations[idx] = { ...annotation, _id: id };
      } else {
        state.annotations.push({ ...annotation, _id: id });
      }
    },
    dismissAnnotation(id) {
      state.annotations = state.annotations.filter((a) => a._id !== id);
    },
    setPermissionGuide(callout) {
      state.permissionGuide = callout || null;
    },
    showGuardianCard(checkId, explanation, x, y, onceOnly = false) {
      state.activeCheckId = checkId;
      // The OS overlay stays click-through. Live decisions belong to the HUD.
      guardianCard.querySelector(".guardian-actions").style.display = taskId ? "none" : "";
      document.getElementById("guardian-approve-session").hidden = onceOnly;
      guardianReason.textContent = taskId ? `${explanation} Review in the HUD.` : explanation;
      guardianCard.style.left = `${Math.min(window.innerWidth - 360, Math.max(16, toPxX(x ?? 500)))}px`;
      guardianCard.style.top = `${Math.min(window.innerHeight - 140, Math.max(64, toPxY(y ?? 300)))}px`;
      guardianCard.classList.remove("hidden");
    },
    showClickPacing(x, y, label, durationMs) {
      state.clickPacing = {
        x,
        y,
        label: label || "",
        durationMs: Math.max(150, durationMs || 800),
        startedAt: performance.now(),
      };
    },
    clear() {
      state.annotations.length = 0;
      state.clickPacing = null;
      state.activeCheckId = null;
      guardianCard.classList.add("hidden");
    },
  };

  if (window.__TAURI__ && window.__TAURI__.event) {
    window.__TAURI__.event.listen("skydive-ui-event", (event) => {
      const ev = event.payload;
      if (!ev || !ev.kind) return;
      if (ev.kind === "task_started") {
        taskId = ev.task_id;
      } else if (ev.kind === "task_finished" && ev.task_id === taskId) {
        taskId = null;
        state.activeCheckId = null;
        state.clickPacing = null;
        guardianCard.classList.add("hidden");
      } else if (ev.kind === "move_cursor" && ev.point) {
        window.__SKYDIVE_OVERLAY__.moveCursor(ev.point.x, ev.point.y, ev.speed);
      } else if (ev.kind === "overlay_annotation" && ev.command) {
        window.__SKYDIVE_OVERLAY__.pushAnnotation(ev.command);
      } else if (ev.kind === "clear_overlay") {
        window.__SKYDIVE_OVERLAY__.clear();
      } else if (ev.kind === "guardian_prompt") {
        window.__SKYDIVE_OVERLAY__.showGuardianCard(ev.check_id, ev.explanation, undefined, undefined, ev.once_only);
      } else if (ev.kind === "guardian_dismissed") {
        state.activeCheckId = null;
        guardianCard.classList.add("hidden");
      } else if (ev.kind === "click_pacing" && ev.point) {
        window.__SKYDIVE_OVERLAY__.showClickPacing(ev.point.x, ev.point.y, ev.label, ev.duration_ms);
      } else if (ev.kind === "update_anchored_annotations" && Array.isArray(ev.annotations)) {
        for (const [id, cmd] of ev.annotations) {
          window.__SKYDIVE_OVERLAY__.updateAnnotation(id, cmd);
        }
      } else if (ev.kind === "permission_guide") {
        window.__SKYDIVE_OVERLAY__.setPermissionGuide(ev.callout);
      }
    });
  }

  requestAnimationFrame(frame);
})();
