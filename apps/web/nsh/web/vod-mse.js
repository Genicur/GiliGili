function toUint8Array(input) {
  if (input instanceof Uint8Array) return input;
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  }
  if (input instanceof ArrayBuffer) {
    return new Uint8Array(input);
  }
  return new Uint8Array(0);
}

function readU16(bytes, offset) {
  return ((bytes[offset] << 8) | bytes[offset + 1]) >>> 0;
}

function readU32(bytes, offset) {
  return (
    ((bytes[offset] << 24) |
      (bytes[offset + 1] << 16) |
      (bytes[offset + 2] << 8) |
      bytes[offset + 3]) >>>
    0
  );
}

function readU64(bytes, offset) {
  const hi = readU32(bytes, offset);
  const lo = readU32(bytes, offset + 4);
  return hi * 4294967296 + lo;
}

function readFourCC(bytes, offset) {
  return String.fromCharCode(
    bytes[offset],
    bytes[offset + 1],
    bytes[offset + 2],
    bytes[offset + 3],
  );
}

function hex2(value) {
  return (value & 0xff).toString(16).padStart(2, "0");
}

function reverseBits32(value) {
  let v = value >>> 0;
  let out = 0;
  for (let i = 0; i < 32; i += 1) {
    out = ((out << 1) | (v & 1)) >>> 0;
    v >>>= 1;
  }
  return out >>> 0;
}

export function parseTopLevelBoxes(input, baseOffset = 0) {
  const bytes = toUint8Array(input);
  const len = bytes.byteLength;
  const boxes = [];
  let pos = 0;

  while (pos + 8 <= len) {
    const rawSize = readU32(bytes, pos);
    const type = readFourCC(bytes, pos + 4);
    let headerSize = 8;
    let size = rawSize;

    if (rawSize === 1) {
      if (pos + 16 > len) break;
      size = readU64(bytes, pos + 8);
      headerSize = 16;
    } else if (rawSize === 0) {
      size = len - pos;
    }

    if (!Number.isFinite(size) || size < headerSize) break;

    const endLocal = pos + size;
    const complete = endLocal <= len;
    boxes.push({
      type,
      offset: baseOffset + pos,
      localOffset: pos,
      headerSize,
      size,
      payloadStart: baseOffset + pos + headerSize,
      payloadEnd: baseOffset + Math.min(len, endLocal),
      localPayloadStart: pos + headerSize,
      localPayloadEnd: Math.min(len, endLocal),
      end: baseOffset + endLocal,
      complete,
    });

    if (!complete) break;
    pos = endLocal;
  }

  return boxes;
}

function findChildBoxes(bytes, start, end) {
  if (start >= end || start < 0 || end > bytes.byteLength) return [];
  return parseTopLevelBoxes(bytes.subarray(start, end), start);
}

function findChildBox(bytes, start, end, targetType) {
  const children = findChildBoxes(bytes, start, end);
  return children.find((b) => b.type === targetType) || null;
}

export function parseSidx(input, boxOffset = 0) {
  const bytes = toUint8Array(input);
  if (bytes.byteLength < 12) return null;

  let pos = 0;
  let boxSize = bytes.byteLength;
  if (bytes.byteLength >= 8 && readFourCC(bytes, 4) === "sidx") {
    const rawSize = readU32(bytes, 0);
    if (rawSize === 1) {
      if (bytes.byteLength < 16) return null;
      boxSize = readU64(bytes, 8);
      pos = 16;
    } else {
      boxSize = rawSize === 0 ? bytes.byteLength : rawSize;
      pos = 8;
    }
    if (bytes.byteLength < boxSize) return null;
  }

  if (pos + 12 > bytes.byteLength) return null;
  const version = bytes[pos];
  const referenceId = readU32(bytes, pos + 4);
  const timescale = readU32(bytes, pos + 8);
  if (timescale === 0) return null;
  pos += 12;

  let earliestPresentationTime = 0;
  let firstOffset = 0;
  if (version === 0) {
    if (pos + 8 > bytes.byteLength) return null;
    earliestPresentationTime = readU32(bytes, pos);
    firstOffset = readU32(bytes, pos + 4);
    pos += 8;
  } else if (version === 1) {
    if (pos + 16 > bytes.byteLength) return null;
    earliestPresentationTime = readU64(bytes, pos);
    firstOffset = readU64(bytes, pos + 8);
    pos += 16;
  } else {
    return null;
  }

  if (pos + 4 > bytes.byteLength) return null;
  const referenceCount = readU16(bytes, pos + 2);
  pos += 4;

  const segments = [];
  let runningTime = earliestPresentationTime;
  let runningByte = boxOffset + boxSize + firstOffset;

  for (let i = 0; i < referenceCount; i += 1) {
    if (pos + 12 > bytes.byteLength) break;
    const w0 = readU32(bytes, pos);
    const subsegmentDuration = readU32(bytes, pos + 4);
    const w2 = readU32(bytes, pos + 8);
    pos += 12;

    const referenceType = (w0 >>> 31) & 1;
    const referencedSize = w0 & 0x7fffffff;
    const startsWithSap = ((w2 >>> 31) & 1) === 1;
    const sapType = (w2 >>> 28) & 0x7;

    if (referencedSize === 0) continue;

    segments.push({
      index: segments.length,
      referenceType,
      timeSec: runningTime / timescale,
      durationSec: subsegmentDuration / timescale,
      startTicks: runningTime,
      durationTicks: subsegmentDuration,
      byteStart: runningByte,
      byteEnd: runningByte + referencedSize - 1,
      byteLength: referencedSize,
      startsWithSap,
      sapType,
    });

    runningTime += subsegmentDuration;
    runningByte += referencedSize;
  }

  const totalDurationSec =
    segments.length > 0
      ? segments[segments.length - 1].timeSec + segments[segments.length - 1].durationSec
      : 0;

  return {
    version,
    referenceId,
    timescale,
    earliestPresentationTime,
    firstOffset,
    totalDurationSec,
    segments,
  };
}

function parseDescriptorLength(bytes, offset, end) {
  let pos = offset;
  let length = 0;
  let count = 0;
  while (pos < end && count < 4) {
    const b = bytes[pos++];
    length = (length << 7) | (b & 0x7f);
    count += 1;
    if ((b & 0x80) === 0) break;
  }
  return { length, next: pos };
}

function parseEsdsCodec(bytes, start, end) {
  let pos = start + 4;
  let oti = 0x40;
  let aot = 2;

  while (pos + 2 < end) {
    const tag = bytes[pos++];
    const { length, next } = parseDescriptorLength(bytes, pos, end);
    pos = next;
    const descEnd = Math.min(end, pos + length);

    if (tag === 0x03) {
      if (pos + 3 > descEnd) break;
      const flags = bytes[pos + 2];
      pos += 3;
      if (flags & 0x80) pos += 2;
      if (flags & 0x40) {
        if (pos < descEnd) pos += 1 + bytes[pos];
      }
      if (flags & 0x20) pos += 2;
    } else if (tag === 0x04) {
      if (pos + 13 > descEnd) break;
      oti = bytes[pos];
      pos += 13;
    } else if (tag === 0x05) {
      if (pos < descEnd) {
        const b0 = bytes[pos];
        let parsedAot = (b0 >> 3) & 0x1f;
        if (parsedAot === 31 && pos + 1 < descEnd) {
          parsedAot = 32 + (((b0 & 0x07) << 3) | ((bytes[pos + 1] >> 5) & 0x07));
        }
        if (parsedAot > 0) aot = parsedAot;
      }
      break;
    } else {
      pos = descEnd;
    }
  }

  return `mp4a.${oti.toString(16)}.${aot}`;
}

function parseHevcCodec(entryType, bytes, start, end) {
  if (end - start < 13) return `${entryType}.1.6.L93.B0`;
  const b1 = bytes[start + 1];
  const profileSpaceCode = (b1 >> 6) & 0x03;
  const profileSpace = ["", "A", "B", "C"][profileSpaceCode] || "";
  const tier = (b1 >> 5) & 0x01 ? "H" : "L";
  const profileIdc = b1 & 0x1f;
  const compat = reverseBits32(readU32(bytes, start + 2));
  const levelIdc = bytes[start + 12];

  const constraints = [];
  for (let i = 0; i < 6; i += 1) {
    constraints.push(bytes[start + 6 + i]);
  }
  while (constraints.length > 0 && constraints[constraints.length - 1] === 0) {
    constraints.pop();
  }
  const constraintSuffix =
    constraints.length > 0
      ? `.${constraints.map((c) => c.toString(16).toUpperCase()).join(".")}`
      : "";

  return `${entryType}.${profileSpace}${profileIdc}.${compat.toString(16).toUpperCase()}.${tier}${levelIdc}${constraintSuffix}`;
}

function parseAv1Codec(bytes, start, end) {
  if (end - start < 4) return "av01.0.05M.08";
  const b1 = bytes[start + 1];
  const b2 = bytes[start + 2];
  const seqProfile = (b1 >> 5) & 0x07;
  const seqLevelIdx = b1 & 0x1f;
  const tier = (b2 >> 7) & 0x01 ? "H" : "M";
  const highBit = (b2 >> 6) & 0x01;
  const twelveBit = (b2 >> 5) & 0x01;
  const bitDepth = highBit ? (twelveBit ? 12 : 10) : 8;
  return `av01.${seqProfile}.${String(seqLevelIdx).padStart(2, "0")}${tier}.${String(bitDepth).padStart(2, "0")}`;
}

function parseVp9Codec(bytes, start, end) {
  if (end - start < 8) return "vp09.00.10.08";
  const profile = bytes[start + 4];
  const level = bytes[start + 5];
  const bitDepth = (bytes[start + 6] >> 4) & 0x0f;
  return `vp09.${String(profile).padStart(2, "0")}.${String(level).padStart(2, "0")}.${String(bitDepth || 8).padStart(2, "0")}`;
}

export function detectCodecFromMoov(input) {
  const bytes = toUint8Array(input);
  if (bytes.byteLength < 8) return null;

  const topBoxes = parseTopLevelBoxes(bytes, 0);
  const moov = topBoxes.find((b) => b.type === "moov");
  if (!moov || !moov.complete) return null;

  const moovChildren = findChildBoxes(bytes, moov.payloadStart, moov.payloadEnd);
  const hasMvex = moovChildren.some((b) => b.type === "mvex");
  const tracks = moovChildren.filter((b) => b.type === "trak");

  const results = [];

  for (const trak of tracks) {
    const mdia = findChildBox(bytes, trak.payloadStart, trak.payloadEnd, "mdia");
    if (!mdia) continue;
    const hdlr = findChildBox(bytes, mdia.payloadStart, mdia.payloadEnd, "hdlr");
    let handlerType = "";
    if (hdlr && hdlr.payloadEnd - hdlr.payloadStart >= 12) {
      handlerType = readFourCC(bytes, hdlr.payloadStart + 8);
    }
    const minf = findChildBox(bytes, mdia.payloadStart, mdia.payloadEnd, "minf");
    if (!minf) continue;
    const stbl = findChildBox(bytes, minf.payloadStart, minf.payloadEnd, "stbl");
    if (!stbl) continue;
    const stsd = findChildBox(bytes, stbl.payloadStart, stbl.payloadEnd, "stsd");
    if (!stsd || stsd.payloadEnd - stsd.payloadStart < 16) continue;

    const entries = findChildBoxes(bytes, stsd.payloadStart + 8, stsd.payloadEnd);
    const entry = entries[0];
    if (!entry) continue;

    const entryType = entry.type;
    const entryStart = entry.offset;
    const entryEnd = entry.payloadEnd;
    const isVideo =
      handlerType === "vide" ||
      entryType === "avc1" ||
      entryType === "avc3" ||
      entryType === "hvc1" ||
      entryType === "hev1" ||
      entryType === "av01" ||
      entryType === "vp09";
    const isAudio =
      handlerType === "soun" ||
      entryType === "mp4a" ||
      entryType === "ec-3" ||
      entryType === "ac-3" ||
      entryType === "Opus" ||
      entryType === "fLaC";

    if (isVideo) {
      const width = entryStart + 34 <= entryEnd ? readU16(bytes, entryStart + 32) : 0;
      const height = entryStart + 36 <= entryEnd ? readU16(bytes, entryStart + 34) : 0;
      const childStart = entryStart + 86;
      let codec = entryType;

      if (entryType === "avc1" || entryType === "avc3") {
        const avcC = findChildBox(bytes, childStart, entryEnd, "avcC");
        if (avcC && avcC.payloadEnd - avcC.payloadStart >= 4) {
          const p = avcC.payloadStart;
          codec = `${entryType}.${hex2(bytes[p + 1])}${hex2(bytes[p + 2])}${hex2(bytes[p + 3])}`;
        } else {
          codec = `${entryType}.640028`;
        }
      } else if (entryType === "hvc1" || entryType === "hev1") {
        const hvcC = findChildBox(bytes, childStart, entryEnd, "hvcC");
        codec = hvcC
          ? parseHevcCodec(entryType, bytes, hvcC.payloadStart, hvcC.payloadEnd)
          : `${entryType}.1.6.L93.B0`;
      } else if (entryType === "av01") {
        const av1C = findChildBox(bytes, childStart, entryEnd, "av1C");
        codec = av1C
          ? parseAv1Codec(bytes, av1C.payloadStart, av1C.payloadEnd)
          : "av01.0.05M.08";
      } else if (entryType === "vp09") {
        const vpcC = findChildBox(bytes, childStart, entryEnd, "vpcC");
        codec = vpcC
          ? parseVp9Codec(bytes, vpcC.payloadStart, vpcC.payloadEnd)
          : "vp09.00.10.08";
      }

      results.push({
        kind: "video",
        codec,
        containerMime: "video/mp4",
        mime: `video/mp4; codecs="${codec}"`,
        hasMvex,
        width,
        height,
        sampleRate: 0,
        channels: 0,
      });
    } else if (isAudio) {
      const version = entryStart + 18 <= entryEnd ? readU16(bytes, entryStart + 16) : 0;
      const channels = entryStart + 26 <= entryEnd ? readU16(bytes, entryStart + 24) : 2;
      const sampleRate = entryStart + 34 <= entryEnd ? readU16(bytes, entryStart + 32) : 48000;
      const extra = version === 1 ? 16 : version === 2 ? 36 : 0;
      const childStart = entryStart + 36 + extra;
      let codec = entryType;

      if (entryType === "mp4a") {
        const esds = findChildBox(bytes, childStart, entryEnd, "esds");
        codec = esds
          ? parseEsdsCodec(bytes, esds.payloadStart, esds.payloadEnd)
          : "mp4a.40.2";
      } else if (entryType === "Opus") {
        codec = "opus";
      }

      results.push({
        kind: "audio",
        codec,
        containerMime: "audio/mp4",
        mime: `audio/mp4; codecs="${codec}"`,
        hasMvex,
        width: 0,
        height: 0,
        sampleRate,
        channels,
      });
    }
  }

  if (results.length === 0) return null;
  const primary = results.find((r) => r.kind === "video") || results[0];
  if (results.length > 1) {
    const codecs = results.map((r) => r.codec).join(", ");
    return {
      ...primary,
      codecs,
      combinedMime: `${primary.containerMime}; codecs="${codecs}"`,
      tracks: results,
    };
  }
  return { ...primary, tracks: results };
}

export function findSegmentForTime(sidxOrSegments, targetSec) {
  const segments = Array.isArray(sidxOrSegments)
    ? sidxOrSegments
    : sidxOrSegments && Array.isArray(sidxOrSegments.segments)
      ? sidxOrSegments.segments
      : [];
  const count = segments.length;
  if (count === 0) return -1;

  const t = Number(targetSec);
  if (!Number.isFinite(t) || t <= segments[0].timeSec) return 0;

  const last = segments[count - 1];
  if (t >= last.timeSec + last.durationSec) return count - 1;

  let lo = 0;
  let hi = count - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >>> 1;
    const seg = segments[mid];
    const segStart = seg.timeSec;
    const segEnd = seg.timeSec + seg.durationSec;
    if (t + 1e-6 < segStart) {
      hi = mid - 1;
    } else if (t + 1e-6 >= segEnd) {
      lo = mid + 1;
    } else {
      return mid;
    }
  }

  return Math.max(0, Math.min(count - 1, lo));
}

export function getMediaSourceConstructor() {
  if (typeof window === "undefined") {
    return { Ctor: null, isManaged: false };
  }
  if (typeof window.MediaSource === "function") {
    return { Ctor: window.MediaSource, isManaged: false };
  }
  if (typeof window.ManagedMediaSource === "function") {
    return { Ctor: window.ManagedMediaSource, isManaged: true };
  }
  return { Ctor: null, isManaged: false };
}

export function isMseSupported() {
  return getMediaSourceConstructor().Ctor !== null;
}

export function captureVideoSnapshot(video, container) {
  if (
    !video ||
    !container ||
    video.readyState < 2 ||
    !video.videoWidth ||
    !video.videoHeight
  ) {
    return { clear() {} };
  }

  const canvas = document.createElement("canvas");
  canvas.dataset.giligiliSnapshot = "quality-switch";
  canvas.width = video.videoWidth;
  canvas.height = video.videoHeight;
  Object.assign(canvas.style, {
    position: "absolute",
    inset: "0",
    width: "100%",
    height: "100%",
    objectFit: video.style.objectFit || "contain",
    transform: video.style.transform || "none",
    transformOrigin: "center center",
    pointerEvents: "none",
    zIndex: "1",
    opacity: "1",
    transition: "opacity 160ms ease-out",
    backgroundColor: "#000",
  });

  try {
    const ctx2d = canvas.getContext("2d");
    if (!ctx2d) return { clear() {} };
    ctx2d.drawImage(video, 0, 0, canvas.width, canvas.height);
    container.appendChild(canvas);
  } catch {
    return { clear() {} };
  }

  let cleared = false;
  let timer = setTimeout(() => clear(), 2500);

  function clear() {
    if (cleared) return;
    cleared = true;
    if (timer) {
      clearTimeout(timer);
      timer = 0;
    }
    canvas.style.opacity = "0";
    setTimeout(() => {
      try {
        canvas.remove();
      } catch {}
    }, 180);
  }

  return { clear };
}

export function concatBytes(parts) {
  let total = 0;
  for (const part of parts) total += part.byteLength;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.byteLength;
  }
  return out;
}

function clampAudioDelayMs(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return 0;
  return Math.max(-5000, Math.min(5000, Math.round(n)));
}

async function fetchRangeWithFailover(candidates, startIdx, rangeStart, rangeEnd, signal, onRetry) {
  const count = candidates.length;
  if (count === 0) throw new Error("No media candidates available");
  let lastError = null;

  for (let attempt = 0; attempt < count; attempt += 1) {
    const idx = (startIdx + attempt) % count;
    const url = candidates[idx];
    try {
      const res = await fetch(url, {
        headers: { Range: `bytes=${rangeStart}-${rangeEnd}` },
        signal,
      });
      if (res.status === 200 || res.status === 206) {
        let buf = new Uint8Array(await res.arrayBuffer());
        if (res.status === 200 && rangeStart > 0 && buf.byteLength > rangeStart) {
          buf = buf.subarray(rangeStart, Math.min(buf.byteLength, rangeEnd + 1));
        }
        return { bytes: buf, candidateIndex: idx, status: res.status };
      }
      lastError = new Error(`HTTP ${res.status}`);
    } catch (err) {
      if (err && err.name === "AbortError") throw err;
      lastError = err;
    }
    if (attempt + 1 < count && typeof onRetry === "function") {
      onRetry((idx + 1) % count);
    }
  }

  throw lastError || new Error("Range request failed");
}

async function fetchDashHeader(candidates, startIdx, signal, onRetry) {
  const INITIAL_END = 65535;
  const MAX_HEADER_BYTES = 4 * 1024 * 1024;
  let activeIdx = startIdx;
  const first = await fetchRangeWithFailover(
    candidates,
    activeIdx,
    0,
    INITIAL_END,
    signal,
    onRetry,
  );
  activeIdx = first.candidateIndex;
  let buf = first.bytes;

  const ensureBytesUpTo = async (targetEndByte) => {
    const clampedEnd = Math.min(MAX_HEADER_BYTES - 1, targetEndByte);
    if (buf.byteLength > clampedEnd) return true;
    const more = await fetchRangeWithFailover(
      candidates,
      activeIdx,
      buf.byteLength,
      clampedEnd,
      signal,
      onRetry,
    );
    activeIdx = more.candidateIndex;
    if (more.status === 200) {
      buf = more.bytes;
    } else {
      buf = concatBytes([buf, more.bytes]);
    }
    return buf.byteLength > clampedEnd;
  };

  for (let pass = 0; pass < 3; pass += 1) {
    const boxes = parseTopLevelBoxes(buf, 0);
    const ftyp = boxes.find((b) => b.type === "ftyp");
    const moov = boxes.find((b) => b.type === "moov");
    const sidx = boxes.find((b) => b.type === "sidx");

    if (moov && !moov.complete) {
      if (moov.end > MAX_HEADER_BYTES) return { mseEligible: false, candidateIndex: activeIdx };
      await ensureBytesUpTo(moov.end + 32767);
      continue;
    }

    if (!moov) {
      if (boxes.some((b) => b.type === "mdat" && b.size > MAX_HEADER_BYTES)) {
        return { mseEligible: false, candidateIndex: activeIdx };
      }
      if (buf.byteLength >= 262144) {
        return { mseEligible: false, candidateIndex: activeIdx };
      }
      await ensureBytesUpTo(buf.byteLength + 131071);
      continue;
    }

    const codecInfo = detectCodecFromMoov(buf);
    if (!codecInfo || !codecInfo.hasMvex) {
      return { mseEligible: false, candidateIndex: activeIdx };
    }

    if (sidx && !sidx.complete) {
      if (sidx.end > MAX_HEADER_BYTES) return { mseEligible: false, candidateIndex: activeIdx };
      await ensureBytesUpTo(sidx.end - 1);
      continue;
    }

    if (!sidx) {
      if (moov.end + 131072 > buf.byteLength && buf.byteLength < 524288) {
        await ensureBytesUpTo(moov.end + 131071);
        continue;
      }
      return { mseEligible: false, candidateIndex: activeIdx };
    }

    const parsedSidx = parseSidx(buf.subarray(sidx.localOffset, sidx.payloadEnd), sidx.offset);
    if (!parsedSidx || parsedSidx.segments.length === 0) {
      return { mseEligible: false, candidateIndex: activeIdx };
    }

    const initParts = [];
    if (ftyp && ftyp.complete) {
      initParts.push(buf.subarray(ftyp.localOffset, ftyp.payloadEnd));
    }
    initParts.push(buf.subarray(moov.localOffset, moov.payloadEnd));

    return {
      mseEligible: true,
      initBytes: concatBytes(initParts),
      codecInfo,
      sidx: parsedSidx,
      candidateIndex: activeIdx,
    };
  }

  return { mseEligible: false, candidateIndex: activeIdx };
}

export function createBufferQueue(mediaSource, sourceBuffer) {
  const queue = [];
  let running = false;
  let aborted = false;

  const waitUpdateEnd = () =>
    new Promise((resolve) => {
      if (!sourceBuffer.updating) {
        resolve();
        return;
      }
      const onEnd = () => {
        sourceBuffer.removeEventListener("updateend", onEnd);
        sourceBuffer.removeEventListener("error", onEnd);
        resolve();
      };
      sourceBuffer.addEventListener("updateend", onEnd);
      sourceBuffer.addEventListener("error", onEnd);
    });

  const drain = async () => {
    if (running) return;
    running = true;
    try {
      while (queue.length > 0 && !aborted) {
        const task = queue.shift();
        if (mediaSource.readyState !== "open") {
          task.resolve(false);
          continue;
        }
        await waitUpdateEnd();
        if (aborted || mediaSource.readyState !== "open") {
          task.resolve(false);
          continue;
        }
        try {
          const res = await task.fn(sourceBuffer, waitUpdateEnd);
          await waitUpdateEnd();
          task.resolve(res);
        } catch (err) {
          task.reject(err);
        }
      }
    } finally {
      running = false;
    }
  };

  return {
    enqueue(fn) {
      return new Promise((resolve, reject) => {
        if (aborted) {
          resolve(false);
          return;
        }
        queue.push({ fn, resolve, reject });
        drain();
      });
    },
    clearAndAbort() {
      while (queue.length > 0) {
        const task = queue.shift();
        task.resolve(false);
      }
      if (mediaSource.readyState === "open") {
        try {
          sourceBuffer.abort();
        } catch {}
      }
    },
    destroy() {
      aborted = true;
      while (queue.length > 0) {
        const task = queue.shift();
        task.resolve(false);
      }
    },
  };
}

export async function createVodMsePlayer({
  video,
  videoCandidates = [],
  audioCandidates = [],
  initialPositionSec = 0,
  audioDelayMs = 0,
  signal,
  onStats,
  onError,
  onCandidateChange,
}) {
  const isAborted = () => Boolean(signal?.aborted);
  if (isAborted()) {
    return { ok: false, reason: "Aborted" };
  }

  const { Ctor, isManaged } = getMediaSourceConstructor();
  if (!Ctor) {
    return { ok: false, reason: "MSE unsupported" };
  }

  const hasVideo = videoCandidates.length > 0;
  const hasAudio = audioCandidates.length > 0;
  if (!hasVideo && !hasAudio) {
    return { ok: false, reason: "No stream candidates" };
  }

  let destroyed = false;
  let retries = 0;
  let videoCandidateIdx = 0;
  let audioCandidateIdx = 0;
  const initController = new AbortController();
  const onExternalAbort = () => {
    initController.abort();
  };
  signal?.addEventListener("abort", onExternalAbort, { once: true });
  const detachExternalAbort = () => {
    signal?.removeEventListener("abort", onExternalAbort);
  };

  let videoHeader = null;
  let audioHeader = null;
  let mediaSource = null;
  let objectUrl = "";
  let videoSb = null;
  let audioSb = null;
  let videoQueue = null;
  let audioQueue = null;
  let totalDuration = 0;
  let currentDelayMs = clampAudioDelayMs(audioDelayMs);

  const cleanupInitResources = () => {
    videoQueue?.clearAndAbort();
    audioQueue?.clearAndAbort();
    videoQueue?.destroy();
    audioQueue?.destroy();
    try {
      if (mediaSource && mediaSource.readyState === "open") {
        mediaSource.endOfStream();
      }
    } catch {}
    try {
      if (objectUrl && video.src === objectUrl) {
        video.pause?.();
        video.removeAttribute?.("src");
        video.load?.();
      }
    } catch {}
    if (objectUrl) {
      try {
        URL.revokeObjectURL(objectUrl);
      } catch {}
      objectUrl = "";
    }
  };

  try {
    try {
      const tasks = [];
      if (hasVideo) {
        tasks.push(
          fetchDashHeader(videoCandidates, 0, initController.signal, (nextIdx) => {
            retries += 1;
            videoCandidateIdx = nextIdx;
            onCandidateChange?.(nextIdx, retries);
          }).then((h) => {
            videoHeader = h;
            videoCandidateIdx = h.candidateIndex;
          }),
        );
      }
      if (hasAudio) {
        tasks.push(
          fetchDashHeader(audioCandidates, 0, initController.signal, () => {
            retries += 1;
          }).then((h) => {
            audioHeader = h;
            audioCandidateIdx = h.candidateIndex;
          }),
        );
      }
      await Promise.all(tasks);
    } catch (err) {
      initController.abort();
      if (isAborted() || (err && err.name === "AbortError")) {
        return { ok: false, reason: "Aborted" };
      }
      return { ok: false, reason: String(err?.message ?? err) };
    }

    if (isAborted()) {
      return { ok: false, reason: "Aborted" };
    }
    if (hasVideo && (!videoHeader || !videoHeader.mseEligible)) {
      return { ok: false, reason: "Video not fragmented DASH with sidx" };
    }
    if (hasAudio && (!audioHeader || !audioHeader.mseEligible)) {
      return { ok: false, reason: "Audio not fragmented DASH with sidx" };
    }

    const videoMime = videoHeader?.codecInfo?.mime || "";
    const audioMime = audioHeader?.codecInfo?.mime || "";

    if (hasVideo && !Ctor.isTypeSupported(videoMime)) {
      return { ok: false, reason: `Unsupported video MIME ${videoMime}` };
    }
    if (hasAudio && !Ctor.isTypeSupported(audioMime)) {
      return { ok: false, reason: `Unsupported audio MIME ${audioMime}` };
    }

    mediaSource = new Ctor();
    if (isManaged) {
      video.disableRemotePlayback = true;
    }
    objectUrl = URL.createObjectURL(mediaSource);

    const openPromise = new Promise((resolve, reject) => {
      if (isAborted()) {
        reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
        return;
      }
      const cleanupListeners = () => {
        mediaSource.removeEventListener("sourceopen", onOpen);
        mediaSource.removeEventListener("error", onErr);
        signal?.removeEventListener("abort", onAbort);
      };
      const onOpen = () => {
        cleanupListeners();
        resolve();
      };
      const onErr = () => {
        cleanupListeners();
        reject(new Error("MediaSource failed to open"));
      };
      const onAbort = () => {
        cleanupListeners();
        reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
      };
      mediaSource.addEventListener("sourceopen", onOpen);
      mediaSource.addEventListener("error", onErr);
      signal?.addEventListener("abort", onAbort, { once: true });
    });

    video.src = objectUrl;
    try {
      await openPromise;
    } catch (err) {
      cleanupInitResources();
      if (isAborted() || (err && err.name === "AbortError")) {
        return { ok: false, reason: "Aborted" };
      }
      return { ok: false, reason: String(err?.message ?? err) };
    }

    if (isAborted()) {
      cleanupInitResources();
      return { ok: false, reason: "Aborted" };
    }
    if (mediaSource.readyState !== "open") {
      cleanupInitResources();
      return { ok: false, reason: "MediaSource closed before setup" };
    }

    try {
      if (hasVideo) {
        videoSb = mediaSource.addSourceBuffer(videoMime);
        videoQueue = createBufferQueue(mediaSource, videoSb);
      }
      if (hasAudio) {
        audioSb = mediaSource.addSourceBuffer(audioMime);
        audioQueue = createBufferQueue(mediaSource, audioSb);
      }
    } catch (err) {
      cleanupInitResources();
      return { ok: false, reason: String(err?.message ?? err) };
    }

    totalDuration = Math.max(
      videoHeader?.sidx?.totalDurationSec || 0,
      audioHeader?.sidx?.totalDurationSec || 0,
    );
    if (totalDuration > 0 && mediaSource.readyState === "open") {
      try {
        mediaSource.duration = totalDuration;
      } catch {}
    }

    try {
      const initOps = [];
      if (videoQueue && videoHeader) {
        initOps.push(
          videoQueue.enqueue((sb) => {
            sb.appendBuffer(videoHeader.initBytes);
          }),
        );
      }
      if (audioQueue && audioHeader) {
        initOps.push(
          audioQueue.enqueue((sb) => {
            if (currentDelayMs !== 0) {
              try {
                sb.timestampOffset = currentDelayMs / 1000;
              } catch {}
            }
            sb.appendBuffer(audioHeader.initBytes);
          }),
        );
      }
      const initAll = Promise.all(initOps);
      if (signal) {
        initAll.catch(() => {});
        await new Promise((resolve, reject) => {
          if (isAborted()) {
            reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
            return;
          }
          const onAbort = () => {
            reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
          };
          signal.addEventListener("abort", onAbort, { once: true });
          initAll.then(
            (val) => {
              signal.removeEventListener("abort", onAbort);
              resolve(val);
            },
            (err) => {
              signal.removeEventListener("abort", onAbort);
              reject(err);
            },
          );
        });
      } else {
        await initAll;
      }
    } catch (err) {
      cleanupInitResources();
      if (isAborted() || (err && err.name === "AbortError")) {
        return { ok: false, reason: "Aborted" };
      }
      return { ok: false, reason: String(err?.message ?? err) };
    }

    if (isAborted()) {
      cleanupInitResources();
      return { ok: false, reason: "Aborted" };
    }
  } finally {
    detachExternalAbort();
  }

  let seekGen = 0;
  let lastSeekTarget = -1;
  let lastSeekAt = 0;
  let activeFetchController = new AbortController();
  let videoNextIdx = hasVideo
    ? Math.max(0, findSegmentForTime(videoHeader.sidx, initialPositionSec))
    : 0;
  let audioNextIdx = hasAudio
    ? Math.max(0, findSegmentForTime(audioHeader.sidx, initialPositionSec))
    : 0;
  let videoFetching = false;
  let audioFetching = false;
  let streamEnded = false;
  let pumpTimer = 0;

  const LOOKAHEAD_SEC = 24;
  const EVICT_BEHIND_SEC = 30;
  const EVICT_KEEP_SEC = 24;

  const reportStats = () => {
    onStats?.({
      decoder: isManaged ? "ManagedMSE Dual-Track" : "MSE Dual-Track",
      audioDecoder: hasAudio ? "MSE AudioBuffer" : "MSE Muxed",
      videoCodec: videoHeader?.codecInfo?.codec || "",
      audioCodec: audioHeader?.codecInfo?.codec || "",
      width: video.videoWidth || videoHeader?.codecInfo?.width || 0,
      height: video.videoHeight || videoHeader?.codecInfo?.height || 0,
      sampleRate: audioHeader?.codecInfo?.sampleRate || 0,
      channels: audioHeader?.codecInfo?.channels || 0,
      candidate: videoCandidateIdx,
      retries,
    });
  };

  if (initialPositionSec > 0) {
    try {
      video.currentTime = initialPositionSec;
    } catch {}
  }

  reportStats();

  const evictIfNeeded = async (sb, queue, currentTime) => {
    if (!sb || !queue || currentTime <= EVICT_BEHIND_SEC) return;
    try {
      if (sb.buffered.length > 0 && sb.buffered.start(0) < currentTime - EVICT_BEHIND_SEC) {
        const removeEnd = Math.max(0, currentTime - EVICT_KEEP_SEC);
        if (removeEnd > sb.buffered.start(0) + 1) {
          await queue.enqueue((buf) => {
            if (buf.buffered.length > 0 && removeEnd > buf.buffered.start(0)) {
              buf.remove(0, removeEnd);
            }
          });
        }
      }
    } catch {}
  };

  const appendWithQuotaRetry = async (sb, queue, bytes) => {
    try {
      await queue.enqueue((buf) => {
        buf.appendBuffer(bytes);
      });
    } catch (err) {
      if (err && err.name === "QuotaExceededError") {
        const ct = video.currentTime || 0;
        const removeEnd = Math.max(0, ct - 5);
        if (removeEnd > 0) {
          await queue.enqueue((buf) => {
            if (buf.buffered.length > 0 && removeEnd > buf.buffered.start(0)) {
              buf.remove(0, removeEnd);
            }
          });
        }
        await queue.enqueue((buf) => {
          buf.appendBuffer(bytes);
        });
        return;
      }
      throw err;
    }
  };

  const maybeEndOfStream = () => {
    if (destroyed || streamEnded || mediaSource.readyState !== "open") return;
    const videoDone = !hasVideo || videoNextIdx >= videoHeader.sidx.segments.length;
    const audioDone = !hasAudio || audioNextIdx >= audioHeader.sidx.segments.length;
    if (!videoDone || !audioDone || videoFetching || audioFetching) return;
    if (videoSb?.updating || audioSb?.updating) return;
    streamEnded = true;
    try {
      mediaSource.endOfStream();
    } catch {}
  };

  const pumpTrack = async (kind) => {
    if (destroyed) return;
    const isVideo = kind === "video";
    if (isVideo ? videoFetching : audioFetching) return;
    const header = isVideo ? videoHeader : audioHeader;
    const sb = isVideo ? videoSb : audioSb;
    const queue = isVideo ? videoQueue : audioQueue;
    const list = isVideo ? videoCandidates : audioCandidates;
    if (!header || !sb || !queue) return;

    const segments = header.sidx.segments;
    const segIdx = isVideo ? videoNextIdx : audioNextIdx;
    if (segIdx >= segments.length) {
      maybeEndOfStream();
      return;
    }

    const ct = Number.isFinite(video.currentTime) ? video.currentTime : initialPositionSec;
    const seg = segments[segIdx];
    if (seg.timeSec > ct + LOOKAHEAD_SEC) {
      await evictIfNeeded(sb, queue, ct);
      return;
    }

    const gen = seekGen;
    const signal = activeFetchController.signal;
    if (isVideo) videoFetching = true;
    else audioFetching = true;

    try {
      await evictIfNeeded(sb, queue, ct);
      if (destroyed || gen !== seekGen) return;

      const startCand = isVideo ? videoCandidateIdx : audioCandidateIdx;
      const res = await fetchRangeWithFailover(
        list,
        startCand,
        seg.byteStart,
        seg.byteEnd,
        signal,
        (nextIdx) => {
          retries += 1;
          if (isVideo) {
            videoCandidateIdx = nextIdx;
            onCandidateChange?.(nextIdx, retries);
          } else {
            audioCandidateIdx = nextIdx;
          }
          reportStats();
        },
      );

      if (destroyed || gen !== seekGen) return;
      if (isVideo) videoCandidateIdx = res.candidateIndex;
      else audioCandidateIdx = res.candidateIndex;

      await appendWithQuotaRetry(sb, queue, res.bytes);
      if (destroyed || gen !== seekGen) return;

      if (isVideo) videoNextIdx = segIdx + 1;
      else audioNextIdx = segIdx + 1;

      reportStats();
      maybeEndOfStream();
    } catch (err) {
      if (destroyed || gen !== seekGen || (err && err.name === "AbortError")) return;
      onError?.(String(err?.message ?? err));
    } finally {
      if (isVideo) videoFetching = false;
      else audioFetching = false;
      if (!destroyed && gen === seekGen) {
        const nextIdx = isVideo ? videoNextIdx : audioNextIdx;
        const nowTime = Number.isFinite(video.currentTime) ? video.currentTime : 0;
        if (nextIdx < segments.length && segments[nextIdx].timeSec <= nowTime + LOOKAHEAD_SEC) {
          queueMicrotask(() => pumpTrack(kind));
        } else {
          maybeEndOfStream();
        }
      }
    }
  };

  const pump = () => {
    if (destroyed) return;
    if (hasVideo) pumpTrack("video");
    if (hasAudio) pumpTrack("audio");
  };

  const seek = (targetSec) => {
    if (destroyed) return;
    const clampedSec = Math.max(0, Math.min(totalDuration > 0 ? totalDuration : targetSec, targetSec));
    seekGen += 1;
    lastSeekTarget = clampedSec;
    lastSeekAt = performance.now();
    streamEnded = false;
    activeFetchController.abort();
    activeFetchController = new AbortController();
    videoFetching = false;
    audioFetching = false;

    videoQueue?.clearAndAbort();
    audioQueue?.clearAndAbort();

    if (hasVideo) {
      videoNextIdx = Math.max(0, findSegmentForTime(videoHeader.sidx, clampedSec));
    }
    if (hasAudio) {
      audioNextIdx = Math.max(0, findSegmentForTime(audioHeader.sidx, clampedSec));
    }

    try {
      video.currentTime = clampedSec;
    } catch {}

    pump();
  };

  const setAudioDelayMs = (ms) => {
    const next = clampAudioDelayMs(ms);
    if (next === currentDelayMs) return;
    currentDelayMs = next;
    if (!audioQueue || !audioHeader || destroyed) return;
    const ct = Number.isFinite(video.currentTime) ? video.currentTime : 0;
    audioQueue
      .enqueue((sb) => {
        if (sb.buffered.length > 0) {
          const end = sb.buffered.end(sb.buffered.length - 1);
          const start = Math.max(0, ct - 0.5);
          if (end > start) {
            sb.remove(start, end + 1);
          }
        }
      })
      .then(() =>
        audioQueue.enqueue((sb) => {
          sb.timestampOffset = currentDelayMs / 1000;
        }),
      )
      .then(() => {
        if (destroyed) return;
        audioNextIdx = Math.max(0, findSegmentForTime(audioHeader.sidx, ct));
        pumpTrack("audio");
      })
      .catch(() => {});
  };

  const onSeeking = () => {
    if (destroyed) return;
    const ct = video.currentTime || 0;
    if (Math.abs(ct - lastSeekTarget) < 0.05 && performance.now() - lastSeekAt < 250) {
      return;
    }
    let bufferedAtTarget = false;
    try {
      for (let i = 0; i < video.buffered.length; i += 1) {
        if (ct >= video.buffered.start(i) - 0.25 && ct <= video.buffered.end(i) - 0.25) {
          bufferedAtTarget = true;
          break;
        }
      }
    } catch {}
    if (!bufferedAtTarget) {
      seek(ct);
    } else {
      pump();
    }
  };

  video.addEventListener("seeking", onSeeking);
  video.addEventListener("timeupdate", pump);
  video.addEventListener("waiting", pump);

  pump();
  pumpTimer = setInterval(pump, 350);

  return {
    ok: true,
    engine: isManaged ? "ManagedMSE Dual-Track" : "MSE Dual-Track",
    durationSec: totalDuration,
    videoCodec: videoHeader?.codecInfo?.codec || "",
    audioCodec: audioHeader?.codecInfo?.codec || "",
    seek,
    setAudioDelayMs,
    getStats() {
      return {
        decoder: isManaged ? "ManagedMSE Dual-Track" : "MSE Dual-Track",
        audioDecoder: hasAudio ? "MSE AudioBuffer" : "MSE Muxed",
        videoCodec: videoHeader?.codecInfo?.codec || "",
        audioCodec: audioHeader?.codecInfo?.codec || "",
        sampleRate: audioHeader?.codecInfo?.sampleRate || 0,
        channels: audioHeader?.codecInfo?.channels || 0,
        candidate: videoCandidateIdx,
        retries,
      };
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      seekGen += 1;
      initController.abort();
      activeFetchController.abort();
      if (pumpTimer) {
        clearInterval(pumpTimer);
        pumpTimer = 0;
      }
      video.removeEventListener("seeking", onSeeking);
      video.removeEventListener("timeupdate", pump);
      video.removeEventListener("waiting", pump);
      videoQueue?.destroy();
      audioQueue?.destroy();
      try {
        if (mediaSource.readyState === "open") {
          mediaSource.endOfStream();
        }
      } catch {}
      try {
        if (objectUrl && video.src === objectUrl) {
          video.pause();
          video.removeAttribute("src");
          video.load();
        }
      } catch {}
      try {
        URL.revokeObjectURL(objectUrl);
      } catch {}
    },
  };
}

export function createFallbackAudioSync({
  video,
  audioEl,
  audioCandidates = [],
  getBaseRate,
  getVolume,
  isMuted,
  audioDelayMs = 0,
}) {
  let destroyed = false;
  let audioIdx = 0;
  let delayMs = clampAudioDelayMs(audioDelayMs);
  let videoPausedForAudio = false;
  let audioPausedForVideo = false;
  let timer = 0;

  const applyLevels = () => {
    const vol = Math.min(1, Math.max(0, Number(getVolume?.() ?? 1)));
    const muted = Boolean(isMuted?.()) || vol <= 0;
    audioEl.volume = vol;
    audioEl.muted = muted;
  };

  const loadAudioCandidate = (idx) => {
    const url = audioCandidates[idx];
    if (!url) return;
    audioEl.src = url;
    applyLevels();
    audioEl.load();
    try {
      audioEl.currentTime = Math.max(0, (video.currentTime || 0) - delayMs / 1000);
    } catch {}
    if (!video.paused && !video.ended) {
      audioEl.play().catch(() => {});
    }
  };

  const sync = (forceHard = false) => {
    if (destroyed || !audioEl.src) return;
    applyLevels();
    const rate = Math.min(4, Math.max(0.25, Number(getBaseRate?.() ?? 1)));
    const target = Math.max(0, (video.currentTime || 0) - delayMs / 1000);
    const actual = Number.isFinite(audioEl.currentTime) ? audioEl.currentTime : 0;
    const drift = actual - target;

    if (forceHard || Math.abs(drift) > 0.25) {
      audioEl.playbackRate = rate;
      try {
        audioEl.currentTime = target;
      } catch {}
    } else if (Math.abs(drift) > 0.04) {
      const nudge = Math.max(-0.04, Math.min(0.04, -drift * 0.25));
      audioEl.playbackRate = rate * (1 + nudge);
    } else {
      audioEl.playbackRate = rate;
    }
  };

  const onVideoWaiting = () => {
    if (destroyed || !audioEl.src) return;
    if (!audioEl.paused) {
      audioPausedForVideo = true;
      audioEl.pause();
    }
  };

  const onVideoPlaying = () => {
    if (destroyed || !audioEl.src) return;
    if (audioPausedForVideo || audioEl.paused) {
      audioPausedForVideo = false;
      sync(false);
      audioEl.play().catch(() => {});
    }
  };

  const onAudioWaiting = () => {
    if (destroyed) return;
    if (!video.paused && !video.ended) {
      videoPausedForAudio = true;
      video.pause();
    }
  };

  const onAudioReady = () => {
    if (destroyed) return;
    if (videoPausedForAudio) {
      videoPausedForAudio = false;
      video.play().catch(() => {});
    }
  };

  const onAudioError = () => {
    if (destroyed) return;
    if (audioIdx + 1 < audioCandidates.length) {
      audioIdx += 1;
      loadAudioCandidate(audioIdx);
    }
  };

  video.addEventListener("waiting", onVideoWaiting);
  video.addEventListener("playing", onVideoPlaying);
  audioEl.addEventListener("waiting", onAudioWaiting);
  audioEl.addEventListener("canplay", onAudioReady);
  audioEl.addEventListener("playing", onAudioReady);
  audioEl.addEventListener("error", onAudioError);

  if (audioCandidates.length > 0) {
    loadAudioCandidate(0);
    timer = setInterval(() => {
      if (!video.paused && !video.ended) sync(false);
    }, 200);
  }

  return {
    sync,
    play() {
      if (destroyed || !audioEl.src) return;
      sync(true);
      audioEl.play().catch(() => {});
    },
    pause() {
      if (destroyed || !audioEl.src) return;
      videoPausedForAudio = false;
      audioPausedForVideo = false;
      audioEl.pause();
    },
    setAudioDelayMs(ms) {
      delayMs = clampAudioDelayMs(ms);
      sync(true);
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      if (timer) {
        clearInterval(timer);
        timer = 0;
      }
      video.removeEventListener("waiting", onVideoWaiting);
      video.removeEventListener("playing", onVideoPlaying);
      audioEl.removeEventListener("waiting", onAudioWaiting);
      audioEl.removeEventListener("canplay", onAudioReady);
      audioEl.removeEventListener("playing", onAudioReady);
      audioEl.removeEventListener("error", onAudioError);
      try {
        audioEl.pause();
        audioEl.removeAttribute("src");
        audioEl.load();
      } catch {}
    },
  };
}
