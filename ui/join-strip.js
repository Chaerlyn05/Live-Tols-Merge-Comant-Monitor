(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.JoinStripLogic = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : this, function () {
  const BURST_WINDOW_MS = 1500;
  const MIN_DISPLAY_MS = 1200;
  const IDLE_HIDE_MS = 3000;
  const MAX_QUEUE_SIZE = 50;

  function createJoinStripState() {
    return {
      current: null,
      extraCount: 0,
      queue: [],
      recentTimestamps: [],
      displayStartedAt: 0,
      lastActivityAt: 0,
    };
  }

  function pruneRecent(state, now) {
    const cutoff = now - BURST_WINDOW_MS;
    while (state.recentTimestamps.length > 0 && state.recentTimestamps[0] < cutoff) {
      state.recentTimestamps.shift();
    }
  }

  function recordRecent(state, now) {
    pruneRecent(state, now);
    state.recentTimestamps.push(now);
    if (state.recentTimestamps.length > MAX_QUEUE_SIZE) {
      state.recentTimestamps.splice(0, state.recentTimestamps.length - MAX_QUEUE_SIZE);
    }
  }

  function promoteFromQueue(state, now) {
    if (state.queue.length === 0) return false;
    pruneRecent(state, now);
    const newest = state.queue[state.queue.length - 1];
    const extraCount = Math.max(
      state.queue.length - 1,
      state.recentTimestamps.length > 1 ? state.recentTimestamps.length - 1 : 0
    );

    state.current = {
      username: newest.username,
      displayName: newest.displayName,
    };
    state.extraCount = extraCount;
    state.displayStartedAt = now;
    state.queue.length = 0;
    state.recentTimestamps.length = 0;
    return true;
  }

  function enqueueJoin(state, entry, now) {
    const rawName = (entry && (entry.displayName || entry.username)) || "";
    const displayName = String(rawName).trim();
    if (!displayName) return false;

    const username = String((entry && entry.username) || displayName).trim() || displayName;
    state.lastActivityAt = now;
    recordRecent(state, now);

    // Jika tidak ada nama tampil atau masa tampil minimal sudah lewat, langsung tampilkan
    const canReplaceNow =
      state.current === null || now - state.displayStartedAt >= MIN_DISPLAY_MS;

    if (canReplaceNow && state.queue.length === 0) {
      const extraCount = state.recentTimestamps.length > 1 ? state.recentTimestamps.length - 1 : 0;
      state.current = { username, displayName };
      state.extraCount = extraCount;
      state.displayStartedAt = now;
      if (extraCount > 0) {
        state.recentTimestamps.length = 0;
      }
      return true;
    }

    state.queue.push({ username, displayName, ts: now });
    if (state.queue.length > MAX_QUEUE_SIZE) {
      state.queue.splice(0, state.queue.length - MAX_QUEUE_SIZE);
    }

    if (canReplaceNow) {
      return promoteFromQueue(state, now);
    }
    return false;
  }

  function tickJoinStrip(state, now) {
    if (state.current === null) {
      if (state.queue.length > 0) {
        return promoteFromQueue(state, now);
      }
      return false;
    }

    if (state.queue.length > 0 && now - state.displayStartedAt >= MIN_DISPLAY_MS) {
      return promoteFromQueue(state, now);
    }

    const activeAnchor = Math.max(state.lastActivityAt, state.displayStartedAt);
    if (state.queue.length === 0 && now - activeAnchor >= IDLE_HIDE_MS) {
      state.current = null;
      state.extraCount = 0;
      state.recentTimestamps.length = 0;
      return true;
    }

    return false;
  }

  function resetJoinStrip(state) {
    state.current = null;
    state.extraCount = 0;
    state.queue.length = 0;
    state.recentTimestamps.length = 0;
    state.displayStartedAt = 0;
    state.lastActivityAt = 0;
  }

  function nextJoinStripDeadline(state) {
    if (state.current === null) {
      return state.queue.length > 0 ? 0 : null;
    }
    if (state.queue.length > 0) {
      return state.displayStartedAt + MIN_DISPLAY_MS;
    }
    const activeAnchor = Math.max(state.lastActivityAt, state.displayStartedAt);
    return activeAnchor + IDLE_HIDE_MS;
  }

  function formatJoinStripView(state) {
    if (state.current === null) {
      return {
        visible: false,
        username: "",
        name: "",
        suffix: "",
        extraCount: 0,
      };
    }
    const extraCount = state.extraCount > 0 ? state.extraCount : 0;
    return {
      visible: true,
      username: state.current.username,
      name: state.current.displayName,
      suffix: extraCount > 0 ? `+${extraCount} lainnya joined live` : "Joined live",
      extraCount,
    };
  }

  return {
    BURST_WINDOW_MS,
    MIN_DISPLAY_MS,
    IDLE_HIDE_MS,
    MAX_QUEUE_SIZE,
    createJoinStripState,
    enqueueJoin,
    tickJoinStrip,
    resetJoinStrip,
    nextJoinStripDeadline,
    formatJoinStripView,
  };
});
