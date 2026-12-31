export function normalizeDanmakuStyle(rawStyle = {}, cssH = 360) {
  const style = rawStyle && typeof rawStyle === "object" ? rawStyle : {};
  const rawScale = Number(style.scale);
  const scale =
    Number.isFinite(rawScale) && rawScale > 0
      ? rawScale > 4
        ? rawScale / 100
        : rawScale
      : 1.0;

  const baseRef = cssH < 300 ? 17 : 21;
  const fontPx = Math.max(12, Math.min(42, Math.round(baseRef * scale)));
  const rawWeight = Number(style.weight);
  const weight = Number.isFinite(rawWeight) && rawWeight >= 100 ? Math.min(900, Math.round(rawWeight)) : 600;

  const rawLineHeight = Number(style.lineHeight);
  const lineRatio =
    Number.isFinite(rawLineHeight) && rawLineHeight > 0
      ? Math.max(1.1, Math.min(2.4, rawLineHeight > 5 ? rawLineHeight / 10 : rawLineHeight))
      : 1.5;

  const rawOutline = Number(style.outline);
  const outlinePx =
    Number.isFinite(rawOutline) && rawOutline >= 0
      ? Math.min(6, rawOutline > 5 ? rawOutline / 10 : rawOutline)
      : 1.5;

  const rawOpacity = Number(style.opacity);
  const opacity =
    Number.isFinite(rawOpacity) && rawOpacity >= 0
      ? Math.max(0, Math.min(1, rawOpacity > 1 ? rawOpacity / 100 : rawOpacity))
      : 1.0;

  const rawArea = Number(style.area);
  const area =
    Number.isFinite(rawArea) && rawArea > 0
      ? Math.max(0.15, Math.min(1.0, rawArea > 1 ? rawArea / 100 : rawArea))
      : 0.5;

  const rawScrollMs = Number(style.scrollMs);
  const scrollMs =
    Number.isFinite(rawScrollMs) && rawScrollMs >= 1000
      ? Math.max(2500, Math.min(20000, rawScrollMs))
      : 7000;

  const rawFixedMs = Number(style.fixedMs);
  const fixedMs =
    Number.isFinite(rawFixedMs) && rawFixedMs >= 1000
      ? Math.max(1500, Math.min(12000, rawFixedMs))
      : 4000;

  return {
    fontPx,
    weight,
    lineStep: Math.max(fontPx + 4, Math.round(fontPx * lineRatio)),
    outlineWidth: outlinePx > 0 ? Math.max(1.2, outlinePx * 2) : 0,
    opacity,
    area,
    scrollMs,
    fixedMs,
    fixedSpeed: Boolean(style.fixedSpeed),
    massive: Boolean(style.massive),
  };
}

function scrollTrackConflictMs(prev, next, viewportWidth, gapPx) {
  if (!prev) return 0;
  const w = Math.max(1, viewportWidth);
  const prevDur = Math.max(1, prev.durationMs);
  const nextDur = Math.max(1, next.durationMs);
  const vPrev = (w + prev.width) / prevDur;
  const vNext = (w + next.width) / nextDur;

  if (next.startMs < prev.startMs) {
    if (next.startMs + nextDur <= prev.startMs) return 0;
    return prev.startMs + prevDur - next.startMs;
  }

  const tailClearAt = prev.startMs + (prev.width + gapPx) / vPrev;
  const entryConflict = tailClearAt - next.startMs;

  const prevExitAt = prev.startMs + prevDur;
  const safeHeadDistance = Math.max(0, w - gapPx);
  const nextReachFarAt = next.startMs + safeHeadDistance / vNext;
  const overtakeConflict = prevExitAt - nextReachFarAt;

  return Math.max(0, entryConflict, overtakeConflict);
}

function fixedTrackConflictMs(prev, next) {
  if (!prev) return 0;
  const prevEnd = prev.startMs + prev.durationMs;
  const nextEnd = next.startMs + next.durationMs;
  if (next.startMs >= prevEnd || nextEnd <= prev.startMs) return 0;
  return Math.min(prevEnd, nextEnd) - Math.max(prev.startMs, next.startMs);
}

export function allocateTrack(tracks, item, config = {}) {
  const trackCount = tracks.length;
  if (trackCount <= 0) return -1;

  const mode = item.mode || "scroll";
  const viewportWidth = Math.max(1, Number(config.viewportWidth) || 640);
  const gapPx = Number.isFinite(config.gapPx) ? Math.max(0, config.gapPx) : 24;
  const allowOverlap = Boolean(config.massive || item.own);
  const isFixed = mode === "top" || mode === "bottom";

  let bestOverflowTrack = -1;
  let bestConflict = Number.POSITIVE_INFINITY;

  for (let t = 0; t < trackCount; t += 1) {
    const prev = tracks[t];
    const conflict = isFixed
      ? fixedTrackConflictMs(prev, item)
      : scrollTrackConflictMs(prev, item, viewportWidth, gapPx);
    if (conflict <= 0) {
      tracks[t] = {
        startMs: item.startMs,
        durationMs: item.durationMs,
        width: item.width,
      };
      return t;
    }
    if (conflict < bestConflict) {
      bestConflict = conflict;
      bestOverflowTrack = t;
    }
  }

  if (allowOverlap && bestOverflowTrack >= 0) {
    tracks[bestOverflowTrack] = {
      startMs: item.startMs,
      durationMs: item.durationMs,
      width: item.width,
    };
    return bestOverflowTrack;
  }

  return -1;
}

export function layoutDanmakuItems(items, config = {}) {
  const trackCount = Math.max(1, Number(config.trackCount) || 6);
  const viewportWidth = Math.max(1, Number(config.viewportWidth) || 640);
  const scrollMs = Math.max(1000, Number(config.scrollMs) || 7000);
  const fixedMs = Math.max(1000, Number(config.fixedMs) || 4000);
  const fixedSpeed = Boolean(config.fixedSpeed);
  const gapPx = Number.isFinite(config.gapPx) ? config.gapPx : 24;
  const massive = Boolean(config.massive);
  const measureWidth =
    typeof config.measureWidth === "function"
      ? config.measureWidth
      : (text) => String(text || "").length * 18;

  const pools = {
    scroll: new Array(trackCount).fill(null),
    reverse: new Array(trackCount).fill(null),
    top: new Array(trackCount).fill(null),
    bottom: new Array(trackCount).fill(null),
  };

  const indexed = items
    .map((item, idx) => ({ item, idx, startMs: Number(item.timeMs ?? item.startMs ?? 0) }))
    .filter(({ item }) => item && item.mode !== "advanced" && String(item.text || "").trim())
    .sort((a, b) => (a.startMs !== b.startMs ? a.startMs - b.startMs : a.idx - b.idx));

  const placed = [];
  for (const { item, startMs } of indexed) {
    const mode = pools[item.mode] ? item.mode : "scroll";
    const text = String(item.text).trim();
    const width = Math.max(1, Number(item.width) || measureWidth(text));
    const isFixed = mode === "top" || mode === "bottom";
    const durationMs = isFixed
      ? fixedMs
      : fixedSpeed
        ? Math.round(((viewportWidth + width) / viewportWidth) * scrollMs)
        : scrollMs;

    const track = allocateTrack(
      pools[mode],
      { mode, startMs, durationMs, width, own: Boolean(item.own) },
      { viewportWidth, gapPx, massive },
    );

    if (track >= 0) {
      placed.push({
        item,
        text,
        mode,
        startMs,
        durationMs,
        width,
        track,
      });
    }
  }

  return placed;
}

function formatColor(color) {
  if (typeof color === "number" && Number.isFinite(color)) {
    return `#${(color & 0xffffff).toString(16).padStart(6, "0")}`;
  }
  if (typeof color === "string" && color.trim()) {
    return color.trim();
  }
  return "#ffffff";
}

function parseColorRgb(color) {
  if (typeof color === "number" && Number.isFinite(color)) {
    const c = color & 0xffffff;
    return [(c >> 16) & 255, (c >> 8) & 255, c & 255];
  }
  if (typeof color === "string") {
    const m = color.trim().match(/^#?([0-9a-f]{6})$/i);
    if (m) {
      const n = parseInt(m[1], 16);
      return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
    }
  }
  return [255, 255, 255];
}

export function resolveAdvancedFontFamily(rawFamily) {
  const fallback = '"Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif';
  const cleaned = String(rawFamily || "")
    .trim()
    .replace(/^['"]+|['"]+$/g, "")
    .replace(/[\r\n\t"\\]/g, "")
    .trim();
  if (!cleaned) return fallback;
  switch (cleaned.toLowerCase()) {
    case "simsun":
    case "nsimsun":
    case "宋体":
      return `"${cleaned}", "Songti SC", "STSong", "Noto Serif CJK SC", serif`;
    case "fangsong":
    case "仿宋":
      return `"${cleaned}", "STFangsong", "Songti SC", "Noto Serif CJK SC", serif`;
    case "kaiti":
    case "楷体":
      return `"${cleaned}", "Kaiti SC", "STKaiti", "Noto Serif CJK SC", serif`;
    case "simhei":
    case "黑体":
    case "microsoft yahei":
    case "microsoft yahei ui":
    case "微软雅黑":
      return `"${cleaned}", ${fallback}`;
    case "monospace":
    case "courier":
    case "courier new":
    case "consolas":
      return `"${cleaned}", "Menlo", "Courier New", monospace`;
    default:
      return `"${cleaned}", ${fallback}`;
  }
}

export function splitAdvancedLines(rawText) {
  const normalized = String(rawText ?? "")
    .replace(/\r\n/g, "\n")
    .replace(/\r/g, "\n");
  const trimmedTrailing = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  if (!trimmedTrailing.trim()) return [];
  return trimmedTrailing.split("\n").slice(0, 32);
}

function buildPolylineCache(rawPoints) {
  if (!Array.isArray(rawPoints) || rawPoints.length === 0) return null;
  const parsed = [];
  for (let i = 0; i < rawPoints.length && parsed.length < 4096; i += 1) {
    const pt = rawPoints[i];
    const x = Array.isArray(pt) ? Number(pt[0]) : Number(pt?.x);
    const y = Array.isArray(pt) ? Number(pt[1]) : Number(pt?.y);
    if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
    parsed.push([x, y]);
  }
  if (parsed.length === 0) return null;
  const start = parsed[0];
  const segments = [];
  let prev = start;
  let distance = 0;
  for (let i = 1; i < parsed.length; i += 1) {
    const pos = parsed[i];
    if (pos[0] === prev[0] && pos[1] === prev[1]) continue;
    distance += Math.hypot(pos[0] - prev[0], pos[1] - prev[1]);
    if (!Number.isFinite(distance)) return null;
    segments.push({ position: pos, distance });
    prev = pos;
  }
  return { start, segments };
}

function samplePolyline(poly, fraction) {
  if (!poly) return [0, 0];
  const segs = poly.segments;
  if (segs.length === 0) return poly.start;
  const last = segs[segs.length - 1];
  if (fraction >= 1) return last.position;
  if (fraction <= 0) return poly.start;
  const targetDist = fraction * last.distance;
  let lo = 0;
  let hi = segs.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (segs[mid].distance < targetDist) lo = mid + 1;
    else hi = mid;
  }
  const idx = Math.min(lo, segs.length - 1);
  const end = segs[idx];
  const startPos = idx > 0 ? segs[idx - 1].position : poly.start;
  const offset = idx > 0 ? segs[idx - 1].distance : 0;
  const span = end.distance - offset;
  const progress = span > 0 ? (targetDist - offset) / span : 1;
  return [
    startPos[0] * (1 - progress) + end.position[0] * progress,
    startPos[1] * (1 - progress) + end.position[1] * progress,
  ];
}

function resolveAdvancedCoord(value, isRel, extent, textExtent) {
  if (!isRel) return value;
  const position = value * extent;
  if (value > 0.8 && value < 1 && position + textExtent > extent) {
    return position - textExtent;
  }
  return position;
}

export function evalAdvancedSample(adv, elapsedMs, viewport, textSize = [0, 0], globalOpacity = 1) {
  if (!adv || typeof adv !== "object") return null;
  const rawDur = Number(adv.durationMs);
  if (!Number.isFinite(rawDur) || rawDur <= 0) return null;
  const durationMs = Math.max(1, Math.min(60000, rawDur));
  if (!Number.isFinite(elapsedMs) || elapsedMs < 0 || elapsedMs >= durationMs) return null;

  const hScale = Number.isFinite(Number(adv.horizontalScale)) ? Number(adv.horizontalScale) : 1;
  if (Math.abs(hScale) < 1e-6) return null;

  const opStart = Number.isFinite(Number(adv.alphaStart ?? adv.startOpacity))
    ? Math.max(0, Math.min(1, Number(adv.alphaStart ?? adv.startOpacity)))
    : 1;
  const opEnd = Number.isFinite(Number(adv.alphaEnd ?? adv.endOpacity))
    ? Math.max(0, Math.min(1, Number(adv.alphaEnd ?? adv.endOpacity)))
    : opStart;
  if (globalOpacity <= 0 || (opStart <= 0 && opEnd <= 0)) return null;

  const rawDelay = Number(adv.delayMs ?? adv.motionDelayMs);
  const delayMs = Number.isFinite(rawDelay) ? Math.max(0, Math.min(60000, rawDelay)) : 0;
  const rawTravel = adv.travelMs ?? adv.motionMs;
  const travelMs =
    rawTravel !== undefined && rawTravel !== null && Number.isFinite(Number(rawTravel))
      ? Math.max(0, Math.min(60000, Number(rawTravel)))
      : 500;

  let t;
  if (elapsedMs < delayMs) {
    t = 0;
  } else if (travelMs === 0) {
    t = 1;
  } else {
    t = Math.max(0, Math.min(1, (elapsedMs - delayMs) / travelMs));
  }
  const progress = adv.easeIn ? t * t : t * (2 - t);

  const cssW = Math.max(1, Number(viewport?.[0]) || 640);
  const cssH = Math.max(1, Number(viewport?.[1]) || 360);
  const textW = Math.max(0, Number(textSize?.[0]) || 0);
  const textH = Math.max(0, Number(textSize?.[1]) || 0);
  const traj = adv.trajectory && typeof adv.trajectory === "object" ? adv.trajectory : adv;

  let x = 0;
  let y = 0;
  if (traj.kind === "path" || (Array.isArray(traj.points) && traj.points.length > 0)) {
    const poly = traj._polyline || buildPolylineCache(traj.points);
    if (!poly) return null;
    [x, y] = samplePolyline(poly, progress);
  } else {
    const fx = Number.isFinite(Number(traj.fromX)) ? Number(traj.fromX) : 0;
    const fy = Number.isFinite(Number(traj.fromY)) ? Number(traj.fromY) : 0;
    const tx = Number.isFinite(Number(traj.toX)) ? Number(traj.toX) : fx;
    const ty = Number.isFinite(Number(traj.toY)) ? Number(traj.toY) : fy;
    const fxRel = Boolean(traj.fromXRel);
    const fyRel = Boolean(traj.fromYRel);
    const txRel = traj.toXRel !== undefined ? Boolean(traj.toXRel) : fxRel;
    const tyRel = traj.toYRel !== undefined ? Boolean(traj.toYRel) : fyRel;

    const fromAnchor = fxRel && fyRel;
    const toAnchor = txRel && tyRel;
    const sx = resolveAdvancedCoord(fx, fxRel, cssW, fromAnchor ? textW : 0);
    const sy = resolveAdvancedCoord(fy, fyRel, cssH, fromAnchor ? textH : 0);
    const ex = resolveAdvancedCoord(tx, txRel, cssW, toAnchor ? textW : 0);
    const ey = resolveAdvancedCoord(ty, tyRel, cssH, toAnchor ? textH : 0);
    x = sx * (1 - progress) + ex * progress;
    y = sy * (1 - progress) + ey * progress;
  }

  const fade = Math.max(0, Math.min(1, elapsedMs / durationMs));
  const alpha = Math.max(0, Math.min(1, (opStart * (1 - fade) + opEnd * fade) * globalOpacity));
  const rotateZ = Number.isFinite(Number(adv.rotateZ)) ? Number(adv.rotateZ) : 0;

  return {
    x,
    y,
    alpha,
    rotateZ,
    horizontalScale: hScale,
  };
}

export function captionPlacement(layout, height, pictureHeight, boxHeight, marginPercent) {
  const origin = (height - pictureHeight) / 2;
  const margin = pictureHeight * marginPercent / 100;
  const travel = Math.max(0, pictureHeight - boxHeight - 2 * margin);
  let y;
  if (Number.isFinite(layout?.custom)) {
    y = margin + travel * layout.custom;
  } else if (layout?.position === "top") {
    y = pictureHeight * 0.05 + margin;
  } else if (layout?.position === "raised") {
    y = pictureHeight * 0.78 - boxHeight - margin;
  } else {
    y = pictureHeight - Math.max(12, pictureHeight * 0.04) - boxHeight - margin;
  }
  const upper = Math.max(origin, (layout?.top || 0) * height);
  const lower = height - Math.max(origin, (layout?.bottom || 0) * height);
  const top = Math.max(origin, Math.min(lower - boxHeight, Math.max(upper, origin + y)));
  const start = travel > 0 ? Math.max(0, Math.min(1, (top - origin - margin) / travel)) : 0;
  return { top, start, travel: travel / height };
}

export function createDanmakuLayer(root, video, onCaptionBounds) {
  const danmakuCanvas = document.createElement("canvas");
  danmakuCanvas.dataset.giligiliLayer = "danmaku";
  Object.assign(danmakuCanvas.style, {
    position: "absolute",
    inset: "0",
    width: "100%",
    height: "100%",
    pointerEvents: "none",
    zIndex: "2",
  });

  const subtitleWrap = document.createElement("div");
  subtitleWrap.dataset.giligiliLayer = "subtitles";
  Object.assign(subtitleWrap.style, {
    position: "absolute",
    left: "6%",
    right: "6%",
    top: "0",
    display: "none",
    justifyContent: "center",
    pointerEvents: "none",
    textAlign: "center",
    zIndex: "3",
  });

  const subtitleBox = document.createElement("div");
  Object.assign(subtitleBox.style, {
    display: "inline-block",
    maxWidth: "92%",
    padding: "4px 12px",
    borderRadius: "6px",
    backgroundColor: "rgba(10, 12, 16, 0.74)",
    color: "#ffffff",
    fontSize: "15px",
    lineHeight: "1.45",
    fontWeight: "500",
    textShadow: "0 1px 2px rgba(0, 0, 0, 0.85)",
    whiteSpace: "pre-wrap",
  });
  subtitleWrap.appendChild(subtitleBox);

  root.append(danmakuCanvas, subtitleWrap);

  const canvas2d = danmakuCanvas.getContext("2d");

  let danmakuEnabled = true;
  let subtitlesEnabled = true;
  let timeline = null;
  let timelineRevision = 0;
  let captionLayout = null;
  let lastSessionId = null;

  let cachedLayoutKey = "";
  let cachedVodPlaced = [];
  let cachedVodAdvanced = [];

  const LIVE_CACHE_CAP = 500;
  const liveItemsMap = new Map();
  let lastLiveSeq = 0;
  let liveTrackPools = null;
  let liveTrackCount = 0;

  const resetLiveState = () => {
    liveItemsMap.clear();
    lastLiveSeq = 0;
    liveTrackPools = null;
    liveTrackCount = 0;
  };

  const ensureLivePools = (trackCount) => {
    if (!liveTrackPools || liveTrackCount !== trackCount) {
      liveTrackCount = trackCount;
      liveTrackPools = {
        scroll: new Array(trackCount).fill(null),
        reverse: new Array(trackCount).fill(null),
        top: new Array(trackCount).fill(null),
        bottom: new Array(trackCount).fill(null),
      };
    }
    return liveTrackPools;
  };

  const ingestLiveBatch = (items, styleObj, cssW, cssH) => {
    const st = normalizeDanmakuStyle(styleObj, cssH);
    const maxTracks = Math.max(2, Math.floor((cssH * st.area - 12) / st.lineStep));
    const pools = ensureLivePools(maxTracks);
    const now = performance.now();

    if (canvas2d) {
      canvas2d.font = `${st.weight} ${st.fontPx}px "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif`;
    }

    let maxSeq = lastLiveSeq;
    for (let i = 0; i < items.length; i += 1) {
      const item = items[i];
      if (Number.isSafeInteger(item?.seq)) {
        if (item.seq <= lastLiveSeq) continue;
        maxSeq = Math.max(maxSeq, item.seq);
      }
      const text = String(item?.text || "").trim();
      if (!text) continue;
      const key =
        item.seq != null
          ? `seq:${item.seq}`
          : item.id != null
            ? `id:${item.id}`
            : item.key != null
              ? `key:${item.key}`
              : `txt:${i}:${text}`;
      if (liveItemsMap.has(key)) continue;

      const mode = pools[item.mode] ? item.mode : "scroll";
      const width = canvas2d ? canvas2d.measureText(text).width : text.length * st.fontPx;
      const isFixed = mode === "top" || mode === "bottom";
      const durationMs = isFixed
        ? st.fixedMs
        : st.fixedSpeed
          ? Math.round(((cssW + width) / Math.max(1, cssW)) * st.scrollMs)
          : st.scrollMs;

      const track = allocateTrack(
        pools[mode],
        { mode, startMs: now, durationMs, width, own: Boolean(item.own) },
        { viewportWidth: cssW, gapPx: 24, massive: st.massive },
      );

      if (track >= 0) {
        liveItemsMap.set(key, {
          item,
          text,
          mode,
          startMs: now,
          durationMs,
          width,
          track,
        });
      }

      if (liveItemsMap.size > LIVE_CACHE_CAP) {
        const oldestKey = liveItemsMap.keys().next().value;
        liveItemsMap.delete(oldestKey);
      }
    }

    lastLiveSeq = maxSeq;
    for (const [k, entry] of liveItemsMap) {
      if (now - entry.startMs > entry.durationMs + 2000) {
        liveItemsMap.delete(k);
      }
    }
  };

  let visibleCue = null;
  let hitSession = null;
  const clearHit = () => {
    if (hitSession !== null) {
      onCaptionBounds({ id: hitSession });
      hitSession = null;
    }
  };

  const placeCaption = () => {
    if (!visibleCue) return;
    const width = root.clientWidth;
    const height = root.clientHeight;
    if (!width || !height) return clearHit();
    const pictureHeight = video.style.objectFit === "contain" && video.videoWidth && video.videoHeight
      ? Math.min(height, width * video.videoHeight / video.videoWidth)
      : height;
    const boxHeight = subtitleBox.offsetHeight;
    const { top, start, travel } = captionPlacement(
      captionLayout, height, pictureHeight, boxHeight, timeline.captionStyle?.bottomMargin || 0,
    );
    subtitleWrap.style.top = `${top}px`;
    if (!captionLayout?.draggable || travel * height <= 1) return clearHit();
    const left = Math.max(0, (width - subtitleBox.offsetWidth) / (2 * width));
    hitSession = timeline.id;
    onCaptionBounds({
      id: hitSession,
      rect: [left, top / height, 1 - left, Math.min(1, (top + boxHeight) / height)],
      start,
      travel,
    });
  };

  const observer = new ResizeObserver(placeCaption);
  observer.observe(root);
  observer.observe(subtitleBox);
  video.addEventListener("resize", placeCaption);

  const hideCaption = () => {
    visibleCue = null;
    subtitleWrap.style.display = "none";
    clearHit();
  };

  const renderSubtitles = (posMs) => {
    const cue = subtitlesEnabled && Array.isArray(timeline?.subtitles) && timeline.subtitles.find(
      (item) => posMs >= item.startMs && posMs < item.endMs && item.text,
    );
    if (!cue) {
      if (visibleCue) hideCaption();
      return;
    }
    if (cue === visibleCue) return;
    visibleCue = cue;
    const rawScale = Number(timeline.captionScale);
    const scale =
      Number.isFinite(rawScale) && rawScale > 0
        ? rawScale > 4
          ? rawScale / 100
          : rawScale
        : 1.0;
    const cs = timeline.captionStyle || {};
    subtitleBox.style.fontSize = `${Math.max(11, Math.round(16 * scale))}px`;
    if (Number.isFinite(Number(cs.weight)) && Number(cs.weight) >= 100) {
      subtitleBox.style.fontWeight = String(Math.round(Number(cs.weight)));
    } else {
      subtitleBox.style.fontWeight = "500";
    }
    const bgAlpha =
      Number.isFinite(Number(cs.opacity)) && Number(cs.opacity) >= 0
        ? Math.max(0, Math.min(1, Number(cs.opacity) > 1 ? Number(cs.opacity) / 100 : Number(cs.opacity)))
        : 0.74;
    subtitleBox.style.backgroundColor = `rgba(10, 12, 16, ${bgAlpha.toFixed(2)})`;
    const sideMargin = Number.isFinite(Number(cs.sideMargin)) ? Math.max(2, Number(cs.sideMargin)) : 6;
    subtitleWrap.style.left = `${sideMargin}%`;
    subtitleWrap.style.right = `${sideMargin}%`;

    subtitleBox.textContent = cue.text;
    subtitleWrap.style.display = "flex";
    placeCaption();
  };

  const renderDanmaku = (posMs) => {
    if (!canvas2d) return;
    const rect = root.getBoundingClientRect();
    const cssW = Math.max(1, Math.round(rect.width || root.clientWidth || 640));
    const cssH = Math.max(1, Math.round(rect.height || root.clientHeight || 360));
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const targetW = Math.round(cssW * dpr);
    const targetH = Math.round(cssH * dpr);
    if (danmakuCanvas.width !== targetW || danmakuCanvas.height !== targetH) {
      danmakuCanvas.width = targetW;
      danmakuCanvas.height = targetH;
    }
    canvas2d.setTransform(dpr, 0, 0, dpr, 0, 0);
    canvas2d.clearRect(0, 0, cssW, cssH);

    if (!danmakuEnabled || !timeline) return;

    const st = normalizeDanmakuStyle(timeline.style, cssH);
    if (st.opacity <= 0) return;

    const maxTracks = Math.max(2, Math.floor((cssH * st.area - 12) / st.lineStep));
    const isLive = Boolean(timeline.live);

    canvas2d.save();
    canvas2d.globalAlpha = st.opacity;
    canvas2d.textBaseline = "top";
    canvas2d.lineJoin = "round";
    canvas2d.miterLimit = 2;
    const baseFont = `${st.weight} ${st.fontPx}px "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif`;
    canvas2d.font = baseFont;

    let drawList;
    let clockMs;

    if (isLive) {
      clockMs = performance.now();
      drawList = Array.from(liveItemsMap.values());
    } else {
      clockMs = posMs;
      const items = Array.isArray(timeline.danmaku) ? timeline.danmaku : [];
      const layoutKey = `${timelineRevision}:${cssW}x${cssH}:${st.fontPx}:${st.lineStep}:${maxTracks}:${st.scrollMs}:${st.fixedMs}:${st.fixedSpeed}:${st.massive}`;
      if (layoutKey !== cachedLayoutKey) {
        cachedLayoutKey = layoutKey;
        cachedVodPlaced = layoutDanmakuItems(items, {
          trackCount: maxTracks,
          viewportWidth: cssW,
          scrollMs: st.scrollMs,
          fixedMs: st.fixedMs,
          fixedSpeed: st.fixedSpeed,
          massive: st.massive,
          gapPx: 24,
          measureWidth: (txt) => canvas2d.measureText(txt).width,
        });
        cachedVodAdvanced = items
          .map((item, idx) => ({ item, idx }))
          .filter(
            ({ item }) =>
              item &&
              item.mode === "advanced" &&
              item.advanced &&
              Number(item.advanced.durationMs) > 0 &&
              String(item.text || "").trim(),
          )
          .sort((a, b) => {
            const sa = Number(a.item.advanced.layerSegment || 0);
            const sb = Number(b.item.advanced.layerSegment || 0);
            if (sa !== sb) return sa - sb;
            const oa = Number(a.item.advanced.layerOrder || 0);
            const ob = Number(b.item.advanced.layerOrder || 0);
            if (oa !== ob) return oa - ob;
            return a.idx - b.idx;
          })
          .slice(0, 256)
          .map(({ item }) => {
            const adv = item.advanced;
            const lines = splitAdvancedLines(item.text);
            const fontSize = Math.max(1, Math.min(256, Number(adv.fontSize) || 36));
            const font = `700 ${fontSize}px ${resolveAdvancedFontFamily(adv.family)}`;
            canvas2d.font = font;
            let textW = 0;
            for (let l = 0; l < lines.length; l += 1) {
              const w = canvas2d.measureText(lines[l]).width;
              if (w > textW) textW = w;
            }
            const textH = fontSize * Math.max(1, lines.length);
            const traj = adv.trajectory && typeof adv.trajectory === "object" ? adv.trajectory : adv;
            const preparedAdv =
              traj.kind === "path" || (Array.isArray(traj.points) && traj.points.length > 0)
                ? { ...adv, trajectory: { ...traj, _polyline: buildPolylineCache(traj.points) } }
                : adv;
            const [r, g, b] = parseColorRgb(item.color);
            const halo = 299 * r + 587 * g + 114 * b < 50000;
            const outline = adv.outline !== false;
            const strokePx = outline
              ? halo
                ? Math.max(1.2, Math.min(1.6, fontSize * 0.05)) * 2
                : Math.max(1.5, Math.min(3.0, fontSize * 0.08)) * 2
              : 0;
            return {
              item,
              adv: preparedAdv,
              lines,
              font,
              fontSize,
              textSize: [textW, textH],
              fillStyle: formatColor(item.color),
              strokeStyle: halo ? "rgba(255, 255, 255, 0.75)" : "rgba(0, 0, 0, 0.90)",
              strokePx,
            };
          })
          .filter((entry) => entry.lines.length > 0);
        canvas2d.font = baseFont;
      }
      drawList = cachedVodPlaced;
    }

    for (let i = 0; i < drawList.length; i += 1) {
      const entry = drawList[i];
      const elapsed = clockMs - entry.startMs;
      if (elapsed < 0 || elapsed > entry.durationMs) continue;

      let drawX = 0;
      let drawY = 8 + entry.track * st.lineStep;

      if (entry.mode === "top") {
        drawX = (cssW - entry.width) * 0.5;
      } else if (entry.mode === "bottom") {
        drawX = (cssW - entry.width) * 0.5;
        drawY = Math.max(8, cssH - 16 - (entry.track + 1) * st.lineStep);
      } else if (entry.mode === "reverse") {
        const progress = elapsed / entry.durationMs;
        drawX = -entry.width + (cssW + entry.width) * progress;
      } else {
        const progress = elapsed / entry.durationMs;
        drawX = cssW - (cssW + entry.width) * progress;
      }

      if (st.outlineWidth > 0) {
        canvas2d.lineWidth = st.outlineWidth;
        canvas2d.strokeStyle = "rgba(0, 0, 0, 0.85)";
        canvas2d.strokeText(entry.text, drawX, drawY);
      }
      canvas2d.fillStyle = formatColor(entry.item.color);
      canvas2d.fillText(entry.text, drawX, drawY);

      if (entry.item.own) {
        canvas2d.strokeStyle = "#fb7299";
        canvas2d.lineWidth = 1.5;
        canvas2d.strokeRect(drawX - 4, drawY - 2, entry.width + 8, st.fontPx + 5);
      }
    }

    if (!isLive && cachedVodAdvanced.length > 0) {
      const viewport = [cssW, cssH];
      for (let i = 0; i < cachedVodAdvanced.length; i += 1) {
        const entry = cachedVodAdvanced[i];
        const startMs = Math.max(0, Number(entry.item.timeMs) || 0);
        const sample = evalAdvancedSample(
          entry.adv,
          clockMs - startMs,
          viewport,
          entry.textSize,
          st.opacity,
        );
        if (!sample || sample.alpha <= 0) continue;

        canvas2d.save();
        canvas2d.globalAlpha = sample.alpha;
        canvas2d.font = entry.font;
        canvas2d.translate(sample.x, sample.y);
        if (sample.rotateZ !== 0) {
          canvas2d.rotate((sample.rotateZ * Math.PI) / 180);
        }
        if (sample.horizontalScale !== 1) {
          canvas2d.scale(sample.horizontalScale, 1);
        }
        canvas2d.fillStyle = entry.fillStyle;
        if (entry.strokePx > 0) {
          canvas2d.lineWidth = entry.strokePx;
          canvas2d.strokeStyle = entry.strokeStyle;
        }
        for (let l = 0; l < entry.lines.length; l += 1) {
          const lineY = l * entry.fontSize;
          if (entry.strokePx > 0) {
            canvas2d.strokeText(entry.lines[l], 0, lineY);
          }
          canvas2d.fillText(entry.lines[l], 0, lineY);
        }
        canvas2d.restore();
      }
      canvas2d.font = baseFont;
    }

    canvas2d.restore();
  };

  return {
    setTimeline(value) {
      let next = null;
      if (typeof value === "string" && value.trim()) {
        try {
          next = JSON.parse(value);
        } catch {
          next = null;
        }
      } else if (value && typeof value === "object") {
        next = value;
      }

      const nextSessionId = next?.id ?? null;
      if (!next || nextSessionId !== lastSessionId || Boolean(next?.live) !== Boolean(timeline?.live)) {
        resetLiveState();
        cachedLayoutKey = "";
        cachedVodPlaced = [];
        cachedVodAdvanced = [];
        lastSessionId = nextSessionId;
      }

      timeline = next;
      timelineRevision += 1;

      if (timeline && timeline.live && Array.isArray(timeline.danmaku) && timeline.danmaku.length > 0) {
        const rect = root.getBoundingClientRect();
        const cssW = Math.max(1, Math.round(rect.width || root.clientWidth || 640));
        const cssH = Math.max(1, Math.round(rect.height || root.clientHeight || 360));
        ingestLiveBatch(timeline.danmaku, timeline.style, cssW, cssH);
      }
    },
    setDanmakuEnabled(enabled) {
      danmakuEnabled = Boolean(enabled);
    },
    setSubtitlesEnabled(enabled) {
      subtitlesEnabled = Boolean(enabled);
    },
    setCaptionLayout(layout) {
      captionLayout = layout && typeof layout === "object" ? layout : null;
      placeCaption();
    },
    placeCaption,
    reset() {
      timeline = null;
      timelineRevision += 1;
      cachedLayoutKey = "";
      cachedVodPlaced = [];
      cachedVodAdvanced = [];
      lastSessionId = null;
      resetLiveState();
      hideCaption();
      if (canvas2d) {
        canvas2d.clearRect(0, 0, danmakuCanvas.width, danmakuCanvas.height);
      }
    },
    hasActiveLiveItems() {
      return Boolean(timeline && timeline.live && liveItemsMap.size > 0);
    },
    render(posMs) {
      renderDanmaku(posMs);
      renderSubtitles(posMs);
    },
    destroy() {
      observer.disconnect();
      video.removeEventListener("resize", placeCaption);
      resetLiveState();
      try {
        danmakuCanvas.remove();
        subtitleWrap.remove();
      } catch {}
    },
  };
}
