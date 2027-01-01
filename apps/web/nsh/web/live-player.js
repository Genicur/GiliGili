import {
  concatBytes,
  createBufferQueue,
  detectCodecFromMoov,
  getMediaSourceConstructor,
} from "./vod-mse.js";

const AAC_SAMPLE_RATES = [
  96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

function resolveUri(uri, baseUrl) {
  const raw = String(uri || "").trim();
  if (!raw) return "";
  if (!baseUrl) return raw;
  try {
    return new URL(raw, baseUrl).href;
  } catch {
    return raw;
  }
}

function parseAttributes(line) {
  const attrs = {};
  const re = /([A-Z0-9-]+)=("([^"]*)"|([^,]*))/g;
  let match = re.exec(line);
  while (match) {
    attrs[match[1]] = match[3] !== undefined ? match[3] : match[4];
    match = re.exec(line);
  }
  return attrs;
}

function parseByteRange(raw, previousEnd = 0) {
  if (!raw) return null;
  const parts = String(raw).trim().split("@");
  const length = Number.parseInt(parts[0], 10);
  if (!Number.isFinite(length) || length <= 0) return null;
  const offset = parts[1] !== undefined ? Number.parseInt(parts[1], 10) : previousEnd;
  if (!Number.isFinite(offset) || offset < 0) return null;
  return { start: offset, end: offset + length - 1, length };
}

export function parseM3u8(text, baseUrl = "") {
  const lines = String(text || "")
    .replace(/\r\n?/g, "\n")
    .split("\n");
  let isMaster = false;
  let targetDuration = 4;
  let mediaSequence = 0;
  let discontinuitySequence = 0;
  let endList = false;
  let currentMap = null;
  let pendingInf = null;
  let pendingStreamInf = null;
  let pendingByteRange = null;
  let pendingDiscontinuity = false;
  let lastByteRangeEnd = 0;
  const variants = [];
  const segments = [];

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i].trim();
    if (!line) continue;

    if (line.startsWith("#EXT-X-STREAM-INF:")) {
      isMaster = true;
      const attrs = parseAttributes(line.slice("#EXT-X-STREAM-INF:".length));
      pendingStreamInf = {
        bandwidth: Number.parseInt(attrs.BANDWIDTH || "0", 10) || 0,
        codecs: attrs.CODECS || "",
        resolution: attrs.RESOLUTION || "",
      };
      continue;
    }

    if (line.startsWith("#EXT-X-TARGETDURATION:")) {
      const val = Number.parseFloat(line.slice("#EXT-X-TARGETDURATION:".length));
      if (Number.isFinite(val) && val > 0) targetDuration = val;
      continue;
    }

    if (line.startsWith("#EXT-X-MEDIA-SEQUENCE:")) {
      const val = Number.parseInt(line.slice("#EXT-X-MEDIA-SEQUENCE:".length), 10);
      if (Number.isFinite(val) && val >= 0) mediaSequence = val;
      continue;
    }

    if (line.startsWith("#EXT-X-DISCONTINUITY-SEQUENCE:")) {
      const val = Number.parseInt(line.slice("#EXT-X-DISCONTINUITY-SEQUENCE:".length), 10);
      if (Number.isFinite(val) && val >= 0) discontinuitySequence = val;
      continue;
    }

    if (line.startsWith("#EXT-X-MAP:")) {
      const attrs = parseAttributes(line.slice("#EXT-X-MAP:".length));
      if (attrs.URI) {
        currentMap = {
          uri: resolveUri(attrs.URI, baseUrl),
          byteRange: parseByteRange(attrs.BYTERANGE, 0),
        };
      }
      continue;
    }

    if (line.startsWith("#EXT-X-BYTERANGE:")) {
      pendingByteRange = parseByteRange(line.slice("#EXT-X-BYTERANGE:".length), lastByteRangeEnd);
      if (pendingByteRange) lastByteRangeEnd = pendingByteRange.end + 1;
      continue;
    }

    if (line === "#EXT-X-DISCONTINUITY") {
      pendingDiscontinuity = true;
      continue;
    }

    if (line === "#EXT-X-ENDLIST") {
      endList = true;
      continue;
    }

    if (line.startsWith("#EXTINF:")) {
      const body = line.slice("#EXTINF:".length);
      const comma = body.indexOf(",");
      const durStr = comma >= 0 ? body.slice(0, comma) : body;
      const dur = Number.parseFloat(durStr);
      pendingInf = {
        duration: Number.isFinite(dur) && dur > 0 ? dur : targetDuration,
        title: comma >= 0 ? body.slice(comma + 1).trim() : "",
      };
      continue;
    }

    if (line.startsWith("#")) continue;

    const uri = resolveUri(line, baseUrl);
    if (pendingStreamInf) {
      variants.push({ ...pendingStreamInf, uri });
      pendingStreamInf = null;
      continue;
    }

    if (pendingInf) {
      const seq = mediaSequence + segments.length;
      segments.push({
        uri,
        duration: pendingInf.duration,
        title: pendingInf.title,
        sequence: seq,
        discontinuity: pendingDiscontinuity,
        byteRange: pendingByteRange,
        map: currentMap,
      });
      pendingInf = null;
      pendingByteRange = null;
      pendingDiscontinuity = false;
    }
  }

  const firstSegUri = segments[0]?.uri || "";
  const isFmp4 = Boolean(
    currentMap || /\.(m4s|mp4|m4v|m4a|cmfv|cmfa)(\?|$)/i.test(firstSegUri),
  );
  const isTs = !isFmp4 && (segments.length > 0 || /\.ts(\?|$)/i.test(firstSegUri));

  return {
    isMaster,
    isFmp4,
    isTs,
    targetDuration,
    mediaSequence,
    discontinuitySequence,
    endList,
    initMap: currentMap,
    variants,
    segments,
  };
}

export function classifyLiveStream(url, mime = "") {
  const u = String(url || "").toLowerCase();
  const m = String(mime || "").toLowerCase();
  if (m.includes("mpegurl") || m.includes("hls") || /\.m3u8(\?|$|#)/.test(u)) {
    return "hls";
  }
  if (m.includes("flv") || /\.flv(\?|$|#)/.test(u)) {
    return "flv";
  }
  if (m.includes("mp4") || /\.(mp4|m4s)(\?|$|#)/.test(u)) {
    return "mp4";
  }
  return "unknown";
}

export function selectLiveMode(url, mime = "", capabilities = {}) {
  const kind = classifyLiveStream(url, mime);
  const hasMse = Boolean(capabilities.mse || capabilities.managedMse);
  const hasNativeHls = Boolean(capabilities.nativeHls);

  if (kind === "hls") {
    if (hasNativeHls && !capabilities.preferMseHls) return "native-hls";
    if (hasMse) return "hls-mse";
    if (hasNativeHls) return "native-hls";
    return "unsupported";
  }
  if (kind === "flv") {
    return hasMse ? "flv-mse" : "unsupported";
  }
  if (kind === "mp4") {
    return "native-direct";
  }
  return hasNativeHls ? "native-hls" : hasMse ? "hls-mse" : "native-direct";
}

function u16be(v) {
  return new Uint8Array([(v >> 8) & 0xff, v & 0xff]);
}

function u32be(v) {
  return new Uint8Array([(v >>> 24) & 0xff, (v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff]);
}

function u64be(v) {
  const hi = Math.floor(v / 4294967296) >>> 0;
  const lo = v >>> 0;
  return concatBytes([u32be(hi), u32be(lo)]);
}

function asciiBytes(str) {
  const out = new Uint8Array(str.length);
  for (let i = 0; i < str.length; i += 1) out[i] = str.charCodeAt(i) & 0xff;
  return out;
}

function mp4Box(type, ...parts) {
  const payload = concatBytes(parts);
  return concatBytes([u32be(payload.byteLength + 8), asciiBytes(type), payload]);
}

function mp4FullBox(type, version, flags, ...parts) {
  const vf = new Uint8Array([
    version & 0xff,
    (flags >>> 16) & 0xff,
    (flags >>> 8) & 0xff,
    flags & 0xff,
  ]);
  return mp4Box(type, vf, ...parts);
}

export function parseAvcDecoderConfig(avcC) {
  const bytes = avcC instanceof Uint8Array ? avcC : new Uint8Array(avcC || 0);
  if (bytes.byteLength < 7) {
    return { codec: "avc1.640028", width: 1280, height: 720 };
  }
  const h = (v) => (v & 0xff).toString(16).padStart(2, "0");
  const codec = `avc1.${h(bytes[1])}${h(bytes[2])}${h(bytes[3])}`;
  return { codec, width: 1280, height: 720 };
}

export function parseAudioSpecificConfig(asc) {
  const bytes = asc instanceof Uint8Array ? asc : new Uint8Array(asc || 0);
  if (bytes.byteLength < 2) {
    return { aot: 2, sampleRate: 48000, channels: 2, codec: "mp4a.40.2" };
  }
  const aot = (bytes[0] >> 3) & 0x1f;
  const freqIdx = ((bytes[0] & 0x07) << 1) | ((bytes[1] >> 7) & 0x01);
  const channels = (bytes[1] >> 3) & 0x0f;
  const sampleRate = AAC_SAMPLE_RATES[freqIdx] || 48000;
  return {
    aot: aot || 2,
    sampleRate,
    channels: channels || 2,
    codec: `mp4a.40.${aot || 2}`,
  };
}

function buildEsds(asc) {
  const ascLen = asc.byteLength;
  const decSpecific = concatBytes([new Uint8Array([0x05, ascLen]), asc]);
  const decConfigBody = concatBytes([
    new Uint8Array([0x40, 0x15, 0x00, 0x00, 0x00, 0x00, 0x01, 0xf4, 0x00, 0x00, 0x01, 0xf4, 0x00]),
    decSpecific,
  ]);
  const decConfig = concatBytes([new Uint8Array([0x04, decConfigBody.byteLength]), decConfigBody]);
  const slConfig = new Uint8Array([0x06, 0x01, 0x02]);
  const esBody = concatBytes([new Uint8Array([0x00, 0x02, 0x00]), decConfig, slConfig]);
  const esDesc = concatBytes([new Uint8Array([0x03, esBody.byteLength]), esBody]);
  return mp4FullBox("esds", 0, 0, esDesc);
}

function buildVideoTrak({ trackId = 1, timescale = 90000, width = 1280, height = 720, avcC }) {
  const tkhd = mp4FullBox(
    "tkhd",
    0,
    3,
    u32be(0),
    u32be(0),
    u32be(trackId),
    u32be(0),
    u32be(0),
    new Uint8Array(8),
    u16be(0),
    u16be(0),
    u16be(0),
    u16be(0),
    u32be(0x00010000),
    u32be(0),
    u32be(0),
    u32be(0),
    u32be(0x00010000),
    u32be(0),
    u32be(0),
    u32be(0),
    u32be(0x40000000),
    u32be((width & 0xffff) << 16),
    u32be((height & 0xffff) << 16),
  );

  const mdhd = mp4FullBox(
    "mdhd",
    0,
    0,
    u32be(0),
    u32be(0),
    u32be(timescale),
    u32be(0),
    u16be(0x55c4),
    u16be(0),
  );

  const hdlr = mp4FullBox(
    "hdlr",
    0,
    0,
    u32be(0),
    asciiBytes("vide"),
    new Uint8Array(12),
    asciiBytes("VideoHandler\0"),
  );

  const vmhd = mp4FullBox("vmhd", 0, 1, new Uint8Array(8));
  const dref = mp4FullBox("dref", 0, 0, u32be(1), mp4FullBox("url ", 0, 1));
  const dinf = mp4Box("dinf", dref);

  const avc1Head = new Uint8Array(78);
  avc1Head[7] = 1;
  avc1Head[24] = (width >> 8) & 0xff;
  avc1Head[25] = width & 0xff;
  avc1Head[26] = (height >> 8) & 0xff;
  avc1Head[27] = height & 0xff;
  avc1Head[29] = 0x48;
  avc1Head[33] = 0x48;
  avc1Head[41] = 1;
  avc1Head[75] = 0x18;
  avc1Head[76] = 0xff;
  avc1Head[77] = 0xff;

  const avc1 = mp4Box("avc1", avc1Head, mp4Box("avcC", avcC));
  const stsd = mp4FullBox("stsd", 0, 0, u32be(1), avc1);
  const empty = (t) => mp4FullBox(t, 0, 0, u32be(0));
  const stsz = mp4FullBox("stsz", 0, 0, u32be(0), u32be(0));
  const stbl = mp4Box("stbl", stsd, empty("stts"), empty("stsc"), stsz, empty("stco"));
  const minf = mp4Box("minf", vmhd, dinf, stbl);
  const mdia = mp4Box("mdia", mdhd, hdlr, minf);
  return mp4Box("trak", tkhd, mdia);
}

function buildAudioTrak({ trackId = 2, sampleRate = 48000, channels = 2, asc }) {
  const tkhd = mp4FullBox(
    "tkhd",
    0,
    3,
    u32be(0),
    u32be(0),
    u32be(trackId),
    u32be(0),
    u32be(0),
    new Uint8Array(8),
    u16be(0),
    u16be(0),
    u16be(0x0100),
    u16be(0),
    u32be(0x00010000),
    u32be(0),
    u32be(0),
    u32be(0),
    u32be(0x00010000),
    u32be(0),
    u32be(0),
    u32be(0),
    u32be(0x40000000),
    u32be(0),
    u32be(0),
  );

  const mdhd = mp4FullBox(
    "mdhd",
    0,
    0,
    u32be(0),
    u32be(0),
    u32be(sampleRate),
    u32be(0),
    u16be(0x55c4),
    u16be(0),
  );

  const hdlr = mp4FullBox(
    "hdlr",
    0,
    0,
    u32be(0),
    asciiBytes("soun"),
    new Uint8Array(12),
    asciiBytes("SoundHandler\0"),
  );

  const smhd = mp4FullBox("smhd", 0, 0, new Uint8Array(4));
  const dref = mp4FullBox("dref", 0, 0, u32be(1), mp4FullBox("url ", 0, 1));
  const dinf = mp4Box("dinf", dref);

  const mp4aHead = new Uint8Array(28);
  mp4aHead[7] = 1;
  mp4aHead[16] = (channels >> 8) & 0xff;
  mp4aHead[17] = channels & 0xff;
  mp4aHead[19] = 16;
  mp4aHead[24] = (sampleRate >> 8) & 0xff;
  mp4aHead[25] = sampleRate & 0xff;

  const mp4a = mp4Box("mp4a", mp4aHead, buildEsds(asc));
  const stsd = mp4FullBox("stsd", 0, 0, u32be(1), mp4a);
  const empty = (t) => mp4FullBox(t, 0, 0, u32be(0));
  const stsz = mp4FullBox("stsz", 0, 0, u32be(0), u32be(0));
  const stbl = mp4Box("stbl", stsd, empty("stts"), empty("stsc"), stsz, empty("stco"));
  const minf = mp4Box("minf", smhd, dinf, stbl);
  const mdia = mp4Box("mdia", mdhd, hdlr, minf);
  return mp4Box("trak", tkhd, mdia);
}

export function buildFmp4InitSegment({ video = null, audio = null }) {
  const ftyp = mp4Box(
    "ftyp",
    asciiBytes("isom"),
    u32be(512),
    asciiBytes("isom"),
    asciiBytes("iso5"),
    asciiBytes("avc1"),
    asciiBytes("mp41"),
  );

  const mvhd = mp4FullBox(
    "mvhd",
    0,
    0,
    u32be(0),
    u32be(0),
    u32be(1000),
    u32be(0),
    u32be(0x00010000),
    u16be(0x0100),
    new Uint8Array(10),
    u32be(0x00010000),
    u32be(0),
    u32be(0),
    u32be(0),
    u32be(0x00010000),
    u32be(0),
    u32be(0),
    u32be(0),
    u32be(0x40000000),
    new Uint8Array(24),
    u32be(3),
  );

  const moovParts = [mvhd];
  const trexParts = [];

  if (video) {
    const id = video.trackId || 1;
    moovParts.push(buildVideoTrak({ ...video, trackId: id }));
    trexParts.push(mp4FullBox("trex", 0, 0, u32be(id), u32be(1), u32be(0), u32be(0), u32be(0)));
  }
  if (audio) {
    const id = audio.trackId || 2;
    moovParts.push(buildAudioTrak({ ...audio, trackId: id }));
    trexParts.push(mp4FullBox("trex", 0, 0, u32be(id), u32be(1), u32be(0), u32be(0), u32be(0)));
  }

  moovParts.push(mp4Box("mvex", ...trexParts));
  const moov = mp4Box("moov", ...moovParts);
  return concatBytes([ftyp, moov]);
}

export function buildFmp4MediaSegment({
  trackId,
  sequenceNumber,
  baseDecodeTime,
  samples,
  isVideo = true,
}) {
  const count = samples.length;
  const mfhd = mp4FullBox("mfhd", 0, 0, u32be(sequenceNumber));
  const tfhd = mp4FullBox("tfhd", 0, 0x020000, u32be(trackId));
  const tfdt = mp4FullBox("tfdt", 1, 0, u64be(Math.max(0, Math.round(baseDecodeTime))));

  const flags = isVideo ? 0x000f01 : 0x000301;
  const entrySize = isVideo ? 16 : 8;
  const trunEntries = new Uint8Array(count * entrySize);
  const trunView = new DataView(trunEntries.buffer);
  const dataParts = [];

  for (let i = 0; i < count; i += 1) {
    const s = samples[i];
    const off = i * entrySize;
    trunView.setUint32(off, Math.max(1, Math.round(s.duration || 1)));
    trunView.setUint32(off + 4, s.data.byteLength);
    if (isVideo) {
      trunView.setUint32(off + 8, s.isKeyframe ? 0x02000000 : 0x01010000);
      trunView.setInt32(off + 12, Math.round(s.cts || 0));
    }
    dataParts.push(s.data);
  }

  const trunSize = 12 + 4 + 4 + trunEntries.byteLength;
  const trafSize = 8 + tfhd.byteLength + tfdt.byteLength + trunSize;
  const moofSize = 8 + mfhd.byteLength + trafSize;
  const dataOffset = moofSize + 8;

  const trun = mp4FullBox("trun", isVideo ? 1 : 0, flags, u32be(count), u32be(dataOffset), trunEntries);
  const traf = mp4Box("traf", tfhd, tfdt, trun);
  const moof = mp4Box("moof", mfhd, traf);
  const mdat = mp4Box("mdat", ...dataParts);
  return concatBytes([moof, mdat]);
}

export function parseFlvHeader(bytes) {
  if (!bytes || bytes.byteLength < 13) return null;
  if (bytes[0] !== 0x46 || bytes[1] !== 0x4c || bytes[2] !== 0x56) return null;
  const version = bytes[3];
  const flags = bytes[4];
  const dataOffset =
    ((bytes[5] << 24) | (bytes[6] << 16) | (bytes[7] << 8) | bytes[8]) >>> 0;
  return {
    version,
    hasAudio: Boolean(flags & 0x04),
    hasVideo: Boolean(flags & 0x01),
    dataOffset,
    firstTagOffset: dataOffset + 4,
  };
}

export function parseFlvTagHeader(bytes, offset = 0) {
  if (!bytes || offset + 11 > bytes.byteLength) return null;
  const tagType = bytes[offset] & 0x1f;
  const dataSize =
    ((bytes[offset + 1] << 16) | (bytes[offset + 2] << 8) | bytes[offset + 3]) >>> 0;
  const tsLow =
    ((bytes[offset + 4] << 16) | (bytes[offset + 5] << 8) | bytes[offset + 6]) >>> 0;
  const tsExt = bytes[offset + 7];
  const timestamp = (((tsExt << 24) >>> 0) | tsLow) >>> 0;
  return {
    tagType,
    dataSize,
    timestamp,
    bodyStart: offset + 11,
    nextTagOffset: offset + 11 + dataSize + 4,
  };
}

function splitAnnexBNalus(data) {
  const nalus = [];
  const len = data.byteLength;
  let i = 0;
  let naluStart = -1;

  while (i < len) {
    let scLen = 0;
    if (i + 3 < len && data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 0 && data[i + 3] === 1) {
      scLen = 4;
    } else if (i + 2 < len && data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1) {
      scLen = 3;
    }
    if (scLen > 0) {
      if (naluStart >= 0 && i > naluStart) {
        nalus.push(data.subarray(naluStart, i));
      }
      i += scLen;
      naluStart = i;
    } else {
      i += 1;
    }
  }
  if (naluStart >= 0 && naluStart < len) {
    nalus.push(data.subarray(naluStart, len));
  }
  return nalus;
}

function buildAvcCFromSpsPps(sps, pps) {
  const out = new Uint8Array(11 + sps.byteLength + pps.byteLength);
  out[0] = 1;
  out[1] = sps[1] || 0x64;
  out[2] = sps[2] || 0x00;
  out[3] = sps[3] || 0x28;
  out[4] = 0xff;
  out[5] = 0xe1;
  out[6] = (sps.byteLength >> 8) & 0xff;
  out[7] = sps.byteLength & 0xff;
  out.set(sps, 8);
  const pOff = 8 + sps.byteLength;
  out[pOff] = 1;
  out[pOff + 1] = (pps.byteLength >> 8) & 0xff;
  out[pOff + 2] = pps.byteLength & 0xff;
  out.set(pps, pOff + 3);
  return out;
}

function parsePesTimestamp(bytes, offset) {
  const b0 = bytes[offset];
  const b1 = bytes[offset + 1];
  const b2 = bytes[offset + 2];
  const b3 = bytes[offset + 3];
  const b4 = bytes[offset + 4];
  const hi = (b0 >> 1) & 0x07;
  const mid = (b1 << 7) | ((b2 >> 1) & 0x7f);
  const lo = (b3 << 7) | ((b4 >> 1) & 0x7f);
  return hi * 1073741824 + mid * 32768 + lo;
}

const TS_PTS_MOD = 8589934592;
const TS_PTS_HALF = 4294967296;

function unwrapTs90k(raw90k, reference90k) {
  const raw = ((raw90k % TS_PTS_MOD) + TS_PTS_MOD) % TS_PTS_MOD;
  if (reference90k === null || reference90k === undefined) return raw;
  const refMod = ((reference90k % TS_PTS_MOD) + TS_PTS_MOD) % TS_PTS_MOD;
  let diff = raw - refMod;
  if (diff > TS_PTS_HALF) diff -= TS_PTS_MOD;
  else if (diff < -TS_PTS_HALF) diff += TS_PTS_MOD;
  return reference90k + diff;
}

export function createTsTimeline() {
  let anchor90k = null;
  let lastVideoRef90k = null;
  let lastAudioRef90k = null;
  let lastVideoFrameDur = null;
  let nextVideoTfdt = null;
  let nextAudioTfdt = null;

  return {
    reset() {
      anchor90k = null;
      lastVideoRef90k = null;
      lastAudioRef90k = null;
      lastVideoFrameDur = null;
      nextVideoTfdt = null;
      nextAudioTfdt = null;
    },
    establishAnchor({ videoSamples = [], audioSamples = [], sampleRate = 48000 } = {}) {
      if (anchor90k !== null) return anchor90k;
      const rate = sampleRate > 0 ? sampleRate : 48000;
      let v90k = null;
      let a90k = null;
      if (videoSamples.length > 0) {
        v90k = unwrapTs90k(videoSamples[0].dts, null);
      }
      if (audioSamples.length > 0) {
        const firstAudio = audioSamples[0];
        const rawAudio90k =
          typeof firstAudio.dts90k === "number"
            ? firstAudio.dts90k
            : Math.round((firstAudio.dts * 90000) / rate);
        a90k = unwrapTs90k(rawAudio90k, v90k);
      }
      if (v90k !== null && a90k !== null) {
        anchor90k = Math.min(v90k, a90k);
      } else if (v90k !== null) {
        anchor90k = v90k;
      } else if (a90k !== null) {
        anchor90k = a90k;
      }
      return anchor90k;
    },
    resolveSegment({ videoSamples = [], audioSamples = [], sampleRate = 48000 } = {}) {
      const rate = sampleRate > 0 ? sampleRate : 48000;
      let videoUnwrapped90k = null;
      let audioUnwrapped90k = null;

      if (videoSamples.length > 0) {
        const videoRef = lastVideoRef90k ?? lastAudioRef90k ?? anchor90k;
        videoUnwrapped90k = unwrapTs90k(videoSamples[0].dts, videoRef);
      }
      if (audioSamples.length > 0) {
        const firstAudio = audioSamples[0];
        const rawAudio90k =
          typeof firstAudio.dts90k === "number"
            ? firstAudio.dts90k
            : Math.round((firstAudio.dts * 90000) / rate);
        const audioRef = lastAudioRef90k ?? videoUnwrapped90k ?? lastVideoRef90k ?? anchor90k;
        audioUnwrapped90k = unwrapTs90k(rawAudio90k, audioRef);
      }

      if (anchor90k === null) {
        if (videoUnwrapped90k !== null && audioUnwrapped90k !== null) {
          anchor90k = Math.min(videoUnwrapped90k, audioUnwrapped90k);
        } else if (videoUnwrapped90k !== null) {
          anchor90k = videoUnwrapped90k;
        } else if (audioUnwrapped90k !== null) {
          anchor90k = audioUnwrapped90k;
        }
      }

      let videoBaseDecodeTime = null;
      if (videoUnwrapped90k !== null && anchor90k !== null) {
        const rawRel = Math.max(0, Math.round(videoUnwrapped90k - anchor90k));
        const currentFrameDur = Math.max(
          900,
          Math.min(18000, Math.round(videoSamples[0].duration || 3000)),
        );
        const prevFrameDur =
          lastVideoFrameDur !== null
            ? Math.max(900, Math.min(18000, lastVideoFrameDur))
            : currentFrameDur;
        const frameTolerance = Math.max(prevFrameDur, currentFrameDur);
        const isBackward =
          nextVideoTfdt !== null &&
          ((lastVideoRef90k !== null && videoUnwrapped90k < lastVideoRef90k) ||
            rawRel < nextVideoTfdt - frameTolerance);
        videoBaseDecodeTime = isBackward ? nextVideoTfdt : rawRel;
        lastVideoRef90k = videoUnwrapped90k;
        let totalDur = 0;
        for (let i = 0; i < videoSamples.length; i += 1) {
          totalDur += Math.max(1, Math.round(videoSamples[i].duration || 1));
        }
        lastVideoFrameDur = Math.max(
          1,
          Math.round(videoSamples[videoSamples.length - 1].duration || 3000),
        );
        nextVideoTfdt = videoBaseDecodeTime + totalDur;
      }

      let audioBaseDecodeTime = null;
      let audioDropCount = 0;
      if (audioUnwrapped90k !== null && anchor90k !== null) {
        let effectiveAudio90k = audioUnwrapped90k;
        if (nextAudioTfdt === null) {
          while (audioDropCount < audioSamples.length && effectiveAudio90k < anchor90k) {
            audioDropCount += 1;
            if (audioDropCount < audioSamples.length) {
              const sample = audioSamples[audioDropCount];
              const raw90k =
                typeof sample.dts90k === "number"
                  ? sample.dts90k
                  : Math.round((sample.dts * 90000) / rate);
              effectiveAudio90k = unwrapTs90k(raw90k, effectiveAudio90k);
            }
          }
        }
        if (audioDropCount < audioSamples.length) {
          const expected = Math.max(
            0,
            Math.round(((effectiveAudio90k - anchor90k) / 90000) * rate),
          );
          if (nextAudioTfdt === null) {
            audioBaseDecodeTime = expected;
          } else {
            const driftTolerance = Math.round(rate * 0.05);
            if (expected > nextAudioTfdt + driftTolerance) {
              audioBaseDecodeTime = expected;
            } else {
              audioBaseDecodeTime = nextAudioTfdt;
            }
          }
          lastAudioRef90k = effectiveAudio90k;
          let totalDur = 0;
          for (let i = audioDropCount; i < audioSamples.length; i += 1) {
            totalDur += Math.max(1, Math.round(audioSamples[i].duration || 1024));
          }
          nextAudioTfdt = audioBaseDecodeTime + totalDur;
        }
      }

      return { videoBaseDecodeTime, audioBaseDecodeTime, anchor90k, audioDropCount };
    },
  };
}

export function demuxMpegTsPackets(input) {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input || 0);
  const len = bytes.byteLength;
  let offset = 0;
  while (offset < len && bytes[offset] !== 0x47) offset += 1;

  let pmtPid = -1;
  let videoPid = -1;
  let audioPid = -1;
  const videoPesList = [];
  const audioPesList = [];
  let curVideoPes = null;
  let curAudioPes = null;

  const flushPes = (pes, target) => {
    if (!pes || pes.chunks.length === 0) return;
    const raw = concatBytes(pes.chunks);
    if (raw.byteLength < 9 || raw[0] !== 0 || raw[1] !== 0 || raw[2] !== 1) return;
    const ptsDtsFlags = (raw[7] >> 6) & 0x03;
    const headerLen = raw[8];
    const payloadStart = 9 + headerLen;
    if (payloadStart >= raw.byteLength) return;
    let pts = 0;
    let dts = 0;
    if (ptsDtsFlags >= 2 && raw.byteLength >= 14) {
      pts = parsePesTimestamp(raw, 9);
      dts = ptsDtsFlags === 3 && raw.byteLength >= 19 ? parsePesTimestamp(raw, 14) : pts;
    }
    target.push({ pts, dts, data: raw.subarray(payloadStart) });
  };

  for (let pos = offset; pos + 188 <= len; pos += 188) {
    if (bytes[pos] !== 0x47) {
      let nextSync = pos + 1;
      while (nextSync + 188 <= len && bytes[nextSync] !== 0x47) nextSync += 1;
      pos = nextSync - 188;
      continue;
    }
    const pusi = (bytes[pos + 1] & 0x40) !== 0;
    const pid = ((bytes[pos + 1] & 0x1f) << 8) | bytes[pos + 2];
    const afc = (bytes[pos + 3] >> 4) & 0x03;
    if ((afc & 0x01) === 0) continue;

    let payloadOff = pos + 4;
    if (afc & 0x02) {
      payloadOff += 1 + bytes[payloadOff];
    }
    if (payloadOff >= pos + 188) continue;
    const payload = bytes.subarray(payloadOff, pos + 188);

    if (pid === 0) {
      const start = pusi ? 1 + payload[0] : 0;
      if (start + 12 <= payload.byteLength) {
        const secLen = ((payload[start + 1] & 0x0f) << 8) | payload[start + 2];
        const secEnd = Math.min(payload.byteLength, start + 3 + secLen - 4);
        for (let p = start + 8; p + 4 <= secEnd; p += 4) {
          const progNum = (payload[p] << 8) | payload[p + 1];
          if (progNum !== 0) {
            pmtPid = ((payload[p + 2] & 0x1f) << 8) | payload[p + 3];
            break;
          }
        }
      }
    } else if (pid === pmtPid) {
      const start = pusi ? 1 + payload[0] : 0;
      if (start + 12 <= payload.byteLength) {
        const secLen = ((payload[start + 1] & 0x0f) << 8) | payload[start + 2];
        const progInfoLen = ((payload[start + 10] & 0x0f) << 8) | payload[start + 11];
        let p = start + 12 + progInfoLen;
        const secEnd = Math.min(payload.byteLength, start + 3 + secLen - 4);
        while (p + 5 <= secEnd) {
          const streamType = payload[p];
          const elemPid = ((payload[p + 1] & 0x1f) << 8) | payload[p + 2];
          const esInfoLen = ((payload[p + 3] & 0x0f) << 8) | payload[p + 4];
          if (streamType === 0x1b && videoPid < 0) videoPid = elemPid;
          if (streamType === 0x0f && audioPid < 0) audioPid = elemPid;
          p += 5 + esInfoLen;
        }
      }
    } else if (pid === videoPid) {
      if (pusi) {
        flushPes(curVideoPes, videoPesList);
        curVideoPes = { chunks: [payload] };
      } else if (curVideoPes) {
        curVideoPes.chunks.push(payload);
      }
    } else if (pid === audioPid) {
      if (pusi) {
        flushPes(curAudioPes, audioPesList);
        curAudioPes = { chunks: [payload] };
      } else if (curAudioPes) {
        curAudioPes.chunks.push(payload);
      }
    }
  }

  flushPes(curVideoPes, videoPesList);
  flushPes(curAudioPes, audioPesList);

  let sps = null;
  let pps = null;
  const videoSamples = [];

  for (let i = 0; i < videoPesList.length; i += 1) {
    const pes = videoPesList[i];
    const nalus = splitAnnexBNalus(pes.data);
    const avccParts = [];
    let isKeyframe = false;
    for (const nalu of nalus) {
      if (nalu.byteLength === 0) continue;
      const naluType = nalu[0] & 0x1f;
      if (naluType === 7) sps = nalu;
      else if (naluType === 8) pps = nalu;
      else if (naluType === 5) isKeyframe = true;
      if (naluType !== 9) {
        avccParts.push(u32be(nalu.byteLength), nalu);
      }
    }
    if (avccParts.length === 0) continue;
    const fallbackDuration =
      videoSamples.length > 0 ? videoSamples[videoSamples.length - 1].duration : 3000;
    const nextDts =
      i + 1 < videoPesList.length
        ? unwrapTs90k(videoPesList[i + 1].dts, pes.dts)
        : pes.dts + fallbackDuration;
    const duration = Math.max(900, Math.min(18000, nextDts - pes.dts || fallbackDuration));
    videoSamples.push({
      dts: pes.dts,
      pts: pes.pts,
      cts: unwrapTs90k(pes.pts, pes.dts) - pes.dts,
      duration,
      isKeyframe,
      data: concatBytes(avccParts),
    });
  }

  let asc = null;
  let sampleRate = 48000;
  let channels = 2;
  const audioSamples = [];

  for (const pes of audioPesList) {
    const buf = pes.data;
    let p = 0;
    let frameIndex = 0;
    while (p + 7 <= buf.byteLength) {
      if (buf[p] !== 0xff || (buf[p + 1] & 0xf0) !== 0xf0) {
        p += 1;
        continue;
      }
      const protectionAbsent = buf[p + 1] & 0x01;
      const headerLen = protectionAbsent ? 7 : 9;
      const frameLen =
        ((buf[p + 3] & 0x03) << 11) | (buf[p + 4] << 3) | ((buf[p + 5] >> 5) & 0x07);
      if (frameLen <= headerLen || p + frameLen > buf.byteLength) break;

      if (!asc) {
        const profile = ((buf[p + 2] >> 6) & 0x03) + 1;
        const freqIdx = (buf[p + 2] >> 2) & 0x0f;
        const ch = ((buf[p + 2] & 0x01) << 2) | ((buf[p + 3] >> 6) & 0x03);
        sampleRate = AAC_SAMPLE_RATES[freqIdx] || 48000;
        channels = ch || 2;
        asc = new Uint8Array([
          ((profile & 0x1f) << 3) | ((freqIdx >> 1) & 0x07),
          ((freqIdx & 0x01) << 7) | ((channels & 0x0f) << 3),
        ]);
      }

      const dts90k = (pes.pts + Math.round((frameIndex * 1024 * 90000) / sampleRate)) % TS_PTS_MOD;
      const dts = Math.round((pes.pts / 90000) * sampleRate) + frameIndex * 1024;
      audioSamples.push({
        dts,
        dts90k,
        duration: 1024,
        data: buf.subarray(p + headerLen, p + frameLen),
      });
      frameIndex += 1;
      p += frameLen;
    }
  }

  return {
    avcC: sps && pps ? buildAvcCFromSpsPps(sps, pps) : null,
    asc,
    sampleRate,
    channels,
    videoSamples,
    audioSamples,
  };
}

function trimLiveBuffer(sb, queue, currentTime) {
  if (!sb || !queue || currentTime <= 30) return Promise.resolve();
  try {
    if (sb.buffered.length > 0 && sb.buffered.start(0) < currentTime - 30) {
      const end = Math.max(0, currentTime - 22);
      if (end > sb.buffered.start(0) + 1) {
        return queue
          .enqueue((buf) => {
            if (buf.buffered.length > 0 && end > buf.buffered.start(0)) {
              buf.remove(buf.buffered.start(0), end);
            }
          })
          .catch(() => {});
      }
    }
  } catch {}
  return Promise.resolve();
}

function adjustLiveLatency(video) {
  if (!video || video.paused || video.readyState < 2) return;
  try {
    if (video.buffered.length === 0) return;
    const edge = video.buffered.end(video.buffered.length - 1);
    const latency = edge - video.currentTime;
    if (latency > 15) {
      video.currentTime = Math.max(0, edge - 2.0);
      video.playbackRate = 1.0;
    } else if (latency > 6) {
      if (Math.abs(video.playbackRate - 1.05) > 0.01) {
        video.playbackRate = 1.05;
      }
    } else if (latency <= 3 && Math.abs(video.playbackRate - 1.0) > 0.01) {
      video.playbackRate = 1.0;
    }
  } catch {}
}

export function createTsSegmentAppender({
  mediaSource,
  Ctor,
  audioOnly = false,
  tsTimeline = createTsTimeline(),
  updateStats,
  isDead = () => false,
  onBuffers,
  maxPendingSegments = 3,
}) {
  let videoSb = null;
  let audioSb = null;
  let videoQueue = null;
  let audioQueue = null;
  let lateVideoSkipped = false;
  let lateAudioSkipped = false;
  let tsSeqNum = 1;
  let pendingDemuxed = [];

  const canAppend = () => !isDead() && mediaSource.readyState === "open";

  const initTracks = async ({ videoMeta, audioMeta, allowLateDegrade }) => {
    if (!canAppend()) return false;
    const wantVideo = !audioOnly && !videoSb && !lateVideoSkipped && Boolean(videoMeta);
    const wantAudio = !audioSb && !lateAudioSkipped && Boolean(audioMeta);
    if (!wantVideo && !wantAudio) return true;

    const statsPatch = { decoder: "Live HLS-TS-MSE" };
    let vInit = null;
    let aInit = null;
    let vSpec = null;
    let aSpec = null;

    if (wantVideo) {
      const vInfo = parseAvcDecoderConfig(videoMeta.avcC);
      const vMime = `video/mp4; codecs="${vInfo.codec}"`;
      if (!Ctor.isTypeSupported(vMime)) {
        if (allowLateDegrade) {
          lateVideoSkipped = true;
        } else {
          throw new Error(`Unsupported TS video ${vMime}`);
        }
      } else {
        vSpec = { vInfo, vMime };
      }
    }

    if (wantAudio) {
      const aInfo = parseAudioSpecificConfig(audioMeta.asc);
      const aMime = `audio/mp4; codecs="${aInfo.codec}"`;
      if (!Ctor.isTypeSupported(aMime)) {
        if (allowLateDegrade) {
          lateAudioSkipped = true;
        } else {
          throw new Error(`Unsupported TS audio ${aMime}`);
        }
      } else {
        aSpec = { aInfo, aMime };
      }
    } else if (!audioSb) {
      statsPatch.audioDecoder = "None";
    }

    try {
      if (vSpec) {
        try {
          videoSb = mediaSource.addSourceBuffer(vSpec.vMime);
          videoQueue = createBufferQueue(mediaSource, videoSb);
          vInit = buildFmp4InitSegment({
            video: {
              trackId: 1,
              width: vSpec.vInfo.width,
              height: vSpec.vInfo.height,
              avcC: videoMeta.avcC,
            },
          });
          statsPatch.videoCodec = vSpec.vInfo.codec;
        } catch (err) {
          if (allowLateDegrade && err && err.name === "QuotaExceededError") {
            lateVideoSkipped = true;
            videoSb = null;
            videoQueue = null;
            vInit = null;
          } else {
            throw err;
          }
        }
      }

      if (aSpec) {
        try {
          audioSb = mediaSource.addSourceBuffer(aSpec.aMime);
          audioQueue = createBufferQueue(mediaSource, audioSb);
          aInit = buildFmp4InitSegment({
            audio: {
              trackId: 2,
              sampleRate: aSpec.aInfo.sampleRate,
              channels: aSpec.aInfo.channels,
              asc: audioMeta.asc,
            },
          });
          statsPatch.audioDecoder = "MSE AAC Audio";
          statsPatch.audioCodec = aSpec.aInfo.codec;
          statsPatch.sampleRate = aSpec.aInfo.sampleRate;
          statsPatch.channels = aSpec.aInfo.channels;
        } catch (err) {
          if (allowLateDegrade && err && err.name === "QuotaExceededError") {
            lateAudioSkipped = true;
            audioSb = null;
            audioQueue = null;
            aInit = null;
          } else {
            throw err;
          }
        }
      }
    } finally {
      onBuffers?.({ videoSb, videoQueue, audioSb, audioQueue });
    }

    if (vInit) {
      if (!canAppend()) return false;
      await videoQueue.enqueue((sb) => sb.appendBuffer(vInit));
      if (!canAppend()) return false;
    }
    if (aInit) {
      if (!canAppend()) return false;
      await audioQueue.enqueue((sb) => sb.appendBuffer(aInit));
      if (!canAppend()) return false;
    }

    updateStats?.(statsPatch);
    return true;
  };

  const appendDemuxed = async (demuxed) => {
    if (!canAppend()) return;
    if (!videoQueue && !audioQueue) return;

    const hasVideoSamples = Boolean(videoQueue && demuxed.videoSamples.length > 0);
    const hasAudioSamples = Boolean(audioQueue && demuxed.audioSamples.length > 0);
    const timing = tsTimeline.resolveSegment({
      videoSamples: hasVideoSamples ? demuxed.videoSamples : [],
      audioSamples: hasAudioSamples ? demuxed.audioSamples : [],
      sampleRate: demuxed.sampleRate,
    });

    if (hasVideoSamples && timing.videoBaseDecodeTime !== null) {
      if (!canAppend()) return;
      const frag = buildFmp4MediaSegment({
        trackId: 1,
        sequenceNumber: tsSeqNum++,
        baseDecodeTime: timing.videoBaseDecodeTime,
        samples: demuxed.videoSamples,
        isVideo: true,
      });
      await videoQueue.enqueue((sb) => sb.appendBuffer(frag));
      if (!canAppend()) return;
    }
    if (hasAudioSamples && timing.audioBaseDecodeTime !== null) {
      const audioSamples =
        timing.audioDropCount > 0
          ? demuxed.audioSamples.slice(timing.audioDropCount)
          : demuxed.audioSamples;
      if (audioSamples.length > 0) {
        if (!canAppend()) return;
        const frag = buildFmp4MediaSegment({
          trackId: 2,
          sequenceNumber: tsSeqNum++,
          baseDecodeTime: timing.audioBaseDecodeTime,
          samples: audioSamples,
          isVideo: false,
        });
        await audioQueue.enqueue((sb) => sb.appendBuffer(frag));
        if (!canAppend()) return;
      }
    }
  };

  const flushPending = async (force) => {
    if (!canAppend() || videoSb || audioSb || pendingDemuxed.length === 0) return;
    const videoSeg = !audioOnly
      ? pendingDemuxed.find((seg) => Boolean(seg.avcC && seg.videoSamples.length > 0))
      : null;
    const audioSeg = pendingDemuxed.find((seg) => Boolean(seg.asc && seg.audioSamples.length > 0));
    if (!videoSeg && !audioSeg) {
      if (force || pendingDemuxed.length >= maxPendingSegments) {
        pendingDemuxed = [];
      }
      return;
    }
    if (
      !force &&
      !audioOnly &&
      (!videoSeg || !audioSeg) &&
      pendingDemuxed.length < maxPendingSegments
    ) {
      return;
    }

    const batch = pendingDemuxed;
    pendingDemuxed = [];
    tsTimeline.establishAnchor({
      videoSamples: videoSeg ? videoSeg.videoSamples : [],
      audioSamples: audioSeg ? audioSeg.audioSamples : [],
      sampleRate: audioSeg?.sampleRate || videoSeg?.sampleRate || 48000,
    });
    const ok = await initTracks({
      videoMeta: videoSeg,
      audioMeta: audioSeg,
      allowLateDegrade: false,
    });
    if (!ok) return;
    for (const item of batch) {
      if (!canAppend()) return;
      await appendDemuxed(item);
    }
  };

  return {
    async appendSegment(segBytesOrDemuxed) {
      if (!canAppend()) return;
      const demuxed =
        segBytesOrDemuxed instanceof Uint8Array ||
        ArrayBuffer.isView(segBytesOrDemuxed) ||
        segBytesOrDemuxed instanceof ArrayBuffer
          ? demuxMpegTsPackets(segBytesOrDemuxed)
          : segBytesOrDemuxed;

      if (!videoSb && !audioSb) {
        pendingDemuxed.push(demuxed);
        await flushPending(false);
        return;
      }

      const lateVideo =
        !audioOnly &&
        !videoSb &&
        !lateVideoSkipped &&
        demuxed.avcC &&
        demuxed.videoSamples.length > 0
          ? demuxed
          : null;
      const lateAudio =
        !audioSb && !lateAudioSkipped && demuxed.asc && demuxed.audioSamples.length > 0
          ? demuxed
          : null;
      if (lateVideo || lateAudio) {
        const ok = await initTracks({
          videoMeta: lateVideo,
          audioMeta: lateAudio,
          allowLateDegrade: true,
        });
        if (!ok) return;
      }
      await appendDemuxed(demuxed);
    },
    async flush() {
      await flushPending(true);
    },
    getBuffers() {
      return { videoSb, videoQueue, audioSb, audioQueue };
    },
    reset() {
      pendingDemuxed = [];
      lateVideoSkipped = false;
      lateAudioSkipped = false;
      tsTimeline.reset();
    },
  };
}

export function createLivePlayer({
  video,
  candidates = [],
  videoMimeType = "",
  audioOnly = false,
  onStats,
  onError,
  onCandidateChange,
  onReadyToPlay,
}) {
  let destroyed = false;
  let candidateIdx = 0;
  let retries = 0;
  let activeCleanup = null;
  let watchdogTimer = 0;
  let reconnectTimer = 0;
  let lastProgressTime = 0;
  let lastProgressAt = performance.now();
  let currentStats = {
    decoder: "Live Engine",
    audioDecoder: "Browser Audio",
    videoCodec: "",
    audioCodec: "",
    sampleRate: 0,
    channels: 0,
    candidate: 0,
    retries: 0,
  };

  const { Ctor, isManaged } = getMediaSourceConstructor();
  const nativeHls = Boolean(
    video &&
      (video.canPlayType("application/vnd.apple.mpegurl") ||
        video.canPlayType("application/x-mpegURL")),
  );

  const updateStats = (patch) => {
    currentStats = { ...currentStats, ...patch, candidate: candidateIdx, retries };
    onStats?.(currentStats);
  };

  const stopActive = () => {
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = 0;
    }
    if (watchdogTimer) {
      clearInterval(watchdogTimer);
      watchdogTimer = 0;
    }
    if (activeCleanup) {
      try {
        activeCleanup();
      } catch {}
      activeCleanup = null;
    }
  };

  const failOrSwitchCandidate = (reason) => {
    if (destroyed) return;
    stopActive();
    if (candidateIdx + 1 < candidates.length) {
      candidateIdx += 1;
      retries += 1;
      onCandidateChange?.(candidateIdx, retries);
      startCandidate(candidateIdx);
      return;
    }
    if (retries < Math.max(3, candidates.length * 2)) {
      retries += 1;
      const delay = Math.min(4000, 1000 * (1 << Math.min(2, retries - 1)));
      candidateIdx = 0;
      onCandidateChange?.(candidateIdx, retries);
      reconnectTimer = setTimeout(() => {
        if (!destroyed) startCandidate(candidateIdx);
      }, delay);
      return;
    }
    onError?.(reason || "直播流连接失败");
  };

  const startWatchdog = () => {
    lastProgressTime = video.currentTime || 0;
    lastProgressAt = performance.now();
    watchdogTimer = setInterval(() => {
      if (destroyed) return;
      adjustLiveLatency(video);
      if (video.paused || video.ended) {
        lastProgressAt = performance.now();
        return;
      }
      const ct = video.currentTime || 0;
      if (Math.abs(ct - lastProgressTime) > 0.05) {
        lastProgressTime = ct;
        lastProgressAt = performance.now();
        return;
      }
      if (performance.now() - lastProgressAt > 9000) {
        try {
          if (video.buffered.length > 0) {
            const edge = video.buffered.end(video.buffered.length - 1);
            if (edge > ct + 1) {
              video.currentTime = Math.max(0, edge - 1.5);
              lastProgressAt = performance.now();
              return;
            }
          }
        } catch {}
        failOrSwitchCandidate("直播流卡顿超时");
      }
    }, 1000);
  };

  const startNativeHls = (url) => {
    updateStats({
      decoder: "Live Native HLS",
      audioDecoder: "Native HLS Audio",
    });
    const onErr = () => failOrSwitchCandidate("原生 HLS 播放失败");
    video.addEventListener("error", onErr);
    video.src = url;
    video.load();
    onReadyToPlay?.();
    startWatchdog();
    activeCleanup = () => {
      video.removeEventListener("error", onErr);
      try {
        video.pause();
        video.removeAttribute("src");
        video.load();
      } catch {}
    };
  };

  const startHlsMse = async (initialUrl) => {
    if (!Ctor) {
      failOrSwitchCandidate("浏览器不支持 MSE");
      return;
    }
    const controller = new AbortController();
    let pollTimer = 0;
    let objectUrl = "";
    let mediaSource = null;
    let videoSb = null;
    let audioSb = null;
    let videoQueue = null;
    let audioQueue = null;
    let localDead = false;

    activeCleanup = () => {
      localDead = true;
      controller.abort();
      if (pollTimer) {
        clearTimeout(pollTimer);
        pollTimer = 0;
      }
      videoQueue?.destroy();
      audioQueue?.destroy();
      try {
        if (mediaSource && mediaSource.readyState === "open") mediaSource.endOfStream();
      } catch {}
      try {
        video.pause();
        video.removeAttribute("src");
        video.load();
      } catch {}
      if (objectUrl) {
        try {
          URL.revokeObjectURL(objectUrl);
        } catch {}
      }
    };

    try {
      let playlistUrl = initialUrl;
      let res = await fetch(playlistUrl, { signal: controller.signal });
      if (!res.ok) throw new Error(`HLS HTTP ${res.status}`);
      let playlist = parseM3u8(await res.text(), res.url || playlistUrl);

      if (playlist.isMaster && playlist.variants.length > 0) {
        const sorted = [...playlist.variants].sort((a, b) => b.bandwidth - a.bandwidth);
        const preferred =
          sorted.find((v) => !v.codecs || /avc1/i.test(v.codecs)) || sorted[0];
        playlistUrl = preferred.uri;
        res = await fetch(playlistUrl, { signal: controller.signal });
        if (!res.ok) throw new Error(`HLS variant HTTP ${res.status}`);
        playlist = parseM3u8(await res.text(), res.url || playlistUrl);
      }

      if (localDead || destroyed) return;

      mediaSource = new Ctor();
      if (isManaged) video.disableRemotePlayback = true;
      objectUrl = URL.createObjectURL(mediaSource);

      const opened = new Promise((resolve, reject) => {
        mediaSource.addEventListener("sourceopen", resolve, { once: true });
        mediaSource.addEventListener("error", () => reject(new Error("Live MSE open error")), {
          once: true,
        });
      });
      video.src = objectUrl;
      await opened;
      if (localDead || destroyed) return;

      const seenSeq = new Set();
      let initUriLoaded = "";
      const tsTimeline = createTsTimeline();
      const tsAppender = createTsSegmentAppender({
        mediaSource,
        Ctor,
        audioOnly,
        tsTimeline,
        updateStats,
        isDead: () => localDead || destroyed,
        onBuffers(buffers) {
          videoSb = buffers.videoSb;
          videoQueue = buffers.videoQueue;
          audioSb = buffers.audioSb;
          audioQueue = buffers.audioQueue;
        },
      });

      const ensureFmp4Init = async (mapInfo, forceReload = false) => {
        if (!mapInfo || !mapInfo.uri || (!forceReload && mapInfo.uri === initUriLoaded)) return;
        const headers = {};
        if (mapInfo.byteRange) {
          headers.Range = `bytes=${mapInfo.byteRange.start}-${mapInfo.byteRange.end}`;
        }
        const mapRes = await fetch(mapInfo.uri, { headers, signal: controller.signal });
        if (!mapRes.ok) throw new Error(`HLS init map HTTP ${mapRes.status}`);
        const initBytes = new Uint8Array(await mapRes.arrayBuffer());
        if (localDead || destroyed) return;

        const info = detectCodecFromMoov(initBytes);
        const mime = info?.combinedMime || info?.mime || 'video/mp4; codecs="avc1.640028, mp4a.40.2"';
        if (!videoSb) {
          if (!Ctor.isTypeSupported(mime)) {
            throw new Error(`Unsupported live fMP4 MIME ${mime}`);
          }
          videoSb = mediaSource.addSourceBuffer(mime);
          videoQueue = createBufferQueue(mediaSource, videoSb);
          const vTrack = info?.tracks?.find((t) => t.kind === "video") || info;
          const aTrack = info?.tracks?.find((t) => t.kind === "audio");
          updateStats({
            decoder: "Live HLS-MSE",
            audioDecoder: "MSE Live Audio",
            videoCodec: vTrack?.codec || "",
            audioCodec: aTrack?.codec || "",
            sampleRate: aTrack?.sampleRate || 0,
            channels: aTrack?.channels || 0,
          });
        }
        await videoQueue.enqueue((sb) => sb.appendBuffer(initBytes));
        initUriLoaded = mapInfo.uri;
      };

      const appendTsSegment = (segBytes) => tsAppender.appendSegment(segBytes);

      const processPlaylist = async (pl, firstBatch) => {
        const segs = pl.segments;
        const toLoad = firstBatch && segs.length > 3 ? segs.slice(segs.length - 3) : segs;
        for (const seg of toLoad) {
          if (localDead || destroyed) return;
          const key = `${seg.sequence}:${seg.uri}`;
          if (seenSeq.has(key)) continue;
          seenSeq.add(key);
          if (seenSeq.size > 200) {
            const oldest = seenSeq.values().next().value;
            seenSeq.delete(oldest);
          }

          if (pl.isFmp4 && seg.map) {
            await ensureFmp4Init(seg.map, seg.discontinuity);
          }

          const headers = {};
          if (seg.byteRange) {
            headers.Range = `bytes=${seg.byteRange.start}-${seg.byteRange.end}`;
          }
          const segRes = await fetch(seg.uri, { headers, signal: controller.signal });
          if (!segRes.ok) throw new Error(`HLS segment HTTP ${segRes.status}`);
          const segBytes = new Uint8Array(await segRes.arrayBuffer());
          if (localDead || destroyed) return;

          if (pl.isFmp4) {
            if (!videoQueue) throw new Error("Missing fMP4 init map");
            await videoQueue.enqueue((sb) => sb.appendBuffer(segBytes));
            await trimLiveBuffer(videoSb, videoQueue, video.currentTime || 0);
          } else {
            await appendTsSegment(segBytes);
            await trimLiveBuffer(videoSb, videoQueue, video.currentTime || 0);
            await trimLiveBuffer(audioSb, audioQueue, video.currentTime || 0);
          }

          if (firstBatch && video.buffered.length > 0 && video.currentTime === 0) {
            const start = video.buffered.start(0);
            if (start > 0.2) {
              try {
                video.currentTime = start;
              } catch {}
            }
          }
        }
        if (!pl.isFmp4 && pl.endList) {
          await tsAppender.flush();
          await trimLiveBuffer(videoSb, videoQueue, video.currentTime || 0);
          await trimLiveBuffer(audioSb, audioQueue, video.currentTime || 0);
        }
        onReadyToPlay?.();
      };

      await processPlaylist(playlist, true);
      startWatchdog();

      const pollDelayMs = Math.max(1000, Math.round((playlist.targetDuration || 4) * 500));
      const schedulePoll = (delay) => {
        if (localDead || destroyed) return;
        pollTimer = setTimeout(async () => {
          if (localDead || destroyed) return;
          try {
            const nextRes = await fetch(playlistUrl, {
              cache: "no-store",
              signal: controller.signal,
            });
            if (!nextRes.ok) throw new Error(`HLS poll HTTP ${nextRes.status}`);
            const nextPl = parseM3u8(await nextRes.text(), nextRes.url || playlistUrl);
            await processPlaylist(nextPl, false);
            if (nextPl.endList) {
              try {
                if (mediaSource.readyState === "open") mediaSource.endOfStream();
              } catch {}
              return;
            }
            schedulePoll(Math.max(1000, Math.round((nextPl.targetDuration || 4) * 500)));
          } catch (err) {
            if (localDead || destroyed || (err && err.name === "AbortError")) return;
            failOrSwitchCandidate(String(err?.message ?? err));
          }
        }, delay);
      };

      if (!playlist.endList) {
        schedulePoll(pollDelayMs);
      }
    } catch (err) {
      if (localDead || destroyed || (err && err.name === "AbortError")) return;
      failOrSwitchCandidate(String(err?.message ?? err));
    }
  };

  const startFlvMse = async (url) => {
    if (!Ctor) {
      failOrSwitchCandidate("浏览器不支持 MSE");
      return;
    }
    const controller = new AbortController();
    let localDead = false;
    let objectUrl = "";
    let mediaSource = null;
    let videoSb = null;
    let audioSb = null;
    let videoQueue = null;
    let audioQueue = null;

    activeCleanup = () => {
      localDead = true;
      controller.abort();
      videoQueue?.destroy();
      audioQueue?.destroy();
      try {
        if (mediaSource && mediaSource.readyState === "open") mediaSource.endOfStream();
      } catch {}
      try {
        video.pause();
        video.removeAttribute("src");
        video.load();
      } catch {}
      if (objectUrl) {
        try {
          URL.revokeObjectURL(objectUrl);
        } catch {}
      }
    };

    try {
      const res = await fetch(url, { signal: controller.signal });
      if (!res.ok || !res.body) throw new Error(`FLV HTTP ${res.status}`);

      mediaSource = new Ctor();
      if (isManaged) video.disableRemotePlayback = true;
      objectUrl = URL.createObjectURL(mediaSource);

      const opened = new Promise((resolve, reject) => {
        mediaSource.addEventListener("sourceopen", resolve, { once: true });
        mediaSource.addEventListener("error", () => reject(new Error("FLV MSE open error")), {
          once: true,
        });
      });
      video.src = objectUrl;
      await opened;
      if (localDead || destroyed) return;

      const reader = res.body.getReader();
      let buffer = new Uint8Array(0);
      let headerParsed = false;
      let cursor = 0;

      let avcC = null;
      let asc = null;
      let audioInfo = null;
      let videoInfo = null;
      let videoInited = false;
      let audioInited = false;
      let seenKeyframe = false;
      let baseVideoTs = null;
      let audioSampleCount = 0;
      let videoSeq = 1;
      let audioSeq = 1;
      let pendingVideo = [];
      let pendingAudio = [];
      let startedPlayback = false;

      const flushVideo = async () => {
        if (!videoQueue || pendingVideo.length === 0) return;
        const batch = pendingVideo;
        pendingVideo = [];
        for (let i = 0; i < batch.length; i += 1) {
          const nextTs = i + 1 < batch.length ? batch[i + 1].ts : batch[i].ts + 33;
          batch[i].duration = Math.max(900, Math.min(18000, (nextTs - batch[i].ts) * 90));
        }
        const baseDts = Math.max(0, (batch[0].ts - baseVideoTs) * 90);
        const frag = buildFmp4MediaSegment({
          trackId: 1,
          sequenceNumber: videoSeq++,
          baseDecodeTime: baseDts,
          samples: batch,
          isVideo: true,
        });
        await videoQueue.enqueue((sb) => sb.appendBuffer(frag));
        await trimLiveBuffer(videoSb, videoQueue, video.currentTime || 0);
        if (!startedPlayback) {
          startedPlayback = true;
          onReadyToPlay?.();
        }
      };

      const flushAudio = async () => {
        if (!audioQueue || pendingAudio.length === 0) return;
        const batch = pendingAudio;
        pendingAudio = [];
        const baseDts = audioSampleCount;
        audioSampleCount += batch.length * 1024;
        const frag = buildFmp4MediaSegment({
          trackId: 2,
          sequenceNumber: audioSeq++,
          baseDecodeTime: baseDts,
          samples: batch,
          isVideo: false,
        });
        await audioQueue.enqueue((sb) => sb.appendBuffer(frag));
        await trimLiveBuffer(audioSb, audioQueue, video.currentTime || 0);
        if (!startedPlayback && audioOnly) {
          startedPlayback = true;
          onReadyToPlay?.();
        }
      };

      startWatchdog();

      while (!localDead && !destroyed) {
        const { done, value } = await reader.read();
        if (done) break;
        if (!value || value.byteLength === 0) continue;

        if (cursor > 0) {
          buffer = buffer.subarray(cursor);
          cursor = 0;
        }
        buffer = buffer.byteLength === 0 ? value : concatBytes([buffer, value]);

        if (!headerParsed) {
          if (buffer.byteLength < 13) continue;
          const hdr = parseFlvHeader(buffer);
          if (!hdr) throw new Error("Invalid FLV stream header");
          if (buffer.byteLength < hdr.firstTagOffset) continue;
          cursor = hdr.firstTagOffset;
          headerParsed = true;
        }

        while (cursor + 11 <= buffer.byteLength) {
          const tag = parseFlvTagHeader(buffer, cursor);
          if (!tag || tag.nextTagOffset > buffer.byteLength) break;
          const body = buffer.subarray(tag.bodyStart, tag.bodyStart + tag.dataSize);
          cursor = tag.nextTagOffset;

          if (tag.tagType === 9 && !audioOnly && body.byteLength >= 5) {
            const frameType = (body[0] >> 4) & 0x0f;
            const codecId = body[0] & 0x0f;
            if (codecId === 7) {
              const avcPacketType = body[1];
              if (avcPacketType === 0) {
                avcC = body.slice(5);
                videoInfo = parseAvcDecoderConfig(avcC);
                if (!videoInited) {
                  const vMime = `video/mp4; codecs="${videoInfo.codec}"`;
                  if (!Ctor.isTypeSupported(vMime)) throw new Error(`Unsupported FLV video ${vMime}`);
                  videoSb = mediaSource.addSourceBuffer(vMime);
                  videoQueue = createBufferQueue(mediaSource, videoSb);
                  const initBytes = buildFmp4InitSegment({
                    video: {
                      trackId: 1,
                      width: videoInfo.width,
                      height: videoInfo.height,
                      avcC,
                    },
                  });
                  await videoQueue.enqueue((sb) => sb.appendBuffer(initBytes));
                  videoInited = true;
                  updateStats({
                    decoder: "Live FLV-MSE",
                    videoCodec: videoInfo.codec,
                  });
                }
              } else if (avcPacketType === 1 && videoInited) {
                const isKeyframe = frameType === 1;
                if (!seenKeyframe) {
                  if (!isKeyframe) continue;
                  seenKeyframe = true;
                  baseVideoTs = tag.timestamp;
                }
                let ctsRaw = (body[2] << 16) | (body[3] << 8) | body[4];
                if (ctsRaw & 0x800000) ctsRaw -= 0x1000000;
                pendingVideo.push({
                  ts: tag.timestamp,
                  cts: ctsRaw * 90,
                  duration: 3000,
                  isKeyframe,
                  data: body.slice(5),
                });
                if (pendingVideo.length >= 12 || (isKeyframe && pendingVideo.length > 1)) {
                  await flushVideo();
                }
              }
            }
          } else if (tag.tagType === 8 && body.byteLength >= 2) {
            const soundFormat = (body[0] >> 4) & 0x0f;
            if (soundFormat === 10) {
              const aacPacketType = body[1];
              if (aacPacketType === 0) {
                asc = body.slice(2);
                audioInfo = parseAudioSpecificConfig(asc);
                if (!audioInited) {
                  const aMime = `audio/mp4; codecs="${audioInfo.codec}"`;
                  if (!Ctor.isTypeSupported(aMime)) throw new Error(`Unsupported FLV audio ${aMime}`);
                  audioSb = mediaSource.addSourceBuffer(aMime);
                  audioQueue = createBufferQueue(mediaSource, audioSb);
                  const initBytes = buildFmp4InitSegment({
                    audio: {
                      trackId: 2,
                      sampleRate: audioInfo.sampleRate,
                      channels: audioInfo.channels,
                      asc,
                    },
                  });
                  await audioQueue.enqueue((sb) => sb.appendBuffer(initBytes));
                  audioInited = true;
                  updateStats({
                    decoder: audioOnly ? "Live FLV-MSE Audio" : currentStats.decoder || "Live FLV-MSE",
                    audioDecoder: "MSE AAC Audio",
                    audioCodec: audioInfo.codec,
                    sampleRate: audioInfo.sampleRate,
                    channels: audioInfo.channels,
                  });
                }
              } else if (aacPacketType === 1 && audioInited) {
                if (!audioOnly && !seenKeyframe && videoInited) continue;
                pendingAudio.push({
                  duration: 1024,
                  data: body.slice(2),
                });
                if (pendingAudio.length >= 12) {
                  await flushAudio();
                }
              }
            }
          }
        }
      }

      if (!localDead && !destroyed) {
        await flushVideo();
        await flushAudio();
        failOrSwitchCandidate("FLV 直播流已断开");
      }
    } catch (err) {
      if (localDead || destroyed || (err && err.name === "AbortError")) return;
      failOrSwitchCandidate(String(err?.message ?? err));
    }
  };

  const startCandidate = (idx) => {
    if (destroyed) return;
    const url = candidates[idx];
    if (!url) {
      onError?.("未提供可用的直播流地址");
      return;
    }
    const mode = selectLiveMode(url, videoMimeType, {
      nativeHls,
      mse: Boolean(Ctor && !isManaged),
      managedMse: Boolean(Ctor && isManaged),
    });

    if (mode === "native-hls") {
      startNativeHls(url);
    } else if (mode === "hls-mse") {
      startHlsMse(url);
    } else if (mode === "flv-mse") {
      startFlvMse(url);
    } else if (mode === "native-direct") {
      startNativeHls(url);
    } else {
      failOrSwitchCandidate("当前浏览器不支持此直播流格式");
    }
  };

  startCandidate(0);

  return {
    getStats() {
      return { ...currentStats };
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      stopActive();
    },
  };
}
