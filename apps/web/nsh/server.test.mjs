import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { brotliCompressSync, deflateSync } from "node:zlib";

import {
  convertDanmakuXmlToJson,
  createCompanionServer,
  decodeBiliLivePackets,
  encodeBiliLivePacket,
  isAllowedMediaAuthority,
  isAllowedMediaHost,
  isLanAddress,
  parseArgs,
  rewriteM3u8,
} from "./server.mjs";

async function startServer(config) {
  const server = createCompanionServer(config);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  const close = () => new Promise((resolve) => server.close(() => resolve()));
  return { server, port, baseUrl, close };
}

function makeNavResponse(imgStem, subStem) {
  return new Response(
    JSON.stringify({
      code: 0,
      data: {
        wbi_img: {
          img_url: `https://i0.hdslb.com/bfs/wbi/${imgStem}.png`,
          sub_url: `https://i0.hdslb.com/bfs/wbi/${subStem}.png`,
        },
      },
    }),
    { status: 200, headers: { "Content-Type": "application/json" } },
  );
}

function rawHttpUpgrade(port, reqPath, headers = {}) {
  return new Promise((resolve, reject) => {
    const socket = net.connect(port, "127.0.0.1", () => {
      const lines = [`GET ${reqPath} HTTP/1.1`, `Host: 127.0.0.1:${port}`];
      for (const [k, v] of Object.entries(headers)) {
        lines.push(`${k}: ${v}`);
      }
      socket.write(`${lines.join("\r\n")}\r\n\r\n`);
    });
    let data = "";
    socket.on("data", (chunk) => {
      data += chunk.toString("utf8");
      if (data.includes("\r\n\r\n")) {
        const statusLine = data.split("\r\n")[0];
        const status = Number.parseInt(statusLine.split(" ")[1], 10);
        socket.destroy();
        resolve({ status, raw: data });
      }
    });
    socket.on("error", reject);
  });
}

function maskClientFrame(opcode, payload, fin = true) {
  const buf = Buffer.isBuffer(payload) ? payload : Buffer.from(payload);
  const maskKey = Buffer.from([0x12, 0x34, 0x56, 0x78]);
  const masked = Buffer.allocUnsafe(buf.length);
  for (let i = 0; i < buf.length; i += 1) {
    masked[i] = buf[i] ^ maskKey[i & 3];
  }
  const b0 = (fin ? 0x80 : 0x00) | (opcode & 0x0f);
  let header;
  if (buf.length < 126) {
    header = Buffer.from([b0, 0x80 | buf.length]);
  } else {
    header = Buffer.allocUnsafe(4);
    header[0] = b0;
    header[1] = 0x80 | 126;
    header.writeUInt16BE(buf.length, 2);
  }
  return Buffer.concat([header, maskKey, masked]);
}

class FakeUpstreamWebSocket extends EventTarget {
  constructor(url) {
    super();
    this.url = url;
    this.binaryType = "arraybuffer";
    this.readyState = 0;
    this.sent = [];
    this.closed = false;
    FakeUpstreamWebSocket.instances.push(this);
    queueMicrotask(() => {
      if (FakeUpstreamWebSocket.onConnect) {
        FakeUpstreamWebSocket.onConnect(this);
      }
    });
  }

  send(data) {
    this.sent.push(Buffer.isBuffer(data) ? data : Buffer.from(data));
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    this.readyState = 3;
    this.dispatchEvent(new Event("close"));
  }

  emitOpen() {
    this.readyState = 1;
    this.dispatchEvent(new Event("open"));
  }

  emitError() {
    this.readyState = 3;
    this.dispatchEvent(new Event("error"));
  }

  emitBinary(buf) {
    const ab = buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
    this.dispatchEvent(new MessageEvent("message", { data: ab }));
  }
}
FakeUpstreamWebSocket.instances = [];
FakeUpstreamWebSocket.onConnect = null;

describe("parseArgs", () => {
  it("applies secure defaults and parses CLI flags and env vars", () => {
    const defaults = parseArgs([], {});
    assert.equal(defaults.host, "127.0.0.1");
    assert.equal(defaults.port, 8787);
    assert.equal(defaults.allowPublic, false);
    assert.equal(defaults.trustProxy, false);
    assert.equal(defaults.passcode, "");
    assert.equal(defaults.allowedOrigin, "");

    const fromEnv = parseArgs([], {
      HOST: "192.168.1.10",
      PORT: "9090",
      GILIGILI_PASSCODE: "secret",
      ALLOW_PUBLIC: "1",
      TRUST_PROXY: "1",
      ALLOWED_ORIGIN: "https://tv.home.arpa/",
    });
    assert.equal(fromEnv.host, "192.168.1.10");
    assert.equal(fromEnv.port, 9090);
    assert.equal(fromEnv.passcode, "secret");
    assert.equal(fromEnv.allowPublic, true);
    assert.equal(fromEnv.trustProxy, true);
    assert.equal(fromEnv.allowedOrigin, "https://tv.home.arpa");

    const fromCli = parseArgs(
      [
        "--lan",
        "--port=8080",
        "--passcode",
        "family123",
        "--allow-public",
        "--trust-proxy",
        "--allowed-origin",
        "*",
      ],
      {},
    );
    assert.equal(fromCli.host, "0.0.0.0");
    assert.equal(fromCli.port, 8080);
    assert.equal(fromCli.passcode, "family123");
    assert.equal(fromCli.allowPublic, true);
    assert.equal(fromCli.trustProxy, true);
    assert.equal(fromCli.allowedOrigin, "");
  });
});

describe("LAN IP Guard", () => {
  it("allows loopback, RFC1918, link-local, Tailscale CGNAT, IPv6 ULA/link-local, and mapped IPv4", () => {
    const allowed = [
      "127.0.0.1",
      "127.255.0.1",
      "10.0.0.1",
      "10.255.255.254",
      "172.16.0.1",
      "172.31.255.254",
      "192.168.0.1",
      "192.168.255.254",
      "169.254.1.1",
      "100.64.0.1",
      "100.127.255.254",
      "::1",
      "[::1]",
      "fc00::1",
      "fd12:3456:789a::1",
      "fe80::1",
      "fe80::1%eth0",
      "::ffff:127.0.0.1",
      "::ffff:192.168.1.42",
      "::ffff:100.64.12.34",
      "::ffff:7f00:1",
      "0:0:0:0:0:ffff:c0a8:101",
    ];
    for (const ip of allowed) {
      assert.equal(isLanAddress(ip), true, `expected LAN allowed: ${ip}`);
    }
  });

  it("rejects public IPv4, public IPv6, mapped public IPv4, and invalid strings", () => {
    const denied = [
      "8.8.8.8",
      "1.1.1.1",
      "172.15.255.255",
      "172.32.0.1",
      "100.63.255.255",
      "100.128.0.1",
      "192.169.1.1",
      "11.0.0.1",
      "::ffff:8.8.8.8",
      "::ffff:0808:0808",
      "2001:db8::1",
      "2606:4700:4700::1111",
      "::",
      "",
      "not-an-ip",
      "127.0.0.1:8787",
    ];
    for (const ip of denied) {
      assert.equal(isLanAddress(ip), false, `expected LAN denied: ${ip}`);
    }
  });

  it("enforces LAN guard on HTTP and WS upgrade and respects trustProxy and allowPublic", async () => {
    const guarded = await startServer({ trustProxy: true, allowPublic: false });
    try {
      const blocked = await fetch(`${guarded.baseUrl}/healthz`, {
        headers: { "X-Forwarded-For": "8.8.8.8, 127.0.0.1" },
      });
      assert.equal(blocked.status, 403);

      const allowed = await fetch(`${guarded.baseUrl}/healthz`, {
        headers: { "X-Forwarded-For": "100.64.5.6" },
      });
      assert.equal(allowed.status, 200);

      const wsBlocked = await rawHttpUpgrade(guarded.port, "/bili-live/ws", {
        Upgrade: "websocket",
        Connection: "Upgrade",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": Buffer.alloc(16, 1).toString("base64"),
        "X-Forwarded-For": "1.1.1.1",
      });
      assert.equal(wsBlocked.status, 403);
    } finally {
      await guarded.close();
    }

    const noTrust = await startServer({ trustProxy: false, allowPublic: false });
    try {
      const ignoredXff = await fetch(`${noTrust.baseUrl}/healthz`, {
        headers: { "X-Forwarded-For": "8.8.8.8" },
      });
      assert.equal(ignoredXff.status, 200);
    } finally {
      await noTrust.close();
    }

    const publicSrv = await startServer({ trustProxy: true, allowPublic: true });
    try {
      const publicOk = await fetch(`${publicSrv.baseUrl}/healthz`, {
        headers: { "X-Forwarded-For": "8.8.8.8" },
      });
      assert.equal(publicOk.status, 200);
    } finally {
      await publicSrv.close();
    }
  });
});

describe("Passcode Gate", () => {
  let tmpDist;
  let srv;

  before(async () => {
    tmpDist = await mkdtemp(path.join(os.tmpdir(), "giligili-gate-test-"));
    await writeFile(path.join(tmpDist, "index.html"), "<html><body>OK</body></html>");
    await writeFile(path.join(tmpDist, "app.js"), "console.log('ok');");
    srv = await startServer({
      distDir: tmpDist,
      passcode: "home-secret-2026",
      trustProxy: true,
      fetchImpl: async () =>
        new Response(JSON.stringify({ code: 0, data: { hello: "world" } }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
    });
  });

  after(async () => {
    await srv.close();
    await rm(tmpDist, { recursive: true, force: true });
  });

  it("blocks API/media/WS with 401 and redirects HTML routes with 302", async () => {
    const health = await fetch(`${srv.baseUrl}/healthz`);
    assert.equal(health.status, 200);
    const healthJson = await health.json();
    assert.equal(healthJson.gateEnabled, true);

    const gatePage = await fetch(`${srv.baseUrl}/_gate?next=%2Fvideo%2FBV1xx`);
    assert.equal(gatePage.status, 200);
    const gateHtml = await gatePage.text();
    assert.match(gateHtml, /访问口令/);
    assert.match(gateHtml, /action="\/_gate\/login"/);

    const htmlRedir = await fetch(`${srv.baseUrl}/video/BV1xx?p=2`, { redirect: "manual" });
    assert.equal(htmlRedir.status, 302);
    assert.equal(htmlRedir.headers.get("location"), "/_gate?next=%2Fvideo%2FBV1xx%3Fp%3D2");

    const apiUnauth = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
    });
    assert.equal(apiUnauth.status, 401);

    const mediaUnauth = await fetch(`${srv.baseUrl}/bili-media/i0.hdslb.com/a.jpg`);
    assert.equal(mediaUnauth.status, 401);

    const assetUnauth = await fetch(`${srv.baseUrl}/app.js`);
    assert.equal(assetUnauth.status, 401);

    const wsUnauth = await rawHttpUpgrade(srv.port, "/bili-live/ws", {
      Upgrade: "websocket",
      Connection: "Upgrade",
      "Sec-WebSocket-Version": "13",
      "Sec-WebSocket-Key": Buffer.alloc(16, 2).toString("base64"),
    });
    assert.equal(wsUnauth.status, 401);
  });

  it("rate limits brute-force failures per IP and unlocks with HttpOnly SameSite=Strict cookie", async () => {
    for (let i = 0; i < 10; i += 1) {
      const bad = await fetch(`${srv.baseUrl}/_gate/login`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Forwarded-For": "192.168.1.99",
        },
        body: JSON.stringify({ passcode: `wrong-${i}` }),
      });
      assert.equal(bad.status, 401);
    }

    const limited = await fetch(`${srv.baseUrl}/_gate/login`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Forwarded-For": "192.168.1.99",
      },
      body: JSON.stringify({ passcode: "home-secret-2026" }),
    });
    assert.equal(limited.status, 429);
    assert.ok(limited.headers.get("retry-after"));

    const formOk = await fetch(`${srv.baseUrl}/_gate/login`, {
      method: "POST",
      redirect: "manual",
      headers: {
        "Content-Type": "application/x-www-form-urlencoded",
        "X-Forwarded-For": "192.168.1.50",
      },
      body: new URLSearchParams({
        passcode: "home-secret-2026",
        next: "//evil.example/steal",
      }),
    });
    assert.equal(formOk.status, 303);
    assert.equal(formOk.headers.get("location"), "/");
    const setCookie = formOk.headers.get("set-cookie") || "";
    assert.match(setCookie, /^giligili_gate=v1\./);
    assert.match(setCookie, /HttpOnly/i);
    assert.match(setCookie, /SameSite=Strict/i);
    assert.match(setCookie, /Max-Age=2592000/i);

    const cookiePair = setCookie.split(";")[0];

    const unlockedHtml = await fetch(`${srv.baseUrl}/video/BV1xx`, {
      headers: { Cookie: cookiePair },
    });
    assert.equal(unlockedHtml.status, 200);
    assert.match(await unlockedHtml.text(), /OK/);

    const unlockedApi = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: cookiePair },
      body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
    });
    assert.equal(unlockedApi.status, 200);

    const tampered = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: `${cookiePair}tampered`,
      },
      body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
    });
    assert.equal(tampered.status, 401);

    const logoutRes = await fetch(`${srv.baseUrl}/_gate/logout`, {
      method: "POST",
      headers: { Cookie: cookiePair },
    });
    assert.equal(logoutRes.status, 200);
    assert.match(logoutRes.headers.get("set-cookie") || "", /Max-Age=0/i);
  });
});

describe("Proxy Security, Validation & Redirect Safety", () => {
  it("validates media host allowlist strictly", () => {
    const valid = [
      "i0.hdslb.com",
      "archive.biliimg.com",
      "upos-sz-mirrorcos.bilivideo.com",
      "d1--ov-gotcha208.bilivideo.cn",
      "cn-sh-fx-01.bilivideo.net",
      "bili.akamaized.net",
      "c1.szbdyd.com",
      "s1.biliapi.net",
      "edge1.edge.mountaintoys.cn",
    ];
    for (const h of valid) {
      assert.equal(isAllowedMediaHost(h), true, `expected valid host: ${h}`);
    }
    for (const a of [
      "xy115x238x200x207xy.mcdn.bilivideo.cn:8082",
      "b-foo.edge.mountaintoys.cn:4483",
      "c1.szbdyd.com:4483",
    ]) {
      assert.equal(isAllowedMediaAuthority(a), true, `expected valid authority: ${a}`);
    }
    for (const bad of [
      "xy1.mcdn.bilivideo.cn:22",
      "i0.hdslb.com:8082",
      "evil.example.com:4483",
      "127.0.0.1:8082",
    ]) {
      assert.equal(isAllowedMediaAuthority(bad), false, `expected invalid authority: ${bad}`);
    }

    const invalid = [
      "",
      ".hdslb.com",
      "hdslb.com",
      "evilhdslb.com",
      "i0.hdslb.com:443",
      "user@i0.hdslb.com",
      "i0.hdslb.com.evil.com",
      "127.0.0.1",
      "::1",
      "foo..hdslb.com",
      "-bad.hdslb.com",
      "bad_.hdslb.com",
      "i0.hdslb.com/path",
    ];
    for (const h of invalid) {
      assert.equal(isAllowedMediaHost(h), false, `expected invalid host: ${h}`);
    }
  });

  it("rejects legacy routes, SSRF hosts, path traversal, open redirects, and cross-origin CSRF", async () => {
    const fetchedUrls = [];
    const srv = await startServer({
      fetchImpl: async (url) => {
        fetchedUrls.push(String(url));
        if (String(url) === "https://api.bilibili.com/open-redirect") {
          return new Response("", {
            status: 302,
            headers: { Location: "https://evil.example/secret" },
          });
        }
        if (String(url) === "https://i0.hdslb.com/downgrade") {
          return new Response("", {
            status: 302,
            headers: { Location: "http://i0.hdslb.com/plain.jpg" },
          });
        }
        if (String(url) === "https://b23.tv/good") {
          return new Response("redirecting", {
            status: 302,
            headers: { Location: "https://www.bilibili.com/video/BV1xx411c7mD?p=1" },
          });
        }
        if (String(url) === "https://b23.tv/evil") {
          return new Response("redirecting", {
            status: 302,
            headers: { Location: "https://evil.example/phish" },
          });
        }
        if (String(url).startsWith("https://api.bilibili.com/loop")) {
          return new Response("", {
            status: 302,
            headers: { Location: "https://api.bilibili.com/loop" },
          });
        }
        return new Response(JSON.stringify({ code: 0, data: {} }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      },
    });

    try {
      const legacyGet = await fetch(`${srv.baseUrl}/bili-api/api/x/web-interface/nav`);
      assert.equal(legacyGet.status, 404);
      assert.equal(legacyGet.headers.get("cache-control"), "no-store");
      assert.equal(legacyGet.headers.get("access-control-allow-origin"), null);

      const legacyPost = await fetch(`${srv.baseUrl}/bili-api/api/x/web-interface/nav`, {
        method: "POST",
      });
      assert.equal(legacyPost.status, 404);

      const proxyGet = await fetch(`${srv.baseUrl}/bili-api/proxy`);
      assert.equal(proxyGet.status, 405);
      assert.equal(proxyGet.headers.get("allow"), "POST");

      const ssrfMedia = await fetch(`${srv.baseUrl}/bili-media/169.254.169.254/latest/meta-data`);
      assert.equal(ssrfMedia.status, 403);

      const ssrfProxy = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ target: "media", method: "GET", path: "/evil.com/secret" }),
      });
      assert.equal(ssrfProxy.status, 403);

      const badPaths = [
        "no-leading-slash",
        "//evil.example/foo",
        "/\\evil.example/foo",
        "/x/../secret",
        "/x/%2e%2e/secret",
        "/user@evil.example/foo",
        "/x/foo\r\nbar",
      ];
      for (const badPath of badPaths) {
        const res = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ target: "api", method: "GET", path: badPath }),
        });
        assert.equal(res.status, 400, `expected 400 for path ${JSON.stringify(badPath)}`);
      }

      const csrfOrigin = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Origin: "https://evil.example",
        },
        body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
      });
      assert.equal(csrfOrigin.status, 403);

      const csrfFetchSite = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Sec-Fetch-Site": "cross-site",
        },
        body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
      });
      assert.equal(csrfFetchSite.status, 403);

      const openRedir = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ target: "api", method: "GET", path: "/open-redirect" }),
      });
      assert.equal(openRedir.status, 403);
      assert.equal(fetchedUrls.includes("https://evil.example/secret"), false);

      const mediaDowngrade = await fetch(`${srv.baseUrl}/bili-media/i0.hdslb.com/downgrade`);
      assert.equal(mediaDowngrade.status, 403);

      const loopRes = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ target: "api", method: "GET", path: "/loop" }),
      });
      assert.equal(loopRes.status, 502);

      const shortGood = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ target: "shortlink", method: "GET", path: "/b23.tv/good" }),
      });
      assert.equal(shortGood.status, 200);
      const shortGoodJson = await shortGood.json();
      assert.equal(shortGoodJson.ok, true);
      assert.equal(
        JSON.parse(shortGoodJson.body).data.url,
        "https://www.bilibili.com/video/BV1xx411c7mD?p=1",
      );
      assert.equal(
        fetchedUrls.includes("https://www.bilibili.com/video/BV1xx411c7mD?p=1"),
        false,
      );

      const shortEvil = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ target: "shortlink", method: "GET", path: "/b23.tv/evil" }),
      });
      assert.equal(shortEvil.status, 403);
      assert.equal(fetchedUrls.includes("https://evil.example/phish"), false);
    } finally {
      await srv.close();
    }
  });
});

describe("WBI Isolation, Retry, Danmaku XML/Protobuf & Multi-Session Isolation", () => {
  it("isolates WBI keys per SESSDATA fingerprint, retries once on -352/-403, and never leaks session cookies", async () => {
    const navCalls = [];
    const apiCalls = [];
    let userAKeyVersion = 1;
    let userARetryTriggered = false;

    const srv = await startServer({
      passcode: "gate-pass",
      fetchImpl: async (url, init) => {
        const urlStr = String(url);
        const cookie = init?.headers?.Cookie || "";
        assert.equal(cookie.includes("giligili_gate"), false);

        if (urlStr === "https://api.bilibili.com/x/web-interface/nav") {
          navCalls.push(cookie);
          if (cookie.includes("SESSDATA=userA")) {
            const stem = userAKeyVersion === 1 ? "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" : "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
            return makeNavResponse(stem, stem);
          }
          if (cookie.includes("SESSDATA=userB")) {
            return makeNavResponse("cccccccccccccccccccccccccccccccc", "cccccccccccccccccccccccccccccccc");
          }
          return makeNavResponse("dddddddddddddddddddddddddddddddd", "dddddddddddddddddddddddddddddddd");
        }

        if (urlStr.startsWith("https://api.bilibili.com/x/v1/dm/list.so")) {
          return new Response(
            '<i><d p="12.5,1,25,0,1700000000,0,abcd1234,99">A &amp;lt; B &lt;3 &#x1F600;</d></i>',
            { status: 200, headers: { "Content-Type": "text/xml" } },
          );
        }

        if (urlStr.startsWith("https://api.bilibili.com/x/v2/dm/web/seg.so")) {
          return new Response(new Uint8Array([0x0a, 0x03, 0x66, 0x6f, 0x6f]), {
            status: 200,
            headers: { "Content-Type": "application/octet-stream" },
          });
        }

        apiCalls.push({ url: urlStr, cookie });
        if (cookie.includes("SESSDATA=userA") && urlStr.includes("trigger_retry=1") && !userARetryTriggered) {
          userARetryTriggered = true;
          userAKeyVersion = 2;
          return new Response(JSON.stringify({ code: -352, message: "风控校验失败" }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
        }
        if (cookie.includes("SESSDATA=userB") && urlStr.includes("trigger_403=1") && !urlStr.includes("retried")) {
          const hits = apiCalls.filter((c) => c.url.includes("trigger_403=1")).length;
          if (hits === 1) {
            return new Response(JSON.stringify({ code: -403, message: "访问权限不足" }), {
              status: 200,
              headers: { "Content-Type": "application/json" },
            });
          }
        }
        return new Response(
          JSON.stringify({ code: 0, data: { seenCookie: cookie, url: urlStr } }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      },
    });

    try {
      const login = await fetch(`${srv.baseUrl}/_gate/login`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ passcode: "gate-pass" }),
      });
      const gateCookie = (login.headers.get("set-cookie") || "").split(";")[0];

      const postProxy = (body) =>
        fetch(`${srv.baseUrl}/bili-api/proxy`, {
          method: "POST",
          headers: { "Content-Type": "application/json", Cookie: gateCookie },
          body: JSON.stringify(body),
        });

      const [resA1, resB1, resAnon] = await Promise.all([
        postProxy({
          target: "api",
          method: "GET",
          path: "/x/space/wbi/acc/info?mid=1",
          cookie: "SESSDATA=userA; bili_jct=csrfA",
          wbi: true,
        }),
        postProxy({
          target: "api",
          method: "GET",
          path: "/x/space/wbi/acc/info?mid=2",
          cookie: "SESSDATA=userB; bili_jct=csrfB",
          wbi: true,
        }),
        postProxy({
          target: "api",
          method: "GET",
          path: "/x/space/wbi/acc/info?mid=3",
          cookie: "",
          wbi: true,
        }),
      ]);

      for (const r of [resA1, resB1, resAnon]) {
        assert.equal(r.status, 200);
        assert.equal(r.headers.get("cache-control"), "no-store");
      }

      const dataA1 = JSON.parse((await resA1.json()).body).data;
      const dataB1 = JSON.parse((await resB1.json()).body).data;
      const dataAnon = JSON.parse((await resAnon.json()).body).data;

      assert.equal(dataA1.seenCookie, "SESSDATA=userA; bili_jct=csrfA");
      assert.equal(dataB1.seenCookie, "SESSDATA=userB; bili_jct=csrfB");
      assert.equal(dataAnon.seenCookie, "");
      assert.equal(navCalls.length, 3);
      assert.ok(navCalls.some((c) => c.includes("SESSDATA=userA")));
      assert.ok(navCalls.some((c) => c.includes("SESSDATA=userB")));
      assert.ok(navCalls.includes(""));

      const resB2 = await postProxy({
        target: "api",
        method: "GET",
        path: "/x/space/wbi/acc/info?mid=22",
        cookie: "SESSDATA=userB; bili_jct=csrfB",
        wbi: true,
      });
      assert.equal(resB2.status, 200);
      assert.equal(navCalls.length, 3);

      const resRetry = await postProxy({
        target: "api",
        method: "GET",
        path: "/x/player/wbi/playurl?trigger_retry=1",
        cookie: "SESSDATA=userA; bili_jct=csrfA",
        wbi: true,
      });
      assert.equal(resRetry.status, 200);
      const retryBody = JSON.parse((await resRetry.json()).body);
      assert.equal(retryBody.code, 0);
      assert.equal(navCalls.length, 4);
      assert.equal(navCalls[3], "SESSDATA=userA; bili_jct=csrfA");

      const resRetry403 = await postProxy({
        target: "api",
        method: "GET",
        path: "/x/player/wbi/playurl?trigger_403=1",
        cookie: "SESSDATA=userB; bili_jct=csrfB",
        wbi: true,
      });
      assert.equal(resRetry403.status, 200);
      const retry403Body = JSON.parse((await resRetry403.json()).body);
      assert.equal(retry403Body.code, 0);
      assert.equal(navCalls.length, 5);
      assert.equal(navCalls[4], "SESSDATA=userB; bili_jct=csrfB");

      const xmlJsonRes = await postProxy({
        target: "api",
        method: "GET",
        path: "/x/v1/dm/list.so?oid=100&format=json",
      });
      const xmlJsonParsed = JSON.parse((await xmlJsonRes.json()).body);
      assert.equal(xmlJsonParsed.data.length, 1);
      assert.equal(xmlJsonParsed.data[0].color, 0);
      assert.equal(xmlJsonParsed.data[0].text, "A &lt; B <3 😀");

      const rawXmlRes = await postProxy({
        target: "api",
        method: "GET",
        path: "/x/v1/dm/list.so?oid=100&format=json",
        rawXml: true,
      });
      assert.match((await rawXmlRes.json()).body, /^<i><d p=/);

      const protoRes = await postProxy({
        target: "api",
        method: "GET",
        path: "/x/v2/dm/web/seg.so?type=1&oid=100&segment_index=1",
        binary: true,
      });
      const protoReply = await protoRes.json();
      assert.equal(protoReply.ok, true);
      assert.deepEqual(
        Buffer.from(protoReply.body, "base64"),
        Buffer.from([0x0a, 0x03, 0x66, 0x6f, 0x6f]),
      );

      const extraTarget = await postProxy({
        target: "member",
        method: "GET",
        path: "/x/web/archives",
      });
      assert.equal(extraTarget.status, 200);
      assert.ok(apiCalls.some((c) => c.url === "https://member.bilibili.com/x/web/archives"));
    } finally {
      await srv.close();
    }
  });

  it("handles convertDanmakuXmlToJson edge cases directly", () => {
    const out = JSON.parse(
      convertDanmakuXmlToJson(
        '<d id="1" p=\'0,4,18,0,0,0,abc,42\'>&amp;quot;&quot;&apos;&#65;</d>',
      ),
    );
    assert.equal(out.data.length, 1);
    assert.equal(out.data[0].time, 0);
    assert.equal(out.data[0].color, 0);
    assert.equal(out.data[0].text, '&quot;"\'A');
  });
});

describe("HLS .m3u8 Rewriting, Live Referer & Client Abort Propagation", () => {
  it("rewrites allowlisted absolute/relative URIs and strips non-allowlisted hosts", () => {
    const manifest = [
      "#EXTM3U",
      "#EXT-X-VERSION:7",
      '#EXT-X-MAP:URI="https://d1--cn-gotcha04.bilivideo.com/live-bvc/init.m4s?sig=abc"',
      '#EXT-X-KEY:METHOD=AES-128,URI="https://evil.example/key.bin"',
      "#EXTINF:2.0,",
      "https://cn-sh-fx-01.bilivideo.net/live-bvc/seg1.m4s?sig=1",
      "#EXTINF:2.0,",
      "https://evil.example/seg-bad.m4s",
      "#EXTINF:2.0,",
      "seg2.m4s?sig=2",
      "#EXT-X-ENDLIST",
    ].join("\n");

    const rewritten = rewriteM3u8(manifest, {
      baseUrl: "https://d1--cn-gotcha04.bilivideo.com/live-bvc/123/index.m3u8",
      ref: "live",
    });

    assert.match(
      rewritten,
      /#EXT-X-MAP:URI="\/bili-media\/d1--cn-gotcha04\.bilivideo\.com\/live-bvc\/init\.m4s\?sig=abc&__ref=live"/,
    );
    assert.match(
      rewritten,
      /\/bili-media\/cn-sh-fx-01\.bilivideo\.net\/live-bvc\/seg1\.m4s\?sig=1&__ref=live/,
    );
    assert.match(
      rewritten,
      /\/bili-media\/d1--cn-gotcha04\.bilivideo\.com\/live-bvc\/123\/seg2\.m4s\?sig=2&__ref=live/,
    );
    assert.equal(rewritten.includes("evil.example"), false);
    assert.equal((rewritten.match(/#EXTINF:2\.0,/g) || []).length, 2);

    const noBase = rewriteM3u8("#EXTM3U\n#EXTINF:1.0,\nchunk1.ts\n", { ref: "live" });
    assert.match(noBase, /chunk1\.ts\?__ref=live/);
  });

  it("strips __ref, sets live Referer/Origin, rewrites .m3u8 over HTTP, and propagates client aborts", async () => {
    const seenRequests = [];
    let abortedUpstream = false;

    const srv = await startServer({
      fetchImpl: async (url, init) => {
        const urlStr = String(url);
        seenRequests.push({ url: urlStr, headers: init?.headers || {} });

        if (urlStr.endsWith("/index.m3u8?sign=raw%2Fval")) {
          return new Response(
            [
              "#EXTM3U",
              '#EXT-X-MAP:URI="init.m4s"',
              "#EXTINF:1.0,",
              "https://c1.szbdyd.com/live-bvc/1.m4s?k=v",
            ].join("\n"),
            {
              status: 200,
              headers: { "Content-Type": "application/vnd.apple.mpegurl" },
            },
          );
        }

        if (urlStr.includes("/slow-stream")) {
          const stream = new ReadableStream({
            start(controller) {
              controller.enqueue(new Uint8Array([1, 2, 3, 4]));
              init.signal.addEventListener("abort", () => {
                abortedUpstream = true;
                try {
                  controller.close();
                } catch {}
              });
            },
          });
          return new Response(stream, {
            status: 200,
            headers: { "Content-Type": "video/mp2t" },
          });
        }

        return new Response("ok", { status: 200 });
      },
    });

    try {
      const m3u8Res = await fetch(
        `${srv.baseUrl}/bili-media/d1.bilivideo.com/live-bvc/room/index.m3u8?sign=raw%2Fval&__ref=live`,
      );
      assert.equal(m3u8Res.status, 200);
      assert.equal(m3u8Res.headers.get("cache-control"), "no-cache");
      const m3u8Text = await m3u8Res.text();
      assert.match(m3u8Text, /\/bili-media\/d1\.bilivideo\.com\/live-bvc\/room\/init\.m4s\?__ref=live/);
      assert.match(m3u8Text, /\/bili-media\/c1\.szbdyd\.com\/live-bvc\/1\.m4s\?k=v&__ref=live/);

      assert.equal(
        seenRequests[0].url,
        "https://d1.bilivideo.com/live-bvc/room/index.m3u8?sign=raw%2Fval",
      );
      assert.equal(seenRequests[0].headers.Referer, "https://live.bilibili.com/");
      assert.equal(seenRequests[0].headers.Origin, "https://live.bilibili.com");

      await new Promise((resolve, reject) => {
        const req = http.get(
          `${srv.baseUrl}/bili-media/d1.bilivideo.com/live-bvc/slow-stream`,
          (res) => {
            res.once("data", () => {
              req.destroy();
              setTimeout(resolve, 50);
            });
          },
        );
        req.on("error", () => {});
        setTimeout(() => reject(new Error("timeout waiting for stream chunk")), 2000).unref();
      });
      assert.equal(abortedUpstream, true);
    } finally {
      await srv.close();
    }
  });
});

describe("Bilibili Live Binary Framing & WebSocket Relay", () => {
  it("decodes op=8, op=3, op=5 protover=0/2/3 and guards 4 MiB decompression limit", () => {
    const authReply = encodeBiliLivePacket(8, { code: 0 }, 1);
    const popBody = Buffer.allocUnsafe(4);
    popBody.writeUInt32BE(54321, 0);
    const popPacket = encodeBiliLivePacket(3, popBody, 1);
    const rawEvent = encodeBiliLivePacket(5, { cmd: "DANMU_MSG", info: [[], "hello"] }, 0);

    const innerBatch = Buffer.concat([
      encodeBiliLivePacket(5, { cmd: "DANMU_MSG", info: [[], "zlib-1"] }, 0),
      encodeBiliLivePacket(5, { cmd: "SEND_GIFT", data: { num: 2 } }, 0),
    ]);
    const zlibPacket = encodeBiliLivePacket(5, deflateSync(innerBatch), 2);

    const brBatch = Buffer.concat([
      encodeBiliLivePacket(5, { cmd: "SUPER_CHAT_MESSAGE", data: { price: 30 } }, 0),
      encodeBiliLivePacket(5, { cmd: "DANMU_MSG", info: [[], "brotli-1"] }, 0),
    ]);
    const brotliPacket = encodeBiliLivePacket(5, brotliCompressSync(brBatch), 3);

    const decoded = decodeBiliLivePackets(
      Buffer.concat([authReply, popPacket, rawEvent, zlibPacket, brotliPacket]),
    );

    assert.deepEqual(decoded, [
      { type: "connected" },
      { type: "popularity", count: 54321 },
      { type: "event", payload: { cmd: "DANMU_MSG", info: [[], "hello"] } },
      { type: "event", payload: { cmd: "DANMU_MSG", info: [[], "zlib-1"] } },
      { type: "event", payload: { cmd: "SEND_GIFT", data: { num: 2 } } },
      { type: "event", payload: { cmd: "SUPER_CHAT_MESSAGE", data: { price: 30 } } },
      { type: "event", payload: { cmd: "DANMU_MSG", info: [[], "brotli-1"] } },
    ]);

    const bomb = encodeBiliLivePacket(5, brotliCompressSync(Buffer.alloc(5 * 1024 * 1024, 0x41)), 3);
    assert.throws(() => decodeBiliLivePackets(bomb));
  });

  it("relays live danmaku over /bili-live/ws with failover, auth, heartbeat, fragmentation, and cleanup", async () => {
    FakeUpstreamWebSocket.instances = [];
    let attempt = 0;
    FakeUpstreamWebSocket.onConnect = (ws) => {
      attempt += 1;
      if (attempt === 1) {
        ws.emitError();
        return;
      }
      ws.emitOpen();
      setTimeout(() => {
        ws.emitBinary(encodeBiliLivePacket(8, { code: 0 }, 1));
        const pop = Buffer.allocUnsafe(4);
        pop.writeUInt32BE(9876, 0);
        ws.emitBinary(encodeBiliLivePacket(3, pop, 1));
        const brBody = brotliCompressSync(
          encodeBiliLivePacket(5, { cmd: "DANMU_MSG", info: [[], "live-ok"] }, 0),
        );
        ws.emitBinary(encodeBiliLivePacket(5, brBody, 3));
      }, 15);
    };

    const srv = await startServer({
      WebSocketImpl: FakeUpstreamWebSocket,
      heartbeatIntervalMs: 40,
      connectTimeoutMs: 500,
    });

    try {
      const crossOriginWs = await rawHttpUpgrade(srv.port, "/bili-live/ws", {
        Upgrade: "websocket",
        Connection: "Upgrade",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": Buffer.alloc(16, 3).toString("base64"),
        Origin: "https://evil.example",
      });
      assert.equal(crossOriginWs.status, 403);

      const badHostMessages = [];
      await new Promise((resolve, reject) => {
        const client = new WebSocket(`ws://127.0.0.1:${srv.port}/bili-live/ws`);
        client.addEventListener("open", () => {
          client.send(
            JSON.stringify({
              type: "join",
              roomId: 12345,
              uid: 0,
              token: "tok",
              buvid: "buv",
              hosts: [{ host: "evil.example", wss_port: 443 }],
            }),
          );
        });
        client.addEventListener("message", (e) => badHostMessages.push(JSON.parse(e.data)));
        client.addEventListener("close", () => resolve());
        client.addEventListener("error", reject);
      });
      assert.equal(badHostMessages[0]?.type, "error");
      assert.equal(FakeUpstreamWebSocket.instances.length, 0);

      const received = [];
      const wsClient = new WebSocket(`ws://127.0.0.1:${srv.port}/bili-live/ws`);
      await new Promise((resolve, reject) => {
        wsClient.addEventListener("open", () => {
          wsClient.send(
            JSON.stringify({
              type: "join",
              roomId: 67890,
              uid: 42,
              token: "live-token",
              buvid: "buvid-xyz",
              hosts: [
                { host: "fail1.chat.bilibili.com", wss_port: 2245 },
                { host: "broadcastlv.chat.bilibili.com", wss_port: 443 },
              ],
            }),
          );
        });
        wsClient.addEventListener("message", (e) => {
          received.push(JSON.parse(e.data));
          if (received.length === 3) resolve();
        });
        wsClient.addEventListener("error", reject);
      });

      assert.deepEqual(received, [
        { type: "connected" },
        { type: "popularity", count: 9876 },
        { type: "event", payload: { cmd: "DANMU_MSG", info: [[], "live-ok"] } },
      ]);

      assert.equal(FakeUpstreamWebSocket.instances.length, 2);
      assert.equal(FakeUpstreamWebSocket.instances[0].url, "wss://fail1.chat.bilibili.com:2245/sub");
      const activeUpstream = FakeUpstreamWebSocket.instances[1];
      assert.equal(activeUpstream.url, "wss://broadcastlv.chat.bilibili.com:443/sub");

      const authPkt = activeUpstream.sent[0];
      assert.equal(authPkt.readUInt16BE(6), 3);
      assert.equal(authPkt.readUInt32BE(8), 7);
      assert.deepEqual(JSON.parse(authPkt.subarray(16).toString("utf8")), {
        uid: 42,
        roomid: 67890,
        protover: 3,
        buvid: "buvid-xyz",
        platform: "web",
        type: 2,
        key: "live-token",
      });

      await new Promise((r) => setTimeout(r, 70));
      assert.ok(activeUpstream.sent.length >= 2);
      assert.equal(activeUpstream.sent[1].readUInt32BE(8), 2);

      wsClient.close();
      await new Promise((r) => setTimeout(r, 40));
      assert.equal(activeUpstream.closed, true);

      await new Promise((resolve, reject) => {
        const key = Buffer.alloc(16, 7).toString("base64");
        const expectedAccept = createHash("sha1")
          .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
          .digest("base64");
        const sock = net.connect(srv.port, "127.0.0.1", () => {
          sock.write(
            [
              "GET /bili-live/ws HTTP/1.1",
              `Host: 127.0.0.1:${srv.port}`,
              "Upgrade: websocket",
              "Connection: Upgrade",
              "Sec-WebSocket-Version: 13",
              `Sec-WebSocket-Key: ${key}`,
              "",
              "",
            ].join("\r\n"),
          );
        });
        let upgraded = false;
        let rx = Buffer.alloc(0);
        sock.on("data", (chunk) => {
          rx = Buffer.concat([rx, chunk]);
          if (!upgraded) {
            const idx = rx.indexOf("\r\n\r\n");
            if (idx >= 0) {
              const headerText = rx.subarray(0, idx).toString("utf8");
              assert.ok(headerText.includes(`Sec-WebSocket-Accept: ${expectedAccept}`));
              upgraded = true;
              rx = rx.subarray(idx + 4);
              sock.write(maskClientFrame(0x9, "ping-body", true));
              const joinStr = JSON.stringify({
                type: "join",
                roomId: 1,
                uid: 0,
                token: "t",
                buvid: "",
                hosts: [{ host: "evil.example", wss_port: 443 }],
              });
              const mid = Math.floor(joinStr.length / 2);
              sock.write(maskClientFrame(0x1, joinStr.slice(0, mid), false));
              sock.write(maskClientFrame(0x0, joinStr.slice(mid), true));
            }
          }
          if (upgraded && rx.length >= 2) {
            if ((rx[0] & 0x0f) === 0x0a) {
              const len = rx[1] & 0x7f;
              if (rx.length >= 2 + len) {
                assert.equal(rx.subarray(2, 2 + len).toString("utf8"), "ping-body");
                sock.end();
                resolve();
              }
            }
          }
        });
        sock.on("error", reject);
      });
    } finally {
      FakeUpstreamWebSocket.onConnect = null;
      await srv.close();
    }
  });
});

describe("Stage 3 SPA Routing Fallback & Static File Serving", () => {
  let tmpDist;
  let srv;

  before(async () => {
    tmpDist = await mkdtemp(path.join(os.tmpdir(), "giligili-spa-test-"));
    await writeFile(path.join(tmpDist, "index.html"), "<!doctype html><div id='spa'>SPA</div>");
    await writeFile(path.join(tmpDist, "app.js"), "export const v = 1;");
    await writeFile(path.join(tmpDist, "chunk.deadbeef12.js"), "export const c = 2;");
    srv = await startServer({ distDir: tmpDist });
  });

  after(async () => {
    await srv.close();
    await rm(tmpDist, { recursive: true, force: true });
  });

  it("serves real static files with Range & caching, falls back clean SPA routes to index.html, and 404s missing extensions", async () => {
    const jsRes = await fetch(`${srv.baseUrl}/app.js`);
    assert.equal(jsRes.status, 200);
    assert.equal(jsRes.headers.get("cache-control"), "no-cache");
    assert.match(jsRes.headers.get("content-type") || "", /text\/javascript/);

    const hashedRes = await fetch(`${srv.baseUrl}/chunk.deadbeef12.js`);
    assert.equal(hashedRes.status, 200);
    assert.match(hashedRes.headers.get("cache-control") || "", /immutable/);

    const rangeRes = await fetch(`${srv.baseUrl}/app.js`, {
      headers: { Range: "bytes=0-5" },
    });
    assert.equal(rangeRes.status, 206);
    assert.equal(await rangeRes.text(), "export");

    for (const spaPath of ["/video/BV1xx411c7mD", "/live/12345", "/search?q=test", "/dynamics"]) {
      const res = await fetch(`${srv.baseUrl}${spaPath}`);
      assert.equal(res.status, 200, `expected 200 for SPA path ${spaPath}`);
      assert.match(res.headers.get("content-type") || "", /text\/html/);
      assert.match(await res.text(), /id='spa'/);
    }

    const headSpa = await fetch(`${srv.baseUrl}/video/BV1xx`, { method: "HEAD" });
    assert.equal(headSpa.status, 200);

    for (const missingAsset of ["/missing.js", "/assets/foo.png", "/deep/file.wasm"]) {
      const res = await fetch(`${srv.baseUrl}${missingAsset}`);
      assert.equal(res.status, 404, `expected 404 for missing asset ${missingAsset}`);
    }

    const traversal = await fetch(`${srv.baseUrl}/%2e%2e%2fpackage.json`);
    assert.equal(traversal.status, 403);

    const traversalNoExt = await fetch(`${srv.baseUrl}/%2e%2e%2fsecret`);
    assert.equal(traversalNoExt.status, 403);
  });
});

describe("Explicit Allowed Origin CORS", () => {
  it("echoes only configured allowedOrigin and blocks other origins without wildcard", async () => {
    const srv = await startServer({
      allowedOrigin: "https://tv.home.arpa",
      fetchImpl: async () =>
        new Response(JSON.stringify({ code: 0, data: { ok: true } }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
    });
    try {
      const allowedPreflight = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "OPTIONS",
        headers: { Origin: "https://tv.home.arpa" },
      });
      assert.equal(allowedPreflight.status, 204);
      assert.equal(
        allowedPreflight.headers.get("access-control-allow-origin"),
        "https://tv.home.arpa",
      );

      const allowedPost = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Origin: "https://tv.home.arpa",
          "Sec-Fetch-Site": "cross-site",
        },
        body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
      });
      assert.equal(allowedPost.status, 200);
      assert.equal(
        allowedPost.headers.get("access-control-allow-origin"),
        "https://tv.home.arpa",
      );

      const blockedPreflight = await fetch(`${srv.baseUrl}/bili-api/proxy`, {
        method: "OPTIONS",
        headers: { Origin: "https://evil.example" },
      });
      assert.equal(blockedPreflight.status, 403);
      assert.equal(blockedPreflight.headers.get("access-control-allow-origin"), null);
    } finally {
      await srv.close();
    }
  });
});
