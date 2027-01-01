import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  allocateTrack,
  captionPlacement,
  createDanmakuLayer,
  evalAdvancedSample,
  layoutDanmakuItems,
  normalizeDanmakuStyle,
  resolveAdvancedFontFamily,
  splitAdvancedLines,
} from "./danmaku-layer.js";
import {
  applySecureSurface,
  buildEnvironmentPayload,
  createVideoStage,
  mapKeyboardEvent,
  normalizeDeviceKind,
  resolveInitialDark,
} from "./giligili-nsh-host.js";
import {
  buildFmp4InitSegment,
  buildFmp4MediaSegment,
  classifyLiveStream,
  createTsSegmentAppender,
  createTsTimeline,
  demuxMpegTsPackets,
  parseAudioSpecificConfig,
  parseAvcDecoderConfig,
  parseFlvHeader,
  parseFlvTagHeader,
  parseM3u8,
  selectLiveMode,
} from "./live-player.js";
import {
  concatBytes,
  createBufferQueue,
  createVodMsePlayer,
  detectCodecFromMoov,
  findSegmentForTime,
  parseSidx,
  parseTopLevelBoxes,
} from "./vod-mse.js";

function u32(v) {
  return new Uint8Array([(v >>> 24) & 0xff, (v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff]);
}

function u16(v) {
  return new Uint8Array([(v >> 8) & 0xff, v & 0xff]);
}

function fourcc(s) {
  return new Uint8Array([s.charCodeAt(0), s.charCodeAt(1), s.charCodeAt(2), s.charCodeAt(3)]);
}

function makeBox(type, payload) {
  return concatBytes([u32(payload.byteLength + 8), fourcc(type), payload]);
}

function makeSidxBox({ version = 0, referenceId = 1, timescale = 1000, ept = 0, firstOffset = 0, refs = [] }) {
  const parts = [
    new Uint8Array([version, 0, 0, 0]),
    u32(referenceId),
    u32(timescale),
  ];
  if (version === 0) {
    parts.push(u32(ept), u32(firstOffset));
  } else {
    parts.push(u32(Math.floor(ept / 4294967296)), u32(ept >>> 0));
    parts.push(u32(Math.floor(firstOffset / 4294967296)), u32(firstOffset >>> 0));
  }
  parts.push(u16(0), u16(refs.length));
  for (const ref of refs) {
    const w0 = ((ref.referenceType ? 1 : 0) << 31) | (ref.size & 0x7fffffff);
    const w2 = ((ref.startsWithSap !== false ? 1 : 0) << 31) | ((ref.sapType ?? 1) << 28);
    parts.push(u32(w0 >>> 0), u32(ref.duration), u32(w2 >>> 0));
  }
  return makeBox("sidx", concatBytes(parts));
}

describe("vod-mse ISO-BMFF helpers", () => {
  it("parses complete and truncated top-level boxes including 64-bit largesize", () => {
    const ftyp = makeBox("ftyp", concatBytes([fourcc("isom"), u32(512), fourcc("iso5")]));
    const freePayload = new Uint8Array([1, 2, 3, 4]);
    const largeBox = concatBytes([
      u32(1),
      fourcc("free"),
      u32(0),
      u32(16 + freePayload.byteLength),
      freePayload,
    ]);
    const truncatedMdat = concatBytes([u32(5000), fourcc("mdat"), new Uint8Array(12)]);
    const stream = concatBytes([ftyp, largeBox, truncatedMdat]);

    const boxes = parseTopLevelBoxes(stream, 0);
    assert.equal(boxes.length, 3);
    assert.equal(boxes[0].type, "ftyp");
    assert.equal(boxes[0].complete, true);
    assert.equal(boxes[0].offset, 0);
    assert.equal(boxes[0].size, ftyp.byteLength);

    assert.equal(boxes[1].type, "free");
    assert.equal(boxes[1].headerSize, 16);
    assert.equal(boxes[1].complete, true);
    assert.equal(boxes[1].size, 20);

    assert.equal(boxes[2].type, "mdat");
    assert.equal(boxes[2].complete, false);
    assert.equal(boxes[2].size, 5000);
    assert.equal(boxes[2].end, ftyp.byteLength + 20 + 5000);
  });

  it("parses sidx v0 and v1 and locates segments accurately with findSegmentForTime", () => {
    const sidxV0 = makeSidxBox({
      version: 0,
      timescale: 1000,
      ept: 0,
      firstOffset: 64,
      refs: [
        { size: 10000, duration: 4000 },
        { size: 12000, duration: 4000 },
        { size: 8000, duration: 2500 },
      ],
    });
    const boxOffset = 1024;
    const parsed = parseSidx(sidxV0, boxOffset);
    assert.ok(parsed);
    assert.equal(parsed.version, 0);
    assert.equal(parsed.segments.length, 3);
    assert.equal(parsed.totalDurationSec, 10.5);

    const anchor = boxOffset + sidxV0.byteLength + 64;
    assert.equal(parsed.segments[0].byteStart, anchor);
    assert.equal(parsed.segments[0].byteEnd, anchor + 9999);
    assert.equal(parsed.segments[1].byteStart, anchor + 10000);
    assert.equal(parsed.segments[1].byteEnd, anchor + 21999);
    assert.equal(parsed.segments[1].timeSec, 4);
    assert.equal(parsed.segments[2].timeSec, 8);
    assert.equal(parsed.segments[2].durationSec, 2.5);

    assert.equal(findSegmentForTime(parsed, -1), 0);
    assert.equal(findSegmentForTime(parsed, 0), 0);
    assert.equal(findSegmentForTime(parsed, 3.99), 0);
    assert.equal(findSegmentForTime(parsed, 4.0), 1);
    assert.equal(findSegmentForTime(parsed, 7.5), 1);
    assert.equal(findSegmentForTime(parsed, 8.0), 2);
    assert.equal(findSegmentForTime(parsed, 99.0), 2);
    assert.equal(findSegmentForTime([], 5), -1);

    const sidxV1 = makeSidxBox({
      version: 1,
      timescale: 90000,
      ept: 90000,
      firstOffset: 0,
      refs: [{ size: 4096, duration: 180000 }],
    });
    const parsedV1 = parseSidx(sidxV1, 512);
    assert.ok(parsedV1);
    assert.equal(parsedV1.version, 1);
    assert.equal(parsedV1.segments[0].timeSec, 1);
    assert.equal(parsedV1.segments[0].durationSec, 2);
    assert.equal(parsedV1.segments[0].byteStart, 512 + sidxV1.byteLength);
  });

  it("detects video and audio codecs from fragmented moov init segments", () => {
    const avcC = new Uint8Array([1, 0x64, 0x00, 0x28, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x28, 0x01, 0x00, 0x02, 0x68, 0xee]);
    const asc = new Uint8Array([0x11, 0x90]);

    const videoInit = buildFmp4InitSegment({
      video: { trackId: 1, width: 1920, height: 1080, avcC },
    });
    const vInfo = detectCodecFromMoov(videoInit);
    assert.ok(vInfo);
    assert.equal(vInfo.kind, "video");
    assert.equal(vInfo.hasMvex, true);
    assert.equal(vInfo.codec, "avc1.640028");
    assert.equal(vInfo.mime, 'video/mp4; codecs="avc1.640028"');
    assert.equal(vInfo.width, 1920);
    assert.equal(vInfo.height, 1080);

    const audioInit = buildFmp4InitSegment({
      audio: { trackId: 2, sampleRate: 48000, channels: 2, asc },
    });
    const aInfo = detectCodecFromMoov(audioInit);
    assert.ok(aInfo);
    assert.equal(aInfo.kind, "audio");
    assert.equal(aInfo.hasMvex, true);
    assert.equal(aInfo.codec, "mp4a.40.2");
    assert.equal(aInfo.mime, 'audio/mp4; codecs="mp4a.40.2"');
    assert.equal(aInfo.sampleRate, 48000);
    assert.equal(aInfo.channels, 2);

    const muxedInit = buildFmp4InitSegment({
      video: { trackId: 1, width: 1280, height: 720, avcC },
      audio: { trackId: 2, sampleRate: 48000, channels: 2, asc },
    });
    const mInfo = detectCodecFromMoov(muxedInit);
    assert.ok(mInfo);
    assert.equal(mInfo.combinedMime, 'video/mp4; codecs="avc1.640028, mp4a.40.2"');
  });

  it("detects HEVC, AV1, EC-3, FLAC codecs and identifies non-fragmented moov without mvex", () => {
    const buildSimpleMoov = (handler, sampleEntryType, fixedHeadLen, childBox, includeMvex = true) => {
      const hdlr = makeBox(
        "hdlr",
        concatBytes([new Uint8Array(8), fourcc(handler), new Uint8Array(13)]),
      );
      const head = new Uint8Array(fixedHeadLen);
      const entry = makeBox(sampleEntryType, childBox ? concatBytes([head, childBox]) : head);
      const stsd = makeBox("stsd", concatBytes([new Uint8Array(4), u32(1), entry]));
      const stbl = makeBox("stbl", stsd);
      const minf = makeBox("minf", stbl);
      const mdia = makeBox("mdia", concatBytes([hdlr, minf]));
      const trak = makeBox("trak", mdia);
      const children = [trak];
      if (includeMvex) children.push(makeBox("mvex", new Uint8Array(0)));
      return makeBox("moov", concatBytes(children));
    };

    const hvcCPayload = new Uint8Array([
      1, 0x01, 0x60, 0x00, 0x00, 0x00, 0xb0, 0x00, 0x00, 0x00, 0x00, 0x00, 93,
    ]);
    const hevcMoov = buildSimpleMoov("vide", "hvc1", 78, makeBox("hvcC", hvcCPayload), true);
    const hevcInfo = detectCodecFromMoov(hevcMoov);
    assert.equal(hevcInfo.codec, "hvc1.1.6.L93.B0");
    assert.equal(hevcInfo.mime, 'video/mp4; codecs="hvc1.1.6.L93.B0"');
    assert.equal(hevcInfo.hasMvex, true);

    const av1CPayload = new Uint8Array([0x81, 0x05, 0x00, 0x00]);
    const av1Moov = buildSimpleMoov("vide", "av01", 78, makeBox("av1C", av1CPayload), false);
    const av1Info = detectCodecFromMoov(av1Moov);
    assert.equal(av1Info.codec, "av01.0.05M.08");
    assert.equal(av1Info.hasMvex, false);

    const ec3Moov = buildSimpleMoov("soun", "ec-3", 28, null, true);
    assert.equal(detectCodecFromMoov(ec3Moov).mime, 'audio/mp4; codecs="ec-3"');

    const flacMoov = buildSimpleMoov("soun", "fLaC", 28, null, true);
    assert.equal(detectCodecFromMoov(flacMoov).mime, 'audio/mp4; codecs="fLaC"');
  });

  it("concatBytes merges arbitrary chunks and createBufferQueue serializes SourceBuffer operations", async () => {
    assert.deepEqual(
      concatBytes([new Uint8Array([1, 2]), new Uint8Array(0), new Uint8Array([3, 4, 5])]),
      new Uint8Array([1, 2, 3, 4, 5]),
    );
    assert.deepEqual(concatBytes([]), new Uint8Array(0));

    const makeMockBuffer = () => {
      const listeners = new Map();
      let abortedCount = 0;
      const sb = {
        updating: false,
        get abortedCount() {
          return abortedCount;
        },
        addEventListener(type, fn) {
          if (!listeners.has(type)) listeners.set(type, new Set());
          listeners.get(type).add(fn);
        },
        removeEventListener(type, fn) {
          listeners.get(type)?.delete(fn);
        },
        emit(type) {
          this.updating = false;
          for (const fn of [...(listeners.get(type) || [])]) fn();
        },
        abort() {
          abortedCount += 1;
        },
      };
      return sb;
    };

    const ms = { readyState: "open" };
    const sb = makeMockBuffer();
    const queue = createBufferQueue(ms, sb);
    const order = [];

    const first = queue.enqueue((buf) => {
      order.push("start-1");
      buf.updating = true;
      setTimeout(() => {
        order.push("end-1");
        buf.emit("updateend");
      }, 5);
      return "ok-1";
    });
    const failing = queue.enqueue(() => {
      order.push("fail-2");
      throw new Error("append failed");
    });
    const third = queue.enqueue((buf) => {
      order.push("start-3");
      buf.updating = true;
      setTimeout(() => {
        order.push("end-3");
        buf.emit("error");
      }, 5);
      return "ok-3";
    });

    assert.equal(await first, "ok-1");
    await assert.rejects(failing, /append failed/);
    assert.equal(await third, "ok-3");
    assert.deepEqual(order, ["start-1", "end-1", "fail-2", "start-3", "end-3"]);

    let activeStarted;
    const activeReady = new Promise((resolve) => {
      activeStarted = resolve;
    });
    const active = queue.enqueue((buf) => {
      buf.updating = true;
      activeStarted();
      return "active";
    });
    const cleared = queue.enqueue(() => "never");
    await activeReady;
    queue.clearAndAbort();
    assert.equal(await cleared, false);
    assert.equal(sb.abortedCount, 1);
    sb.emit("updateend");
    assert.equal(await active, "active");

    ms.readyState = "ended";
    assert.equal(await queue.enqueue(() => "closed"), false);

    ms.readyState = "open";
    let inflightStarted;
    const inflightReady = new Promise((resolve) => {
      inflightStarted = resolve;
    });
    const runningBeforeDestroy = queue.enqueue((buf) => {
      buf.updating = true;
      inflightStarted();
      return "inflight";
    });
    const droppedOnDestroy = queue.enqueue(() => "dropped");
    await inflightReady;
    queue.destroy();
    assert.equal(await droppedOnDestroy, false);
    assert.equal(await queue.enqueue(() => "after-destroy"), false);
    sb.emit("updateend");
    assert.equal(await runningBeforeDestroy, "inflight");
  });
});

describe("live-player HLS & FLV/TS helpers", () => {
  it("parses HLS master and fMP4 media playlists with EXT-X-MAP and BYTERANGE", () => {
    const master = [
      "#EXTM3U",
      '#EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1280x720,CODECS="avc1.64001f,mp4a.40.2"',
      "720p/index.m3u8",
      '#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,CODECS="avc1.640028,mp4a.40.2"',
      "1080p/index.m3u8",
    ].join("\n");

    const parsedMaster = parseM3u8(master, "https://live.example.com/room/master.m3u8");
    assert.equal(parsedMaster.isMaster, true);
    assert.equal(parsedMaster.variants.length, 2);
    assert.equal(parsedMaster.variants[1].bandwidth, 6000000);
    assert.equal(parsedMaster.variants[1].uri, "https://live.example.com/room/1080p/index.m3u8");

    const media = [
      "#EXTM3U",
      "#EXT-X-VERSION:7",
      "#EXT-X-TARGETDURATION:2",
      "#EXT-X-MEDIA-SEQUENCE:105",
      '#EXT-X-MAP:URI="h105.m4s",BYTERANGE="1024@0"',
      "#EXTINF:1.984,",
      "seg105.m4s",
      "#EXT-X-DISCONTINUITY",
      "#EXTINF:2.000,next",
      "#EXT-X-BYTERANGE:4096@1024",
      "seg106.m4s",
    ].join("\n");

    const parsedMedia = parseM3u8(media, "https://live.example.com/room/1080p/index.m3u8");
    assert.equal(parsedMedia.isMaster, false);
    assert.equal(parsedMedia.isFmp4, true);
    assert.equal(parsedMedia.isTs, false);
    assert.equal(parsedMedia.targetDuration, 2);
    assert.equal(parsedMedia.mediaSequence, 105);
    assert.equal(parsedMedia.initMap.uri, "https://live.example.com/room/1080p/h105.m4s");
    assert.deepEqual(parsedMedia.initMap.byteRange, { start: 0, end: 1023, length: 1024 });
    assert.equal(parsedMedia.segments.length, 2);
    assert.equal(parsedMedia.segments[0].sequence, 105);
    assert.equal(parsedMedia.segments[1].sequence, 106);
    assert.equal(parsedMedia.segments[1].discontinuity, true);
    assert.deepEqual(parsedMedia.segments[1].byteRange, { start: 1024, end: 5119, length: 4096 });
  });

  it("classifies live stream types and chooses browser-appropriate playback modes", () => {
    assert.equal(classifyLiveStream("/bili-media/host/live/room.m3u8?token=1"), "hls");
    assert.equal(classifyLiveStream("/bili-media/host/live/room.flv?token=1"), "flv");
    assert.equal(classifyLiveStream("/bili-media/host/stream", "video/x-flv"), "flv");

    assert.equal(
      selectLiveMode("/live/a.m3u8", "", { nativeHls: true, mse: false }),
      "native-hls",
    );
    assert.equal(
      selectLiveMode("/live/a.m3u8", "", { nativeHls: false, mse: true }),
      "hls-mse",
    );
    assert.equal(
      selectLiveMode("/live/a.flv", "video/x-flv", { nativeHls: true, mse: true }),
      "flv-mse",
    );
    assert.equal(
      selectLiveMode("/live/a.flv", "video/x-flv", { nativeHls: false, mse: false }),
      "unsupported",
    );
  });

  it("parses FLV headers, tag headers, codec configs, and constructs valid fMP4 fragments", () => {
    const flvHeader = new Uint8Array([0x46, 0x4c, 0x56, 1, 0x05, 0, 0, 0, 9, 0, 0, 0, 0]);
    const parsedHdr = parseFlvHeader(flvHeader);
    assert.deepEqual(parsedHdr, {
      version: 1,
      hasAudio: true,
      hasVideo: true,
      dataOffset: 9,
      firstTagOffset: 13,
    });

    const tagBytes = new Uint8Array([
      9,
      0x00, 0x00, 0x0a,
      0x00, 0x03, 0xe8,
      0x01,
      0, 0, 0,
    ]);
    const parsedTag = parseFlvTagHeader(tagBytes, 0);
    assert.equal(parsedTag.tagType, 9);
    assert.equal(parsedTag.dataSize, 10);
    assert.equal(parsedTag.timestamp, (1 << 24) | 1000);
    assert.equal(parsedTag.bodyStart, 11);
    assert.equal(parsedTag.nextTagOffset, 25);

    const avcInfo = parseAvcDecoderConfig(new Uint8Array([1, 0x4d, 0x40, 0x1f, 0xff, 0xe1, 0]));
    assert.equal(avcInfo.codec, "avc1.4d401f");

    const ascInfo = parseAudioSpecificConfig(new Uint8Array([0x12, 0x10]));
    assert.equal(ascInfo.aot, 2);
    assert.equal(ascInfo.sampleRate, 44100);
    assert.equal(ascInfo.channels, 2);
    assert.equal(ascInfo.codec, "mp4a.40.2");

    const frag = buildFmp4MediaSegment({
      trackId: 1,
      sequenceNumber: 1,
      baseDecodeTime: 90000,
      samples: [
        { duration: 3000, cts: 0, isKeyframe: true, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
      ],
      isVideo: true,
    });
    const top = parseTopLevelBoxes(frag, 0);
    assert.deepEqual(
      top.map((b) => b.type),
      ["moof", "mdat"],
    );
    assert.equal(top[0].complete, true);
    assert.equal(top[1].complete, true);

    const emptyTs = demuxMpegTsPackets(new Uint8Array(0));
    assert.equal(emptyTs.videoSamples.length, 0);
    assert.equal(emptyTs.audioSamples.length, 0);
  });

  it("demuxes MPEG-TS PAT/PMT + H.264 Annex-B video and ADTS AAC audio into fMP4 init/media", () => {
    const makeTsPacket = (pid, pusi, payload) => {
      const pkt = new Uint8Array(188);
      pkt.fill(0xff);
      pkt[0] = 0x47;
      pkt[1] = (pusi ? 0x40 : 0) | ((pid >> 8) & 0x1f);
      pkt[2] = pid & 0xff;
      pkt[3] = 0x10;
      pkt.set(payload.subarray(0, Math.min(184, payload.byteLength)), 4);
      return pkt;
    };

    const patSection = new Uint8Array([
      0x00,
      0x00, 0xb0, 0x11, 0x00, 0x01, 0xc1, 0x00, 0x00,
      0x00, 0x00, 0xe0, 0x10,
      0x00, 0x01, 0xe1, 0x00,
      0, 0, 0, 0,
    ]);
    const pmtSection = new Uint8Array([
      0x00,
      0x02, 0xb0, 0x17, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe1, 0x01, 0xf0, 0x00,
      0x1b, 0xe1, 0x01, 0xf0, 0x00,
      0x0f, 0xe1, 0x02, 0xf0, 0x00,
      0, 0, 0, 0,
    ]);

    const encodePts = (pts) =>
      new Uint8Array([
        0x21 | (((pts / 1073741824) & 0x07) << 1),
        ((pts >>> 22) & 0xff),
        0x01 | (((pts >>> 15) & 0x7f) << 1),
        ((pts >>> 7) & 0xff),
        0x01 | ((pts & 0x7f) << 1),
      ]);

    const annexB = new Uint8Array([
      0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28,
      0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80,
      0, 0, 0, 1, 0x65, 0x88, 0x84, 0x01,
    ]);
    const videoPes = concatBytes([
      new Uint8Array([0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5]),
      encodePts(90000),
      annexB,
    ]);

    const rawAac = new Uint8Array([0x21, 0x00, 0x49, 0x90]);
    const adtsLen = 7 + rawAac.byteLength;
    const adtsHeader = new Uint8Array([
      0xff,
      0xf1,
      0x4c,
      0x80 | ((adtsLen >> 11) & 0x03),
      (adtsLen >> 3) & 0xff,
      ((adtsLen & 0x07) << 5) | 0x1f,
      0xfc,
    ]);
    const audioPes = concatBytes([
      new Uint8Array([0, 0, 1, 0xc0, 0, 0, 0x80, 0x80, 5]),
      encodePts(90000),
      adtsHeader,
      rawAac,
    ]);

    const tsStream = concatBytes([
      makeTsPacket(0x0000, true, patSection),
      makeTsPacket(0x0100, true, pmtSection),
      makeTsPacket(0x0101, true, videoPes),
      makeTsPacket(0x0102, true, audioPes),
    ]);

    const demuxed = demuxMpegTsPackets(tsStream);
    assert.ok(demuxed.avcC);
    assert.ok(demuxed.asc);
    assert.equal(demuxed.sampleRate, 48000);
    assert.equal(demuxed.channels, 2);
    assert.equal(demuxed.videoSamples.length, 1);
    assert.equal(demuxed.videoSamples[0].isKeyframe, true);
    assert.equal(demuxed.audioSamples.length, 1);
    assert.deepEqual(Array.from(demuxed.audioSamples[0].data), Array.from(rawAac));

    const initSeg = buildFmp4InitSegment({
      video: { trackId: 1, width: 1280, height: 720, avcC: demuxed.avcC },
      audio: { trackId: 2, sampleRate: demuxed.sampleRate, channels: demuxed.channels, asc: demuxed.asc },
    });
    const detected = detectCodecFromMoov(initSeg);
    assert.equal(detected.combinedMime, 'video/mp4; codecs="avc1.640028, mp4a.40.2"');
  });
});

describe("subtitle placement", () => {
  it("keeps preset positions distinct when custom is null and clears visible controls", () => {
    const place = (position) =>
      captionPlacement({ position, custom: null, top: 0.1, bottom: 0.2 }, 400, 400, 50, 0);
    assert.equal(place("top").top, 40);
    assert.equal(place("raised").top, 262);
    assert.equal(place("bottom").top, 270);
  });

  it("maps dragging to the space left by letterboxing, margins and both subtitle lines", () => {
    const place = (custom) => captionPlacement({ custom }, 500, 300, 60, 10);
    assert.equal(place(0).top, 130);
    assert.deepEqual(place(0.5), { top: 220, start: 0.5, travel: 0.36 });
    assert.equal(place(1).top, 310);
  });
});

function mockResizeObserver(t) {
  const original = globalThis.ResizeObserver;
  globalThis.ResizeObserver = class { observe() {} disconnect() {} };
  t.after(() => {
    if (original === undefined) delete globalThis.ResizeObserver;
    else globalThis.ResizeObserver = original;
  });
}

describe("danmaku-layer collision-free track allocator", () => {
  it("does not replay expired or crowded-out live comments from overlapping snapshots", (t) => {
    let now = 0;
    t.mock.method(performance, "now", () => now);
    const drawn = [];
    const paint = {
      measureText: () => ({ width: 80 }),
      fillText: (text) => drawn.push(text),
      save() {}, restore() {}, setTransform() {}, clearRect() {}, strokeText() {},
    };
    globalThis.document = {
      createElement: () => ({
        style: {}, dataset: {}, appendChild() {}, remove() {}, getContext: () => paint,
      }),
    };
    globalThis.window = { devicePixelRatio: 1 };
    mockResizeObserver(t);
    t.after(() => {
      delete globalThis.document;
      delete globalThis.window;
    });
    const root = { append() {}, getBoundingClientRect: () => ({ width: 320, height: 120 }) };
    const layer = createDanmakuLayer(root, new EventTarget(), () => {});
    t.after(() => layer.destroy());
    const frame = (id, ...seqs) => {
      drawn.length = 0;
      layer.setTimeline({ id, live: true, danmaku: seqs.map((seq) => ({ seq, text: String(seq) })) });
      layer.render(0);
      return drawn;
    };
    assert.deepEqual(frame(1, 1, 2, 3), ["1", "2"]);
    now = 10000;
    assert.deepEqual(frame(1, 1, 2, 3, 4), ["4"]);
    now += 100;
    assert.deepEqual(frame(1, 1, 2, 3, 4, 5), ["4", "5"]);
    assert.deepEqual(frame(2, 1), ["1"]);
  });

  it("prevents overlap at entry and prevents fast comments from overtaking slow ones", () => {
    const tracks = new Array(4).fill(null);
    const cfg = { viewportWidth: 800, gapPx: 24, massive: false };

    const t0 = allocateTrack(
      tracks,
      { mode: "scroll", startMs: 0, durationMs: 7000, width: 100 },
      cfg,
    );
    assert.equal(t0, 0);

    const t1 = allocateTrack(
      tracks,
      { mode: "scroll", startMs: 100, durationMs: 7000, width: 120 },
      cfg,
    );
    assert.equal(t1, 1);

    const t2 = allocateTrack(
      tracks,
      { mode: "scroll", startMs: 1200, durationMs: 7000, width: 450 },
      cfg,
    );
    assert.notEqual(t2, 0);
    assert.equal(t2, 2);

    const t3 = allocateTrack(
      tracks,
      { mode: "scroll", startMs: 3200, durationMs: 7000, width: 100 },
      cfg,
    );
    assert.equal(t3, 0);
  });

  it("drops overflow when saturated unless massive or own danmaku", () => {
    const tracks = new Array(2).fill(null);
    const cfg = { viewportWidth: 640, gapPx: 24, massive: false };

    assert.equal(
      allocateTrack(tracks, { mode: "top", startMs: 1000, durationMs: 4000, width: 100 }, cfg),
      0,
    );
    assert.equal(
      allocateTrack(tracks, { mode: "top", startMs: 1200, durationMs: 4000, width: 100 }, cfg),
      1,
    );
    assert.equal(
      allocateTrack(tracks, { mode: "top", startMs: 1500, durationMs: 4000, width: 100 }, cfg),
      -1,
    );
    assert.equal(
      allocateTrack(
        tracks,
        { mode: "top", startMs: 1500, durationMs: 4000, width: 100, own: true },
        cfg,
      ),
      0,
    );

    const massiveTrack = allocateTrack(
      tracks,
      { mode: "top", startMs: 1600, durationMs: 4000, width: 100 },
      { ...cfg, massive: true },
    );
    assert.ok(massiveTrack >= 0 && massiveTrack < 2);
  });

  it("verifies zero visual overlap across a dense laid-out batch on every track", () => {
    const viewportWidth = 800;
    const gapPx = 24;
    const items = [];
    for (let i = 0; i < 40; i += 1) {
      items.push({
        timeMs: i * 180,
        mode: "scroll",
        text: i % 3 === 0 ? "这是一条非常非常长的测试弹幕用来验证追尾检测逻辑" : "短弹幕",
      });
    }
    const placed = layoutDanmakuItems(items, {
      trackCount: 8,
      viewportWidth,
      scrollMs: 7000,
      gapPx,
      massive: false,
      measureWidth: (t) => t.length * 16,
    });

    assert.ok(placed.length > 0);
    const byTrack = new Map();
    for (const p of placed) {
      if (!byTrack.has(p.track)) byTrack.set(p.track, []);
      byTrack.get(p.track).push(p);
    }

    for (const list of byTrack.values()) {
      for (let i = 1; i < list.length; i += 1) {
        const prev = list[i - 1];
        const curr = list[i];
        const tStart = curr.startMs;
        const tEnd = Math.min(prev.startMs + prev.durationMs, curr.startMs + curr.durationMs);
        for (let t = tStart; t <= tEnd; t += 100) {
          const prevX = viewportWidth - ((viewportWidth + prev.width) * (t - prev.startMs)) / prev.durationMs;
          const prevRight = prevX + prev.width;
          const currX = viewportWidth - ((viewportWidth + curr.width) * (t - curr.startMs)) / curr.durationMs;
          assert.ok(
            currX >= prevRight - 1e-3,
            `overlap at t=${t}: prevRight=${prevRight}, currX=${currX}`,
          );
        }
      }
    }
  });

  it("normalizes percentage-based NSH danmaku style tokens cleanly", () => {
    const style = normalizeDanmakuStyle(
      {
        scale: 100,
        weight: 600,
        lineHeight: 16,
        outline: 15,
        opacity: 40,
        area: 50,
        scrollMs: 7000,
        fixedMs: 4000,
      },
      720,
    );
    assert.equal(style.fontPx, 21);
    assert.equal(style.opacity, 0.4);
    assert.equal(style.area, 0.5);
    assert.equal(style.outlineWidth, 3);
    assert.equal(style.lineStep, Math.round(21 * 1.6));
  });

  it("matches app-core Advanced::sample math for easing, travelMs=0, fade clock, edge clamp, and polyline arc-length", () => {
    const easeOut = evalAdvancedSample(
      {
        durationMs: 4000,
        delayMs: 500,
        travelMs: 1000,
        alphaStart: 1,
        alphaEnd: 0,
        easeIn: false,
        rotateZ: 30,
        horizontalScale: 0.5,
        trajectory: {
          kind: "line",
          fromX: 0,
          fromXRel: false,
          fromY: 0,
          fromYRel: false,
          toX: 100,
          toXRel: false,
          toY: 0,
          toYRel: false,
        },
      },
      1000,
      [1000, 500],
      [80, 36],
      0.8,
    );
    assert.ok(Math.abs(easeOut.x - 75) < 1e-6);
    assert.ok(Math.abs(easeOut.alpha - 0.6) < 1e-6);
    assert.equal(easeOut.rotateZ, 30);
    assert.equal(easeOut.horizontalScale, 0.5);

    const instant = evalAdvancedSample(
      {
        durationMs: 100,
        delayMs: 20,
        travelMs: 0,
        alphaStart: 1,
        alphaEnd: 1,
        easeIn: true,
        trajectory: {
          kind: "line",
          fromX: 0.9,
          fromXRel: true,
          fromY: 0.9,
          fromYRel: true,
          toX: 0.9,
          toXRel: true,
          toY: 0.9,
          toYRel: true,
        },
      },
      20,
      [1000, 500],
      [200, 100],
      1,
    );
    assert.ok(Math.abs(instant.x - 700) < 1e-6);
    assert.ok(Math.abs(instant.y - 350) < 1e-6);

    const polyMid = evalAdvancedSample(
      {
        durationMs: 2000,
        delayMs: 0,
        travelMs: 1000,
        alphaStart: 1,
        alphaEnd: 1,
        easeIn: true,
        trajectory: {
          kind: "path",
          points: [
            [0, 0],
            [100, 0],
            [100, 300],
          ],
        },
      },
      500,
      [1280, 720],
    );
    assert.ok(Math.abs(polyMid.x - 100) < 1e-6);
    assert.ok(Math.abs(polyMid.y - 0) < 1e-6);

    assert.equal(
      evalAdvancedSample(
        { durationMs: 1000, horizontalScale: 0, trajectory: { kind: "line", fromX: 0, fromY: 0 } },
        100,
        [1000, 500],
      ),
      null,
    );
    assert.deepEqual(splitAdvancedLines("第一行\r\n第二行\n"), ["第一行", "第二行"]);
    assert.ok(resolveAdvancedFontFamily("宋体").includes("Songti SC"));
  });
});

describe("giligili-nsh-host environment and keyboard helpers", () => {
  it("normalizes device modes and builds TV/auto/demo environment payloads", () => {
    assert.equal(normalizeDeviceKind("tv"), "tv");
    assert.equal(normalizeDeviceKind("android_tv"), "tv");
    assert.equal(normalizeDeviceKind("tablet"), "tablet");
    assert.equal(normalizeDeviceKind("phone"), "phone");
    assert.equal(normalizeDeviceKind(""), "auto");

    const tvEnv = buildEnvironmentPayload({ mode: "live", deviceKind: "tv", embedded: false });
    assert.equal(tvEnv.tv, true);
    assert.equal(tvEnv.device_kind, "android_tv");
    assert.equal(tvEnv.flv, true);
    assert.equal(tvEnv.url_routing, true);

    const autoEnv = buildEnvironmentPayload({ mode: "live", deviceKind: "auto", embedded: false });
    assert.equal(autoEnv.tv, false);
    assert.equal(autoEnv.device_kind, "handheld");
    assert.equal(autoEnv.responsive_window, true);
    assert.equal(autoEnv.desktop_wide_sidebar, true);
    assert.equal(autoEnv.web_desktop, true);
    assert.equal(autoEnv.flv, true);
    assert.equal(autoEnv.super_resolution, false);

    const demoEnv = buildEnvironmentPayload({ mode: "demo", deviceKind: "tablet", embedded: true });
    assert.equal(demoEnv.mode, "demo");
    assert.equal(demoEnv.url_routing, false);
    assert.equal(demoEnv.web_desktop, false);
  });

  it("maps desktop keyboard chords cleanly for NSH host", () => {
    assert.deepEqual(mapKeyboardEvent({ key: "k", ctrlKey: true }), {
      channel: "giligili.shortcut",
      value: "secondary-k",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "f", metaKey: true }), {
      channel: "giligili.shortcut",
      value: "secondary-f",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "3", ctrlKey: true }), {
      channel: "giligili.shortcut",
      value: "secondary-3",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "ArrowLeft", altKey: true }), {
      channel: "giligili.key",
      value: "back",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "ArrowRight", altKey: true }), {
      channel: "giligili.shortcut",
      value: "alt-right",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "?", shiftKey: true }), {
      channel: "giligili.shortcut",
      value: "shift-/",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: " " }), {
      channel: "giligili.key",
      value: "media_play_pause",
      preventDefault: true,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "f" }), {
      channel: "giligili.shortcut",
      value: "f",
      preventDefault: false,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "5" }), {
      channel: "giligili.shortcut",
      value: "5",
      preventDefault: false,
    });
    assert.deepEqual(mapKeyboardEvent({ key: "Q", shiftKey: true }), {
      channel: "giligili.shortcut",
      value: "shift-q",
      preventDefault: false,
    });
  });

  it("handles giligili.secure surface activation and release cleanly", () => {
    const container = { dataset: {} };
    assert.equal(applySecureSurface(container, true, true), true);
    assert.equal(container.dataset.giligiliSecure, "true");
    assert.equal(applySecureSurface(container, false, false), true);
    assert.equal("giligiliSecure" in container.dataset, false);
    assert.equal(applySecureSurface(container, undefined, true), true);
    assert.equal(container.dataset.giligiliSecure, "true");
  });

  it("defers initial color scheme to system preference unless explicitly overridden", () => {
    assert.equal(resolveInitialDark(undefined), undefined);
    assert.equal(resolveInitialDark(""), undefined);
    assert.equal(resolveInitialDark("system"), undefined);
    assert.equal(resolveInitialDark("light"), false);
    assert.equal(resolveInitialDark("dark"), true);
  });
});

describe("createVodMsePlayer external AbortSignal cancellation", () => {
  function withMockMseEnv(fn) {
    const origWindow = globalThis.window;
    const origMediaSource = globalThis.MediaSource;
    const origManaged = globalThis.ManagedMediaSource;
    const origFetch = globalThis.fetch;
    const origCreateObjectURL = URL.createObjectURL;
    const origRevokeObjectURL = URL.revokeObjectURL;

    const createdMediaSources = [];
    const createdUrls = [];
    const revokedUrls = [];

    class FakeMediaSource {
      static isTypeSupported() {
        return true;
      }
      constructor() {
        this.readyState = "closed";
        this.listeners = new Map();
        this.endOfStreamCalls = 0;
        this.sourceBuffers = [];
        createdMediaSources.push(this);
      }
      addEventListener(type, listener) {
        if (!this.listeners.has(type)) this.listeners.set(type, new Set());
        this.listeners.get(type).add(listener);
      }
      removeEventListener(type, listener) {
        this.listeners.get(type)?.delete(listener);
      }
      dispatch(type) {
        for (const fn of [...(this.listeners.get(type) || [])]) {
          fn();
        }
      }
      addSourceBuffer(mime) {
        const sb = {
          mime,
          updating: false,
          abortCalls: 0,
          appended: [],
          listeners: new Map(),
          addEventListener(t, fn) {
            if (!this.listeners.has(t)) this.listeners.set(t, new Set());
            this.listeners.get(t).add(fn);
          },
          removeEventListener(t, fn) {
            this.listeners.get(t)?.delete(fn);
          },
          appendBuffer(buf) {
            this.updating = true;
            this.appended.push(buf);
          },
          abort() {
            this.abortCalls += 1;
            this.updating = false;
          },
        };
        this.sourceBuffers.push(sb);
        return sb;
      }
      endOfStream() {
        this.endOfStreamCalls += 1;
        this.readyState = "ended";
      }
    }

    globalThis.MediaSource = FakeMediaSource;
    globalThis.ManagedMediaSource = undefined;
    globalThis.window = { MediaSource: FakeMediaSource };
    URL.createObjectURL = () => {
      const url = `blob:mock-${createdUrls.length + 1}`;
      createdUrls.push(url);
      return url;
    };
    URL.revokeObjectURL = (url) => {
      revokedUrls.push(url);
    };

    const restore = () => {
      if (origWindow === undefined) delete globalThis.window;
      else globalThis.window = origWindow;
      globalThis.MediaSource = origMediaSource;
      globalThis.ManagedMediaSource = origManaged;
      globalThis.fetch = origFetch;
      URL.createObjectURL = origCreateObjectURL;
      URL.revokeObjectURL = origRevokeObjectURL;
    };

    return Promise.resolve()
      .then(() => fn({ createdMediaSources, createdUrls, revokedUrls }))
      .finally(restore);
  }

  function makeMockVideo() {
    return {
      src: "",
      pauseCalls: 0,
      loadCalls: 0,
      removedAttrs: [],
      pause() {
        this.pauseCalls += 1;
      },
      removeAttribute(name) {
        this.removedAttrs.push(name);
        if (name === "src") this.src = "";
      },
      load() {
        this.loadCalls += 1;
      },
    };
  }

  function makeMinimalDashHeaderBytes() {
    const avcC = new Uint8Array([
      1, 0x64, 0x00, 0x28, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x28, 0x01, 0x00, 0x02,
      0x68, 0xee,
    ]);
    const init = buildFmp4InitSegment({
      video: { trackId: 1, width: 1280, height: 720, avcC },
    });
    const sidx = makeSidxBox({
      version: 0,
      timescale: 1000,
      ept: 0,
      firstOffset: 0,
      refs: [{ size: 4096, duration: 2000 }],
    });
    return concatBytes([init, sidx]);
  }

  it("returns immediately when passed an already-aborted signal", async () => {
    await withMockMseEnv(async ({ createdMediaSources, createdUrls }) => {
      let fetchCalls = 0;
      globalThis.fetch = async () => {
        fetchCalls += 1;
        throw new Error("should not fetch");
      };
      const controller = new AbortController();
      controller.abort();
      const video = makeMockVideo();
      const res = await createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/v.m4s"],
        signal: controller.signal,
      });
      assert.deepEqual(res, { ok: false, reason: "Aborted" });
      assert.equal(fetchCalls, 0);
      assert.equal(createdMediaSources.length, 0);
      assert.equal(createdUrls.length, 0);
    });
  });

  it("cancels in-flight fetchDashHeader immediately when signal aborts", async () => {
    await withMockMseEnv(async ({ createdMediaSources, createdUrls }) => {
      let capturedSignal = null;
      globalThis.fetch = (_url, opts) => {
        capturedSignal = opts.signal;
        return new Promise((_resolve, reject) => {
          opts.signal.addEventListener("abort", () => {
            reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
          });
        });
      };
      const controller = new AbortController();
      const video = makeMockVideo();
      const pending = createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/v.m4s"],
        signal: controller.signal,
      });
      await Promise.resolve();
      assert.ok(capturedSignal);
      assert.equal(capturedSignal.aborted, false);
      controller.abort();
      assert.equal(capturedSignal.aborted, true);
      const res = await pending;
      assert.deepEqual(res, { ok: false, reason: "Aborted" });
      assert.equal(createdMediaSources.length, 0);
      assert.equal(createdUrls.length, 0);
    });
  });

  it("cleans up MediaSource listeners, video src, and objectURL when aborted during sourceopen", async () => {
    await withMockMseEnv(async ({ createdMediaSources, createdUrls, revokedUrls }) => {
      const headerBytes = makeMinimalDashHeaderBytes();
      globalThis.fetch = async () => ({
        ok: true,
        status: 206,
        arrayBuffer: async () =>
          headerBytes.buffer.slice(
            headerBytes.byteOffset,
            headerBytes.byteOffset + headerBytes.byteLength,
          ),
      });
      const controller = new AbortController();
      const video = makeMockVideo();
      const pending = createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/v.m4s"],
        signal: controller.signal,
      });

      for (let i = 0; i < 20 && createdMediaSources.length === 0; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
      }
      assert.equal(createdMediaSources.length, 1);
      assert.equal(createdUrls.length, 1);
      assert.equal(video.src, createdUrls[0]);
      const ms = createdMediaSources[0];
      assert.equal(ms.listeners.get("sourceopen")?.size, 1);
      assert.equal(ms.listeners.get("error")?.size, 1);

      controller.abort();
      const res = await pending;
      assert.deepEqual(res, { ok: false, reason: "Aborted" });
      assert.equal(ms.listeners.get("sourceopen")?.size, 0);
      assert.equal(ms.listeners.get("error")?.size, 0);
      assert.deepEqual(revokedUrls, [createdUrls[0]]);
      assert.equal(video.src, "");
      assert.equal(video.loadCalls, 1);
    });
  });

  it("aborts immediately during init segment appendBuffer and aborts SourceBuffer cleanly", async () => {
    await withMockMseEnv(async ({ createdMediaSources, createdUrls, revokedUrls }) => {
      const headerBytes = makeMinimalDashHeaderBytes();
      globalThis.fetch = async () => ({
        ok: true,
        status: 206,
        arrayBuffer: async () =>
          headerBytes.buffer.slice(
            headerBytes.byteOffset,
            headerBytes.byteOffset + headerBytes.byteLength,
          ),
      });
      const controller = new AbortController();
      const video = makeMockVideo();
      const pending = createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/v.m4s"],
        signal: controller.signal,
      });

      for (let i = 0; i < 20 && createdMediaSources.length === 0; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
      }
      const ms = createdMediaSources[0];
      ms.readyState = "open";
      ms.dispatch("sourceopen");

      for (let i = 0; i < 20 && ms.sourceBuffers.length === 0; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
      }
      assert.equal(ms.sourceBuffers.length, 1);
      const sb = ms.sourceBuffers[0];
      assert.equal(sb.updating, true);

      controller.abort();
      const res = await pending;
      assert.deepEqual(res, { ok: false, reason: "Aborted" });
      assert.equal(sb.abortCalls, 1);
      assert.deepEqual(revokedUrls, [createdUrls[0]]);
      assert.equal(video.src, "");
      assert.equal(video.loadCalls, 1);
    });
  });

  it("aborts sibling fetchDashHeader when one track header fetch fails", async () => {
    await withMockMseEnv(async () => {
      let audioSignal = null;
      globalThis.fetch = (url, opts) => {
        if (url.includes("audio")) {
          audioSignal = opts.signal;
          return new Promise((_resolve, reject) => {
            opts.signal.addEventListener("abort", () => {
              reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
            });
          });
        }
        return Promise.resolve({ ok: false, status: 403 });
      };
      const video = makeMockVideo();
      const res = await createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/video.m4s"],
        audioCandidates: ["https://cdn.example/audio.m4s"],
      });
      assert.equal(res.ok, false);
      assert.ok(audioSignal);
      assert.equal(audioSignal.aborted, true);
    });
  });

  it("does not clear video.src when replaced by a newer source before cleanupInitResources runs", async () => {
    await withMockMseEnv(async ({ createdMediaSources, createdUrls, revokedUrls }) => {
      const headerBytes = makeMinimalDashHeaderBytes();
      globalThis.fetch = async () => ({
        ok: true,
        status: 206,
        arrayBuffer: async () =>
          headerBytes.buffer.slice(
            headerBytes.byteOffset,
            headerBytes.byteOffset + headerBytes.byteLength,
          ),
      });
      const controller = new AbortController();
      const video = makeMockVideo();
      const pending = createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/v.m4s"],
        signal: controller.signal,
      });

      for (let i = 0; i < 20 && createdMediaSources.length === 0; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
      }
      assert.equal(video.src, createdUrls[0]);
      video.src = "blob:newer-session";

      controller.abort();
      const res = await pending;
      assert.deepEqual(res, { ok: false, reason: "Aborted" });
      assert.equal(video.src, "blob:newer-session");
      assert.equal(video.loadCalls, 0);
      assert.deepEqual(revokedUrls, [createdUrls[0]]);
    });
  });

  it("detaches external signal listeners after init succeeds and preserves replaced video.src on destroy", async () => {
    await withMockMseEnv(async ({ createdMediaSources, createdUrls, revokedUrls }) => {
      const headerBytes = makeMinimalDashHeaderBytes();
      globalThis.fetch = async () => ({
        ok: true,
        status: 206,
        arrayBuffer: async () =>
          headerBytes.buffer.slice(
            headerBytes.byteOffset,
            headerBytes.byteOffset + headerBytes.byteLength,
          ),
      });
      const baseController = new AbortController();
      let activeAbortListeners = 0;
      const wrappedSignal = {
        get aborted() {
          return baseController.signal.aborted;
        },
        addEventListener(type, fn, opts) {
          if (type === "abort") activeAbortListeners += 1;
          baseController.signal.addEventListener(type, fn, opts);
        },
        removeEventListener(type, fn, opts) {
          if (type === "abort") activeAbortListeners -= 1;
          baseController.signal.removeEventListener(type, fn, opts);
        },
      };

      const video = {
        ...makeMockVideo(),
        currentTime: 0,
        buffered: { length: 0 },
        addEventListener() {},
        removeEventListener() {},
      };

      const pending = createVodMsePlayer({
        video,
        videoCandidates: ["https://cdn.example/v.m4s"],
        signal: wrappedSignal,
      });

      for (let i = 0; i < 20 && createdMediaSources.length === 0; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
      }
      const ms = createdMediaSources[0];
      ms.readyState = "open";
      ms.dispatch("sourceopen");

      for (let i = 0; i < 20 && ms.sourceBuffers.length === 0; i += 1) {
        await new Promise((r) => setTimeout(r, 0));
      }
      const sb = ms.sourceBuffers[0];
      sb.updating = false;
      for (const fn of [...(sb.listeners.get("updateend") || [])]) {
        fn();
      }

      const player = await pending;
      assert.equal(player.ok, true);
      assert.equal(activeAbortListeners, 0);

      let externalAbortTriggered = 0;
      baseController.signal.addEventListener("abort", () => {
        externalAbortTriggered += 1;
      });

      video.src = "blob:replaced-after-init";
      player.destroy();
      assert.equal(externalAbortTriggered, 0);
      assert.equal(video.src, "blob:replaced-after-init");
      assert.equal(video.loadCalls, 0);
      assert.deepEqual(revokedUrls, [createdUrls[0]]);
    });
  });

  it("does not fall back to direct playback when host receives stop or video error during VOD MSE init", async (t) => {
    mockResizeObserver(t);
    await withMockMseEnv(async () => {
      const origDocument = globalThis.document;
      const origWindow = globalThis.window;

      const makeEl = (tag) => {
        const listeners = new Map();
        const el = {
          tagName: tag.toUpperCase(),
          style: {},
          dataset: {},
          children: [],
          src: "",
          paused: true,
          ended: false,
          currentTime: 0,
          duration: NaN,
          volume: 1,
          muted: false,
          playbackRate: 1,
          readyState: 0,
          buffered: { length: 0 },
          error: null,
          loadCalls: 0,
          srcHistory: [],
          append(...nodes) {
            this.children.push(...nodes);
          },
          appendChild(node) {
            this.children.push(node);
            return node;
          },
          remove() {},
          setAttribute() {},
          removeAttribute(name) {
            if (name === "src") this.src = "";
          },
          addEventListener(type, fn) {
            if (!listeners.has(type)) listeners.set(type, new Set());
            listeners.get(type).add(fn);
          },
          removeEventListener(type, fn) {
            listeners.get(type)?.delete(fn);
          },
          dispatch(type) {
            for (const fn of [...(listeners.get(type) || [])]) {
              fn();
            }
          },
          pause() {
            this.paused = true;
          },
          play() {
            this.paused = false;
            return Promise.resolve();
          },
          load() {
            this.loadCalls += 1;
            this.srcHistory.push(this.src);
          },
          getContext() {
            return null;
          },
          getBoundingClientRect() {
            return { width: 0, height: 0 };
          },
        };
        return el;
      };

      const createdVideos = [];
      globalThis.document = {
        createElement(tag) {
          const el = makeEl(tag);
          if (tag === "video") createdVideos.push(el);
          return el;
        },
      };
      globalThis.window = {
        ...origWindow,
        setInterval: () => 1,
        clearInterval() {},
        requestAnimationFrame: () => 1,
        cancelAnimationFrame() {},
      };

      let fetchSignal = null;
      globalThis.fetch = (_url, opts) => {
        fetchSignal = opts.signal;
        return new Promise((_resolve, reject) => {
          opts.signal.addEventListener("abort", () => {
            reject(Object.assign(new Error("Aborted"), { name: "AbortError" }));
          });
        });
      };

      const stage = createVideoStage(
        { emit() {} },
        (u) => u,
        {
          mediaSessionEnabled: false,
          setActiveVideo() {},
          clearActiveVideo() {},
          setMediaSessionOwner() {},
          isMediaSessionOwner: () => false,
          clearMediaSessionOwner() {},
        },
      );

      try {
        const video = createdVideos[0];
        stage.setProp("source", {
          id: 1,
          video: ["https://cdn.example/video.m4s"],
          audio: ["https://cdn.example/audio.m4s"],
          live: false,
          playing: true,
        });

        await Promise.resolve();
        assert.ok(fetchSignal);
        assert.equal(fetchSignal.aborted, false);

        video.error = { code: 4 };
        video.dispatch("error");
        assert.equal(video.loadCalls, 0);

        stage.command("stop");
        assert.equal(fetchSignal.aborted, true);

        for (let i = 0; i < 10; i += 1) {
          await new Promise((r) => setTimeout(r, 0));
        }

        assert.equal(video.loadCalls, 0);
        assert.deepEqual(video.srcHistory, []);
        assert.equal(video.src, "");
      } finally {
        stage.destroy();
        if (origDocument === undefined) delete globalThis.document;
        else globalThis.document = origDocument;
        globalThis.window = origWindow;
      }
    });
  });
});

describe("live-player TS timeline alignment and 33-bit wrap", () => {
  const sampleVideo = (dts, duration = 3000) => ({ dts, duration });
  const sampleAudio = (dts90k, sampleRate = 48000, duration = 1024) => ({
    dts: Math.round((dts90k / 90000) * sampleRate),
    dts90k,
    duration,
  });

  it("aligns audio lagging behind video to a common 90kHz anchor", () => {
    const timeline = createTsTimeline();
    const res = timeline.resolveSegment({
      videoSamples: [sampleVideo(900000, 3000), sampleVideo(903000, 3000)],
      audioSamples: [sampleAudio(945000, 48000), sampleAudio(946920, 48000)],
      sampleRate: 48000,
    });
    assert.equal(res.anchor90k, 900000);
    assert.equal(res.videoBaseDecodeTime, 0);
    assert.equal(res.audioBaseDecodeTime, 24000);
  });

  it("aligns audio leading video to a common anchor without negative tfdt", () => {
    const timeline = createTsTimeline();
    const res = timeline.resolveSegment({
      videoSamples: [sampleVideo(945000, 3000)],
      audioSamples: [sampleAudio(900000, 48000)],
      sampleRate: 48000,
    });
    assert.equal(res.anchor90k, 900000);
    assert.equal(res.audioBaseDecodeTime, 0);
    assert.equal(res.videoBaseDecodeTime, 45000);
  });

  it("handles audio-only or video-only first segments before the other track arrives", () => {
    const audioFirst = createTsTimeline();
    const a1 = audioFirst.resolveSegment({
      audioSamples: [sampleAudio(180000, 44100), sampleAudio(182090, 44100)],
      sampleRate: 44100,
    });
    assert.equal(a1.audioBaseDecodeTime, 0);
    assert.equal(a1.videoBaseDecodeTime, null);
    const a2 = audioFirst.resolveSegment({
      videoSamples: [sampleVideo(225000, 3000)],
      audioSamples: [sampleAudio(225000, 44100)],
      sampleRate: 44100,
    });
    assert.equal(a2.videoBaseDecodeTime, 45000);
    assert.equal(a2.audioBaseDecodeTime, 22050);

    const videoFirst = createTsTimeline();
    const v1 = videoFirst.resolveSegment({
      videoSamples: [sampleVideo(360000, 3000)],
      sampleRate: 48000,
    });
    assert.equal(v1.videoBaseDecodeTime, 0);
    assert.equal(v1.audioBaseDecodeTime, null);
    const v2 = videoFirst.resolveSegment({
      videoSamples: [sampleVideo(450000, 3000)],
      audioSamples: [sampleAudio(405000, 48000)],
      sampleRate: 48000,
    });
    assert.equal(v2.videoBaseDecodeTime, 90000);
    assert.equal(v2.audioBaseDecodeTime, 24000);
  });

  it("unwraps 33-bit MPEG-TS DTS rollover monotonically and clears state on reset", () => {
    const MOD33 = 8589934592;
    const timeline = createTsTimeline();
    const beforeWrap = MOD33 - 90000;
    const afterWrap = 90000;

    const seg1 = timeline.resolveSegment({
      videoSamples: [sampleVideo(beforeWrap, 90000)],
      audioSamples: [sampleAudio(beforeWrap + 45000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(seg1.videoBaseDecodeTime, 0);
    assert.equal(seg1.audioBaseDecodeTime, 24000);

    const seg2 = timeline.resolveSegment({
      videoSamples: [sampleVideo(afterWrap, 90000)],
      audioSamples: [sampleAudio(afterWrap + 45000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(seg2.videoBaseDecodeTime, 180000);
    assert.equal(seg2.audioBaseDecodeTime, 120000);

    const segBackward = timeline.resolveSegment({
      videoSamples: [sampleVideo(afterWrap + 30000, 3000)],
      audioSamples: [sampleAudio(afterWrap + 30000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(segBackward.videoBaseDecodeTime, 270000);
    assert.equal(segBackward.audioBaseDecodeTime, 121024);

    timeline.reset();
    const fresh = timeline.resolveSegment({
      videoSamples: [sampleVideo(500000, 3000)],
      audioSamples: [sampleAudio(500000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(fresh.anchor90k, 500000);
    assert.equal(fresh.videoBaseDecodeTime, 0);
    assert.equal(fresh.audioBaseDecodeTime, 0);
  });

  it("handles A/V straddling the 33-bit boundary on the first segment and trims pre-anchor audio frames", () => {
    const MOD33 = 8589934592;

    const vBeforeA = createTsTimeline();
    const s1 = vBeforeA.resolveSegment({
      videoSamples: [sampleVideo(MOD33 - 45000, 3000)],
      audioSamples: [sampleAudio(45000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(s1.videoBaseDecodeTime, 0);
    assert.equal(s1.audioBaseDecodeTime, 48000);
    assert.equal(s1.audioDropCount, 0);

    const aBeforeV = createTsTimeline();
    const s2 = aBeforeV.resolveSegment({
      videoSamples: [sampleVideo(45000, 3000)],
      audioSamples: [sampleAudio(MOD33 - 45000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(s2.audioBaseDecodeTime, 0);
    assert.equal(s2.videoBaseDecodeTime, 90000);
    assert.equal(s2.audioDropCount, 0);

    const preAnchorAllDrop = createTsTimeline();
    preAnchorAllDrop.resolveSegment({
      videoSamples: [sampleVideo(945000, 3000)],
      sampleRate: 48000,
    });
    const allDropped = preAnchorAllDrop.resolveSegment({
      audioSamples: [sampleAudio(900000, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(allDropped.audioDropCount, 1);
    assert.equal(allDropped.audioBaseDecodeTime, null);

    const preAnchorPartial = createTsTimeline();
    preAnchorPartial.resolveSegment({
      videoSamples: [sampleVideo(945000, 3000)],
      sampleRate: 48000,
    });
    const partial = preAnchorPartial.resolveSegment({
      audioSamples: [
        sampleAudio(941160, 48000, 1024),
        sampleAudio(943080, 48000, 1024),
        sampleAudio(945000, 48000, 1024),
        sampleAudio(946920, 48000, 1024),
      ],
      sampleRate: 48000,
    });
    assert.equal(partial.audioDropCount, 2);
    assert.equal(partial.audioBaseDecodeTime, 0);

    const longAudioThenVideo = createTsTimeline();
    const half33 = 4294967296;
    longAudioThenVideo.resolveSegment({
      audioSamples: [sampleAudio(90000, 48000, 1024)],
      sampleRate: 48000,
    });
    longAudioThenVideo.resolveSegment({
      audioSamples: [sampleAudio(90000 + half33 - 90000, 48000, 1024)],
      sampleRate: 48000,
    });
    const lateVideo = longAudioThenVideo.resolveSegment({
      videoSamples: [sampleVideo((90000 + half33 + 180000) % MOD33, 3000)],
      audioSamples: [sampleAudio((90000 + half33 + 180000) % MOD33, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(lateVideo.videoBaseDecodeTime, half33 + 180000);

    const postStartBackJump = createTsTimeline();
    const initDual = postStartBackJump.resolveSegment({
      videoSamples: [sampleVideo(900000, 3000)],
      audioSamples: [sampleAudio(900000, 48000, 1024), sampleAudio(901920, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(initDual.audioBaseDecodeTime, 0);
    assert.equal(initDual.audioDropCount, 0);
    const jumpedBack = postStartBackJump.resolveSegment({
      videoSamples: [sampleVideo(450000, 3000)],
      audioSamples: [sampleAudio(450000, 48000, 1024), sampleAudio(451920, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(jumpedBack.audioDropCount, 0);
    assert.equal(jumpedBack.audioBaseDecodeTime, 2048);

    const longVideoThenAudioOnly = createTsTimeline();
    longVideoThenAudioOnly.resolveSegment({
      videoSamples: [sampleVideo(90000, 3000)],
      sampleRate: 48000,
    });
    longVideoThenAudioOnly.resolveSegment({
      videoSamples: [sampleVideo(90000 + half33 - 90000, 3000)],
      sampleRate: 48000,
    });
    const lateAudioOnly = longVideoThenAudioOnly.resolveSegment({
      audioSamples: [sampleAudio((90000 + half33 + 180000) % MOD33, 48000, 1024)],
      sampleRate: 48000,
    });
    assert.equal(lateAudioOnly.audioDropCount, 0);
    assert.equal(
      lateAudioOnly.audioBaseDecodeTime,
      Math.round(((half33 + 180000) / 90000) * 48000),
    );
  });

  it("maintains zero cumulative A/V drift across 10 consecutive 60fps segments", () => {
    const timeline = createTsTimeline();
    const frameDur90k = 1500;
    const framesPerSeg = 60;
    const audioFramesPerSeg = 47;
    const sampleRate = 48000;
    const base90k = 900000;

    let maxDriftSec = 0;
    for (let seg = 0; seg < 10; seg += 1) {
      const segStart90k = base90k + seg * framesPerSeg * frameDur90k;
      const videoSamples = [];
      for (let f = 0; f < framesPerSeg; f += 1) {
        videoSamples.push(
          sampleVideo(
            segStart90k + f * frameDur90k,
            f === framesPerSeg - 1 ? 3000 : frameDur90k,
          ),
        );
      }
      const audioSamples = [];
      for (let a = 0; a < audioFramesPerSeg; a += 1) {
        const globalAudioIdx = seg * audioFramesPerSeg + a;
        const dts90k = base90k + Math.round((globalAudioIdx * 1024 * 90000) / sampleRate);
        audioSamples.push(sampleAudio(dts90k, sampleRate, 1024));
      }
      const res = timeline.resolveSegment({ videoSamples, audioSamples, sampleRate });
      const expectedVideoTfdt = seg * framesPerSeg * frameDur90k;
      assert.equal(res.videoBaseDecodeTime, expectedVideoTfdt);
      const videoSec = res.videoBaseDecodeTime / 90000;
      const audioSec = res.audioBaseDecodeTime / sampleRate;
      const driftSec = Math.abs(videoSec - audioSec);
      if (driftSec > maxDriftSec) maxDriftSec = driftSec;
    }
    assert.ok(maxDriftSec < 0.05, `expected drift < 0.05s, got ${maxDriftSec}`);
  });

  it("synchronously creates all SourceBuffers before first appendBuffer and buffers single-track initial segments", async () => {
    const avcC = new Uint8Array([
      1, 0x64, 0x00, 0x28, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x28, 0x01, 0x00, 0x02,
      0x68, 0xee,
    ]);
    const asc = new Uint8Array([0x11, 0x90]);

    function createStrictMediaSource() {
      const events = [];
      let haveMetadata = false;
      const sourceBuffers = [];
      const ms = {
        readyState: "open",
        sourceBuffers,
        events,
        addSourceBuffer(mime) {
          events.push({ op: "addSourceBuffer", mime });
          if (haveMetadata) {
            throw Object.assign(new Error("QuotaExceededError"), {
              name: "QuotaExceededError",
            });
          }
          const listeners = new Map();
          const sb = {
            mime,
            updating: false,
            appended: [],
            addEventListener(type, fn) {
              if (!listeners.has(type)) listeners.set(type, new Set());
              listeners.get(type).add(fn);
            },
            removeEventListener(type, fn) {
              listeners.get(type)?.delete(fn);
            },
            appendBuffer(bytes) {
              events.push({ op: "appendBuffer", mime, len: bytes.byteLength });
              haveMetadata = true;
              this.updating = true;
              this.appended.push(bytes);
              queueMicrotask(() => {
                this.updating = false;
                for (const fn of [...(listeners.get("updateend") || [])]) fn();
              });
            },
            abort() {
              this.updating = false;
            },
          };
          sourceBuffers.push(sb);
          return sb;
        },
      };
      return ms;
    }

    const FakeCtor = { isTypeSupported: () => true };

    const msDual = createStrictMediaSource();
    const appenderDual = createTsSegmentAppender({
      mediaSource: msDual,
      Ctor: FakeCtor,
    });
    await appenderDual.appendSegment({
      avcC,
      asc,
      sampleRate: 48000,
      channels: 2,
      videoSamples: [
        { dts: 900000, pts: 900000, cts: 0, duration: 1500, isKeyframe: true, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
      ],
      audioSamples: [
        { dts: 480000, dts90k: 900000, duration: 1024, data: new Uint8Array([0x21, 0x10]) },
      ],
    });
    assert.equal(msDual.sourceBuffers.length, 2);
    assert.equal(msDual.events[0].op, "addSourceBuffer");
    assert.equal(msDual.events[1].op, "addSourceBuffer");
    assert.equal(msDual.events[2].op, "appendBuffer");

    const msBuffered = createStrictMediaSource();
    const timelineBuffered = createTsTimeline();
    const appenderBuffered = createTsSegmentAppender({
      mediaSource: msBuffered,
      Ctor: FakeCtor,
      tsTimeline: timelineBuffered,
    });
    await appenderBuffered.appendSegment({
      avcC,
      asc: null,
      sampleRate: 48000,
      channels: 2,
      videoSamples: [
        { dts: 945000, pts: 945000, cts: 0, duration: 3000, isKeyframe: true, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
      ],
      audioSamples: [],
    });
    assert.equal(msBuffered.sourceBuffers.length, 0);

    await appenderBuffered.appendSegment({
      avcC,
      asc,
      sampleRate: 48000,
      channels: 2,
      videoSamples: [
        { dts: 948000, pts: 948000, cts: 0, duration: 3000, isKeyframe: false, data: new Uint8Array([0, 0, 0, 2, 0x41, 0x99]) },
      ],
      audioSamples: [
        { dts: 480000, dts90k: 900000, duration: 1024, data: new Uint8Array([0x21, 0x10]) },
      ],
    });
    assert.equal(msBuffered.sourceBuffers.length, 2);
    assert.equal(msBuffered.events[0].op, "addSourceBuffer");
    assert.equal(msBuffered.events[1].op, "addSourceBuffer");
    assert.equal(msBuffered.events[2].op, "appendBuffer");
    assert.equal(msBuffered.sourceBuffers[0].appended.length, 3);
    assert.equal(msBuffered.sourceBuffers[1].appended.length, 2);

    const msDegrade = createStrictMediaSource();
    const appenderDegrade = createTsSegmentAppender({
      mediaSource: msDegrade,
      Ctor: FakeCtor,
      maxPendingSegments: 2,
    });
    for (let i = 0; i < 2; i += 1) {
      await appenderDegrade.appendSegment({
        avcC,
        asc: null,
        sampleRate: 48000,
        channels: 2,
        videoSamples: [
          { dts: 900000 + i * 3000, pts: 900000 + i * 3000, cts: 0, duration: 3000, isKeyframe: i === 0, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
        ],
        audioSamples: [],
      });
    }
    assert.equal(msDegrade.sourceBuffers.length, 1);
    await appenderDegrade.appendSegment({
      avcC,
      asc,
      sampleRate: 48000,
      channels: 2,
      videoSamples: [
        { dts: 906000, pts: 906000, cts: 0, duration: 3000, isKeyframe: false, data: new Uint8Array([0, 0, 0, 2, 0x41, 0x99]) },
      ],
      audioSamples: [
        { dts: 483200, dts90k: 906000, duration: 1024, data: new Uint8Array([0x21, 0x10]) },
      ],
    });
    assert.equal(msDegrade.sourceBuffers.length, 1);
    assert.equal(msDegrade.sourceBuffers[0].appended.length, 4);
  });

  it("drops pre-anchor audio frames in appendSegment before building fMP4 media segment", async () => {
    const avcC = new Uint8Array([
      1, 0x64, 0x00, 0x28, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x28, 0x01, 0x00, 0x02,
      0x68, 0xee,
    ]);
    const asc = new Uint8Array([0x11, 0x90]);
    const sourceBuffers = [];
    const ms = {
      readyState: "open",
      addSourceBuffer(mime) {
        const listeners = new Map();
        const sb = {
          mime,
          updating: false,
          appended: [],
          addEventListener(type, fn) {
            if (!listeners.has(type)) listeners.set(type, new Set());
            listeners.get(type).add(fn);
          },
          removeEventListener(type, fn) {
            listeners.get(type)?.delete(fn);
          },
          appendBuffer(bytes) {
            this.updating = true;
            this.appended.push(bytes);
            queueMicrotask(() => {
              this.updating = false;
              for (const fn of [...(listeners.get("updateend") || [])]) fn();
            });
          },
          abort() {
            this.updating = false;
          },
        };
        sourceBuffers.push(sb);
        return sb;
      },
    };
    const timeline = createTsTimeline();
    timeline.establishAnchor({
      videoSamples: [{ dts: 945000, duration: 3000 }],
      sampleRate: 48000,
    });
    const appender = createTsSegmentAppender({
      mediaSource: ms,
      Ctor: { isTypeSupported: () => true },
      tsTimeline: timeline,
    });
    await appender.appendSegment({
      avcC,
      asc,
      sampleRate: 48000,
      channels: 2,
      videoSamples: [
        { dts: 945000, pts: 945000, cts: 0, duration: 3000, isKeyframe: true, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
      ],
      audioSamples: [
        { dts: 499952, dts90k: 941160, duration: 1024, data: new Uint8Array([0xaa, 0xaa]) },
        { dts: 500976, dts90k: 943080, duration: 1024, data: new Uint8Array([0xbb, 0xbb]) },
        { dts: 502000, dts90k: 945000, duration: 1024, data: new Uint8Array([0xcc, 0xcc, 0xcc]) },
      ],
    });
    assert.equal(sourceBuffers.length, 2);
    const audioFrag = sourceBuffers[1].appended[1];
    const boxes = parseTopLevelBoxes(audioFrag);
    const mdat = boxes.find((b) => b.type === "mdat");
    assert.ok(mdat);
    const payload = audioFrag.subarray(mdat.offset + 8, mdat.offset + mdat.size);
    assert.deepEqual([...payload], [0xcc, 0xcc, 0xcc]);
  });

  it("flushes short single-track pending segments on flush() and validates both codecs before addSourceBuffer", async () => {
    const avcC = new Uint8Array([
      1, 0x64, 0x00, 0x28, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x28, 0x01, 0x00, 0x02,
      0x68, 0xee,
    ]);
    const asc = new Uint8Array([0x11, 0x90]);
    const makeMs = () => {
      const sourceBuffers = [];
      return {
        readyState: "open",
        sourceBuffers,
        addSourceBuffer(mime) {
          const listeners = new Map();
          const sb = {
            mime,
            updating: false,
            appended: [],
            addEventListener(type, fn) {
              if (!listeners.has(type)) listeners.set(type, new Set());
              listeners.get(type).add(fn);
            },
            removeEventListener(type, fn) {
              listeners.get(type)?.delete(fn);
            },
            appendBuffer(bytes) {
              this.updating = true;
              this.appended.push(bytes);
              queueMicrotask(() => {
                this.updating = false;
                for (const fn of [...(listeners.get("updateend") || [])]) fn();
              });
            },
            abort() {
              this.updating = false;
            },
          };
          sourceBuffers.push(sb);
          return sb;
        },
      };
    };

    const msFlush = makeMs();
    const appenderFlush = createTsSegmentAppender({
      mediaSource: msFlush,
      Ctor: { isTypeSupported: () => true },
      maxPendingSegments: 3,
    });
    await appenderFlush.appendSegment({
      avcC,
      asc: null,
      sampleRate: 48000,
      channels: 2,
      videoSamples: [
        { dts: 900000, pts: 900000, cts: 0, duration: 3000, isKeyframe: true, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
      ],
      audioSamples: [],
    });
    assert.equal(msFlush.sourceBuffers.length, 0);
    await appenderFlush.flush();
    assert.equal(msFlush.sourceBuffers.length, 1);
    assert.equal(msFlush.sourceBuffers[0].appended.length, 2);

    const msUnsupported = makeMs();
    const appenderUnsupported = createTsSegmentAppender({
      mediaSource: msUnsupported,
      Ctor: { isTypeSupported: (mime) => mime.startsWith("video/") },
    });
    await assert.rejects(
      () =>
        appenderUnsupported.appendSegment({
          avcC,
          asc,
          sampleRate: 48000,
          channels: 2,
          videoSamples: [
            { dts: 900000, pts: 900000, cts: 0, duration: 3000, isKeyframe: true, data: new Uint8Array([0, 0, 0, 2, 0x65, 0x88]) },
          ],
          audioSamples: [
            { dts: 480000, dts90k: 900000, duration: 1024, data: new Uint8Array([0x21, 0x10]) },
          ],
        }),
      /Unsupported TS audio/,
    );
    assert.equal(msUnsupported.sourceBuffers.length, 0);
  });

  it("demuxMpegTsPackets inherits previous frame duration for the final 60fps video PES", () => {
    const makeTsPacket = (pid, pusi, payload) => {
      const pkt = new Uint8Array(188);
      pkt.fill(0xff);
      pkt[0] = 0x47;
      pkt[1] = (pusi ? 0x40 : 0) | ((pid >> 8) & 0x1f);
      pkt[2] = pid & 0xff;
      pkt[3] = 0x10;
      pkt.set(payload.subarray(0, Math.min(184, payload.byteLength)), 4);
      return pkt;
    };
    const patSection = new Uint8Array([
      0x00,
      0x00, 0xb0, 0x11, 0x00, 0x01, 0xc1, 0x00, 0x00,
      0x00, 0x00, 0xe0, 0x10,
      0x00, 0x01, 0xe1, 0x00,
      0, 0, 0, 0,
    ]);
    const pmtSection = new Uint8Array([
      0x00,
      0x02, 0xb0, 0x12, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe1, 0x01, 0xf0, 0x00,
      0x1b, 0xe1, 0x01, 0xf0, 0x00,
      0, 0, 0, 0,
    ]);
    const encodePts = (pts) =>
      new Uint8Array([
        0x21 | ((Math.floor(pts / 1073741824) & 0x07) << 1),
        (pts >>> 22) & 0xff,
        0x01 | (((pts >>> 15) & 0x7f) << 1),
        (pts >>> 7) & 0xff,
        0x01 | ((pts & 0x7f) << 1),
      ]);
    const keyframeNalu = new Uint8Array([
      0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28,
      0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80,
      0, 0, 0, 1, 0x65, 0x88, 0x84, 0x01,
    ]);
    const interNalu = new Uint8Array([0, 0, 0, 1, 0x41, 0x9a, 0x24, 0x01]);
    const makeVideoPes = (pts, nalu) =>
      concatBytes([
        new Uint8Array([0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5]),
        encodePts(pts),
        nalu,
      ]);

    const tsBytes = concatBytes([
      makeTsPacket(0x0000, true, patSection),
      makeTsPacket(0x0100, true, pmtSection),
      makeTsPacket(0x0101, true, makeVideoPes(90000, keyframeNalu)),
      makeTsPacket(0x0101, true, makeVideoPes(91500, interNalu)),
      makeTsPacket(0x0101, true, makeVideoPes(93000, interNalu)),
    ]);

    const demuxed = demuxMpegTsPackets(tsBytes);
    assert.equal(demuxed.videoSamples.length, 3);
    assert.deepEqual(
      demuxed.videoSamples.map((s) => s.duration),
      [1500, 1500, 1500],
    );
  });
});
