(() => {
  const MAX_MESSAGES = 100;
  const MAX_VIEWERS_IN_PANEL = 50;
  const VIEWER_PANEL_MIN_INTERVAL_MS = 2000;
  const MAX_DIAG_LINES = 100;
  const SCROLL_THRESHOLD_PX = 24;
  const joinStripLogic = window.JoinStripLogic;

  const tauriCore = window.__TAURI__?.core;
  const tauriEvent = window.__TAURI__?.event;
  const tauriWindow = window.__TAURI__?.window;

  const appRoot = document.getElementById("app");
  const chatViewport = document.getElementById("chat-viewport");
  const chatList = document.getElementById("chat-list");
  const tiktokBadge = document.getElementById("tiktok-badge");
  const tiktokBadgeText = document.getElementById("tiktok-badge-text");
  const youtubeBadge = document.getElementById("youtube-badge");
  const youtubeBadgeText = document.getElementById("youtube-badge-text");
  const opacitySlider = document.getElementById("opacity-slider");
  const opacityValue = document.getElementById("opacity-value");
  const lockBtn = document.getElementById("lock-btn");
  const lockIndicator = document.getElementById("lock-indicator");
  const closeBtn = document.getElementById("close-btn");
  const scrollBottomBtn = document.getElementById("scroll-bottom-btn");

  const errorBanner = document.getElementById("error-banner");
  const errorBannerText = document.getElementById("error-banner-text");
  const errorBannerClose = document.getElementById("error-banner-close");

  const settingsPanel = document.getElementById("settings-panel");
  const settingsCloseBtn = document.getElementById("settings-close-btn");
  const settingTiktokUsername = document.getElementById("setting-tiktok-username");
  const tiktokConnectBtn = document.getElementById("tiktok-connect-btn");
  const tiktokFeedback = document.getElementById("tiktok-feedback");
  const settingYoutubeInput = document.getElementById("setting-youtube-input");
  const youtubeConnectBtn = document.getElementById("youtube-connect-btn");
  const youtubeFeedback = document.getElementById("youtube-feedback");

  const diagToggleBtn = document.getElementById("diag-toggle-btn");
  const diagLogWrap = document.getElementById("diag-log-wrap");
  const diagLogPath = document.getElementById("diag-log-path");
  const diagLog = document.getElementById("diag-log");
  const diagOpenFolderBtn = document.getElementById("diag-open-folder-btn");
  const diagClearBtn = document.getElementById("diag-clear-btn");

  const settingFontSize = document.getElementById("setting-font-size");
  const settingFontValue = document.getElementById("setting-font-value");
  const settingViewerFontSize = document.getElementById("setting-viewer-font-size");
  const settingViewerFontValue = document.getElementById("setting-viewer-font-value");
  const settingShowGifts = document.getElementById("setting-show-gifts");
  const settingShowJoins = document.getElementById("setting-show-joins");
  const settingShowShares = document.getElementById("setting-show-shares");
  const settingShowViewerPanel = document.getElementById("setting-show-viewer-panel");
  const joinStripEl = document.getElementById("join-strip");
  const joinStripNameEl = document.getElementById("join-strip-name");
  const joinStripSuffixEl = document.getElementById("join-strip-suffix");
  const viewerPanel = document.getElementById("viewer-panel");
  const viewerCountEl = document.getElementById("viewer-count");
  const viewerSourceLabelEl = document.getElementById("viewer-source-label");
  const viewerListEl = document.getElementById("viewer-list");
  const resizeGrip = document.getElementById("resize-grip");

  let autoScroll = true;
  let tiktokStatus = "disconnected";
  let youtubeStatus = "disconnected";
  let tiktokActionInFlight = false;
  let demoModeActive = false;
  let viewerPanelActive = false;
  const joinStripState = joinStripLogic.createJoinStripState();
  let joinStripTimer = null;
  let demoTimer = null;
  let demoViewerTimer = null;
  let demoBurstInterval = null;
  const demoOneShotTimers = [];
  let viewerThrottleTimer = null;
  let pendingViewerPayload = null;
  let lastViewerRenderAt = 0;
  let lastViewerSignature = "";
  let panelRevealTimer = null;
  let panelSafetyTimer = null;
  let panelResizeCleanup = null;
  let firstStateHandled = false;
  let logVisible = false;
  const diagLines = [];
  const recentIds = new Set();
  const recentIdQueue = [];

  async function invokeCmd(cmd, args = {}) {
    if (!tauriCore?.invoke) return null;
    try {
      return await tauriCore.invoke(cmd, args);
    } catch (err) {
      console.error(`Command ${cmd} gagal:`, err);
      throw err;
    }
  }

  function trackMessageId(platform, id) {
    if (!id) return true;
    const key = `${platform || "tiktok"}:${id}`;
    if (recentIds.has(key)) return false;
    if (recentIdQueue.length >= 300) {
      const oldest = recentIdQueue.shift();
      recentIds.delete(oldest);
    }
    recentIds.add(key);
    recentIdQueue.push(key);
    return true;
  }

  function hashUsernameColor(username) {
    let hash = 2166136261;
    for (let i = 0; i < username.length; i++) {
      hash ^= username.charCodeAt(i);
      hash = Math.imul(hash, 16777619);
    }
    const hue = (hash >>> 0) % 360;
    return `hsl(${hue}, 82%, 70%)`;
  }

  function createPlatformSvg(platform) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");

    const path = document.createElementNS(ns, "path");
    if (platform === "youtube") {
      svg.setAttribute("fill", "#FF0033");
      path.setAttribute(
        "d",
        "M23.5 6.2a3 3 0 0 0-2.1-2.1C19.5 3.6 12 3.6 12 3.6s-7.5 0-9.4.5A3 3 0 0 0 .5 6.2C0 8.1 0 12 0 12s0 3.9.5 5.8a3 3 0 0 0 2.1 2.1c1.9.5 9.4.5 9.4.5s7.5 0 9.4-.5a3 3 0 0 0 2.1-2.1c.5-1.9.5-5.8.5-5.8s0-3.9-.5-5.8zM9.6 15.6V8.4l6.3 3.6-6.3 3.6z"
      );
    } else {
      svg.setAttribute("fill", "#25F4EE");
      path.setAttribute(
        "d",
        "M19.59 6.69a4.83 4.83 0 0 1-3.77-4.25V2h-3.45v13.67a2.89 2.89 0 0 1-5.2 1.74 2.89 2.89 0 0 1 2.31-4.64 2.93 2.93 0 0 1 .88.13V9.4a6.84 6.84 0 0 0-1-.05A6.33 6.33 0 0 0 5 20.1a6.34 6.34 0 0 0 10.86-4.43v-7a8.16 8.16 0 0 0 4.77 1.52v-3.4a4.85 4.85 0 0 1-1.04-.1z"
      );
    }
    svg.appendChild(path);
    return svg;
  }

  function isNearBottom() {
    const distance =
      chatViewport.scrollHeight -
      chatViewport.scrollTop -
      chatViewport.clientHeight;
    return distance <= SCROLL_THRESHOLD_PX;
  }

  function scrollToBottom() {
    chatViewport.scrollTop = chatViewport.scrollHeight;
  }

  function clearJoinStripTimer() {
    if (joinStripTimer !== null) {
      clearTimeout(joinStripTimer);
      joinStripTimer = null;
    }
  }

  function isJoinStripSlotActive() {
    if (!settingShowJoins.checked) return false;
    return (
      tiktokStatus === "connected" ||
      (demoModeActive && tiktokStatus === "disconnected" && youtubeStatus === "disconnected")
    );
  }

  function renderJoinStripView() {
    const view = joinStripLogic.formatJoinStripView(joinStripState);
    if (!view.visible) {
      joinStripEl.classList.add("is-idle");
      return;
    }
    joinStripNameEl.textContent = view.name;
    joinStripNameEl.style.color = hashUsernameColor(view.username || view.name);
    joinStripSuffixEl.textContent = view.suffix;
    joinStripEl.classList.remove("is-idle");
  }

  function scheduleJoinStripTick() {
    clearJoinStripTimer();
    const deadline = joinStripLogic.nextJoinStripDeadline(joinStripState);
    if (deadline === null) return;
    const waitMs = Math.max(0, deadline - Date.now());
    joinStripTimer = setTimeout(() => {
      joinStripTimer = null;
      if (joinStripLogic.tickJoinStrip(joinStripState, Date.now())) {
        renderJoinStripView();
      }
      scheduleJoinStripTick();
    }, waitMs);
  }

  function clearJoinStrip() {
    clearJoinStripTimer();
    joinStripLogic.resetJoinStrip(joinStripState);
    joinStripNameEl.textContent = "";
    joinStripSuffixEl.textContent = "";
    joinStripEl.classList.add("is-idle");
  }

  function syncJoinStripSlotVisibility() {
    const slotActive = isJoinStripSlotActive();
    joinStripEl.hidden = !slotActive;
    if (!slotActive) {
      clearJoinStrip();
    }
  }

  function pushJoinToStrip(msg) {
    if (!isJoinStripSlotActive()) return;
    const changed = joinStripLogic.enqueueJoin(
      joinStripState,
      {
        username: msg.username,
        displayName: msg.display_name || msg.username,
      },
      Date.now()
    );
    if (changed) {
      renderJoinStripView();
    }
    scheduleJoinStripTick();
  }

  function createBubbleElement(msg) {
    const kind = msg.kind || (msg.is_gift ? "gift" : "chat");
    const bubble = document.createElement("div");
    bubble.className =
      kind === "gift"
        ? "chat-bubble is-gift"
        : kind === "share"
        ? "chat-bubble is-share"
        : "chat-bubble";
    bubble.dataset.id = `${msg.platform}:${msg.id}`;

    const iconWrap = document.createElement("span");
    iconWrap.className = "platform-icon";
    iconWrap.title = msg.platform === "youtube" ? "YouTube Live" : "TikTok Live";
    iconWrap.appendChild(createPlatformSvg(msg.platform));

    const body = document.createElement("div");
    body.className = "msg-body";

    const nameEl = document.createElement("span");
    nameEl.className = "msg-username";
    nameEl.textContent = msg.display_name || msg.username;
    nameEl.style.color = hashUsernameColor(msg.username);

    const textEl = document.createElement("span");
    textEl.className = "msg-text";
    if (Array.isArray(msg.parts) && msg.parts.length > 0) {
      for (const part of msg.parts) {
        if (
          part &&
          part.kind === "emoji" &&
          typeof part.url === "string" &&
          /^https?:\/\//i.test(part.url)
        ) {
          const img = document.createElement("img");
          img.className = "chat-emoji";
          img.src = part.url;
          img.alt = part.alt || "";
          img.title = part.alt || "";
          img.loading = "lazy";
          img.decoding = "async";
          img.referrerPolicy = "no-referrer";
          img.addEventListener("error", () => {
            img.replaceWith(document.createTextNode(part.alt || ""));
          });
          textEl.appendChild(img);
        } else {
          const fallback = (part && (part.text ?? part.alt)) || "";
          if (fallback) {
            textEl.appendChild(document.createTextNode(fallback));
          }
        }
      }
    } else {
      textEl.textContent = msg.text;
    }

    body.appendChild(nameEl);
    body.appendChild(textEl);
    bubble.appendChild(iconWrap);
    bubble.appendChild(body);
    return bubble;
  }

  function appendMessages(messages) {
    if (!Array.isArray(messages) || messages.length === 0) return;

    const fragment = document.createDocumentFragment();
    let added = 0;

    for (const msg of messages) {
      if (!trackMessageId(msg.platform, msg.id)) continue;
      const kind = msg.kind || (msg.is_gift ? "gift" : "chat");
      if (kind === "join") {
        pushJoinToStrip(msg);
        continue;
      }
      fragment.appendChild(createBubbleElement(msg));
      added += 1;
    }

    if (added === 0) return;
    chatList.appendChild(fragment);

    while (chatList.childElementCount > MAX_MESSAGES) {
      const oldest = chatList.firstElementChild;
      if (!oldest) break;
      oldest.remove();
    }

    if (autoScroll) {
      scrollToBottom();
    }
  }

  function applyOpacityCss(percent) {
    const clamped = Math.max(30, Math.min(100, Number(percent) || 78));
    document.documentElement.style.setProperty("--bg-alpha", (clamped / 100).toFixed(2));
    opacitySlider.value = String(clamped);
    opacityValue.textContent = `${clamped}%`;
  }

  function applyFontSizeCss(px) {
    const clamped = Math.max(10, Math.min(28, Number(px) || 14));
    document.documentElement.style.setProperty("--comment-font-size", `${clamped}px`);
    settingFontSize.value = String(clamped);
    settingFontValue.textContent = `${clamped} px`;
    if (autoScroll) {
      scrollToBottom();
    }
  }

  function applyViewerFontSizeCss(px) {
    const clamped = Math.max(9, Math.min(20, Number(px) || 11));
    document.documentElement.style.setProperty("--viewer-font-size", `${clamped}px`);
    settingViewerFontSize.value = String(clamped);
    settingViewerFontValue.textContent = `${clamped} px`;
  }

  function clearPanelTransitionTimers() {
    if (panelRevealTimer !== null) {
      clearTimeout(panelRevealTimer);
      panelRevealTimer = null;
    }
    if (panelSafetyTimer !== null) {
      clearTimeout(panelSafetyTimer);
      panelSafetyTimer = null;
    }
    if (panelResizeCleanup) {
      panelResizeCleanup();
      panelResizeCleanup = null;
    }
  }

  function beginPanelTransition() {
    clearPanelTransitionTimers();
    appRoot.classList.add("is-panel-transitioning");
    panelSafetyTimer = setTimeout(() => {
      panelSafetyTimer = null;
      appRoot.classList.remove("is-panel-transitioning");
    }, 240);
  }

  function finishPanelTransitionAfterLayout(expectResize) {
    clearPanelTransitionTimers();
    let revealed = false;

    const reveal = () => {
      if (revealed) return;
      revealed = true;
      clearPanelTransitionTimers();
      if (autoScroll) {
        scrollToBottom();
      }
      requestAnimationFrame(() => {
        appRoot.classList.remove("is-panel-transitioning");
      });
    };

    if (expectResize) {
      const onResize = () => {
        requestAnimationFrame(reveal);
      };
      window.addEventListener("resize", onResize, { once: true });
      panelResizeCleanup = () => {
        window.removeEventListener("resize", onResize);
      };
      panelRevealTimer = setTimeout(reveal, 75);
    } else {
      requestAnimationFrame(reveal);
    }
  }

  function formatCompactViewerCount(count) {
    const n = Math.max(0, Math.floor(Number(count) || 0));
    if (n < 1000) return String(n);
    const formatTenths = (tenths, suffix) => {
      const whole = Math.floor(tenths / 10);
      const frac = tenths % 10;
      return frac === 0 ? `${whole}${suffix}` : `${whole},${frac}${suffix}`;
    };
    if (n < 1_000_000) {
      const tenths = Math.floor((n + 50) / 100);
      if (tenths >= 10_000) return "1M";
      return formatTenths(tenths, "K");
    }
    if (n < 1_000_000_000) {
      const tenths = Math.floor((n + 50_000) / 100_000);
      if (tenths >= 10_000) return "1B";
      return formatTenths(tenths, "M");
    }
    const tenths = Math.floor((n + 50_000_000) / 100_000_000);
    return formatTenths(tenths, "B");
  }

  function renderViewerSnapshotNow(payload) {
    const countText =
      typeof payload?.viewerCountText === "string" && payload.viewerCountText.length > 0
        ? payload.viewerCountText
        : formatCompactViewerCount(payload?.viewerCount);
    const sourceLabel = payload?.sourceLabel || "Top penonton";
    const list = Array.isArray(payload?.viewers)
      ? payload.viewers.slice(0, MAX_VIEWERS_IN_PANEL)
      : [];

    const namesKey = list
      .map((item) => `${item?.username || ""}:${item?.displayName || item?.username || ""}`)
      .join("|");
    const signature = `${countText}#${sourceLabel}#${namesKey}`;
    if (signature === lastViewerSignature) {
      return;
    }

    lastViewerSignature = signature;
    lastViewerRenderAt = Date.now();

    viewerCountEl.textContent = countText;
    viewerSourceLabelEl.textContent = sourceLabel;

    const fragment = document.createDocumentFragment();
    if (list.length === 0) {
      const emptyLi = document.createElement("li");
      emptyLi.className = "viewer-empty";
      emptyLi.textContent = "Menunggu data...";
      fragment.appendChild(emptyLi);
    } else {
      for (const viewer of list) {
        const name = viewer?.displayName || viewer?.username || "";
        if (!name) continue;
        const li = document.createElement("li");
        li.className = "viewer-item";
        li.title = name;

        const iconWrap = document.createElement("span");
        iconWrap.className = "viewer-item-icon";
        iconWrap.appendChild(createPlatformSvg("tiktok"));

        const nameSpan = document.createElement("span");
        nameSpan.className = "viewer-item-name";
        nameSpan.textContent = name;

        li.appendChild(iconWrap);
        li.appendChild(nameSpan);
        fragment.appendChild(li);
      }
    }

    const prevScrollTop = viewerListEl.scrollTop;
    viewerListEl.replaceChildren(fragment);
    if (prevScrollTop > 0 && !appRoot.classList.contains("is-locked")) {
      const maxScroll = Math.max(0, viewerListEl.scrollHeight - viewerListEl.clientHeight);
      viewerListEl.scrollTop = Math.min(prevScrollTop, maxScroll);
    }
  }

  function scheduleViewerPanelUpdate(payload, immediate = false) {
    if (!payload) return;
    if (immediate) {
      if (viewerThrottleTimer !== null) {
        clearTimeout(viewerThrottleTimer);
        viewerThrottleTimer = null;
      }
      pendingViewerPayload = null;
      renderViewerSnapshotNow(payload);
      return;
    }

    const elapsed = Date.now() - lastViewerRenderAt;
    if (elapsed >= VIEWER_PANEL_MIN_INTERVAL_MS && viewerThrottleTimer === null) {
      renderViewerSnapshotNow(payload);
      return;
    }

    pendingViewerPayload = payload;
    if (viewerThrottleTimer === null) {
      const waitMs = Math.max(0, VIEWER_PANEL_MIN_INTERVAL_MS - elapsed);
      viewerThrottleTimer = setTimeout(() => {
        viewerThrottleTimer = null;
        if (pendingViewerPayload) {
          const next = pendingViewerPayload;
          pendingViewerPayload = null;
          renderViewerSnapshotNow(next);
        }
      }, waitMs);
    }
  }

  function resetViewerPanelData() {
    if (viewerThrottleTimer !== null) {
      clearTimeout(viewerThrottleTimer);
      viewerThrottleTimer = null;
    }
    pendingViewerPayload = null;
    lastViewerSignature = "";
    lastViewerRenderAt = 0;
    renderViewerSnapshotNow({
      viewerCount: 0,
      viewerCountText: "0",
      sourceLabel: "Top penonton",
      viewers: [],
    });
  }

  function updateSinglePlatformUI(platformName, badgeEl, badgeTextEl, btnEl, feedbackEl, status, message, demoMode) {
    const normalized = status || "disconnected";
    badgeEl.className = "status-badge";

    let shortLabel = "Off";
    let fullLabel = "Terputus";
    if (demoMode && normalized === "disconnected") {
      badgeEl.classList.add("status-demo");
      shortLabel = "Demo";
      fullLabel = "Mode Demo";
    } else if (normalized === "connecting") {
      badgeEl.classList.add("status-connecting");
      shortLabel = "...";
      fullLabel = "Menghubungkan";
    } else if (normalized === "connected") {
      badgeEl.classList.add("status-connected");
      shortLabel = "Live";
      fullLabel = "Terhubung";
    } else if (normalized === "error") {
      badgeEl.classList.add("status-error");
      shortLabel = "Err";
      fullLabel = "Error";
    } else {
      badgeEl.classList.add("status-disconnected");
    }

    badgeTextEl.textContent = shortLabel;
    badgeEl.title = `${platformName}: ${message || fullLabel} · Klik untuk Pengaturan`;

    const active = normalized === "connected" || normalized === "connecting";
    btnEl.textContent = active ? "Disconnect" : "Connect";
    btnEl.classList.toggle("is-disconnect", active);

    if (message) {
      feedbackEl.textContent = message;
      feedbackEl.hidden = false;
      feedbackEl.className = "connection-feedback";
      if (normalized === "error") {
        feedbackEl.classList.add("is-error");
      } else if (normalized === "connected") {
        feedbackEl.classList.add("is-ok");
      } else {
        feedbackEl.classList.add("is-info");
      }
    } else {
      feedbackEl.hidden = true;
    }

    return normalized;
  }

  function updateBannerFromPlatforms(ttMsg, ytMsg) {
    if (!settingsPanel.hidden) {
      errorBanner.hidden = true;
      return;
    }

    const alerts = [];
    const ttReconn = tiktokStatus === "connecting" && Boolean(ttMsg?.toLowerCase().includes("mencoba ulang"));
    const ytReconn = youtubeStatus === "connecting" && Boolean(ytMsg?.toLowerCase().includes("mencoba ulang"));

    if ((tiktokStatus === "error" || ttReconn) && ttMsg) {
      alerts.push(`[TikTok] ${ttMsg}`);
    }
    if ((youtubeStatus === "error" || ytReconn) && ytMsg) {
      alerts.push(`[YouTube] ${ytMsg}`);
    }

    if (alerts.length > 0) {
      errorBannerText.textContent = alerts.join(" | ");
      errorBanner.hidden = false;
    } else {
      errorBanner.hidden = true;
    }
  }

  function appendDiagLog(line) {
    if (!line) return;
    diagLines.push(line);
    if (diagLines.length > MAX_DIAG_LINES) {
      diagLines.splice(0, diagLines.length - MAX_DIAG_LINES);
    }
    diagLog.textContent = diagLines.join("\n");
    if (logVisible) {
      diagLog.scrollTop = diagLog.scrollHeight;
    }
  }

  function startDemoStream() {
    if (demoTimer !== null) return;

    const INITIAL_DUMMY = [
      { id: "d2", platform: "tiktok", kind: "chat", username: "rizky_pratama", display_name: "Rizky Pratama", text: "Halo bang, baru mampir nih!" },
      { id: "d3", platform: "tiktok", kind: "share", username: "dimas_99", display_name: "Dimas99", text: "Shared live" },
      { id: "d4", platform: "youtube", kind: "chat", username: "UC_nadia", display_name: "Nadia Gaming", text: "Suaranya jelas banget, gas push rank!" },
      { id: "d5", platform: "tiktok", kind: "chat", username: "dimas_99", display_name: "Dimas99", text: "Pake settingan mic apa bang?" },
      { id: "d6", platform: "youtube", kind: "chat", username: "UC_salsa", display_name: "Salsa", text: "Semangat live-nya kak 🔥" },
      { id: "d7", platform: "tiktok", kind: "chat", username: "bang_fajar", display_name: "Bang Fajar", text: "FPS aman lancar jaya kah?" },
      { id: "d8", platform: "youtube", kind: "chat", username: "UC_oren", display_name: "Kucing Oren", text: "Wkwk hampir kena gank tadi" },
      { id: "d9", platform: "tiktok", kind: "chat", username: "arya_wijaya", display_name: "Arya", text: "Coba cek map sebelah kanan bang" },
      { id: "d10", platform: "youtube", kind: "chat", username: "UC_mira", display_name: "Mira", text: "Overlay chat gabungan TikTok + YouTube rapi!" }
    ];

    const STREAM_DUMMY = [
      { platform: "tiktok", kind: "chat", username: "rendy_id", display_name: "RendyID", text: "Nice clutch! Gila refleksnya" },
      { platform: "youtube", kind: "chat", username: "UC_citra", display_name: "Citra", text: "Dari kota mana aja yang nonton?" },
      { platform: "tiktok", kind: "share", username: "kevin.id", display_name: "Kevin", text: "Shared live" },
      { platform: "tiktok", kind: "chat", username: "bima_sakti", display_name: "BimaSakti", text: "Jangan lupa minum air bang" },
      { platform: "youtube", kind: "chat", username: "UC_tika", display_name: "Tika ML", text: "Main bareng habis match ini yuk" },
      { platform: "tiktok", kind: "chat", username: "hendra_k", display_name: "Hendra", text: "Mantap jiwa, lanjut teruss" },
      { platform: "youtube", kind: "chat", username: "UC_yusuf", display_name: "Yusuf07", text: "Komen panjang buat test wrapping bubble chat supaya kelihatan rapi di overlay ya ges ya" }
    ];

    const BURST_JOIN_DUMMY = [
      { username: "ani_putri", display_name: "Ani Putri" },
      { username: "budi_s", display_name: "Budi Santoso" },
      { username: "citra_k", display_name: "Citra Kirana" },
      { username: "dani_99", display_name: "Dani99" },
      { username: "eka_w", display_name: "Eka Wijaya" },
      { username: "fariz_id", display_name: "Fariz ID" },
      { username: "gita_l", display_name: "Gita Laras" },
      { username: "hadi_pr", display_name: "Hadi Pratama" },
    ];

    const DEMO_VIEWERS = [
      { username: "rizky_pratama", displayName: "Rizky Pratama", isTop: true },
      { username: "rina_putri", displayName: "Rina Putri", isTop: true },
      { username: "dimas_99", displayName: "Dimas99", isTop: true },
      { username: "bang_fajar", displayName: "Bang Fajar", isTop: false },
      { username: "arya_wijaya", displayName: "Arya Wijaya", isTop: false },
      { username: "kevin.id", displayName: "Kevin ID", isTop: false },
      { username: "rendy_id", displayName: "RendyID", isTop: false },
      { username: "maya_sari", displayName: "Maya Sari", isTop: false },
      { username: "bima_sakti", displayName: "BimaSakti", isTop: false },
      { username: "hendra_k", displayName: "Hendra K", isTop: false },
      { username: "nadia_g", displayName: "Nadia Gaming", isTop: false },
      { username: "bagus_08", displayName: "Bagus08", isTop: false },
      { username: "salsa_bila", displayName: "Salsa Bila", isTop: false },
      { username: "fadhil_rx", displayName: "Fadhil RX", isTop: false },
      { username: "putra_jkt", displayName: "Putra JKT", isTop: false },
      { username: "dina_oktavia", displayName: "Dina Oktavia", isTop: false },
      { username: "ilham_gg", displayName: "Ilham GG", isTop: false },
      { username: "tika_ml", displayName: "Tika ML", isTop: false },
      { username: "yusuf_07", displayName: "Yusuf07", isTop: false },
      { username: "citra_ayu", displayName: "Citra Ayu", isTop: false },
      { username: "rafi_stream", displayName: "Rafi Stream", isTop: false },
      { username: "galih_pr", displayName: "Galih Pratama", isTop: false },
      { username: "intan_k", displayName: "Intan Kusuma", isTop: false },
      { username: "wahyu_97", displayName: "Wahyu97", isTop: false },
      { username: "farhan_z", displayName: "Farhan Z", isTop: false },
      { username: "dewi_laras", displayName: "Dewi Laras", isTop: false },
      { username: "bayu_setiawan", displayName: "Bayu Setiawan", isTop: false },
      { username: "nabil_id", displayName: "Nabil ID", isTop: false },
    ];
    const DEMO_COUNTS = [1840, 1860, 1910, 1890, 1820];
    let demoViewerTick = 0;

    scheduleViewerPanelUpdate(
      {
        viewerCount: DEMO_COUNTS[0],
        viewerCountText: formatCompactViewerCount(DEMO_COUNTS[0]),
        sourceLabel: "Top & aktif (Demo)",
        viewers: DEMO_VIEWERS,
      },
      true
    );

    demoViewerTimer = setInterval(() => {
      if (!viewerPanelActive) return;
      demoViewerTick += 1;
      const count = DEMO_COUNTS[demoViewerTick % DEMO_COUNTS.length];
      scheduleViewerPanelUpdate({
        viewerCount: count,
        viewerCountText: formatCompactViewerCount(count),
        sourceLabel: "Top & aktif (Demo)",
        viewers: DEMO_VIEWERS,
      });
    }, 4000);

    appendMessages(
      INITIAL_DUMMY.filter(
        (item) => item.kind !== "share" || settingShowShares.checked
      )
    );

    const scheduleDemoOneShot = (fn, delayMs) => {
      const id = setTimeout(() => {
        const idx = demoOneShotTimers.indexOf(id);
        if (idx !== -1) demoOneShotTimers.splice(idx, 1);
        fn();
      }, delayMs);
      demoOneShotTimers.push(id);
    };

    let demoBurstSeq = 0;
    const triggerDemoJoinBurst = () => {
      if (!isJoinStripSlotActive()) return;
      demoBurstSeq += 1;
      const batchTag = demoBurstSeq;
      BURST_JOIN_DUMMY.forEach((user, idx) => {
        scheduleDemoOneShot(() => {
          pushJoinToStrip({
            id: `demo-burst-${batchTag}-${idx}`,
            platform: "tiktok",
            kind: "join",
            username: user.username,
            display_name: user.display_name,
            text: "Joined live",
          });
        }, idx * 120);
      });
    };

    // Join tunggal di awal, lalu burst 8 join dalam ~1 detik untuk menguji penghitung
    scheduleDemoOneShot(() => {
      pushJoinToStrip({
        id: "demo-join-single-1",
        platform: "tiktok",
        kind: "join",
        username: "rina_putri",
        display_name: "Rina Putri",
        text: "Joined live",
      });
    }, 350);
    scheduleDemoOneShot(triggerDemoJoinBurst, 4800);
    demoBurstInterval = setInterval(triggerDemoJoinBurst, 16000);

    let dummyCounter = 100;
    demoTimer = setInterval(() => {
      const sample = STREAM_DUMMY[dummyCounter % STREAM_DUMMY.length];
      dummyCounter += 1;
      if (sample.kind === "share" && !settingShowShares.checked) {
        return;
      }
      appendMessages([
        {
          id: `dummy-${dummyCounter}`,
          platform: sample.platform,
          kind: sample.kind,
          username: sample.username,
          display_name: sample.display_name,
          text: sample.text
        }
      ]);
    }, 2500);
  }

  function stopDemoStream() {
    if (demoTimer !== null) {
      clearInterval(demoTimer);
      demoTimer = null;
    }
    if (demoViewerTimer !== null) {
      clearInterval(demoViewerTimer);
      demoViewerTimer = null;
    }
    if (demoBurstInterval !== null) {
      clearInterval(demoBurstInterval);
      demoBurstInterval = null;
    }
    while (demoOneShotTimers.length > 0) {
      clearTimeout(demoOneShotTimers.pop());
    }
  }

  function applyOverlayState(state) {
    if (!state) return;

    applyOpacityCss(state.opacity);
    applyFontSizeCss(state.fontSize);
    applyViewerFontSizeCss(state.viewerFontSize);

    const locked = Boolean(state.locked);
    appRoot.classList.toggle("is-locked", locked);
    lockIndicator.hidden = !locked;
    lockBtn.classList.toggle("is-locked", locked);
    lockBtn.textContent = locked ? "Buka Kunci" : "Kunci";

    if (locked) {
      settingsPanel.hidden = true;
      scrollBottomBtn.hidden = true;
      errorBanner.hidden = true;
      autoScroll = true;
      viewerListEl.scrollTop = 0;
      scrollToBottom();
    }

    if (document.activeElement !== settingTiktokUsername) {
      settingTiktokUsername.value = state.tiktokUsername || "";
    }
    if (document.activeElement !== settingYoutubeInput) {
      settingYoutubeInput.value = state.youtubeInput || "";
    }
    settingShowGifts.checked = Boolean(state.showGifts);
    settingShowJoins.checked = state.showJoins !== false;
    settingShowShares.checked = state.showShares !== false;
    settingShowViewerPanel.checked = state.showViewerPanel !== false;

    if (typeof state.connectionLogPath === "string" && state.connectionLogPath.length > 0) {
      diagLogPath.textContent = `File log: ${state.connectionLogPath}`;
      diagLogPath.hidden = false;
    } else {
      diagLogPath.hidden = true;
    }

    const demoMode = Boolean(state.demoMode);
    demoModeActive = demoMode;
    tiktokStatus = updateSinglePlatformUI(
      "TikTok",
      tiktokBadge,
      tiktokBadgeText,
      tiktokConnectBtn,
      tiktokFeedback,
      state.tiktokStatus,
      state.tiktokStatusMessage,
      demoMode
    );
    youtubeStatus = updateSinglePlatformUI(
      "YouTube",
      youtubeBadge,
      youtubeBadgeText,
      youtubeConnectBtn,
      youtubeFeedback,
      state.youtubeStatus,
      state.youtubeStatusMessage,
      demoMode
    );

    const nextViewerPanelActive = Boolean(state.viewerPanelActive);
    const panelChanged = nextViewerPanelActive !== viewerPanelActive;
    if (panelChanged) {
      if (firstStateHandled && !appRoot.classList.contains("is-panel-transitioning")) {
        beginPanelTransition();
      }
      viewerPanelActive = nextViewerPanelActive;
      viewerPanel.hidden = !viewerPanelActive;
      if (firstStateHandled) {
        finishPanelTransitionAfterLayout(true);
      }
    } else if (appRoot.classList.contains("is-panel-transitioning")) {
      finishPanelTransitionAfterLayout(false);
    }

    if (!locked) {
      updateBannerFromPlatforms(state.tiktokStatusMessage, state.youtubeStatusMessage);
    }

    const bothDisconnected = tiktokStatus === "disconnected" && youtubeStatus === "disconnected";
    syncJoinStripSlotVisibility();
    if (demoMode && bothDisconnected) {
      startDemoStream();
    } else if (!demoMode || !bothDisconnected) {
      stopDemoStream();
      if (tiktokStatus !== "connected") {
        resetViewerPanelData();
      }
    }

    if (!firstStateHandled) {
      firstStateHandled = true;
      if (!demoMode && !state.tiktokUsername && !state.youtubeInput && !locked) {
        settingsPanel.hidden = false;
      }
    }
  }

  opacitySlider.addEventListener("input", (e) => {
    const val = Number(e.target.value);
    applyOpacityCss(val);
    invokeCmd("set_opacity", { opacity: val }).catch(() => {});
  });

  settingFontSize.addEventListener("input", (e) => {
    const val = Number(e.target.value);
    applyFontSizeCss(val);
    invokeCmd("set_font_size", { fontSize: val }).catch(() => {});
  });

  settingViewerFontSize.addEventListener("input", (e) => {
    const val = Number(e.target.value);
    applyViewerFontSizeCss(val);
    invokeCmd("set_viewer_font_size", { fontSize: val }).catch(() => {});
  });

  resizeGrip.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || appRoot.classList.contains("is-locked")) return;
    e.preventDefault();
    e.stopPropagation();
    if (tauriWindow?.getCurrentWindow) {
      tauriWindow
        .getCurrentWindow()
        .startResizeDragging("SouthEast")
        .catch(() => {});
    }
  });

  function syncDraftSettings() {
    invokeCmd("update_settings_draft", {
      tiktokUsername: settingTiktokUsername.value,
      youtubeInput: settingYoutubeInput.value,
      showGifts: settingShowGifts.checked,
      showJoins: settingShowJoins.checked,
      showShares: settingShowShares.checked,
      showViewerPanel: settingShowViewerPanel.checked
    }).catch(() => {});
  }

  settingTiktokUsername.addEventListener("change", syncDraftSettings);
  settingYoutubeInput.addEventListener("change", syncDraftSettings);
  settingShowGifts.addEventListener("change", syncDraftSettings);
  settingShowJoins.addEventListener("change", () => {
    syncJoinStripSlotVisibility();
    syncDraftSettings();
  });
  settingShowShares.addEventListener("change", syncDraftSettings);
  settingShowViewerPanel.addEventListener("change", () => {
    const canShowPanel =
      tiktokStatus === "connected" ||
      (demoModeActive && tiktokStatus === "disconnected" && youtubeStatus === "disconnected");
    if (canShowPanel) {
      // Sembunyikan konten 1 frame sebelum SetWindowPos agar transisi bebas glitch
      beginPanelTransition();
      requestAnimationFrame(() => {
        syncDraftSettings();
      });
    } else {
      syncDraftSettings();
    }
  });

  async function handleTiktokConnect() {
    if (tiktokActionInFlight) return;
    tiktokActionInFlight = true;
    tiktokConnectBtn.disabled = true;

    try {
      if (tiktokStatus === "connected" || tiktokStatus === "connecting") {
        await invokeCmd("disconnect_tiktok").catch(() => {});
        return;
      }

      await invokeCmd("connect_tiktok", {
        username: settingTiktokUsername.value,
        showGifts: settingShowGifts.checked,
        showJoins: settingShowJoins.checked,
        showShares: settingShowShares.checked
      });
    } catch (err) {
      const msg = typeof err === "string" ? err : String(err || "Gagal menghubungkan TikTok.");
      if (tiktokStatus !== "connecting" && tiktokStatus !== "connected") {
        tiktokStatus = updateSinglePlatformUI(
          "TikTok",
          tiktokBadge,
          tiktokBadgeText,
          tiktokConnectBtn,
          tiktokFeedback,
          "error",
          msg,
          false
        );
      }
    } finally {
      tiktokActionInFlight = false;
      tiktokConnectBtn.disabled = false;
    }
  }

  async function handleYoutubeConnect() {
    if (youtubeStatus === "connected" || youtubeStatus === "connecting") {
      await invokeCmd("disconnect_youtube").catch(() => {});
      return;
    }

    try {
      await invokeCmd("connect_youtube", {
        input: settingYoutubeInput.value,
        showGifts: settingShowGifts.checked
      });
    } catch (err) {
      const msg = typeof err === "string" ? err : String(err || "Gagal menghubungkan YouTube.");
      youtubeStatus = updateSinglePlatformUI(
        "YouTube",
        youtubeBadge,
        youtubeBadgeText,
        youtubeConnectBtn,
        youtubeFeedback,
        "error",
        msg,
        false
      );
    }
  }

  diagToggleBtn.addEventListener("click", () => {
    logVisible = !logVisible;
    diagLogWrap.hidden = !logVisible;
    diagToggleBtn.textContent = logVisible ? "Sembunyikan log" : "Tampilkan log";
    if (logVisible) {
      diagLog.scrollTop = diagLog.scrollHeight;
    }
  });

  diagOpenFolderBtn.addEventListener("click", () => {
    invokeCmd("open_log_folder").catch((err) => {
      appendDiagLog(`[WARN] Gagal membuka folder log: ${String(err)}`);
    });
  });

  diagClearBtn.addEventListener("click", () => {
    diagLines.length = 0;
    diagLog.textContent = "";
  });

  tiktokConnectBtn.addEventListener("click", handleTiktokConnect);
  youtubeConnectBtn.addEventListener("click", handleYoutubeConnect);

  settingTiktokUsername.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      handleTiktokConnect();
    }
  });

  settingYoutubeInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      handleYoutubeConnect();
    }
  });

  function toggleSettingsFromBadge(focusTarget) {
    settingsPanel.hidden = !settingsPanel.hidden;
    if (!settingsPanel.hidden) {
      errorBanner.hidden = true;
      focusTarget.focus();
    }
  }

  tiktokBadge.addEventListener("click", () => toggleSettingsFromBadge(settingTiktokUsername));
  youtubeBadge.addEventListener("click", () => toggleSettingsFromBadge(settingYoutubeInput));

  errorBannerClose.addEventListener("click", () => {
    errorBanner.hidden = true;
  });

  settingsCloseBtn.addEventListener("click", () => {
    syncDraftSettings();
    settingsPanel.hidden = true;
  });

  chatViewport.addEventListener("scroll", () => {
    if (appRoot.classList.contains("is-locked")) return;
    if (isNearBottom()) {
      autoScroll = true;
      scrollBottomBtn.hidden = true;
    } else {
      autoScroll = false;
      scrollBottomBtn.hidden = false;
    }
  });

  scrollBottomBtn.addEventListener("click", () => {
    autoScroll = true;
    scrollBottomBtn.hidden = true;
    scrollToBottom();
  });

  lockBtn.addEventListener("click", () => {
    invokeCmd("toggle_lock").catch(() => {});
  });

  closeBtn.addEventListener("click", async () => {
    try {
      if (tauriCore?.invoke) {
        await tauriCore.invoke("close_window");
        return;
      }
      if (tauriWindow?.getCurrentWindow) {
        await tauriWindow.getCurrentWindow().close();
        return;
      }
    } catch (err) {
      console.error("Gagal menutup window:", err);
    }
    window.close();
  });

  async function initTauriSync() {
    if (tauriEvent?.listen) {
      await tauriEvent.listen("overlay-state", (event) => {
        applyOverlayState(event.payload);
      });
      await tauriEvent.listen("open-settings", () => {
        settingsPanel.hidden = false;
        errorBanner.hidden = true;
      });
      await tauriEvent.listen("chat-batch", (event) => {
        appendMessages(event.payload);
      });
      await tauriEvent.listen("tiktok-viewers", (event) => {
        if (tiktokStatus === "connected" || tiktokStatus === "connecting") {
          scheduleViewerPanelUpdate(event.payload);
        }
      });
      await tauriEvent.listen("provider-log", (event) => {
        appendDiagLog(event.payload);
      });
    }
    try {
      const initialState = await invokeCmd("get_state");
      if (initialState) {
        applyOverlayState(initialState);
      }
    } catch (_) {
      // Abaikan jika dijalankan di luar Tauri runtime
    }
  }

  applyOpacityCss(78);
  applyFontSizeCss(14);
  applyViewerFontSizeCss(11);
  initTauriSync();
})();
