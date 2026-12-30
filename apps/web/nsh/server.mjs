#!/usr/bin/env node
import { createHash, createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { createReadStream, existsSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import http from "node:http";
import net from "node:net";
import path from "node:path";
import { Readable } from "node:stream";
import { fileURLToPath } from "node:url";
import { brotliDecompressSync, inflateSync } from "node:zlib";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

const BILI_USER_AGENT =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const TARGET_ORIGINS = Object.freeze({
  api: "https://api.bilibili.com",
  passport: "https://passport.bilibili.com",
  live: "https://api.live.bilibili.com",
  search: "https://s.search.bilibili.com",
  vc: "https://api.vc.bilibili.com",
  www: "https://www.bilibili.com",
  member: "https://member.bilibili.com",
  space: "https://space.bilibili.com",
});

const ALLOWED_API_HOSTS = new Set(
  Object.values(TARGET_ORIGINS).map((origin) => new URL(origin).hostname),
);

const ALLOWED_SHORTLINK_HOSTS = new Set(["b23.tv", "bili2233.cn"]);

const ALLOWED_MEDIA_SUFFIXES = Object.freeze([
  ".hdslb.com",
  ".biliimg.com",
  ".bilivideo.com",
  ".bilivideo.cn",
  ".bilivideo.net",
  ".akamaized.net",
  ".szbdyd.com",
  ".biliapi.net",
  ".mountaintoys.cn",
]);

const ALLOWED_MEDIA_PORT_SUFFIXES = Object.freeze([
  ".bilivideo.com",
  ".bilivideo.cn",
  ".bilivideo.net",
  ".akamaized.net",
  ".szbdyd.com",
  ".mountaintoys.cn",
]);

const ALLOWED_LIVE_CHAT_SUFFIXES = Object.freeze([
  ".chat.bilibili.com",
  ".live.bilibili.com",
]);

const MIXIN_KEY_ENC_TAB = [
  46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35,
  27, 43, 5, 49, 33, 9, 42, 19, 29, 28, 14, 39, 12, 38, 41, 13,
  37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4,
  22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
];

const DNS_LABEL_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const HASHED_ASSET_RE = /(?:[.-][0-9a-f]{8,})\.[a-z0-9]+$/i;
const WS_MAGIC_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

const WBI_CACHE_MAX_ENTRIES = 64;
const WBI_CACHE_TTL_MS = 30 * 60 * 1000;
const MAX_REDIRECT_HOPS = 5;
const MAX_BINARY_PROXY_BYTES = 12 * 1024 * 1024;
const MAX_M3U8_BYTES = 4 * 1024 * 1024;
const MAX_WS_FRAME_BYTES = 1024 * 1024;
const MAX_DECOMPRESSED_BYTES = 4 * 1024 * 1024;
const MAX_BILI_DECODE_DEPTH = 4;
const LIVE_HEARTBEAT_INTERVAL_MS = 30 * 1000;
const LIVE_CONNECT_TIMEOUT_MS = 8 * 1000;
const GATE_COOKIE_NAME = "giligili_gate";
const GATE_COOKIE_MAX_AGE = 2592000;
const GATE_RATE_LIMIT_WINDOW_MS = 5 * 60 * 1000;
const GATE_RATE_LIMIT_MAX_FAILURES = 10;
const GATE_RATE_LIMIT_MAX_IPS = 1024;

class HttpError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

function parseBoolEnv(val) {
  const normalized = String(val || "").trim().toLowerCase();
  return normalized === "1" || normalized === "true" || normalized === "yes";
}

function normalizeAllowedOrigin(raw) {
  const trimmed = String(raw || "").trim();
  if (!trimmed || trimmed === "*") return "";
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "";
    return parsed.origin;
  } catch {
    return "";
  }
}

export function parseArgs(argv = [], env = process.env) {
  const envPort = Number(env.PORT || 8787);
  const out = {
    host: env.HOST || "127.0.0.1",
    port: Number.isInteger(envPort) && envPort >= 0 && envPort <= 65535 ? envPort : 8787,
    distDir: path.resolve(__dirname, env.NSH_DIST_DIR || "dist"),
    demoMediaDir: path.resolve(__dirname, env.DEMO_MEDIA_DIR || "../../../website/media"),
    passcode: String(env.GILIGILI_PASSCODE || ""),
    allowPublic: parseBoolEnv(env.ALLOW_PUBLIC),
    trustProxy: parseBoolEnv(env.TRUST_PROXY),
    allowedOrigin: normalizeAllowedOrigin(env.ALLOWED_ORIGIN),
  };

  for (let i = 0; i < argv.length; i += 1) {
    const rawArg = String(argv[i] || "");
    const eq = rawArg.indexOf("=");
    const flag = eq >= 0 ? rawArg.slice(0, eq) : rawArg;
    const inlineVal = eq >= 0 ? rawArg.slice(eq + 1) : undefined;
    const nextVal = () => {
      if (inlineVal !== undefined) return inlineVal;
      if (i + 1 < argv.length) {
        i += 1;
        return argv[i];
      }
      return undefined;
    };

    if (flag === "--port") {
      const val = Number(nextVal());
      if (Number.isInteger(val) && val >= 0 && val <= 65535) {
        out.port = val;
      }
    } else if (flag === "--host") {
      const val = nextVal();
      if (val) out.host = val;
    } else if (flag === "--lan") {
      out.host = "0.0.0.0";
    } else if (flag === "--dist") {
      const val = nextVal();
      if (val) out.distDir = path.resolve(val);
    } else if (flag === "--demo-media") {
      const val = nextVal();
      if (val) out.demoMediaDir = path.resolve(val);
    } else if (flag === "--passcode") {
      const val = nextVal();
      if (val !== undefined) out.passcode = String(val);
    } else if (flag === "--allow-public") {
      out.allowPublic = inlineVal === undefined ? true : parseBoolEnv(inlineVal);
    } else if (flag === "--trust-proxy") {
      out.trustProxy = inlineVal === undefined ? true : parseBoolEnv(inlineVal);
    } else if (flag === "--allowed-origin") {
      const val = nextVal();
      if (val !== undefined) out.allowedOrigin = normalizeAllowedOrigin(val);
    }
  }
  return out;
}

function isLanIpv4Octets(a, b) {
  if (a === 127) return true;
  if (a === 10) return true;
  if (a === 172 && b >= 16 && b <= 31) return true;
  if (a === 192 && b === 168) return true;
  if (a === 169 && b === 254) return true;
  if (a === 100 && b >= 64 && b <= 127) return true;
  return false;
}

function parseIpv6Groups(ip) {
  const halves = ip.split("::");
  if (halves.length > 2) return null;

  const parseSide = (side) => {
    if (!side) return [];
    const parts = side.split(":");
    const groups = [];
    for (let i = 0; i < parts.length; i += 1) {
      const part = parts[i];
      if (part.includes(".")) {
        if (i !== parts.length - 1 || !net.isIPv4(part)) return null;
        const octets = part.split(".").map((n) => Number.parseInt(n, 10));
        groups.push((octets[0] << 8) | octets[1], (octets[2] << 8) | octets[3]);
      } else {
        const num = Number.parseInt(part, 16);
        if (!Number.isFinite(num) || num < 0 || num > 0xffff) return null;
        groups.push(num);
      }
    }
    return groups;
  };

  const left = parseSide(halves[0]);
  if (!left) return null;
  if (halves.length === 1) {
    return left.length === 8 ? left : null;
  }
  const right = parseSide(halves[1]);
  if (!right) return null;
  const missing = 8 - (left.length + right.length);
  if (missing < 1) return null;
  return [...left, ...new Array(missing).fill(0), ...right];
}

export function isLanAddress(rawAddr) {
  if (typeof rawAddr !== "string") return false;
  let addr = rawAddr.trim();
  if (!addr) return false;
  if (addr.startsWith("[") && addr.endsWith("]")) {
    addr = addr.slice(1, -1);
  }
  const zoneIdx = addr.indexOf("%");
  if (zoneIdx >= 0) {
    addr = addr.slice(0, zoneIdx);
  }
  addr = addr.toLowerCase();

  if (net.isIPv4(addr)) {
    const octets = addr.split(".").map((n) => Number.parseInt(n, 10));
    return isLanIpv4Octets(octets[0], octets[1]);
  }
  if (!net.isIPv6(addr)) {
    return false;
  }
  const groups = parseIpv6Groups(addr);
  if (!groups) return false;

  const isLoopback =
    groups[0] === 0 &&
    groups[1] === 0 &&
    groups[2] === 0 &&
    groups[3] === 0 &&
    groups[4] === 0 &&
    groups[5] === 0 &&
    groups[6] === 0 &&
    groups[7] === 1;
  if (isLoopback) return true;

  const isIpv4Mapped =
    groups[0] === 0 &&
    groups[1] === 0 &&
    groups[2] === 0 &&
    groups[3] === 0 &&
    groups[4] === 0 &&
    groups[5] === 0xffff;
  if (isIpv4Mapped) {
    return isLanIpv4Octets(groups[6] >> 8, groups[6] & 0xff);
  }

  if ((groups[0] & 0xfe00) === 0xfc00) return true;
  if ((groups[0] & 0xffc0) === 0xfe80) return true;
  return false;
}

function isStrictAsciiHostname(host) {
  if (typeof host !== "string") return false;
  if (!host || host.length > 253) return false;
  if (host.startsWith(".") || host.endsWith(".")) return false;
  const lower = host.toLowerCase();
  if (net.isIP(lower) !== 0) return false;
  const labels = lower.split(".");
  if (labels.length < 2) return false;
  for (const label of labels) {
    if (!DNS_LABEL_RE.test(label)) return false;
  }
  return true;
}

export function isAllowedMediaHost(host) {
  if (!isStrictAsciiHostname(host)) return false;
  const lower = host.toLowerCase();
  return ALLOWED_MEDIA_SUFFIXES.some(
    (suffix) => lower.length > suffix.length && lower.endsWith(suffix),
  );
}

export function isAllowedMediaAuthority(authority) {
  if (typeof authority !== "string" || !authority) return false;
  const colon = authority.indexOf(":");
  if (colon < 0) {
    return isAllowedMediaHost(authority);
  }
  if (authority.indexOf(":", colon + 1) >= 0) return false;
  const host = authority.slice(0, colon);
  const portStr = authority.slice(colon + 1);
  if (!/^\d{1,5}$/.test(portStr)) return false;
  const port = Number(portStr);
  if (!isAllowedLiveChatPort(port)) return false;
  if (!isStrictAsciiHostname(host)) return false;
  const lower = host.toLowerCase();
  return ALLOWED_MEDIA_PORT_SUFFIXES.some(
    (suffix) => lower.length > suffix.length && lower.endsWith(suffix),
  );
}

function isAllowedLiveChatHost(host) {
  if (!isStrictAsciiHostname(host)) return false;
  const lower = host.toLowerCase();
  return ALLOWED_LIVE_CHAT_SUFFIXES.some(
    (suffix) => lower.length > suffix.length && lower.endsWith(suffix),
  );
}

function isAllowedLiveChatPort(port) {
  return Number.isInteger(port) && (port === 443 || (port >= 1024 && port <= 65535));
}

function isAllowedShortlinkDestHost(host) {
  if (!isStrictAsciiHostname(host)) return false;
  const lower = host.toLowerCase();
  return (
    lower === "bilibili.com" ||
    lower.endsWith(".bilibili.com") ||
    lower === "b23.tv" ||
    lower.endsWith(".b23.tv") ||
    lower === "bili2233.cn" ||
    lower.endsWith(".bili2233.cn")
  );
}

function hasControlChars(str) {
  for (let i = 0; i < str.length; i += 1) {
    const code = str.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

function validateProxyPath(rawPath) {
  if (typeof rawPath !== "string" || !rawPath) return false;
  if (!rawPath.startsWith("/") || rawPath.startsWith("//") || rawPath.startsWith("/\\")) {
    return false;
  }
  if (hasControlChars(rawPath)) return false;
  const qIdx = rawPath.indexOf("?");
  const hIdx = rawPath.indexOf("#");
  let endPath = rawPath.length;
  if (qIdx >= 0 && qIdx < endPath) endPath = qIdx;
  if (hIdx >= 0 && hIdx < endPath) endPath = hIdx;
  const pathPart = rawPath.slice(0, endPath);
  if (pathPart.includes("@") || pathPart.includes("\\")) return false;

  const segments = pathPart.split("/");
  for (const seg of segments) {
    if (seg === "..") return false;
    let decoded;
    try {
      decoded = decodeURIComponent(seg);
    } catch {
      return false;
    }
    if (decoded === ".." || decoded.includes("/") || decoded.includes("\\")) {
      return false;
    }
  }
  return true;
}

function extractKeyStem(url) {
  const str = String(url || "");
  const slash = str.lastIndexOf("/");
  const file = slash >= 0 ? str.slice(slash + 1) : str;
  const dot = file.indexOf(".");
  return dot >= 0 ? file.slice(0, dot) : file;
}

function computeMixinKey(raw) {
  let out = "";
  for (let i = 0; i < 32; i += 1) {
    const idx = MIXIN_KEY_ENC_TAB[i];
    if (idx < raw.length) {
      out += raw[idx];
    }
  }
  return out;
}

function extractSessdataFingerprint(cookieHeader) {
  if (typeof cookieHeader !== "string" || !cookieHeader) return "anon";
  for (const pair of cookieHeader.split(";")) {
    const trimmed = pair.trim();
    const eq = trimmed.indexOf("=");
    if (eq <= 0) continue;
    if (trimmed.slice(0, eq).trim() === "SESSDATA") {
      const value = trimmed.slice(eq + 1).trim();
      if (value) {
        return createHash("sha256").update(value).digest("hex");
      }
    }
  }
  return "anon";
}

function createWbiCache(maxEntries = WBI_CACHE_MAX_ENTRIES, ttlMs = WBI_CACHE_TTL_MS) {
  const store = new Map();
  return {
    get(key, now = Date.now()) {
      const entry = store.get(key);
      if (!entry) return null;
      if (now >= entry.expiresAt) {
        store.delete(key);
        return null;
      }
      store.delete(key);
      store.set(key, entry);
      return entry.mixinKey;
    },
    set(key, mixinKey, now = Date.now()) {
      store.delete(key);
      while (store.size >= maxEntries) {
        const oldest = store.keys().next().value;
        store.delete(oldest);
      }
      store.set(key, { mixinKey, expiresAt: now + ttlMs });
    },
    delete(key) {
      store.delete(key);
    },
  };
}

function signWbiPath(pathAndQuery, mixinKey) {
  const parsed = new URL(pathAndQuery, "https://api.bilibili.com");
  const entries = [];
  for (const [k, v] of parsed.searchParams.entries()) {
    if (k !== "w_rid" && k !== "wts") {
      entries.push([k, String(v).replace(/[!'()*]/g, "")]);
    }
  }
  const wts = String(Math.floor(Date.now() / 1000));
  entries.push(["wts", wts]);
  entries.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  const query = entries
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
    .join("&");
  const wRid = createHash("md5").update(query + mixinKey).digest("hex");
  return `${parsed.pathname}?${query}&w_rid=${wRid}`;
}

function decodeXmlEntities(str) {
  return str.replace(
    /&(?:#x([0-9a-fA-F]+)|#([0-9]+)|(quot|apos|lt|gt|amp));/g,
    (full, hex, dec, named) => {
      if (hex) {
        const cp = Number.parseInt(hex, 16);
        return cp >= 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : full;
      }
      if (dec) {
        const cp = Number.parseInt(dec, 10);
        return cp >= 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : full;
      }
      switch (named) {
        case "quot":
          return '"';
        case "apos":
          return "'";
        case "lt":
          return "<";
        case "gt":
          return ">";
        case "amp":
          return "&";
        default:
          return full;
      }
    },
  );
}

export function convertDanmakuXmlToJson(xml) {
  const src = String(xml || "");
  const items = [];
  const re = /<d\b[^>]*\bp=["']([^"']+)["'][^>]*>([\s\S]*?)<\/d>/gi;
  let match = re.exec(src);
  while (match) {
    const parts = match[1].split(",");
    if (parts.length >= 8) {
      const time = Number.parseFloat(parts[0]);
      const mode = Number.parseInt(parts[1], 10);
      const size = Number.parseInt(parts[2], 10);
      const color = Number.parseInt(parts[3], 10);
      const sentAt = Number.parseInt(parts[4], 10);
      const pool = Number.parseInt(parts[5], 10);
      items.push({
        time: Number.isFinite(time) ? time : 0,
        mode: Number.isFinite(mode) ? mode : 1,
        size: Number.isFinite(size) ? size : 25,
        color: Number.isFinite(color) ? color : 0xffffff,
        sentAt: Number.isFinite(sentAt) ? sentAt : 0,
        pool: Number.isFinite(pool) ? pool : 0,
        senderHash: parts[6] || "",
        id: parts[7] || "0",
        text: decodeXmlEntities(match[2]),
      });
    }
    match = re.exec(src);
  }
  return JSON.stringify({ code: 0, message: "0", data: items });
}

function appendRefParam(search, ref) {
  if (!ref) return search || "";
  const encoded = `__ref=${encodeURIComponent(ref)}`;
  if (!search || search === "?") return `?${encoded}`;
  const raw = search.startsWith("?") ? search.slice(1) : search;
  for (const part of raw.split("&")) {
    const eq = part.indexOf("=");
    const key = eq >= 0 ? part.slice(0, eq) : part;
    if (key === "__ref") return search;
  }
  return `${search}&${encoded}`;
}

function stripRefParam(search) {
  if (!search || search === "?") return { search: "", ref: "" };
  const raw = search.startsWith("?") ? search.slice(1) : search;
  const kept = [];
  let ref = "";
  for (const part of raw.split("&")) {
    if (!part) continue;
    const eq = part.indexOf("=");
    const key = eq >= 0 ? part.slice(0, eq) : part;
    if (key === "__ref") {
      try {
        ref = eq >= 0 ? decodeURIComponent(part.slice(eq + 1)) : "";
      } catch {
        ref = "";
      }
    } else {
      kept.push(part);
    }
  }
  return {
    search: kept.length > 0 ? `?${kept.join("&")}` : "",
    ref,
  };
}

function rewriteSingleM3u8Uri(rawUri, baseUrl, ref, mediaPrefix) {
  const uri = rawUri.trim();
  if (!uri || hasControlChars(uri)) return null;

  const isProtocolRelative = uri.startsWith("//");
  const isAbsolute = isProtocolRelative || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(uri);

  if (isAbsolute) {
    let parsed;
    try {
      parsed = new URL(isProtocolRelative ? `https:${uri}` : uri);
    } catch {
      return null;
    }
    const authority = parsed.port
      ? `${parsed.hostname.toLowerCase()}:${parsed.port}`
      : parsed.hostname.toLowerCase();
    if (
      (parsed.protocol !== "https:" && parsed.protocol !== "http:") ||
      parsed.username ||
      parsed.password ||
      !isAllowedMediaAuthority(authority) ||
      !validateProxyPath(parsed.pathname)
    ) {
      return null;
    }
    const cleaned = stripRefParam(parsed.search);
    const effectiveRef = ref || cleaned.ref;
    return `${mediaPrefix}/${authority}${parsed.pathname}${appendRefParam(cleaned.search, effectiveRef)}`;
  }

  if (baseUrl) {
    let resolved;
    try {
      resolved = new URL(uri, baseUrl);
    } catch {
      return null;
    }
    const authority = resolved.port
      ? `${resolved.hostname.toLowerCase()}:${resolved.port}`
      : resolved.hostname.toLowerCase();
    if (
      (resolved.protocol !== "https:" && resolved.protocol !== "http:") ||
      resolved.username ||
      resolved.password ||
      !isAllowedMediaAuthority(authority) ||
      !validateProxyPath(resolved.pathname)
    ) {
      return null;
    }
    const cleaned = stripRefParam(resolved.search);
    const effectiveRef = ref || cleaned.ref;
    return `${mediaPrefix}/${authority}${resolved.pathname}${appendRefParam(cleaned.search, effectiveRef)}`;
  }

  const qIdx = uri.indexOf("?");
  const pathPart = qIdx >= 0 ? uri.slice(0, qIdx) : uri;
  const searchPart = qIdx >= 0 ? uri.slice(qIdx) : "";
  if (pathPart.includes("\\") || pathPart.split("/").includes("..")) {
    return null;
  }
  const cleaned = stripRefParam(searchPart);
  const effectiveRef = ref || cleaned.ref;
  return `${pathPart}${appendRefParam(cleaned.search, effectiveRef)}`;
}

export function rewriteM3u8(content, options = {}) {
  const opts = typeof options === "string" ? { baseUrl: options } : options || {};
  const baseUrl = opts.baseUrl || "";
  const ref = opts.ref || "";
  const mediaPrefix = String(opts.mediaPrefix || "/bili-media").replace(/\/+$/, "");

  const inputLines = String(content || "").split(/\r?\n/);
  const outputLines = [];
  const pendingTags = [];

  for (const rawLine of inputLines) {
    const trimmed = rawLine.trim();
    if (!trimmed) {
      if (pendingTags.length > 0) {
        outputLines.push(...pendingTags);
        pendingTags.length = 0;
      }
      outputLines.push("");
      continue;
    }

    if (trimmed.startsWith("#")) {
      if (
        trimmed.startsWith("#EXTINF:") ||
        trimmed.startsWith("#EXT-X-STREAM-INF:") ||
        trimmed.startsWith("#EXT-X-BYTERANGE:")
      ) {
        pendingTags.push(trimmed);
        continue;
      }

      if (pendingTags.length > 0) {
        outputLines.push(...pendingTags);
        pendingTags.length = 0;
      }

      if (/\bURI="([^"]+)"/.test(trimmed)) {
        let valid = true;
        const rewritten = trimmed.replace(/\bURI="([^"]+)"/g, (_match, uriVal) => {
          const next = rewriteSingleM3u8Uri(uriVal, baseUrl, ref, mediaPrefix);
          if (!next) {
            valid = false;
            return "";
          }
          return `URI="${next}"`;
        });
        if (valid) {
          outputLines.push(rewritten);
        }
        continue;
      }

      outputLines.push(trimmed);
      continue;
    }

    const rewrittenUri = rewriteSingleM3u8Uri(trimmed, baseUrl, ref, mediaPrefix);
    if (rewrittenUri) {
      if (pendingTags.length > 0) {
        outputLines.push(...pendingTags);
        pendingTags.length = 0;
      }
      outputLines.push(rewrittenUri);
    } else {
      pendingTags.length = 0;
    }
  }

  return outputLines.join("\n");
}

export function encodeBiliLivePacket(op, body, protover = 1, seq = 1) {
  let bodyBuf;
  if (Buffer.isBuffer(body)) {
    bodyBuf = body;
  } else if (body instanceof Uint8Array) {
    bodyBuf = Buffer.from(body);
  } else if (typeof body === "string") {
    bodyBuf = Buffer.from(body, "utf8");
  } else if (body != null) {
    bodyBuf = Buffer.from(JSON.stringify(body), "utf8");
  } else {
    bodyBuf = Buffer.alloc(0);
  }
  const header = Buffer.allocUnsafe(16);
  header.writeUInt32BE(16 + bodyBuf.length, 0);
  header.writeUInt16BE(16, 4);
  header.writeUInt16BE(protover, 6);
  header.writeUInt32BE(op, 8);
  header.writeUInt32BE(seq, 12);
  return Buffer.concat([header, bodyBuf]);
}

export function decodeBiliLivePackets(input, depth = 0) {
  if (depth > MAX_BILI_DECODE_DEPTH) {
    throw new Error("数据包嵌套层数超出限制");
  }
  const buf = Buffer.isBuffer(input)
    ? input
    : input instanceof ArrayBuffer
      ? Buffer.from(input)
      : Buffer.from(input.buffer, input.byteOffset, input.byteLength);

  const events = [];
  let offset = 0;

  while (offset + 16 <= buf.length) {
    const packetLen = buf.readUInt32BE(offset);
    const headerLen = buf.readUInt16BE(offset + 4);
    const protover = buf.readUInt16BE(offset + 6);
    const op = buf.readUInt32BE(offset + 8);
    if (headerLen < 16 || packetLen < headerLen || offset + packetLen > buf.length) {
      break;
    }
    const body = buf.subarray(offset + headerLen, offset + packetLen);
    offset += packetLen;

    if (op === 8) {
      let authCode = 0;
      if (body.length > 0) {
        try {
          const parsed = JSON.parse(body.toString("utf8"));
          if (typeof parsed?.code === "number") authCode = parsed.code;
        } catch {}
      }
      if (authCode === 0) {
        events.push({ type: "connected" });
      } else {
        events.push({ type: "error", code: authCode, message: "直播弹幕鉴权失败" });
      }
    } else if (op === 3) {
      if (body.length >= 4) {
        events.push({ type: "popularity", count: body.readUInt32BE(0) });
      }
    } else if (op === 5) {
      if (protover === 0 || protover === 1) {
        try {
          const payload = JSON.parse(body.toString("utf8"));
          events.push({ type: "event", payload });
        } catch {}
      } else if (protover === 2) {
        const inflated = inflateSync(body, { maxOutputLength: MAX_DECOMPRESSED_BYTES });
        events.push(...decodeBiliLivePackets(inflated, depth + 1));
      } else if (protover === 3) {
        const decompressed = brotliDecompressSync(body, {
          maxOutputLength: MAX_DECOMPRESSED_BYTES,
        });
        events.push(...decodeBiliLivePackets(decompressed, depth + 1));
      }
    }
  }
  return events;
}

function deriveGateKey(passcode) {
  if (!passcode) return null;
  return createHmac("sha256", "giligili-nsh-web-gate-v1").update(passcode).digest();
}

function verifyPasscodeConstantTime(input, expected) {
  if (typeof input !== "string" || typeof expected !== "string" || !expected) return false;
  const a = createHash("sha256").update(input).digest();
  const b = createHash("sha256").update(expected).digest();
  return timingSafeEqual(a, b);
}

function signGateToken(gateKey, nowSec = Math.floor(Date.now() / 1000)) {
  const exp = nowSec + GATE_COOKIE_MAX_AGE;
  const nonce = randomBytes(12).toString("hex");
  const payload = `v1.${exp}.${nonce}`;
  const sig = createHmac("sha256", gateKey).update(payload).digest("base64url");
  return `${payload}.${sig}`;
}

function verifyGateToken(token, gateKey, nowSec = Math.floor(Date.now() / 1000)) {
  if (!token || !gateKey || typeof token !== "string") return false;
  const parts = token.split(".");
  if (parts.length !== 4 || parts[0] !== "v1") return false;
  const exp = Number.parseInt(parts[1], 10);
  if (!Number.isFinite(exp) || exp <= nowSec || !parts[2] || !parts[3]) return false;
  const payload = `${parts[0]}.${parts[1]}.${parts[2]}`;
  const expectedSig = createHmac("sha256", gateKey).update(payload).digest();
  let providedSig;
  try {
    providedSig = Buffer.from(parts[3], "base64url");
  } catch {
    return false;
  }
  if (providedSig.length !== expectedSig.length) return false;
  return timingSafeEqual(expectedSig, providedSig);
}

function parseCookies(headerValue) {
  const out = {};
  if (typeof headerValue !== "string" || !headerValue) return out;
  for (const part of headerValue.split(";")) {
    const idx = part.indexOf("=");
    if (idx <= 0) continue;
    const key = part.slice(0, idx).trim();
    const val = part.slice(idx + 1).trim();
    if (key) out[key] = val;
  }
  return out;
}

function hasValidGateCookie(req, gateKey) {
  if (!gateKey) return true;
  const cookies = parseCookies(req.headers.cookie);
  return verifyGateToken(cookies[GATE_COOKIE_NAME], gateKey);
}

function sanitizeNextPath(raw) {
  if (typeof raw !== "string") return "/";
  const trimmed = raw.trim();
  if (
    !trimmed.startsWith("/") ||
    trimmed.startsWith("//") ||
    trimmed.startsWith("/\\") ||
    hasControlChars(trimmed) ||
    trimmed.includes("\\")
  ) {
    return "/";
  }
  try {
    const parsed = new URL(trimmed, "http://localhost");
    if (parsed.origin !== "http://localhost") return "/";
    if (parsed.pathname === "/_gate" || parsed.pathname.startsWith("/_gate/")) return "/";
    return `${parsed.pathname}${parsed.search}`;
  } catch {
    return "/";
  }
}

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderGatePage(nextPath, errorMessage = "") {
  const safeNext = escapeHtml(sanitizeNextPath(nextPath));
  const errHtml = errorMessage
    ? `<p class="err" role="alert">${escapeHtml(errorMessage)}</p>`
    : "";
  return `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
  <meta name="color-scheme" content="dark light">
  <title>GiliGili 访问验证</title>
  <style>
    :root {
      color-scheme: dark light;
      --bg: #0f1115;
      --card: #171a21;
      --border: #2a2f3a;
      --fg: #f3f4f6;
      --muted: #9ca3af;
      --accent: #fb7299;
      --accent-hover: #f25d8e;
      --err: #f87171;
      --input-bg: #101318;
    }
    @media (prefers-color-scheme: light) {
      :root {
        --bg: #f6f7f9;
        --card: #ffffff;
        --border: #e5e7eb;
        --fg: #111827;
        --muted: #6b7280;
        --input-bg: #f9fafb;
        --err: #dc2626;
      }
    }
    * { box-sizing: border-box; }
    html, body {
      margin: 0;
      min-height: 100%;
      background: var(--bg);
      color: var(--fg);
      font-family: Inter, -apple-system, BlinkMacSystemFont, "PingFang SC", "Noto Sans CJK SC", "Microsoft YaHei", sans-serif;
      display: grid;
      place-items: center;
      padding: 20px;
    }
    main {
      width: 100%;
      max-width: 360px;
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 14px;
      padding: 24px;
    }
    h1 {
      margin: 0 0 6px;
      font-size: 20px;
      font-weight: 600;
    }
    p.sub {
      margin: 0 0 18px;
      font-size: 13px;
      color: var(--muted);
    }
    form { display: grid; gap: 12px; }
    input[type="password"] {
      width: 100%;
      padding: 10px 12px;
      font-size: 15px;
      border-radius: 8px;
      border: 1px solid var(--border);
      background: var(--input-bg);
      color: var(--fg);
      outline: none;
    }
    input[type="password"]:focus { border-color: var(--accent); }
    button {
      padding: 10px 14px;
      font-size: 15px;
      font-weight: 600;
      border: 0;
      border-radius: 8px;
      background: var(--accent);
      color: #fff;
      cursor: pointer;
    }
    button:hover { background: var(--accent-hover); }
    p.err {
      margin: 0 0 12px;
      font-size: 13px;
      color: var(--err);
    }
  </style>
</head>
<body>
  <main>
    <h1>GiliGili 访问验证</h1>
    <p class="sub">请输入家庭访问口令以继续浏览。</p>
    ${errHtml}
    <form method="post" action="/_gate/login">
      <input type="hidden" name="next" value="${safeNext}">
      <input type="password" name="passcode" placeholder="输入访问口令" autocomplete="current-password" required autofocus>
      <button type="submit">进入</button>
    </form>
  </main>
</body>
</html>`;
}

function getClientIp(req, trustProxy) {
  if (trustProxy) {
    const xff = req.headers["x-forwarded-for"];
    if (typeof xff === "string" && xff.trim()) {
      const first = xff.split(",")[0].trim();
      if (first) return first;
    }
  }
  return req.socket?.remoteAddress || "";
}

function isRequestSecure(req, trustProxy) {
  if (req.socket?.encrypted) return true;
  if (trustProxy) {
    const proto = String(req.headers["x-forwarded-proto"] || "").split(",")[0].trim().toLowerCase();
    if (proto === "https") return true;
  }
  return false;
}

function normalizeHostForProtocol(hostHeader, protocol) {
  const host = String(hostHeader || "").trim().toLowerCase();
  if (!host) return "";
  if (protocol === "http:" && host.endsWith(":80")) return host.slice(0, -3);
  if (protocol === "https:" && host.endsWith(":443")) return host.slice(0, -4);
  return host;
}

function originMatchesRequestHost(origin, req) {
  if (typeof origin !== "string" || !origin) return false;
  let parsed;
  try {
    parsed = new URL(origin);
  } catch {
    return false;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
  const reqHost = normalizeHostForProtocol(req.headers.host, parsed.protocol);
  if (!reqHost) return false;
  return parsed.host.toLowerCase() === reqHost;
}

function isAllowedRequestOrigin(req, allowedOrigin) {
  const origin = typeof req.headers.origin === "string" ? req.headers.origin.trim() : "";
  const secFetchSite = String(req.headers["sec-fetch-site"] || "").trim().toLowerCase();
  const matchesConfigured = Boolean(allowedOrigin) && origin === allowedOrigin;

  if (origin) {
    if (!originMatchesRequestHost(origin, req) && !matchesConfigured) {
      return false;
    }
  }
  if (secFetchSite === "cross-site" && !matchesConfigured) {
    return false;
  }
  return true;
}

function applyCorsHeaders(req, res, allowedOrigin) {
  const origin = typeof req.headers.origin === "string" ? req.headers.origin.trim() : "";
  res.setHeader("Vary", "Origin");
  if (allowedOrigin && origin === allowedOrigin) {
    res.setHeader("Access-Control-Allow-Origin", allowedOrigin);
    res.setHeader("Access-Control-Allow-Credentials", "true");
    res.setHeader("Access-Control-Allow-Methods", "GET, HEAD, POST, OPTIONS");
    res.setHeader("Access-Control-Allow-Headers", "Content-Type, Range, X-Bili-Ref");
    res.setHeader("Access-Control-Expose-Headers", "Content-Length, Content-Range, Accept-Ranges");
  }
}

function mimeForExt(filePath) {
  const ext = path.extname(filePath).toLowerCase();
  switch (ext) {
    case ".html":
      return "text/html; charset=utf-8";
    case ".js":
    case ".mjs":
      return "text/javascript; charset=utf-8";
    case ".css":
      return "text/css; charset=utf-8";
    case ".wasm":
      return "application/wasm";
    case ".json":
    case ".map":
      return "application/json; charset=utf-8";
    case ".webp":
      return "image/webp";
    case ".png":
      return "image/png";
    case ".jpg":
    case ".jpeg":
      return "image/jpeg";
    case ".gif":
      return "image/gif";
    case ".svg":
      return "image/svg+xml";
    case ".ico":
      return "image/x-icon";
    case ".mp4":
      return "video/mp4";
    case ".m4s":
      return "video/iso.segment";
    case ".m3u8":
      return "application/vnd.apple.mpegurl; charset=utf-8";
    case ".ts":
      return "video/mp2t";
    case ".woff2":
      return "font/woff2";
    case ".woff":
      return "font/woff";
    case ".ttf":
      return "font/ttf";
    case ".txt":
      return "text/plain; charset=utf-8";
    default:
      return "application/octet-stream";
  }
}

function cacheControlForStatic(filePath, gated) {
  const ext = path.extname(filePath).toLowerCase();
  const base = path.basename(filePath);
  if (ext !== ".html" && HASHED_ASSET_RE.test(base)) {
    return gated ? "private, max-age=31536000, immutable" : "public, max-age=31536000, immutable";
  }
  return "no-cache";
}

function safeResolveUnder(baseDir, relPath) {
  let decoded;
  try {
    decoded = decodeURIComponent(relPath).replace(/^\/+/, "");
  } catch {
    return null;
  }
  if (decoded.includes("\0") || decoded.includes("\\")) return null;
  const normalizedBase = path.resolve(baseDir);
  const resolved = path.resolve(normalizedBase, decoded);
  if (resolved !== normalizedBase && !resolved.startsWith(normalizedBase + path.sep)) {
    return null;
  }
  return resolved;
}

function serveFileWithRange(req, res, filePath, gated) {
  if (!existsSync(filePath)) {
    res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8" });
    res.end("Not Found");
    return;
  }
  const st = statSync(filePath);
  if (!st.isFile()) {
    res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8" });
    res.end("Not Found");
    return;
  }

  const total = st.size;
  const contentType = mimeForExt(filePath);
  const cacheControl = cacheControlForStatic(filePath, gated);
  const rangeHeader = req.headers.range;

  if (rangeHeader && rangeHeader.startsWith("bytes=")) {
    if (total === 0) {
      res.writeHead(416, {
        "Content-Range": "bytes */0",
        "Accept-Ranges": "bytes",
      });
      res.end();
      return;
    }
    const [startStr, endStr] = rangeHeader.slice(6).split("-");
    let start = startStr ? Number.parseInt(startStr, 10) : 0;
    let end = endStr ? Number.parseInt(endStr, 10) : total - 1;
    if (!startStr && endStr) {
      const suffix = Number.parseInt(endStr, 10);
      start = Math.max(0, total - suffix);
      end = total - 1;
    }
    if (
      !Number.isFinite(start) ||
      !Number.isFinite(end) ||
      start < 0 ||
      start >= total ||
      end < start
    ) {
      res.writeHead(416, {
        "Content-Range": `bytes */${total}`,
        "Accept-Ranges": "bytes",
      });
      res.end();
      return;
    }
    end = Math.min(end, total - 1);
    const chunkLen = end - start + 1;
    res.writeHead(206, {
      "Content-Type": contentType,
      "Content-Length": String(chunkLen),
      "Content-Range": `bytes ${start}-${end}/${total}`,
      "Accept-Ranges": "bytes",
      "Cache-Control": cacheControl,
    });
    if (req.method === "HEAD") {
      res.end();
      return;
    }
    const stream = createReadStream(filePath, { start, end });
    stream.on("error", () => {
      if (!res.writableEnded) res.end();
    });
    stream.pipe(res);
    return;
  }

  res.writeHead(200, {
    "Content-Type": contentType,
    "Content-Length": String(total),
    "Accept-Ranges": "bytes",
    "Cache-Control": cacheControl,
  });
  if (req.method === "HEAD") {
    res.end();
    return;
  }
  const stream = createReadStream(filePath);
  stream.on("error", () => {
    if (!res.writableEnded) res.end();
  });
  stream.pipe(res);
}

function extractSetCookiePairs(headers) {
  const rawList = typeof headers.getSetCookie === "function" ? headers.getSetCookie() : [];
  const pairs = [];
  for (const line of rawList) {
    const first = String(line).split(";")[0]?.trim();
    if (first && first.includes("=")) {
      pairs.push(first);
    }
  }
  return pairs.length > 0 ? pairs.join("; ") : undefined;
}

async function readRequestBody(req, maxBytes = 2 * 1024 * 1024) {
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > maxBytes) {
      throw new HttpError(413, "请求体超出大小限制");
    }
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

async function readResponseBufferLimited(upstreamRes, maxBytes) {
  if (!upstreamRes.body) {
    return Buffer.alloc(0);
  }
  const reader = upstreamRes.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel().catch(() => {});
        throw new HttpError(413, "资源体积超出代理限制");
      }
      chunks.push(Buffer.from(value.buffer, value.byteOffset, value.byteLength));
    }
  } finally {
    reader.releaseLock();
  }
  return Buffer.concat(chunks);
}

function safeReferer(raw, defaultReferer = "https://www.bilibili.com/") {
  if (typeof raw !== "string" || !raw.trim()) {
    return defaultReferer;
  }
  try {
    const parsed = new URL(raw);
    const host = parsed.hostname.toLowerCase();
    if (
      parsed.protocol === "https:" &&
      !parsed.port &&
      !parsed.username &&
      !parsed.password &&
      isStrictAsciiHostname(host) &&
      (host === "bilibili.com" || host.endsWith(".bilibili.com"))
    ) {
      return parsed.href;
    }
  } catch {}
  return defaultReferer;
}

function isRedirectStatus(status) {
  return status === 301 || status === 302 || status === 303 || status === 307 || status === 308;
}

async function fetchWithValidatedRedirects(
  fetchImpl,
  initialUrl,
  init,
  validateUrl,
  allowValidatedPort = false,
) {
  let currentUrl = initialUrl;
  let currentInit = { ...init, redirect: "manual" };

  for (let hop = 0; hop <= MAX_REDIRECT_HOPS; hop += 1) {
    const res = await fetchImpl(currentUrl, currentInit);
    if (!isRedirectStatus(res.status)) {
      return { res, finalUrl: currentUrl };
    }
    const location = res.headers.get("location");
    if (!location) {
      return { res, finalUrl: currentUrl };
    }
    await res.body?.cancel?.().catch(() => {});
    if (hop === MAX_REDIRECT_HOPS) {
      throw new HttpError(502, "重定向次数超过限制");
    }

    let nextUrl;
    try {
      nextUrl = new URL(location, currentUrl);
    } catch {
      throw new HttpError(403, "无效的重定向地址");
    }
    if (
      nextUrl.protocol !== "https:" ||
      (!allowValidatedPort && nextUrl.port) ||
      nextUrl.username ||
      nextUrl.password ||
      !validateUrl(nextUrl)
    ) {
      throw new HttpError(403, "重定向目标域名不在允许范围内");
    }

    const nextHeaders = { ...(currentInit.headers || {}) };
    let nextMethod = currentInit.method || "GET";
    let nextBody = currentInit.body;
    if (
      res.status === 303 ||
      ((res.status === 301 || res.status === 302) && nextMethod === "POST")
    ) {
      nextMethod = "GET";
      nextBody = undefined;
      delete nextHeaders["Content-Type"];
    }
    currentUrl = nextUrl.href;
    currentInit = {
      ...currentInit,
      method: nextMethod,
      headers: nextHeaders,
      body: nextBody,
      redirect: "manual",
    };
  }
  throw new HttpError(502, "重定向次数超过限制");
}

async function resolveShortlinkUrl(fetchImpl, initialUrl) {
  let currentUrl = initialUrl;

  for (let hop = 0; hop <= MAX_REDIRECT_HOPS; hop += 1) {
    const res = await fetchImpl(currentUrl, {
      method: "GET",
      headers: { "User-Agent": BILI_USER_AGENT },
      redirect: "manual",
    });
    await res.body?.cancel?.().catch(() => {});

    if (!isRedirectStatus(res.status)) {
      const parsed = new URL(currentUrl);
      if (parsed.protocol !== "https:" || !isAllowedShortlinkDestHost(parsed.hostname)) {
        throw new HttpError(403, "短链目标域名不在允许范围内");
      }
      return { status: res.status, url: parsed.href };
    }

    const location = res.headers.get("location");
    if (!location) {
      throw new HttpError(502, "短链缺少跳转目标");
    }
    if (hop === MAX_REDIRECT_HOPS) {
      throw new HttpError(502, "短链重定向次数超过限制");
    }

    let nextUrl;
    try {
      nextUrl = new URL(location, currentUrl);
    } catch {
      throw new HttpError(403, "无效的短链跳转地址");
    }
    if (
      nextUrl.protocol !== "https:" ||
      nextUrl.port ||
      nextUrl.username ||
      nextUrl.password ||
      !isAllowedShortlinkDestHost(nextUrl.hostname)
    ) {
      throw new HttpError(403, "短链目标域名不在允许范围内");
    }

    const nextHost = nextUrl.hostname.toLowerCase();
    if (!ALLOWED_SHORTLINK_HOSTS.has(nextHost)) {
      return { status: 200, url: nextUrl.href };
    }
    currentUrl = nextUrl.href;
  }
  throw new HttpError(502, "短链重定向次数超过限制");
}

function encodeWsFrame(opcode, payload) {
  const buf = Buffer.isBuffer(payload) ? payload : Buffer.from(payload || "");
  const len = buf.length;
  let header;
  if (len < 126) {
    header = Buffer.allocUnsafe(2);
    header[0] = 0x80 | (opcode & 0x0f);
    header[1] = len;
  } else if (len < 65536) {
    header = Buffer.allocUnsafe(4);
    header[0] = 0x80 | (opcode & 0x0f);
    header[1] = 126;
    header.writeUInt16BE(len, 2);
  } else {
    header = Buffer.allocUnsafe(10);
    header[0] = 0x80 | (opcode & 0x0f);
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(len), 2);
  }
  return Buffer.concat([header, buf]);
}

function attachWsPeer(socket, head, handlers) {
  let closed = false;
  let rxBuf = head && head.length > 0 ? Buffer.from(head) : Buffer.alloc(0);
  let fragOpcode = 0;
  let fragChunks = [];
  let fragBytes = 0;

  const sendFrame = (opcode, payload) => {
    if (closed || socket.destroyed || !socket.writable) return;
    socket.write(encodeWsFrame(opcode, payload));
  };

  const close = (code = 1000, reason = "") => {
    if (closed) return;
    closed = true;
    const reasonBuf = Buffer.from(String(reason || ""), "utf8").subarray(0, 123);
    const body = Buffer.allocUnsafe(2 + reasonBuf.length);
    body.writeUInt16BE(code, 0);
    reasonBuf.copy(body, 2);
    if (!socket.destroyed && socket.writable) {
      socket.write(encodeWsFrame(0x8, body));
      socket.end();
    }
    handlers.onClose?.();
  };

  const peer = {
    sendText(text) {
      sendFrame(0x1, Buffer.from(String(text), "utf8"));
    },
    sendJson(obj) {
      sendFrame(0x1, Buffer.from(JSON.stringify(obj), "utf8"));
    },
    close,
    isClosed() {
      return closed;
    },
  };

  const drain = () => {
    while (!closed && rxBuf.length >= 2) {
      const b0 = rxBuf[0];
      const b1 = rxBuf[1];
      const fin = (b0 & 0x80) !== 0;
      const rsv = b0 & 0x70;
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      if (rsv !== 0 || !masked) {
        close(1002, "protocol error");
        return;
      }

      let payloadLen = b1 & 0x7f;
      let offset = 2;
      if (payloadLen === 126) {
        if (rxBuf.length < 4) return;
        payloadLen = rxBuf.readUInt16BE(2);
        offset = 4;
      } else if (payloadLen === 127) {
        if (rxBuf.length < 10) return;
        const bigLen = rxBuf.readBigUInt64BE(2);
        if (bigLen > BigInt(MAX_WS_FRAME_BYTES)) {
          close(1009, "message too big");
          return;
        }
        payloadLen = Number(bigLen);
        offset = 10;
      }

      if (payloadLen > MAX_WS_FRAME_BYTES) {
        close(1009, "message too big");
        return;
      }
      if (opcode >= 0x8 && (!fin || payloadLen > 125)) {
        close(1002, "invalid control frame");
        return;
      }

      const frameTotal = offset + 4 + payloadLen;
      if (rxBuf.length < frameTotal) return;

      const maskKey = rxBuf.subarray(offset, offset + 4);
      const payload = Buffer.from(rxBuf.subarray(offset + 4, frameTotal));
      for (let i = 0; i < payload.length; i += 1) {
        payload[i] ^= maskKey[i & 3];
      }
      rxBuf = frameTotal < rxBuf.length ? rxBuf.subarray(frameTotal) : Buffer.alloc(0);

      if (opcode === 0x8) {
        close(1000, "");
        return;
      }
      if (opcode === 0x9) {
        sendFrame(0xa, payload);
        continue;
      }
      if (opcode === 0xa) {
        continue;
      }

      if (opcode === 0x0) {
        if (fragOpcode === 0) {
          close(1002, "unexpected continuation");
          return;
        }
        fragBytes += payload.length;
        if (fragBytes > MAX_WS_FRAME_BYTES) {
          close(1009, "message too big");
          return;
        }
        fragChunks.push(payload);
        if (fin) {
          const full = Buffer.concat(fragChunks);
          const msgOpcode = fragOpcode;
          fragOpcode = 0;
          fragChunks = [];
          fragBytes = 0;
          handlers.onMessage?.(msgOpcode, full, peer);
        }
      } else if (opcode === 0x1 || opcode === 0x2) {
        if (fragOpcode !== 0) {
          close(1002, "interleaved data frame");
          return;
        }
        if (fin) {
          handlers.onMessage?.(opcode, payload, peer);
        } else {
          fragOpcode = opcode;
          fragChunks = [payload];
          fragBytes = payload.length;
        }
      } else {
        close(1002, "unsupported opcode");
        return;
      }
    }
  };

  socket.on("data", (chunk) => {
    if (closed) return;
    if (rxBuf.length + chunk.length > MAX_WS_FRAME_BYTES + 64) {
      close(1009, "frame buffer exceeded");
      return;
    }
    rxBuf = rxBuf.length > 0 ? Buffer.concat([rxBuf, chunk]) : chunk;
    drain();
  });

  socket.on("close", () => {
    if (!closed) {
      closed = true;
      handlers.onClose?.();
    }
  });

  socket.on("error", () => {
    if (!closed) {
      closed = true;
      handlers.onClose?.();
    }
  });

  if (rxBuf.length > 0) {
    drain();
  }
  return peer;
}

function rejectUpgrade(socket, status, message) {
  if (!socket.destroyed && socket.writable) {
    socket.write(
      `HTTP/1.1 ${status} ${message}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n${message}`,
    );
  }
  socket.destroy();
}

function isApiStylePath(pathname) {
  return (
    pathname === "/bili-api" ||
    pathname.startsWith("/bili-api/") ||
    pathname === "/bili-media" ||
    pathname.startsWith("/bili-media/") ||
    pathname === "/bili-live" ||
    pathname.startsWith("/bili-live/") ||
    pathname === "/demo-media" ||
    pathname.startsWith("/demo-media/") ||
    pathname === "/_gate" ||
    pathname.startsWith("/_gate/") ||
    pathname === "/healthz"
  );
}

function shouldRedirectToGate(req, pathname) {
  if (req.method !== "GET" && req.method !== "HEAD") return false;
  if (isApiStylePath(pathname)) return false;
  const accept = String(req.headers.accept || "").toLowerCase();
  if (accept.includes("application/json") && !accept.includes("text/html")) {
    return false;
  }
  if (pathname === "/") return true;
  const lastSeg = pathname.split("/").filter(Boolean).pop() || "";
  const ext = path.extname(lastSeg).toLowerCase();
  return ext === "" || ext === ".html";
}

export function createCompanionServer(rawConfig = {}) {
  const config = {
    distDir: rawConfig.distDir || path.resolve(__dirname, "dist"),
    demoMediaDir: rawConfig.demoMediaDir || path.resolve(__dirname, "../../../website/media"),
    passcode: String(rawConfig.passcode || ""),
    allowPublic: Boolean(rawConfig.allowPublic),
    trustProxy: Boolean(rawConfig.trustProxy),
    allowedOrigin: normalizeAllowedOrigin(rawConfig.allowedOrigin),
    fetchImpl: rawConfig.fetchImpl || globalThis.fetch,
    WebSocketImpl: rawConfig.WebSocketImpl || globalThis.WebSocket,
    heartbeatIntervalMs: rawConfig.heartbeatIntervalMs || LIVE_HEARTBEAT_INTERVAL_MS,
    connectTimeoutMs: rawConfig.connectTimeoutMs || LIVE_CONNECT_TIMEOUT_MS,
  };

  const gateKey = deriveGateKey(config.passcode);
  const wbiCache = createWbiCache();
  const gateFailures = new Map();
  const activeWsCleanups = new Set();

  function recordGateFailure(ip, now = Date.now()) {
    const existing = gateFailures.get(ip);
    if (!existing || now - existing.windowStart >= GATE_RATE_LIMIT_WINDOW_MS) {
      if (gateFailures.size >= GATE_RATE_LIMIT_MAX_IPS) {
        const oldest = gateFailures.keys().next().value;
        gateFailures.delete(oldest);
      }
      gateFailures.set(ip, { count: 1, windowStart: now });
      return 1;
    }
    existing.count += 1;
    return existing.count;
  }

  function isGateRateLimited(ip, now = Date.now()) {
    const existing = gateFailures.get(ip);
    if (!existing) return false;
    if (now - existing.windowStart >= GATE_RATE_LIMIT_WINDOW_MS) {
      gateFailures.delete(ip);
      return false;
    }
    return existing.count >= GATE_RATE_LIMIT_MAX_FAILURES;
  }

  async function getWbiMixinKey(cookieHeader, forceRefresh = false) {
    const fingerprint = extractSessdataFingerprint(cookieHeader);
    if (!forceRefresh) {
      const cached = wbiCache.get(fingerprint);
      if (cached) return cached;
    }

    const headers = {
      "User-Agent": BILI_USER_AGENT,
      Referer: "https://www.bilibili.com/",
      Origin: "https://www.bilibili.com",
      Accept: "application/json",
    };
    if (cookieHeader) {
      headers.Cookie = cookieHeader;
    }

    const { res } = await fetchWithValidatedRedirects(
      config.fetchImpl,
      "https://api.bilibili.com/x/web-interface/nav",
      { method: "GET", headers },
      (url) => ALLOWED_API_HOSTS.has(url.hostname.toLowerCase()),
    );
    const json = await res.json();
    const wbiImg = json?.data?.wbi_img;
    const imgKey = extractKeyStem(wbiImg?.img_url);
    const subKey = extractKeyStem(wbiImg?.sub_url);
    if (imgKey && subKey) {
      const mixinKey = computeMixinKey(imgKey + subKey);
      wbiCache.set(fingerprint, mixinKey);
      return mixinKey;
    }
    throw new Error("未能获取 WBI 签名密钥");
  }

  function sendProxyJson(res, status, payload) {
    res.writeHead(status, {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store",
    });
    res.end(JSON.stringify(payload));
  }

  async function handleGateLogin(req, res, clientIp) {
    if (!isAllowedRequestOrigin(req, config.allowedOrigin)) {
      sendProxyJson(res, 403, { ok: false, error: "拒绝跨站登录请求" });
      return;
    }

    const wantsJson =
      String(req.headers["content-type"] || "").toLowerCase().includes("application/json") ||
      (String(req.headers.accept || "").toLowerCase().includes("application/json") &&
        !String(req.headers.accept || "").toLowerCase().includes("text/html"));

    if (!gateKey) {
      sendProxyJson(res, 200, { ok: true, next: "/" });
      return;
    }

    if (isGateRateLimited(clientIp)) {
      res.writeHead(429, {
        "Content-Type": wantsJson
          ? "application/json; charset=utf-8"
          : "text/html; charset=utf-8",
        "Cache-Control": "no-store",
        "Retry-After": String(Math.ceil(GATE_RATE_LIMIT_WINDOW_MS / 1000)),
      });
      res.end(
        wantsJson
          ? JSON.stringify({ ok: false, error: "尝试次数过多，请稍后再试" })
          : renderGatePage("/", "尝试次数过多，请稍后再试"),
      );
      return;
    }

    const rawBody = await readRequestBody(req, 16 * 1024);
    const contentType = String(req.headers["content-type"] || "").toLowerCase();
    let inputPasscode = "";
    let nextPath = "/";

    if (contentType.includes("application/json")) {
      let parsed;
      try {
        parsed = JSON.parse(rawBody.toString("utf8"));
      } catch {
        sendProxyJson(res, 400, { ok: false, error: "无效的登录请求" });
        return;
      }
      inputPasscode = typeof parsed?.passcode === "string" ? parsed.passcode : "";
      nextPath = sanitizeNextPath(parsed?.next);
    } else {
      const params = new URLSearchParams(rawBody.toString("utf8"));
      inputPasscode = params.get("passcode") || "";
      nextPath = sanitizeNextPath(params.get("next"));
    }

    if (!verifyPasscodeConstantTime(inputPasscode, config.passcode)) {
      recordGateFailure(clientIp);
      res.writeHead(401, {
        "Content-Type": wantsJson
          ? "application/json; charset=utf-8"
          : "text/html; charset=utf-8",
        "Cache-Control": "no-store",
      });
      res.end(
        wantsJson
          ? JSON.stringify({ ok: false, error: "访问口令错误" })
          : renderGatePage(nextPath, "访问口令错误，请重试"),
      );
      return;
    }

    gateFailures.delete(clientIp);
    const token = signGateToken(gateKey);
    const secureFlag = isRequestSecure(req, config.trustProxy) ? "; Secure" : "";
    const setCookie = `${GATE_COOKIE_NAME}=${token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=${GATE_COOKIE_MAX_AGE}${secureFlag}`;

    if (wantsJson) {
      res.writeHead(200, {
        "Content-Type": "application/json; charset=utf-8",
        "Cache-Control": "no-store",
        "Set-Cookie": setCookie,
      });
      res.end(JSON.stringify({ ok: true, next: nextPath }));
      return;
    }

    res.writeHead(303, {
      Location: nextPath,
      "Cache-Control": "no-store",
      "Set-Cookie": setCookie,
    });
    res.end();
  }

  function handleGateLogout(req, res) {
    if (!isAllowedRequestOrigin(req, config.allowedOrigin)) {
      sendProxyJson(res, 403, { ok: false, error: "拒绝跨站退出请求" });
      return;
    }
    const secureFlag = isRequestSecure(req, config.trustProxy) ? "; Secure" : "";
    const clearCookie = `${GATE_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0${secureFlag}`;
    res.writeHead(200, {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store",
      "Set-Cookie": clearCookie,
    });
    res.end(JSON.stringify({ ok: true }));
  }

  async function handleBiliProxyPost(req, res) {
    if (!isAllowedRequestOrigin(req, config.allowedOrigin)) {
      sendProxyJson(res, 403, {
        ok: false,
        status: 403,
        body: "",
        error: "拒绝跨站代理请求",
      });
      return;
    }

    try {
      const rawBody = await readRequestBody(req);
      let payload;
      try {
        payload = JSON.parse(rawBody.toString("utf8"));
      } catch {
        sendProxyJson(res, 400, {
          ok: false,
          status: 400,
          body: "",
          error: "无效的 JSON 请求体",
        });
        return;
      }
      if (!payload || typeof payload !== "object") {
        sendProxyJson(res, 400, {
          ok: false,
          status: 400,
          body: "",
          error: "无效的代理请求参数",
        });
        return;
      }

      const targetKey = String(payload.target || "api");
      const method = String(payload.method || "GET").toUpperCase();
      if (method !== "GET" && method !== "POST" && method !== "HEAD") {
        sendProxyJson(res, 400, {
          ok: false,
          status: 400,
          body: "",
          error: "不支持的请求方法",
        });
        return;
      }

      const reqPath = typeof payload.path === "string" ? payload.path : "";
      if (!validateProxyPath(reqPath)) {
        sendProxyJson(res, 400, {
          ok: false,
          status: 400,
          body: "",
          error: "非法的请求路径",
        });
        return;
      }

      const cookieHeader = typeof payload.cookie === "string" ? payload.cookie.trim() : "";
      const defaultReferer =
        targetKey === "live" ? "https://live.bilibili.com/" : "https://www.bilibili.com/";
      const referer = safeReferer(payload.referer, defaultReferer);
      const upstreamOrigin = new URL(referer).origin;

      if (targetKey === "shortlink") {
        const rest = reqPath.slice(1);
        const slash = rest.indexOf("/");
        if (slash <= 0) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "无效的短链路径",
          });
          return;
        }
        const host = rest.slice(0, slash).toLowerCase();
        const subPath = rest.slice(slash);
        if (!ALLOWED_SHORTLINK_HOSTS.has(host)) {
          sendProxyJson(res, 403, {
            ok: false,
            status: 403,
            body: "",
            error: "不支持的短链域名",
          });
          return;
        }
        if (!validateProxyPath(subPath)) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "无效的短链子路径",
          });
          return;
        }
        const resolved = await resolveShortlinkUrl(config.fetchImpl, `https://${host}${subPath}`);
        sendProxyJson(res, 200, {
          ok: true,
          status: resolved.status,
          body: JSON.stringify({ code: 0, message: "0", data: { url: resolved.url } }),
        });
        return;
      }

      let validateRedirect;
      let buildUpstreamUrl;
      let isWbiTarget = false;

      if (targetKey === "subtitle" || targetKey === "media") {
        const rest = reqPath.slice(1);
        const slash = rest.indexOf("/");
        if (slash <= 0) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "无效的媒体资源路径",
          });
          return;
        }
        const host = rest.slice(0, slash).toLowerCase();
        const subPath = rest.slice(slash);
        if (!isAllowedMediaHost(host)) {
          sendProxyJson(res, 403, {
            ok: false,
            status: 403,
            body: "",
            error: "不允许的资源域名",
          });
          return;
        }
        if (!validateProxyPath(subPath)) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "非法的媒体资源路径",
          });
          return;
        }
        const fixedUrl = new URL(subPath, `https://${host}`);
        if (fixedUrl.hostname.toLowerCase() !== host) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "非法的媒体资源路径",
          });
          return;
        }
        validateRedirect = (url) => isAllowedMediaHost(url.hostname);
        buildUpstreamUrl = async () => fixedUrl.href;
      } else {
        const origin = TARGET_ORIGINS[targetKey];
        if (!origin) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "不支持的目标域名",
          });
          return;
        }
        const checkParsed = new URL(reqPath, origin);
        if (checkParsed.origin !== origin) {
          sendProxyJson(res, 400, {
            ok: false,
            status: 400,
            body: "",
            error: "非法的请求路径",
          });
          return;
        }
        isWbiTarget = Boolean(payload.wbi);
        validateRedirect = (url) => ALLOWED_API_HOSTS.has(url.hostname.toLowerCase());
        buildUpstreamUrl = async (forceRefreshWbi) => {
          const finalPath = isWbiTarget
            ? signWbiPath(reqPath, await getWbiMixinKey(cookieHeader, forceRefreshWbi))
            : reqPath;
          const built = new URL(finalPath, origin);
          if (built.origin !== origin) {
            throw new HttpError(400, "非法的请求路径");
          }
          return built.href;
        };
      }

      const wantsXmlJson =
        targetKey === "api" &&
        !payload.binary &&
        !payload.rawXml &&
        reqPath.startsWith("/x/v1/dm/list.so") &&
        reqPath.includes("format=json");

      const executeUpstream = async (forceRefreshWbi) => {
        const upstreamUrl = await buildUpstreamUrl(forceRefreshWbi);
        const headers = {
          "User-Agent": BILI_USER_AGENT,
          Referer: referer,
          Origin: upstreamOrigin,
          Accept: payload.binary ? "*/*" : "application/json, text/plain",
        };
        if (cookieHeader && targetKey !== "media" && targetKey !== "subtitle") {
          headers.Cookie = cookieHeader;
        }
        const fetchInit = {
          method,
          headers,
        };
        if (method === "POST" && payload.body != null) {
          headers["Content-Type"] =
            payload.contentType === "json"
              ? "application/json; charset=UTF-8"
              : "application/x-www-form-urlencoded; charset=UTF-8";
          fetchInit.body = String(payload.body);
        }
        return fetchWithValidatedRedirects(config.fetchImpl, upstreamUrl, fetchInit, validateRedirect);
      };

      let { res: upstreamRes } = await executeUpstream(false);
      let setCookie = extractSetCookiePairs(upstreamRes.headers);

      if (payload.binary) {
        const buf = await readResponseBufferLimited(upstreamRes, MAX_BINARY_PROXY_BYTES);
        sendProxyJson(res, 200, {
          ok: upstreamRes.status >= 200 && upstreamRes.status < 400,
          status: upstreamRes.status,
          body: buf.toString("base64"),
          set_cookie: setCookie,
        });
        return;
      }

      let text = await upstreamRes.text();

      if (isWbiTarget) {
        let biliCode = null;
        try {
          const parsedJson = JSON.parse(text);
          if (typeof parsedJson?.code === "number") {
            biliCode = parsedJson.code;
          }
        } catch {}
        if (biliCode === -352 || biliCode === -403) {
          wbiCache.delete(extractSessdataFingerprint(cookieHeader));
          const retried = await executeUpstream(true);
          upstreamRes = retried.res;
          setCookie = extractSetCookiePairs(upstreamRes.headers);
          text = await upstreamRes.text();
        }
      }

      const finalBody =
        wantsXmlJson && text.trimStart().startsWith("<") ? convertDanmakuXmlToJson(text) : text;

      sendProxyJson(res, 200, {
        ok: upstreamRes.status >= 200 && upstreamRes.status < 500,
        status: upstreamRes.status,
        body: finalBody,
        set_cookie: setCookie,
      });
    } catch (err) {
      if (err instanceof HttpError) {
        sendProxyJson(res, err.status, {
          ok: false,
          status: err.status,
          body: "",
          error: err.message,
        });
        return;
      }
      sendProxyJson(res, 200, {
        ok: false,
        status: 502,
        body: "",
        error: String(err?.message ?? err),
      });
    }
  }

  async function handleBiliMediaProxy(req, res, pathname, search) {
    if (req.method !== "GET" && req.method !== "HEAD") {
      res.writeHead(405, {
        Allow: "GET, HEAD",
        "Content-Type": "text/plain; charset=utf-8",
      });
      res.end("Method Not Allowed");
      return;
    }

    const rest = pathname.slice("/bili-media/".length);
    const slash = rest.indexOf("/");
    if (slash <= 0) {
      res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Invalid media path");
      return;
    }
    const host = rest.slice(0, slash).toLowerCase();
    const mediaPath = rest.slice(slash);
    if (!isAllowedMediaAuthority(host)) {
      res.writeHead(403, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Forbidden upstream media host");
      return;
    }
    if (!validateProxyPath(mediaPath)) {
      res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Invalid media path");
      return;
    }

    const { search: cleanSearch, ref: queryRef } = stripRefParam(search);
    const headerRef = String(req.headers["x-bili-ref"] || "").trim().toLowerCase();
    const isLiveRef =
      queryRef.toLowerCase() === "live" ||
      headerRef === "live" ||
      /\/live-(?:bvc|qn|h5)\//i.test(mediaPath);

    const upstreamUrl = `https://${host}${mediaPath}${cleanSearch}`;
    const headers = {
      "User-Agent": BILI_USER_AGENT,
      Referer: isLiveRef ? "https://live.bilibili.com/" : "https://www.bilibili.com/",
      Origin: isLiveRef ? "https://live.bilibili.com" : "https://www.bilibili.com",
    };
    if (req.headers.range) {
      headers.Range = req.headers.range;
    }

    const abortController = new AbortController();
    let upstreamStream = null;
    const onClientAbort = () => {
      if (!res.writableEnded) {
        abortController.abort();
        upstreamStream?.destroy();
      }
    };
    const cleanupAbortListeners = () => {
      req.off("aborted", onClientAbort);
      res.off("close", onClientAbort);
    };
    req.on("aborted", onClientAbort);
    res.on("close", onClientAbort);

    let streaming = false;
    try {
      const { res: upstreamRes, finalUrl } = await fetchWithValidatedRedirects(
        config.fetchImpl,
        upstreamUrl,
        {
          method: req.method === "HEAD" ? "HEAD" : "GET",
          headers,
          signal: abortController.signal,
        },
        (url) => isAllowedMediaAuthority(url.host),
        true,
      );

      const contentType = upstreamRes.headers.get("content-type") || "application/octet-stream";
      const finalPathname = new URL(finalUrl).pathname.toLowerCase();
      const isM3u8 =
        upstreamRes.status === 200 &&
        req.method !== "HEAD" &&
        (contentType.toLowerCase().includes("mpegurl") ||
          mediaPath.toLowerCase().endsWith(".m3u8") ||
          finalPathname.endsWith(".m3u8"));

      if (isM3u8) {
        const rawBuf = await readResponseBufferLimited(upstreamRes, MAX_M3U8_BYTES);
        const rewritten = rewriteM3u8(rawBuf.toString("utf8"), {
          baseUrl: finalUrl,
          ref: isLiveRef ? "live" : "",
        });
        const outBuf = Buffer.from(rewritten, "utf8");
        if (!res.writableEnded && !abortController.signal.aborted) {
          res.writeHead(200, {
            "Content-Type": "application/vnd.apple.mpegurl; charset=utf-8",
            "Content-Length": String(outBuf.length),
            "Cache-Control": "no-cache",
          });
          res.end(outBuf);
        }
        return;
      }

      const outHeaders = {
        "Content-Type": contentType,
        "Cache-Control": isLiveRef
          ? "no-store"
          : gateKey
            ? "private, max-age=300"
            : "public, max-age=300",
      };
      for (const key of ["content-length", "content-range", "accept-ranges"]) {
        const val = upstreamRes.headers.get(key);
        if (val) outHeaders[key] = val;
      }

      if (abortController.signal.aborted || res.writableEnded) {
        await upstreamRes.body?.cancel?.().catch(() => {});
        return;
      }

      res.writeHead(upstreamRes.status, outHeaders);
      if (req.method === "HEAD" || !upstreamRes.body) {
        res.end();
        return;
      }

      streaming = true;
      upstreamStream = Readable.fromWeb(upstreamRes.body);
      upstreamStream.on("error", () => {
        cleanupAbortListeners();
        if (!res.writableEnded) res.end();
      });
      res.once("finish", cleanupAbortListeners);
      upstreamStream.once("close", cleanupAbortListeners);
      upstreamStream.pipe(res);
    } catch (err) {
      if (abortController.signal.aborted || err?.name === "AbortError") {
        return;
      }
      if (!res.headersSent) {
        const status = err instanceof HttpError ? err.status : 502;
        res.writeHead(status, { "Content-Type": "text/plain; charset=utf-8" });
        res.end(err instanceof HttpError ? err.message : "Upstream media request failed");
      } else if (!res.writableEnded) {
        res.end();
      }
    } finally {
      if (!streaming) {
        cleanupAbortListeners();
      }
    }
  }

  function handleLiveWsUpgrade(req, socket, head) {
    const clientIp = getClientIp(req, config.trustProxy);
    if (!config.allowPublic && !isLanAddress(clientIp)) {
      rejectUpgrade(socket, 403, "Forbidden");
      return;
    }
    if (gateKey && !hasValidGateCookie(req, gateKey)) {
      rejectUpgrade(socket, 401, "Unauthorized");
      return;
    }
    if (!isAllowedRequestOrigin(req, config.allowedOrigin)) {
      rejectUpgrade(socket, 403, "Forbidden");
      return;
    }

    const upgrade = String(req.headers.upgrade || "").toLowerCase();
    const version = String(req.headers["sec-websocket-version"] || "");
    const wsKey = String(req.headers["sec-websocket-key"] || "").trim();
    if (upgrade !== "websocket" || version !== "13" || !wsKey) {
      rejectUpgrade(socket, 400, "Bad Request");
      return;
    }

    const accept = createHash("sha1").update(wsKey + WS_MAGIC_GUID).digest("base64");
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );

    let joined = false;
    let closed = false;
    let upstreamWs = null;
    let heartbeatTimer = null;
    let connectTimer = null;

    const cleanup = (forceDestroy = false) => {
      if (closed) return;
      closed = true;
      activeWsCleanups.delete(cleanup);
      if (heartbeatTimer) {
        clearInterval(heartbeatTimer);
        heartbeatTimer = null;
      }
      if (connectTimer) {
        clearTimeout(connectTimer);
        connectTimer = null;
      }
      if (upstreamWs) {
        try {
          upstreamWs.close();
        } catch {}
        upstreamWs = null;
      }
      if (forceDestroy && !socket.destroyed) {
        socket.destroy();
      }
    };
    activeWsCleanups.add(cleanup);

    const connectHostAt = (joinParams, idx, peer) => {
      if (closed || peer.isClosed()) return;
      if (idx >= joinParams.hosts.length) {
        peer.sendJson({ type: "error", message: "无法连接直播弹幕服务器" });
        peer.close(1011, "upstream unavailable");
        return;
      }

      const target = joinParams.hosts[idx];
      const url = `wss://${target.host}:${target.port}/sub`;
      let opened = false;
      let failedOver = false;
      let ws;
      try {
        ws = new config.WebSocketImpl(url);
      } catch {
        connectHostAt(joinParams, idx + 1, peer);
        return;
      }
      ws.binaryType = "arraybuffer";
      upstreamWs = ws;

      const failOver = () => {
        if (failedOver || closed || opened) return;
        failedOver = true;
        if (connectTimer) {
          clearTimeout(connectTimer);
          connectTimer = null;
        }
        try {
          ws.close();
        } catch {}
        if (upstreamWs === ws) upstreamWs = null;
        connectHostAt(joinParams, idx + 1, peer);
      };

      connectTimer = setTimeout(failOver, config.connectTimeoutMs);
      connectTimer.unref?.();

      ws.addEventListener("open", () => {
        if (closed || peer.isClosed()) {
          try {
            ws.close();
          } catch {}
          return;
        }
        opened = true;
        if (connectTimer) {
          clearTimeout(connectTimer);
          connectTimer = null;
        }
        const authPayload = {
          uid: joinParams.uid,
          roomid: joinParams.roomId,
          protover: 3,
          buvid: joinParams.buvid,
          platform: "web",
          type: 2,
          key: joinParams.token,
        };
        ws.send(encodeBiliLivePacket(7, authPayload, 3));
        heartbeatTimer = setInterval(() => {
          if (closed || ws.readyState !== 1) return;
          try {
            ws.send(encodeBiliLivePacket(2, "[object Object]", 1));
          } catch {}
        }, config.heartbeatIntervalMs);
        heartbeatTimer.unref?.();
      });

      ws.addEventListener("message", async (event) => {
        if (closed || peer.isClosed()) return;
        try {
          let rawBuf;
          if (event.data instanceof ArrayBuffer) {
            rawBuf = Buffer.from(event.data);
          } else if (ArrayBuffer.isView(event.data)) {
            rawBuf = Buffer.from(event.data.buffer, event.data.byteOffset, event.data.byteLength);
          } else if (event.data && typeof event.data.arrayBuffer === "function") {
            rawBuf = Buffer.from(await event.data.arrayBuffer());
          } else {
            return;
          }
          const messages = decodeBiliLivePackets(rawBuf);
          for (const msg of messages) {
            if (closed || peer.isClosed()) break;
            peer.sendJson(msg);
          }
        } catch {
          peer.sendJson({ type: "error", message: "弹幕数据包解码失败" });
        }
      });

      ws.addEventListener("error", () => {
        if (!opened) {
          failOver();
        }
      });

      ws.addEventListener("close", () => {
        if (!opened) {
          failOver();
          return;
        }
        if (heartbeatTimer) {
          clearInterval(heartbeatTimer);
          heartbeatTimer = null;
        }
        if (upstreamWs === ws) upstreamWs = null;
        if (!closed && !peer.isClosed()) {
          peer.close(1000, "upstream closed");
        }
      });
    };

    attachWsPeer(socket, head, {
      onMessage(opcode, payload, peer) {
        if (opcode !== 0x1 || joined) return;
        let msg;
        try {
          msg = JSON.parse(payload.toString("utf8"));
        } catch {
          peer.sendJson({ type: "error", message: "无效的初始化消息" });
          peer.close(1003, "invalid json");
          return;
        }
        if (!msg || msg.type !== "join") {
          peer.sendJson({ type: "error", message: "首条消息必须为 join" });
          peer.close(1003, "expected join");
          return;
        }

        const roomId = Number(msg.roomId);
        const uid = msg.uid === undefined ? 0 : Number(msg.uid);
        const token = typeof msg.token === "string" ? msg.token : "";
        const buvid = typeof msg.buvid === "string" ? msg.buvid : "";
        if (
          !Number.isSafeInteger(roomId) ||
          roomId <= 0 ||
          !Number.isSafeInteger(uid) ||
          uid < 0 ||
          token.length > 4096 ||
          buvid.length > 256 ||
          !Array.isArray(msg.hosts) ||
          msg.hosts.length === 0 ||
          msg.hosts.length > 16
        ) {
          peer.sendJson({ type: "error", message: "无效的直播间参数" });
          peer.close(1008, "invalid join params");
          return;
        }

        const validatedHosts = [];
        for (const entry of msg.hosts) {
          const host = typeof entry?.host === "string" ? entry.host.trim().toLowerCase() : "";
          const port = Number(entry?.wss_port ?? entry?.port ?? 443);
          if (!isAllowedLiveChatHost(host) || !isAllowedLiveChatPort(port)) {
            peer.sendJson({ type: "error", message: "不允许的弹幕服务器地址" });
            peer.close(1008, "forbidden host");
            return;
          }
          validatedHosts.push({ host, port });
        }

        joined = true;
        connectHostAt({ roomId, uid, token, buvid, hosts: validatedHosts }, 0, peer);
      },
      onClose() {
        cleanup();
      },
    });
  }

  const server = http.createServer(async (req, res) => {
    const clientIp = getClientIp(req, config.trustProxy);
    if (!config.allowPublic && !isLanAddress(clientIp)) {
      res.writeHead(403, {
        "Content-Type": "text/plain; charset=utf-8",
        "Cache-Control": "no-store",
      });
      res.end("Forbidden: LAN access only");
      return;
    }

    applyCorsHeaders(req, res, config.allowedOrigin);

    if (req.method === "OPTIONS") {
      if (!isAllowedRequestOrigin(req, config.allowedOrigin)) {
        res.writeHead(403, { "Cache-Control": "no-store" });
        res.end();
        return;
      }
      res.writeHead(204);
      res.end();
      return;
    }

    let parsed;
    try {
      parsed = new URL(req.url || "/", `http://${req.headers.host || "localhost"}`);
    } catch {
      res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Bad Request");
      return;
    }
    const { pathname, search } = parsed;

    try {
      if (pathname === "/healthz") {
        const wasmBytes = await readFile(path.join(config.distDir, "giligili-nsh.wasm"))
          .then((b) => b.byteLength)
          .catch(() => 0);
        res.writeHead(200, {
          "Content-Type": "application/json; charset=utf-8",
          "Cache-Control": "no-store",
        });
        res.end(JSON.stringify({ ok: true, wasmBytes, gateEnabled: Boolean(gateKey) }));
        return;
      }

      if (pathname === "/_gate" && (req.method === "GET" || req.method === "HEAD")) {
        const nextParam = sanitizeNextPath(parsed.searchParams.get("next"));
        const html = renderGatePage(nextParam);
        res.writeHead(200, {
          "Content-Type": "text/html; charset=utf-8",
          "Content-Length": String(Buffer.byteLength(html, "utf8")),
          "Cache-Control": "no-store",
        });
        res.end(req.method === "HEAD" ? undefined : html);
        return;
      }

      if (pathname === "/_gate/login" && req.method === "POST") {
        await handleGateLogin(req, res, clientIp);
        return;
      }

      if (gateKey && !hasValidGateCookie(req, gateKey)) {
        if (shouldRedirectToGate(req, pathname)) {
          const safeNext = sanitizeNextPath(`${pathname}${search}`);
          res.writeHead(302, {
            Location: `/_gate?next=${encodeURIComponent(safeNext)}`,
            "Cache-Control": "no-store",
          });
          res.end();
          return;
        }
        const isJsonEndpoint =
          pathname.startsWith("/bili-api/") || pathname === "/_gate/logout";
        res.writeHead(401, {
          "Content-Type": isJsonEndpoint
            ? "application/json; charset=utf-8"
            : "text/plain; charset=utf-8",
          "Cache-Control": "no-store",
        });
        res.end(
          isJsonEndpoint
            ? JSON.stringify({ ok: false, status: 401, body: "", error: "未通过访问口令验证" })
            : "Unauthorized",
        );
        return;
      }

      if (pathname === "/_gate/logout" && req.method === "POST") {
        handleGateLogout(req, res);
        return;
      }

      if (pathname === "/bili-api/proxy") {
        if (req.method !== "POST") {
          res.writeHead(405, {
            Allow: "POST",
            "Content-Type": "application/json; charset=utf-8",
            "Cache-Control": "no-store",
          });
          res.end(JSON.stringify({ ok: false, status: 405, body: "", error: "仅允许 POST 请求" }));
          return;
        }
        await handleBiliProxyPost(req, res);
        return;
      }

      if (pathname === "/bili-api" || pathname.startsWith("/bili-api/")) {
        sendProxyJson(res, 404, {
          ok: false,
          status: 404,
          body: "",
          error: "接口不存在",
        });
        return;
      }

      if (pathname.startsWith("/bili-media/")) {
        await handleBiliMediaProxy(req, res, pathname, search);
        return;
      }

      if (pathname.startsWith("/demo-media/")) {
        if (req.method !== "GET" && req.method !== "HEAD") {
          res.writeHead(405, { Allow: "GET, HEAD" });
          res.end("Method Not Allowed");
          return;
        }
        const rel = pathname.slice("/demo-media/".length);
        const target = safeResolveUnder(config.demoMediaDir, rel);
        if (!target) {
          res.writeHead(403, { "Content-Type": "text/plain; charset=utf-8" });
          res.end("Forbidden");
          return;
        }
        serveFileWithRange(req, res, target, Boolean(gateKey));
        return;
      }

      if (pathname === "/bili-live" || pathname.startsWith("/bili-live/")) {
        res.writeHead(426, {
          Upgrade: "websocket",
          "Content-Type": "text/plain; charset=utf-8",
        });
        res.end("Upgrade Required");
        return;
      }

      if (req.method !== "GET" && req.method !== "HEAD") {
        res.writeHead(405, { Allow: "GET, HEAD" });
        res.end("Method Not Allowed");
        return;
      }

      const relStatic = pathname === "/" ? "index.html" : pathname;
      const staticTarget = safeResolveUnder(config.distDir, relStatic);
      if (!staticTarget) {
        res.writeHead(403, { "Content-Type": "text/plain; charset=utf-8" });
        res.end("Forbidden");
        return;
      }

      if (existsSync(staticTarget) && statSync(staticTarget).isFile()) {
        serveFileWithRange(req, res, staticTarget, Boolean(gateKey));
        return;
      }

      const lastSeg = pathname.split("/").filter(Boolean).pop() || "";
      const hasExt = path.extname(lastSeg) !== "";
      if (!hasExt && !isApiStylePath(pathname)) {
        const indexHtml = path.join(config.distDir, "index.html");
        if (existsSync(indexHtml) && statSync(indexHtml).isFile()) {
          serveFileWithRange(req, res, indexHtml, Boolean(gateKey));
          return;
        }
      }

      res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Not Found");
    } catch (err) {
      if (!res.headersSent) {
        const status = err instanceof HttpError ? err.status : 500;
        res.writeHead(status, { "Content-Type": "text/plain; charset=utf-8" });
        res.end(err instanceof HttpError ? err.message : "Internal Server Error");
      } else if (!res.writableEnded) {
        res.end();
      }
    }
  });

  server.on("upgrade", (req, socket, head) => {
    let parsed;
    try {
      parsed = new URL(req.url || "/", `http://${req.headers.host || "localhost"}`);
    } catch {
      rejectUpgrade(socket, 400, "Bad Request");
      return;
    }
    if (parsed.pathname === "/bili-live/ws") {
      handleLiveWsUpgrade(req, socket, head);
      return;
    }
    rejectUpgrade(socket, 404, "Not Found");
  });

  server.on("close", () => {
    for (const fn of [...activeWsCleanups]) {
      fn(true);
    }
  });

  return server;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const cfg = parseArgs(process.argv.slice(2));
  const server = createCompanionServer(cfg);
  server.listen(cfg.port, cfg.host, () => {
    const scope = cfg.allowPublic ? "public" : "lan-only";
    const gate = cfg.passcode ? "passcode-gated" : "open";
    console.log(
      `GiliGili NSH Web server listening on http://${cfg.host}:${cfg.port} (${scope}, ${gate})`,
    );
  });
}
