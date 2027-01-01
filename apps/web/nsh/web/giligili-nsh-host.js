import { createDanmakuLayer } from "./danmaku-layer.js";
import { createLivePlayer } from "./live-player.js";
import {
  captureVideoSnapshot,
  createFallbackAudioSync,
  createVodMsePlayer,
  getMediaSourceConstructor,
  isMseSupported,
} from "./vod-mse.js";

const STORAGE_PREFIX = "nsh:io.github.giligili.web:";
const DEVICE_MODE_STORAGE_KEY = "giligili:web:deviceMode";
const IDB_NAME = "giligili-nsh-web";
const IDB_STORE = "kv";

const SECONDARY_SHORTCUT_KEYS = new Set([
  "k",
  "f",
  "r",
  ",",
  "b",
  "o",
  "/",
  "1",
  "2",
  "3",
  "4",
  "5",
  "6",
  "7",
  "8",
  "9",
]);

const SINGLE_PLAYER_SHORTCUT_KEYS = new Set([
  "f",
  "m",
  "t",
  "d",
  "c",
  "p",
  "l",
  "w",
  "b",
  "q",
  "e",
  "g",
  "u",
  "o",
  "v",
  "z",
  "a",
  "s",
  "[",
  "]",
  ",",
  ".",
  "/",
  "0",
  "1",
  "2",
  "3",
  "4",
  "5",
  "6",
  "7",
  "8",
  "9",
]);

export async function checkNshCapability() {
  const wasm =
    typeof WebAssembly === "object" &&
    typeof WebAssembly.instantiate === "function";
  return {
    ok: wasm,
    wasm,
    requiresWebGpu: false,
    reason: wasm ? undefined : "当前浏览器未启用 WebAssembly",
  };
}

function isMacPlatform() {
  if (typeof navigator === "undefined") return false;
  return /mac/i.test(navigator.platform || navigator.userAgent || "");
}

function sanitizeStatName(value) {
  const cleaned = String(value || "")
    .replace(/[^A-Za-z0-9 ._-]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 120);
  return cleaned || undefined;
}

function openIdb() {
  return new Promise((resolve) => {
    if (typeof indexedDB === "undefined") {
      resolve(null);
      return;
    }
    try {
      const req = indexedDB.open(IDB_NAME, 1);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(IDB_STORE)) {
          db.createObjectStore(IDB_STORE);
        }
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

function canonicalStorageKey(key) {
  const str = String(key ?? "");
  return str.startsWith(STORAGE_PREFIX) ? str.slice(STORAGE_PREFIX.length) : str;
}

const idbCache =
  typeof globalThis !== "undefined"
    ? (globalThis.__giligiliIdbCache ||= new Map())
    : new Map();

if (typeof globalThis !== "undefined") {
  globalThis.__giligiliIdbGet = (key) => {
    const val = idbCache.get(canonicalStorageKey(key));
    return typeof val === "string" ? val : undefined;
  };
  globalThis.__giligiliIdbSet = (key, value) => {
    idbCache.set(canonicalStorageKey(key), String(value ?? ""));
  };
  globalThis.__giligiliIdbDelete = (key) => {
    idbCache.delete(canonicalStorageKey(key));
  };
}

async function hydrateIdbToLocalStorage(db) {
  if (!db) return;
  await new Promise((resolve) => {
    try {
      const tx = db.transaction(IDB_STORE, "readonly");
      const store = tx.objectStore(IDB_STORE);
      const keysReq = store.getAllKeys();
      const valsReq = store.getAll();
      tx.oncomplete = () => {
        const keys = keysReq.result || [];
        const vals = valsReq.result || [];
        for (let i = 0; i < keys.length; i += 1) {
          if (typeof vals[i] !== "string") continue;
          const canonical = canonicalStorageKey(keys[i]);
          idbCache.set(canonical, vals[i]);
          if (typeof localStorage === "undefined" || canonical.includes(":asset:")) {
            continue;
          }
          const fullKey = `${STORAGE_PREFIX}${canonical}`;
          try {
            if (localStorage.getItem(fullKey) === null) {
              localStorage.setItem(fullKey, vals[i]);
            }
          } catch {}
        }
        resolve();
      };
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    } catch {
      resolve();
    }
  });
}

function idbPut(db, key, value) {
  if (!key) return;
  const canonical = canonicalStorageKey(key);
  const str = String(value ?? "");
  idbCache.set(canonical, str);
  if (!db) return;
  try {
    const tx = db.transaction(IDB_STORE, "readwrite");
    tx.objectStore(IDB_STORE).put(str, canonical);
  } catch {}
}

function idbDelete(db, key) {
  if (!key) return;
  const canonical = canonicalStorageKey(key);
  idbCache.delete(canonical);
  if (!db) return;
  try {
    const tx = db.transaction(IDB_STORE, "readwrite");
    tx.objectStore(IDB_STORE).delete(canonical);
  } catch {}
}

export function applySecureSurface(container, args, defaultOn = false) {
  const on = typeof args === "boolean" ? args : Boolean(args?.secure ?? defaultOn);
  if (container?.dataset) {
    if (on) {
      container.dataset.giligiliSecure = "true";
    } else {
      delete container.dataset.giligiliSecure;
    }
  }
  return true;
}

export function normalizeDeviceKind(kind) {
  const raw = String(kind ?? "").trim().toLowerCase();
  if (raw === "phone" || raw === "mobile") return "phone";
  if (raw === "tablet" || raw === "pad") return "tablet";
  if (raw === "tv" || raw === "android_tv" || raw === "android-tv" || raw === "apple_tv") {
    return "tv";
  }
  return "auto";
}

export function buildEnvironmentPayload(options = {}) {
  const mode = String(options.mode ?? "demo").trim().toLowerCase() === "live" ? "live" : "demo";
  const isLive = mode === "live";
  const deviceKind = normalizeDeviceKind(options.deviceKind);
  const isTv = deviceKind === "tv";
  const embedded =
    options.embedded ??
    (typeof window !== "undefined" ? window.top !== window : true);
  const rawMediaBase = String(
    options.mediaBaseUrl || (isLive ? "/bili-media" : "/demo-media"),
  );
  let mediaBaseUrl = rawMediaBase;
  if (
    rawMediaBase.startsWith("/") &&
    !rawMediaBase.startsWith("//") &&
    typeof window !== "undefined" &&
    window.location?.origin &&
    window.location.origin !== "null"
  ) {
    mediaBaseUrl = `${window.location.origin}${rawMediaBase}`.replace(/\/+$/, "");
  }
  const apiBaseUrl = String(options.apiBaseUrl || "/bili-api");
  const storageScope = String(options.storageScope || mode);

  const formFactor = isTv
    ? {
        device_kind: "android_tv",
        responsive_window: false,
      }
    : deviceKind === "phone"
      ? {
          device_kind: "phone",
          smallest_width_dp: 390.0,
          responsive_window: false,
        }
      : deviceKind === "tablet"
        ? {
            device_kind: "tablet",
            smallest_width_dp: 800.0,
            responsive_window: false,
          }
        : {
            device_kind: "handheld",
            responsive_window: true,
          };

  const canPip = Boolean(
    typeof document !== "undefined" && document.pictureInPictureEnabled,
  );
  const hasMediaSession =
    !embedded && typeof navigator !== "undefined" && "mediaSession" in navigator;
  const initialRoute =
    !embedded && typeof window !== "undefined"
      ? `${window.location.pathname}${window.location.search}`
      : undefined;

  return {
    tv: isTv,
    ...formFactor,
    offline: false,
    background_download: false,
    download_notification_permission: false,
    background_audio: false,
    online_audio: true,
    system_media: hasMediaSession,
    audio_disconnect: false,
    playback_tuning: false,
    super_resolution: false,
    flv: true,
    caption_drag: true,
    clipboard: true,
    secure_storage: true,
    system_menu: false,
    card_overflow_button: true,
    pip: canPip,
    multi_window: false,
    can_rotate: false,
    pause_on_link_open: true,
    incoming: false,
    foreground_links: false,
    qr_scan: false,
    voice_search: false,
    screenshot: false,
    app_update: false,
    auto_update_check: false,
    update_check: false,
    fullscreen_input: false,
    cast: false,
    network_proxy: false,
    media_export: false,
    embedded_webview: false,
    error_log: false,
    clear_app_data: false,
    local_backup: isLive,
    live_card_preview: false,
    command_modifier: isMacPlatform(),
    desktop_wide_sidebar: !isTv,
    web_desktop: !isTv && !embedded,
    url_routing: !embedded,
    initial_route: initialRoute,
    web_device_mode: deviceKind,
    mode,
    mediaBaseUrl,
    apiBaseUrl,
    storageScope,
    webDirectory: options.webDirectory,
    shared_accounts: options.webDirectory?.shared === true,
    theme: options.theme || undefined,
    signedIn: options.signedIn ?? !isLive,
  };
}

export function resolveInitialDark(theme) {
  const normalized = String(theme || "").trim().toLowerCase();
  if (normalized === "light") return false;
  if (normalized === "dark") return true;
  return undefined;
}

function detectPlayableCodecs() {
  const codecs = ["video/avc"];
  try {
    const probe = document.createElement("video");
    const { Ctor } = getMediaSourceConstructor();
    const can = (mime) => {
      const res = probe.canPlayType(mime);
      if (res === "probably" || res === "maybe") return true;
      return Boolean(Ctor && typeof Ctor.isTypeSupported === "function" && Ctor.isTypeSupported(mime));
    };
    if (
      can('video/mp4; codecs="hvc1.1.6.L93.B0"') ||
      can('video/mp4; codecs="hev1.1.6.L93.B0"')
    ) {
      codecs.push("video/hevc");
    }
    if (can('video/mp4; codecs="av01.0.05M.08"')) {
      codecs.push("video/av01");
    }
  } catch {}
  return codecs;
}

function clampRate(value) {
  const num = Number(value);
  if (!Number.isFinite(num) || num <= 0) return 1.0;
  return Math.min(4.0, Math.max(0.25, num));
}

function resolvePictureFit(value) {
  if (typeof value === "number" && Number.isFinite(value)) {
    switch (Math.round(value)) {
      case 1:
        return "fill";
      case 2:
        return "cover";
      case 5:
        return "none";
      case 6:
        return "scale-down";
      default:
        return "contain";
    }
  }
  const fit = String(value || "contain").trim().toLowerCase();
  if (fit === "cover" || fit === "crop") return "cover";
  if (fit === "fill" || fit === "stretch") return "fill";
  if (fit === "none" || fit === "original") return "none";
  if (fit === "scale-down" || fit === "scaledown") return "scale-down";
  return "contain";
}

export function mapKeyboardEvent(event, isMac = false) {
  const key = String(event?.key || "");
  if (!key) return null;
  const lower = key.toLowerCase();
  const ctrl = Boolean(event.ctrlKey);
  const meta = Boolean(event.metaKey);
  const alt = Boolean(event.altKey);
  const shift = Boolean(event.shiftKey);

  if (alt && !ctrl && !meta) {
    if (key === "ArrowLeft") {
      return { channel: "giligili.key", value: "back", preventDefault: true };
    }
    if (key === "ArrowRight") {
      return { channel: "giligili.shortcut", value: "alt-right", preventDefault: true };
    }
    return null;
  }

  if ((meta || ctrl) && !alt) {
    if (SECONDARY_SHORTCUT_KEYS.has(lower)) {
      return {
        channel: "giligili.shortcut",
        value: `secondary-${lower}`,
        preventDefault: true,
      };
    }
    if (key === "[" || key === "]") {
      return {
        channel: "giligili.shortcut",
        value: `${isMac ? "cmd" : "ctrl"}-${key}`,
        preventDefault: true,
      };
    }
    return null;
  }

  if (shift && !ctrl && !meta && !alt) {
    if (key === "?" || key === "/") {
      return { channel: "giligili.shortcut", value: "shift-/", preventDefault: true };
    }
    if (key === "ArrowRight") {
      return { channel: "giligili.shortcut", value: "shift-right", preventDefault: true };
    }
    if (key === "Tab") {
      return { channel: "giligili.key", value: "shiftTab", preventDefault: false };
    }
    if (lower.length === 1 && lower >= "a" && lower <= "z") {
      return { channel: "giligili.shortcut", value: `shift-${lower}`, preventDefault: false };
    }
    return null;
  }

  if (ctrl || meta || alt || shift) return null;

  switch (key) {
    case "Escape":
      return { channel: "giligili.key", value: "back", preventDefault: false };
    case "ArrowUp":
      return { channel: "giligili.key", value: "up", preventDefault: true };
    case "ArrowDown":
      return { channel: "giligili.key", value: "down", preventDefault: true };
    case "ArrowLeft":
      return { channel: "giligili.key", value: "left", preventDefault: true };
    case "ArrowRight":
      return { channel: "giligili.key", value: "right", preventDefault: true };
    case "Enter":
      return { channel: "giligili.key", value: "ok", preventDefault: false };
    case "Tab":
      return { channel: "giligili.key", value: "tab", preventDefault: false };
    case " ":
      return { channel: "giligili.key", value: "media_play_pause", preventDefault: true };
    case "PageUp":
      return { channel: "giligili.key", value: "pageUp", preventDefault: true };
    case "PageDown":
      return { channel: "giligili.key", value: "pageDown", preventDefault: true };
    case "F5":
      return { channel: "giligili.shortcut", value: "secondary-r", preventDefault: true };
    case "?":
      return { channel: "giligili.shortcut", value: "shift-/", preventDefault: true };
    default:
      break;
  }

  if (SINGLE_PLAYER_SHORTCUT_KEYS.has(lower)) {
    return {
      channel: "giligili.shortcut",
      value: lower,
      preventDefault: lower === "/",
    };
  }

  return null;
}

function sameStringList(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

export function createVideoStage(ctx, resolveUrl, hooks) {
  const root = document.createElement("div");
  root.dataset.giligiliStage = "video";
  Object.assign(root.style, {
    position: "relative",
    width: "100%",
    height: "100%",
    overflow: "hidden",
    backgroundColor: "#000",
    userSelect: "none",
  });

  const video = document.createElement("video");
  video.playsInline = true;
  video.preload = "auto";
  video.setAttribute("playsinline", "");
  video.setAttribute("webkit-playsinline", "");
  Object.assign(video.style, {
    width: "100%",
    height: "100%",
    display: "block",
    objectFit: "contain",
    backgroundColor: "#000",
    transformOrigin: "center center",
  });

  const audioEl = document.createElement("audio");
  audioEl.preload = "auto";

  root.append(video);
  const overlayLayer = createDanmakuLayer(root, video, (bounds) => ctx.emit("captionBounds", bounds));

  let destroyed = false;
  let sessionId = 0;
  let loadToken = 0;
  let candidates = [];
  let audioCandidates = [];
  let candidateIndex = 0;
  let retryCount = 0;
  let expectedMs = 0;
  let initialPositionMs = 0;
  let pendingInitialSeek = false;
  let requestedPlaying = false;
  let isLiveStream = false;
  let isAudioOnly = false;
  let baseRate = 1.0;
  let holdRate = 0;
  let volumeLevel = 1.0;
  let isMuted = false;
  let audioDelayMs = 0;
  let released = false;
  let lastError = null;
  let loadStartedAt = 0;
  let firstFrameMs = 0;
  let syntheticFrames = 0;
  let externalSeekRevision = 0;
  let skipSeconds = 10;
  let sourceTitle = "GiliGili";
  let sourceArtist = "";
  let sourceShareUrl = "";
  let sourceArtworkUrl = "";
  let sourceSystemMedia = true;
  let sourcePrevious = false;
  let sourceNext = false;
  let sourceDeclaredFps = 0;
  let videoMimeType = "";
  let rafId = 0;
  let statusTimer = 0;

  let activeVodMse = null;
  let activeVodInitController = null;
  let activeFallbackSync = null;
  let activeLivePlayer = null;
  let activeSnapshot = null;
  let engineStats = {
    decoder: "HTML5 Video",
    audioDecoder: "Browser Audio",
    videoCodec: "",
    audioCodec: "",
    sampleRate: 0,
    channels: 0,
    candidate: 0,
    retries: 0,
  };

  function activeRate() {
    return isLiveStream ? 1.0 : holdRate > 0 ? holdRate : baseRate;
  }

  function clearSnapshot() {
    if (activeSnapshot) {
      activeSnapshot.clear();
      activeSnapshot = null;
    }
  }

  function teardownEngines() {
    if (activeVodInitController) {
      activeVodInitController.abort();
      activeVodInitController = null;
    }
    if (activeVodMse) {
      activeVodMse.destroy();
      activeVodMse = null;
    }
    if (activeFallbackSync) {
      activeFallbackSync.destroy();
      activeFallbackSync = null;
    }
    if (activeLivePlayer) {
      activeLivePlayer.destroy();
      activeLivePlayer = null;
    }
  }

  function currentPositionMs() {
    if (isLiveStream) return 0;
    const sec = Number(video.currentTime);
    if (!Number.isFinite(sec) || sec < 0) return initialPositionMs;
    return Math.round(sec * 1000);
  }

  function currentDurationMs() {
    if (isLiveStream) return 0;
    if (activeVodMse && activeVodMse.durationSec > 0) {
      return Math.round(activeVodMse.durationSec * 1000);
    }
    const dur = Number(video.duration);
    if (Number.isFinite(dur) && dur > 0) {
      return Math.round(dur * 1000);
    }
    return expectedMs;
  }

  function currentBufferedMs() {
    try {
      const ranges = video.buffered;
      if (!ranges || ranges.length === 0) return 0;
      const now = video.currentTime || 0;
      for (let i = 0; i < ranges.length; i += 1) {
        const start = ranges.start(i);
        const end = ranges.end(i);
        if (now >= start - 0.5 && now <= end + 0.5) {
          return Math.round(end * 1000);
        }
      }
      return Math.round(ranges.end(ranges.length - 1) * 1000);
    } catch {
      return 0;
    }
  }

  function currentBufferAheadMs() {
    const endMs = currentBufferedMs();
    const posMs = isLiveStream ? Math.round((video.currentTime || 0) * 1000) : currentPositionMs();
    return Math.max(0, endMs - posMs);
  }

  function currentPhase() {
    if (lastError) return "error";
    if (released) return "paused";
    if (video.ended && !isLiveStream) return "ended";
    if (video.readyState < 2) {
      return candidates.length > 0 || audioCandidates.length > 0 ? "loading" : "paused";
    }
    if (!video.paused) return "ready";
    return "paused";
  }

  function renderedFrameCount() {
    try {
      if (typeof video.getVideoPlaybackQuality === "function") {
        const q = video.getVideoPlaybackQuality();
        if (q && q.totalVideoFrames > 0) return q.totalVideoFrames;
      }
    } catch {}
    return syntheticFrames;
  }

  function droppedFrameCount() {
    try {
      if (typeof video.getVideoPlaybackQuality === "function") {
        const q = video.getVideoPlaybackQuality();
        if (q && q.droppedVideoFrames > 0) return q.droppedVideoFrames;
      }
    } catch {}
    return 0;
  }

  function updateMediaSessionMetadata() {
    if (!hooks.mediaSessionEnabled || !sourceSystemMedia || typeof navigator === "undefined" || !navigator.mediaSession) {
      return;
    }
    try {
      if (typeof MediaMetadata === "function") {
        const artwork = sourceArtworkUrl
          ? [{ src: sourceArtworkUrl, sizes: "320x320", type: "image/jpeg" }]
          : [];
        navigator.mediaSession.metadata = new MediaMetadata({
          title: sourceTitle || "GiliGili",
          artist: sourceArtist || "",
          album: "GiliGili",
          artwork,
        });
      }
    } catch {}
  }

  function updateMediaSessionPlayback() {
    if (!hooks.mediaSessionEnabled || !sourceSystemMedia || typeof navigator === "undefined" || !navigator.mediaSession) {
      return;
    }
    try {
      if (!sessionId || released) {
        navigator.mediaSession.playbackState = "none";
        return;
      }
      navigator.mediaSession.playbackState =
        !video.paused && !video.ended ? "playing" : "paused";
      if (
        !isLiveStream &&
        typeof navigator.mediaSession.setPositionState === "function"
      ) {
        const durSec = currentDurationMs() / 1000;
        const posSec = Math.max(0, Math.min(durSec, currentPositionMs() / 1000));
        const rate = activeRate();
        if (Number.isFinite(durSec) && durSec > 0 && Number.isFinite(posSec) && rate > 0) {
          navigator.mediaSession.setPositionState({
            duration: durSec,
            playbackRate: rate,
            position: posSec,
          });
        }
      }
    } catch {}
  }

  function seekToMs(targetMs, isExternal = false) {
    if (isLiveStream || !Number.isFinite(targetMs) || targetMs < 0) return;
    const durMs = currentDurationMs();
    const clampedMs = durMs > 0 ? Math.min(durMs, Math.max(0, Math.round(targetMs))) : Math.max(0, Math.round(targetMs));
    initialPositionMs = clampedMs;
    if (isExternal) {
      externalSeekRevision += 1;
    }
    if (activeVodMse) {
      activeVodMse.seek(clampedMs / 1000);
    } else {
      try {
        video.currentTime = clampedMs / 1000;
      } catch {
        pendingInitialSeek = true;
      }
      activeFallbackSync?.sync(true);
    }
    renderOverlaysNow();
    updateMediaSessionPlayback();
    emitStatus();
  }

  function installMediaSessionHandlers() {
    if (!hooks.mediaSessionEnabled || typeof navigator === "undefined" || !navigator.mediaSession) {
      return;
    }
    const ms = navigator.mediaSession;
    const bind = (action, handler) => {
      try {
        ms.setActionHandler(action, handler);
      } catch {}
    };
    hooks.setMediaSessionOwner(video);
    bind("play", () => {
      if (destroyed) return;
      requestedPlaying = true;
      playMedia();
    });
    bind("pause", () => {
      if (destroyed) return;
      requestedPlaying = false;
      video.pause();
      activeFallbackSync?.pause();
      updateMediaSessionPlayback();
      emitStatus("paused");
    });
    bind("seekbackward", (details) => {
      if (destroyed || isLiveStream) return;
      const offsetSec = Number(details?.seekOffset) || skipSeconds || 10;
      seekToMs(Math.max(0, currentPositionMs() - offsetSec * 1000), true);
    });
    bind("seekforward", (details) => {
      if (destroyed || isLiveStream) return;
      const offsetSec = Number(details?.seekOffset) || skipSeconds || 10;
      seekToMs(currentPositionMs() + offsetSec * 1000, true);
    });
    bind("seekto", (details) => {
      if (destroyed || isLiveStream || !Number.isFinite(details?.seekTime)) return;
      seekToMs(details.seekTime * 1000, true);
    });
    bind("previoustrack", sourcePrevious
      ? () => {
          if (!destroyed && sessionId) {
            ctx.emit("skip", { id: sessionId, direction: "previous" });
          }
        }
      : null);
    bind("nexttrack", sourceNext
      ? () => {
          if (!destroyed && sessionId) {
            ctx.emit("skip", { id: sessionId, direction: "next" });
          }
        }
      : null);
  }

  function clearMediaSessionIfOwned() {
    if (!hooks.mediaSessionEnabled || typeof navigator === "undefined" || !navigator.mediaSession) {
      return;
    }
    if (!hooks.isMediaSessionOwner(video)) return;
    hooks.clearMediaSessionOwner(video);
    try {
      navigator.mediaSession.playbackState = "none";
      for (const action of [
        "play",
        "pause",
        "seekbackward",
        "seekforward",
        "seekto",
        "previoustrack",
        "nexttrack",
      ]) {
        try {
          navigator.mediaSession.setActionHandler(action, null);
        } catch {}
      }
    } catch {}
  }

  function emitStatus(overridePhase) {
    if (destroyed || !sessionId) return;
    const ready = video.readyState >= 2;
    if (ready && firstFrameMs === 0) {
      firstFrameMs = Math.max(1, Math.round(performance.now() - loadStartedAt));
    }
    const phase = overridePhase || currentPhase();
    const isPlaying = phase === "ready" && !video.paused && !video.ended;
    if (isPlaying) syntheticFrames += 1;

    ctx.emit("status", {
      id: sessionId,
      phase,
      state: phase,
      foreground: true,
      requested: requestedPlaying,
      videoFailure: Boolean(lastError),
      errorCategory: lastError ? "io" : "",
      systemLight: null,
      firstFrame: ready && !isAudioOnly,
      audioReady: ready,
      backgroundAudio: false,
      firstFrameMs,
      playing: isPlaying,
      positionMs: currentPositionMs(),
      externalSeekRevision,
      bufferedMs: currentBufferedMs(),
      durationMs: currentDurationMs(),
      speed: activeRate(),
      width: video.videoWidth || (isAudioOnly ? 0 : 960),
      height: video.videoHeight || (isAudioOnly ? 0 : 540),
      pixelRatio: 1.0,
      decoder: sanitizeStatName(engineStats.decoder) || "HTML5 Video",
      renderedFrames: renderedFrameCount(),
      droppedFrames: droppedFrameCount(),
      candidate: candidateIndex,
      retries: retryCount,
      released,
      error: lastError,
    });
  }

  async function playMedia() {
    if (destroyed || (candidates.length === 0 && audioCandidates.length === 0)) return;
    lastError = null;
    if (!isLiveStream) {
      video.playbackRate = activeRate();
    }
    video.volume = Math.min(1, Math.max(0, volumeLevel));
    video.muted = isMuted || volumeLevel <= 0;
    try {
      await video.play();
      activeFallbackSync?.play();
      updateMediaSessionPlayback();
      emitStatus();
    } catch (err) {
      if (err && (err.name === "NotAllowedError" || err.name === "AbortError")) {
        if (err.name === "NotAllowedError" && !video.muted) {
          video.muted = true;
          try {
            await video.play();
            activeFallbackSync?.play();
            updateMediaSessionPlayback();
            emitStatus();
            return;
          } catch {}
        }
        emitStatus();
        return;
      }
      handleVodFallbackFailure(String(err?.message ?? err));
    }
  }

  function handleVodFallbackFailure(reason) {
    if (destroyed || activeLivePlayer || activeVodMse || activeVodInitController) return;
    if (candidateIndex + 1 < candidates.length) {
      candidateIndex += 1;
      retryCount += 1;
      loadDirectFallback(candidateIndex);
      return;
    }
    clearSnapshot();
    lastError = reason || "媒体流加载失败";
    emitStatus("error");
  }

  function loadDirectFallback(index) {
    const resolvedVideo = candidates.map(resolveUrl).filter(Boolean);
    const resolvedAudio = audioCandidates.map(resolveUrl).filter(Boolean);
    const targetUrl =
      isAudioOnly && resolvedAudio.length > 0
        ? resolvedAudio[index] || resolvedAudio[0]
        : resolvedVideo[index] || resolvedAudio[0];

    if (!targetUrl) {
      clearSnapshot();
      lastError = "未提供可播放的视频地址";
      emitStatus("error");
      return;
    }

    lastError = null;
    released = false;
    firstFrameMs = 0;
    loadStartedAt = performance.now();
    engineStats = {
      decoder: resolvedAudio.length > 0 && !isAudioOnly ? "HTML5 Dual-Element" : "HTML5 Video",
      audioDecoder: resolvedAudio.length > 0 ? "HTML5 Audio" : "Browser Audio",
      videoCodec: "",
      audioCodec: "",
      sampleRate: 0,
      channels: 0,
      candidate: index,
      retries: retryCount,
    };

    video.src = targetUrl;
    video.playbackRate = activeRate();
    video.volume = Math.min(1, Math.max(0, volumeLevel));
    video.muted = isMuted || volumeLevel <= 0;
    video.load();

    if (activeFallbackSync) {
      activeFallbackSync.destroy();
      activeFallbackSync = null;
    }
    if (!isAudioOnly && resolvedAudio.length > 0) {
      activeFallbackSync = createFallbackAudioSync({
        video,
        audioEl,
        audioCandidates: resolvedAudio,
        getBaseRate: activeRate,
        getVolume: () => volumeLevel,
        isMuted: () => isMuted,
        audioDelayMs,
      });
    }

    emitStatus("loading");
  }

  async function startVodSession(token) {
    const resolvedVideo = candidates.map(resolveUrl).filter(Boolean);
    const resolvedAudio = audioCandidates.map(resolveUrl).filter(Boolean);
    const wantMse =
      isMseSupported() &&
      (resolvedAudio.length > 0 ||
        resolvedVideo.some((u) => /\.m4s(\?|$)/i.test(u)) ||
        (isAudioOnly && resolvedAudio.length > 0));

    loadStartedAt = performance.now();
    firstFrameMs = 0;
    lastError = null;
    released = false;
    emitStatus("loading");

    if (wantMse) {
      if (activeVodInitController) {
        activeVodInitController.abort();
      }
      const vodInitController = new AbortController();
      activeVodInitController = vodInitController;
      const mseResult = await createVodMsePlayer({
        video,
        videoCandidates: isAudioOnly ? [] : resolvedVideo,
        audioCandidates: resolvedAudio,
        initialPositionSec: initialPositionMs / 1000,
        audioDelayMs,
        signal: vodInitController.signal,
        onStats(stats) {
          if (destroyed || token !== loadToken) return;
          engineStats = { ...engineStats, ...stats };
          candidateIndex = stats.candidate ?? candidateIndex;
          retryCount = stats.retries ?? retryCount;
        },
        onCandidateChange(nextIdx, retries) {
          if (destroyed || token !== loadToken) return;
          candidateIndex = nextIdx;
          retryCount = retries;
        },
        onError(msg) {
          if (destroyed || token !== loadToken) return;
          clearSnapshot();
          lastError = msg || "MSE 媒体流读取失败";
          emitStatus("error");
        },
      });
      if (activeVodInitController === vodInitController) {
        activeVodInitController = null;
      }

      if (destroyed || token !== loadToken || vodInitController.signal.aborted) {
        if (mseResult?.ok) mseResult.destroy();
        return;
      }

      if (mseResult && mseResult.ok) {
        activeVodMse = mseResult;
        engineStats = { ...engineStats, ...mseResult.getStats() };
        pendingInitialSeek = false;
        video.playbackRate = activeRate();
        video.volume = Math.min(1, Math.max(0, volumeLevel));
        video.muted = isMuted || volumeLevel <= 0;
        if (requestedPlaying) {
          playMedia();
        } else {
          emitStatus();
        }
        return;
      }
    }

    if (destroyed || token !== loadToken) return;
    loadDirectFallback(0);
  }

  function startLiveSession(token) {
    const resolvedVideo = candidates.map(resolveUrl).filter(Boolean);
    loadStartedAt = performance.now();
    firstFrameMs = 0;
    lastError = null;
    released = false;
    video.volume = Math.min(1, Math.max(0, volumeLevel));
    video.muted = isMuted || volumeLevel <= 0;
    emitStatus("loading");

    activeLivePlayer = createLivePlayer({
      video,
      candidates: resolvedVideo,
      videoMimeType,
      audioOnly: isAudioOnly,
      onStats(stats) {
        if (destroyed || token !== loadToken) return;
        engineStats = { ...engineStats, ...stats };
        candidateIndex = stats.candidate ?? candidateIndex;
        retryCount = stats.retries ?? retryCount;
      },
      onCandidateChange(nextIdx, retries) {
        if (destroyed || token !== loadToken) return;
        candidateIndex = nextIdx;
        retryCount = retries;
      },
      onReadyToPlay() {
        if (destroyed || token !== loadToken) return;
        if (requestedPlaying && video.paused) {
          playMedia();
        }
      },
      onError(msg) {
        if (destroyed || token !== loadToken) return;
        clearSnapshot();
        lastError = msg || "直播流播放失败";
        emitStatus("error");
      },
    });
  }

  function renderOverlaysNow() {
    if (destroyed) return;
    overlayLayer.render(currentPositionMs());
  }

  function tickOverlay() {
    if (destroyed) return;
    renderOverlaysNow();
    if ((!video.paused && !video.ended) || overlayLayer.hasActiveLiveItems()) {
      rafId = requestAnimationFrame(tickOverlay);
    } else {
      rafId = 0;
    }
  }

  function ensureOverlayLoop() {
    renderOverlaysNow();
    if (!rafId && ((!video.paused && !video.ended) || overlayLayer.hasActiveLiveItems())) {
      rafId = requestAnimationFrame(tickOverlay);
    }
  }

  const onEnterPip = () => {
    hooks.onPipChange(true);
  };

  const onLeavePip = () => {
    hooks.onPipChange(false);
  };

  video.addEventListener("enterpictureinpicture", onEnterPip);
  video.addEventListener("leavepictureinpicture", onLeavePip);

  video.addEventListener("loadedmetadata", () => {
    if (pendingInitialSeek && initialPositionMs > 0 && !isLiveStream) {
      pendingInitialSeek = false;
      try {
        video.currentTime = initialPositionMs / 1000;
      } catch {}
    }
    updateMediaSessionPlayback();
    emitStatus();
    renderOverlaysNow();
  });

  video.addEventListener("loadeddata", () => {
    clearSnapshot();
    emitStatus();
    renderOverlaysNow();
    if (requestedPlaying && video.paused) {
      playMedia();
    }
  });

  video.addEventListener("canplay", () => {
    emitStatus();
    if (requestedPlaying && video.paused) {
      playMedia();
    }
  });

  video.addEventListener("play", () => {
    ensureOverlayLoop();
    updateMediaSessionPlayback();
    emitStatus();
  });

  video.addEventListener("playing", () => {
    clearSnapshot();
    activeFallbackSync?.sync(false);
    ensureOverlayLoop();
    updateMediaSessionPlayback();
    emitStatus("ready");
  });

  video.addEventListener("pause", () => {
    activeFallbackSync?.pause();
    updateMediaSessionPlayback();
    renderOverlaysNow();
    emitStatus();
  });

  video.addEventListener("waiting", () => {
    emitStatus("buffering");
  });

  video.addEventListener("seeked", () => {
    activeFallbackSync?.sync(true);
    updateMediaSessionPlayback();
    renderOverlaysNow();
    emitStatus();
  });

  video.addEventListener("ratechange", () => {
    activeFallbackSync?.sync(false);
    updateMediaSessionPlayback();
    emitStatus();
  });

  video.addEventListener("ended", () => {
    activeFallbackSync?.pause();
    updateMediaSessionPlayback();
    renderOverlaysNow();
    if (!isLiveStream) {
      emitStatus("ended");
    }
  });

  video.addEventListener("error", () => {
    if (activeLivePlayer || activeVodMse || activeVodInitController) return;
    const code = video.error ? video.error.code : 0;
    handleVodFallbackFailure(`视频解码或网络读取错误 (code ${code})`);
  });

  statusTimer = window.setInterval(() => {
    if (!destroyed && sessionId && !video.paused && !video.ended) {
      updateMediaSessionPlayback();
      emitStatus();
    }
  }, 250);

  hooks.setActiveVideo(video);

  return {
    element: root,
    setProp(name, value) {
      if (destroyed) return;
      switch (name) {
        case "source": {
          if (!value || typeof value !== "object") {
            loadToken += 1;
            requestedPlaying = false;
            released = true;
            clearSnapshot();
            teardownEngines();
            video.pause();
            emitStatus("paused");
            sessionId = 0;
            candidates = [];
            audioCandidates = [];
            isLiveStream = false;
            isAudioOnly = false;
            video.removeAttribute("src");
            video.load();
            overlayLayer.reset();
            clearMediaSessionIfOwned();
            return;
          }

          const nextId = Number(value.id || 0);
          const nextVideo = Array.isArray(value.video) ? value.video.filter(Boolean) : [];
          const nextAudio = Array.isArray(value.audio) ? value.audio.filter(Boolean) : [];
          const nextLive = Boolean(value.live);
          const nextAudioOnly = Boolean(value.audioOnly);

          if (
            nextId === sessionId &&
            nextId > 0 &&
            nextLive === isLiveStream &&
            nextAudioOnly === isAudioOnly &&
            sameStringList(nextVideo, candidates) &&
            sameStringList(nextAudio, audioCandidates)
          ) {
            sourceTitle = String(value.title || sourceTitle || "GiliGili");
            sourceArtist = String(value.artist || sourceArtist || "");
            sourceShareUrl = String(value.shareUrl || sourceShareUrl || "");
            sourceSystemMedia = value.systemMedia !== false;
            skipSeconds = Number(value.skipSeconds) || skipSeconds || 10;
            sourcePrevious = Boolean(value.previous);
            sourceNext = Boolean(value.next);
            updateMediaSessionMetadata();
            installMediaSessionHandlers();
            return;
          }

          const prevPosMs = currentPositionMs();
          const nextPosMs = Number(value.positionMs || 0);
          const isQualitySwitch =
            !nextLive &&
            !isLiveStream &&
            !nextAudioOnly &&
            sessionId > 0 &&
            video.readyState >= 2 &&
            video.videoWidth > 0 &&
            ((value.shareUrl && value.shareUrl === sourceShareUrl) ||
              (value.title &&
                value.title === sourceTitle &&
                Math.abs(nextPosMs - prevPosMs) < 15000));

          clearSnapshot();
          if (isQualitySwitch) {
            activeSnapshot = captureVideoSnapshot(video, root);
          }

          loadToken += 1;
          const token = loadToken;
          teardownEngines();

          sessionId = nextId;
          candidates = nextVideo;
          audioCandidates = nextAudio;
          candidateIndex = 0;
          retryCount = 0;
          expectedMs = Number(value.expectedMs || 0);
          initialPositionMs = nextPosMs;
          pendingInitialSeek = !nextLive && initialPositionMs > 0;
          requestedPlaying = value.playing !== false;
          isLiveStream = nextLive;
          isAudioOnly = nextAudioOnly;
          videoMimeType = String(value.videoMimeType || "");
          baseRate = clampRate(value.speed ?? 1.0);
          holdRate = 0;
          isMuted = Boolean(value.muted);
          sourceTitle = String(value.title || "GiliGili");
          sourceArtist = String(value.artist || "");
          sourceShareUrl = String(value.shareUrl || "");
          if (!isQualitySwitch) {
            sourceArtworkUrl = "";
          }
          sourceSystemMedia = value.systemMedia !== false;
          skipSeconds = Number(value.skipSeconds) || 10;
          sourcePrevious = Boolean(value.previous);
          sourceNext = Boolean(value.next);
          sourceDeclaredFps = Number(value.sourceFps || 0) || 0;

          hooks.setActiveVideo(video);
          updateMediaSessionMetadata();
          installMediaSessionHandlers();

          if (isLiveStream) {
            startLiveSession(token);
          } else {
            startVodSession(token);
          }
          break;
        }
        case "volume": {
          const v = Number(value);
          if (Number.isFinite(v)) {
            volumeLevel = Math.min(1, Math.max(0, v));
            video.volume = volumeLevel;
            video.muted = isMuted || volumeLevel <= 0;
            activeFallbackSync?.sync(false);
          }
          break;
        }
        case "audioDelayMs": {
          const ms = Number(value);
          if (Number.isFinite(ms)) {
            audioDelayMs = Math.max(-5000, Math.min(5000, Math.round(ms)));
            activeVodMse?.setAudioDelayMs(audioDelayMs);
            activeFallbackSync?.setAudioDelayMs(audioDelayMs);
          }
          break;
        }
        case "pictureFit": {
          video.style.objectFit = resolvePictureFit(value);
          overlayLayer.placeCaption();
          break;
        }
        case "pictureTransform": {
          if (Array.isArray(value) && value.length >= 4) {
            const [a, b, c, d] = value.map(Number);
            if ([a, b, c, d].every(Number.isFinite)) {
              video.style.transform = `matrix(${a}, ${b}, ${c}, ${d}, 0, 0)`;
            }
          } else {
            video.style.transform = "none";
          }
          break;
        }
        case "overlay": {
          overlayLayer.setTimeline(value);
          ensureOverlayLoop();
          break;
        }
        case "danmaku": {
          overlayLayer.setDanmakuEnabled(Boolean(value));
          renderOverlaysNow();
          break;
        }
        case "subtitles": {
          overlayLayer.setSubtitlesEnabled(Boolean(value));
          renderOverlaysNow();
          break;
        }
        case "captionLayout": {
          overlayLayer.setCaptionLayout(value);
          renderOverlaysNow();
          break;
        }
        case "windowBrightness": {
          const b = Number(value || 0);
          if (Number.isFinite(b) && b > 0) {
            const norm = b > 100 ? b / 255 : b / 100;
            const factor = Math.min(1.35, Math.max(0.55, 0.65 + norm * 0.6));
            video.style.filter = `brightness(${factor.toFixed(3)})`;
          } else {
            video.style.filter = "none";
          }
          break;
        }
        default:
          break;
      }
    },
    command(name, args) {
      if (destroyed) return;
      if (
        isLiveStream &&
        (name === "seek" ||
          name === "forward" ||
          name === "rewind" ||
          name === "rate" ||
          name === "hold")
      ) {
        return;
      }
      switch (name) {
        case "play":
          requestedPlaying = true;
          playMedia();
          break;
        case "pause":
          requestedPlaying = false;
          video.pause();
          activeFallbackSync?.pause();
          updateMediaSessionPlayback();
          emitStatus("paused");
          break;
        case "toggle":
          if (video.paused || video.ended) {
            requestedPlaying = true;
            playMedia();
          } else {
            requestedPlaying = false;
            video.pause();
            activeFallbackSync?.pause();
            updateMediaSessionPlayback();
            emitStatus("paused");
          }
          break;
        case "stop":
          loadToken += 1;
          requestedPlaying = false;
          released = true;
          clearSnapshot();
          teardownEngines();
          video.pause();
          updateMediaSessionPlayback();
          emitStatus("paused");
          break;
        case "seek": {
          const targetMs = Number(
            args && typeof args === "object" ? (args.positionMs ?? args.ms ?? 0) : args,
          );
          if (Number.isFinite(targetMs) && targetMs >= 0) {
            seekToMs(targetMs, false);
          }
          break;
        }
        case "forward":
        case "rewind": {
          const delta = (skipSeconds || 10) * 1000 * (name === "forward" ? 1 : -1);
          seekToMs(Math.max(0, currentPositionMs() + delta), false);
          break;
        }
        case "rate": {
          baseRate = clampRate(args && typeof args === "object" ? args.speed : args);
          video.playbackRate = activeRate();
          activeFallbackSync?.sync(false);
          updateMediaSessionPlayback();
          emitStatus();
          break;
        }
        case "hold": {
          const nextHold = Number(args && typeof args === "object" ? args.speed : args);
          holdRate = Number.isFinite(nextHold) && nextHold > 0 ? clampRate(nextHold) : 0;
          video.playbackRate = activeRate();
          activeFallbackSync?.sync(false);
          updateMediaSessionPlayback();
          emitStatus();
          break;
        }
        case "volume": {
          const v = Number(args);
          if (Number.isFinite(v)) {
            volumeLevel = Math.min(1, Math.max(0, v));
            video.volume = volumeLevel;
            video.muted = isMuted || volumeLevel <= 0;
            activeFallbackSync?.sync(false);
          }
          break;
        }
        case "audioDelayMs": {
          const ms = Number(args);
          if (Number.isFinite(ms)) {
            audioDelayMs = Math.max(-5000, Math.min(5000, Math.round(ms)));
            activeVodMse?.setAudioDelayMs(audioDelayMs);
            activeFallbackSync?.setAudioDelayMs(audioDelayMs);
          }
          break;
        }
        case "mute": {
          isMuted = Boolean(args && typeof args === "object" ? args.muted : args);
          video.muted = isMuted || volumeLevel <= 0;
          activeFallbackSync?.sync(false);
          emitStatus();
          break;
        }
        case "previous":
        case "next": {
          if (sessionId) {
            ctx.emit("skip", { id: sessionId, direction: name });
          }
          break;
        }
        case "mediaArtwork": {
          if (
            args &&
            typeof args === "object" &&
            Number(args.id) === sessionId &&
            typeof args.jpeg === "string" &&
            args.jpeg.trim()
          ) {
            sourceArtworkUrl = `data:image/jpeg;base64,${args.jpeg.trim()}`;
            updateMediaSessionMetadata();
          }
          break;
        }
        case "statistics": {
          const liveStats = activeLivePlayer?.getStats() || activeVodMse?.getStats() || engineStats;
          ctx.emit("statistics", {
            id: sessionId,
            request: Number(args) || 0,
            width: video.videoWidth || 0,
            height: video.videoHeight || 0,
            decoder: sanitizeStatName(liveStats.decoder) || "HTML5 Video",
            audioDecoder: sanitizeStatName(liveStats.audioDecoder) || "Browser Audio",
            videoCodec: sanitizeStatName(liveStats.videoCodec),
            audioCodec: sanitizeStatName(liveStats.audioCodec),
            sourceFps: sourceDeclaredFps > 0 ? sourceDeclaredFps : undefined,
            sampleRate: liveStats.sampleRate || undefined,
            channels: liveStats.channels || undefined,
            firstFrameMs: firstFrameMs > 0 ? firstFrameMs : undefined,
            renderedFrames: renderedFrameCount(),
            droppedFrames: droppedFrameCount(),
            bufferMs: currentBufferAheadMs(),
            candidate: liveStats.candidate ?? candidateIndex,
            retries: liveStats.retries ?? retryCount,
            decoderKind: "hardware",
            videoOutput: "surface",
          });
          break;
        }
        default:
          break;
      }
    },
    destroy() {
      destroyed = true;
      loadToken += 1;
      clearSnapshot();
      teardownEngines();
      clearMediaSessionIfOwned();
      hooks.clearActiveVideo(video);
      video.removeEventListener("enterpictureinpicture", onEnterPip);
      video.removeEventListener("leavepictureinpicture", onLeavePip);
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      if (statusTimer) {
        clearInterval(statusTimer);
        statusTimer = 0;
      }
      overlayLayer.destroy();
      try {
        video.pause();
        video.removeAttribute("src");
        video.load();
      } catch {}
      try {
        audioEl.pause();
        audioEl.removeAttribute("src");
      } catch {}
    },
  };
}

function clearLegacyAccounts(db) {
  const sanitize = (raw) => {
    const state = JSON.parse(raw);
    if (!state || !("accounts" in state || "selected_mid" in state || "purposes" in state || "buvid" in state)) return raw;
    delete state.accounts;
    delete state.selected_mid;
    delete state.purposes;
    delete state.buvid;
    return JSON.stringify(state);
  };
  const isLiveState = (key) => key.startsWith("giligili:") && key.endsWith(":live_state");
  for (const [key, raw] of idbCache) {
    if (!isLiveState(key)) continue;
    try {
      const clean = sanitize(raw);
      if (clean !== raw) idbPut(db, key, clean);
    } catch {
      idbDelete(db, key);
    }
  }
  try {
    for (const key of Object.keys(localStorage)) {
      if (!isLiveState(canonicalStorageKey(key))) continue;
      try {
        const raw = localStorage.getItem(key);
        const clean = sanitize(raw);
        if (clean !== raw) localStorage.setItem(key, clean);
      } catch {
        localStorage.removeItem(key);
      }
    }
  } catch {}
}

async function openWebSession(scope) {
  const ticket = new URLSearchParams(location.hash.slice(1)).get("gili-launch");
  if (ticket) history.replaceState(history.state, "", location.pathname + location.search);
  const launch = ticket || sessionStorage.getItem("gili.web.launch") || "";
  sessionStorage.removeItem("gili.web.launch");
  const independent = `gili.web.independent.${scope || "live"}`;
  let previous = sessionStorage.getItem("gili.web.session");
  if (!previous && !launch) {
    try { previous = localStorage.getItem(independent); } catch {}
  }
  const headers = { "Content-Type": "application/json" };
  if (previous && !launch) headers["X-Gili-Session"] = previous;
  const start = (ticket) => fetch("/bili-api/session", {
    method: "POST", headers, body: JSON.stringify({ ticket }), redirect: "error",
  });
  let response = await start(launch);
  if (launch && response.status === 401) response = await start("");
  if (!response.ok) throw new Error("无法创建网页会话");
  const { session, directory } = await response.json();
  sessionStorage.setItem("gili.web.session", session);
  if (!directory.shared) {
    try { localStorage.setItem(independent, session); } catch {}
  }
  return directory;
}

export async function mountNshApp(container, options = {}) {
  if (!container || !(container instanceof HTMLElement)) {
    throw new Error("mountNshApp 需要有效的 DOM 容器元素");
  }

  const assetBaseUrl = options.baseURL || new URL("./", import.meta.url).href;
  const nshJsUrl = options.nshJsUrl || new URL("./nsh.js", import.meta.url).href;
  const wasmUrl = options.wasmUrl || new URL("./giligili-nsh.wasm", import.meta.url).href;
  const glueUrl = options.glueUrl || new URL("./nsh-bindgen.js", import.meta.url).href;

  const idb = await openIdb();
  await hydrateIdbToLocalStorage(idb);
  if (options.mode === "live") {
    clearLegacyAccounts(idb);
    const webDirectory = await openWebSession(options.storageScope);
    options = { ...options, apiBaseUrl: "/bili-api", webDirectory };
  }

  const { createPlayer } = await import(nshJsUrl);

  const embedded = options.embedded ?? (typeof window !== "undefined" && window.top !== window);
  let currentOptions = { ...options, embedded };
  let envPayload = buildEnvironmentPayload(currentOptions);
  let activeVideoEl = null;
  let mediaSessionOwner = null;

  const resolveMediaUrl = (rawUrl) => {
    const str = String(rawUrl || "").trim();
    if (!str) return "";
    if (/^[a-z][a-z\d+.-]*:/i.test(str)) return str;
    return new URL(str, assetBaseUrl).href;
  };

  const applyRouteUpdate = (args) => {
    if (embedded || typeof window === "undefined") return false;
    const rawPath = typeof args === "string" ? args : args?.path;
    const title = typeof args === "object" && args ? args.title : undefined;
    const replace = Boolean(typeof args === "object" && args && args.replace);

    if (typeof title === "string" && title.trim()) {
      document.title = title.trim();
    }

    if (typeof rawPath !== "string" || !rawPath.trim()) return true;
    const normalizedPath = rawPath.startsWith("/") ? rawPath : `/${rawPath}`;
    const currentPath = `${window.location.pathname}${window.location.search}`;
    if (normalizedPath === currentPath) return true;

    const nextState = {
      ...(window.history.state && typeof window.history.state === "object"
        ? window.history.state
        : {}),
      giligiliRoute: normalizedPath,
    };
    try {
      if (replace) {
        window.history.replaceState(nextState, "", normalizedPath);
      } else {
        window.history.pushState(nextState, "", normalizedPath);
      }
      return true;
    } catch {
      return false;
    }
  };

  const handleSetWebDeviceMode = async (args) => {
    const raw =
      typeof args === "string"
        ? args
        : args?.mode ?? args?.deviceKind ?? args?.device ?? "auto";
    const nextKind = normalizeDeviceKind(raw);
    const prevKind = normalizeDeviceKind(currentOptions.deviceKind);
    try {
      localStorage.setItem(DEVICE_MODE_STORAGE_KEY, nextKind);
    } catch {}

    const crossingTv = (prevKind === "tv") !== (nextKind === "tv");
    if (crossingTv && !embedded && typeof window !== "undefined") {
      try {
        const nextUrl = new URL(window.location.href);
        nextUrl.searchParams.delete("tv");
        nextUrl.searchParams.delete("device");
        nextUrl.searchParams.delete("deviceKind");
        window.location.assign(nextUrl.href);
      } catch {
        window.location.reload();
      }
      return nextKind;
    }

    await setDeviceKind(nextKind);
    return nextKind;
  };

  const handlePipRequest = async (args) => {
    const want = Boolean(
      typeof args === "boolean" ? args : args?.pip ?? !document.pictureInPictureElement,
    );
    try {
      if (want) {
        if (!document.pictureInPictureEnabled || !activeVideoEl) return false;
        if (document.pictureInPictureElement === activeVideoEl) return true;
        await activeVideoEl.requestPictureInPicture();
        return document.pictureInPictureElement === activeVideoEl;
      }
      if (document.pictureInPictureElement) {
        await document.exitPictureInPicture();
      }
      return !document.pictureInPictureElement;
    } catch {
      return false;
    }
  };

  const player = await createPlayer(container, {
    wasm: wasmUrl,
    glue: glueUrl,
    baseURL: assetBaseUrl,
    embedded,
    history: envPayload.url_routing ? false : (options.history ?? false),
    dark: resolveInitialDark(options.theme),
    host: {
      async call(name, args) {
        switch (name) {
          case "giligili.getEnvironment":
            return envPayload;
          case "giligili.codecs":
            return detectPlayableCodecs();
          case "giligili.clipboardLinks":
            return "";
          case "giligili.canRotate":
            return false;
          case "giligili.pip":
            return handlePipRequest(args);
          case "giligili.setWebDeviceMode":
            return handleSetWebDeviceMode(args);
          case "giligili.route":
            return applyRouteUpdate(args);
          case "giligili.fullscreen": {
            const want = Boolean(
              typeof args === "boolean" ? args : args?.fullscreen ?? !document.fullscreenElement,
            );
            try {
              if (want && !document.fullscreenElement) {
                await (container.requestFullscreen?.() ?? Promise.resolve());
              } else if (!want && document.fullscreenElement) {
                await (document.exitFullscreen?.() ?? Promise.resolve());
              }
            } catch {}
            return Boolean(document.fullscreenElement);
          }
          case "giligili.secure":
            return applySecureSurface(container, args, true);
          case "giligili.exportSettings": {
            try {
              const text = typeof args === "string" ? args : JSON.stringify(args ?? {}, null, 2);
              const blob = new Blob([text], { type: "application/json;charset=utf-8" });
              const link = document.createElement("a");
              link.href = URL.createObjectURL(blob);
              link.download = "giligili-settings.json";
              link.click();
              setTimeout(() => URL.revokeObjectURL(link.href), 2000);
              return true;
            } catch {
              return false;
            }
          }
          default:
            return null;
        }
      },
      post(name, args) {
        switch (name) {
          case "giligili.idbPut":
            idbPut(idb, args?.key, args?.value);
            break;
          case "giligili.idbDelete":
            idbDelete(idb, args?.key);
            break;
          case "giligili.route":
            applyRouteUpdate(args);
            break;
          case "giligili.setWebDeviceMode":
            handleSetWebDeviceMode(args).catch(() => {});
            break;
          case "giligili.pip":
            handlePipRequest(args).catch(() => {});
            break;
          case "giligili.secure":
            applySecureSurface(container, args, false);
            break;
          case "giligili.fullscreen": {
            const want = Boolean(typeof args === "boolean" ? args : args?.fullscreen);
            if (!want && document.fullscreenElement) {
              document.exitFullscreen?.().catch(() => {});
            } else if (want && !document.fullscreenElement) {
              container.requestFullscreen?.().catch(() => {});
            }
            break;
          }
          default:
            break;
        }
      },
    },
  });

  const stageHooks = {
    mediaSessionEnabled: !embedded,
    setActiveVideo(el) {
      activeVideoEl = el;
    },
    clearActiveVideo(el) {
      if (activeVideoEl === el) activeVideoEl = null;
    },
    setMediaSessionOwner(el) {
      mediaSessionOwner = el;
    },
    isMediaSessionOwner(el) {
      return mediaSessionOwner === el;
    },
    clearMediaSessionOwner(el) {
      if (mediaSessionOwner === el) mediaSessionOwner = null;
    },
    onPipChange(active) {
      if (!disposed) {
        player.hostEvent("giligili.pipMode", Boolean(active));
      }
    },
  };

  player.registerComponent("giligili.video", (ctx) =>
    createVideoStage(ctx, resolveMediaUrl, stageHooks),
  );
  player.hostEvent("giligili.environment", envPayload);
  player.runRust();

  let disposed = false;
  const isMac = isMacPlatform();

  const isEditableTarget = (target) => {
    if (!target || typeof target !== "object") return false;
    const tag = String(target.tagName || "").toUpperCase();
    return (
      tag === "INPUT" ||
      tag === "TEXTAREA" ||
      tag === "SELECT" ||
      Boolean(target.isContentEditable)
    );
  };

  const onKeyDown = (event) => {
    if (disposed || event.isComposing) return;
    if (isEditableTarget(event.target) && event.key !== "Escape") return;
    const mapped = mapKeyboardEvent(event, isMac);
    if (!mapped) return;
    if (mapped.channel === "giligili.key" && mapped.value === "back" && event.defaultPrevented) {
      return;
    }
    if (mapped.preventDefault) {
      event.preventDefault();
    }
    player.hostEvent(mapped.channel, mapped.value);
  };

  const onKeyUp = (event) => {
    if (disposed || event.isComposing) return;
    if (event.key === "ArrowRight") {
      player.hostEvent("giligili.keyUp", "right");
    } else if (event.key === "Enter") {
      player.hostEvent("giligili.keyUp", "ok");
    }
  };

  const onWindowBlur = () => {
    if (!disposed) {
      player.hostEvent("giligili.keyUp", "cancel");
    }
  };

  const onPopState = () => {
    if (disposed || embedded) return;
    player.hostEvent("giligili.navigate", {
      path: window.location.pathname,
      search: window.location.search,
    });
  };

  window.addEventListener("keydown", onKeyDown);
  window.addEventListener("keyup", onKeyUp);
  window.addEventListener("blur", onWindowBlur);
  if (!embedded) {
    window.addEventListener("popstate", onPopState);
  }

  const resize = () => {
    if (disposed) return;
    window.dispatchEvent(new Event("resize"));
  };

  const setDeviceKind = async (kind) => {
    if (disposed) return;
    const normalized = normalizeDeviceKind(kind);
    currentOptions = { ...currentOptions, deviceKind: normalized };
    envPayload = buildEnvironmentPayload(currentOptions);
    player.hostEvent("giligili.formFactor", normalized);
    resize();
  };

  const setTheme = async (theme) => {
    if (disposed) return;
    const normalized = theme === "light" ? "light" : theme === "system" ? "system" : "dark";
    currentOptions = { ...currentOptions, theme: normalized };
    envPayload = buildEnvironmentPayload(currentOptions);
    const isDark =
      normalized === "system"
        ? (window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true)
        : normalized !== "light";
    if (typeof player.setDark === "function") {
      player.setDark(isDark);
    }
    player.hostEvent("giligili.theme", normalized);
  };

  const update = async (nextOptions = {}) => {
    if (disposed) return;
    if (nextOptions.deviceKind && nextOptions.deviceKind !== currentOptions.deviceKind) {
      await setDeviceKind(nextOptions.deviceKind);
    }
    if (nextOptions.theme && nextOptions.theme !== currentOptions.theme) {
      await setTheme(nextOptions.theme);
    }
    currentOptions = { ...currentOptions, ...nextOptions };
    resize();
  };

  const unmount = async () => {
    if (disposed) return;
    disposed = true;
    window.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("keyup", onKeyUp);
    window.removeEventListener("blur", onWindowBlur);
    if (!embedded) {
      window.removeEventListener("popstate", onPopState);
    }
    try {
      if (typeof player.destroy === "function") {
        player.destroy();
      } else if (typeof player.stop === "function") {
        player.stop();
      }
    } catch {}
    try {
      idb?.close?.();
    } catch {}
    container.replaceChildren();
  };

  return {
    player,
    capabilities: {
      wasm: true,
      requiresWebGpu: false,
    },
    setDeviceKind,
    setTheme,
    update,
    resize,
    unmount,
    destroy: unmount,
  };
}

export default mountNshApp;
