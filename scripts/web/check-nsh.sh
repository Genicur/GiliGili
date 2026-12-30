#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
APP_DIR="$ROOT_DIR/apps/web/nsh"
NSH_JS="$ROOT_DIR/outputs/mobile/build/sources/nsh-runtime/crates/nsh-platform-web/web/nsh.js"

SKIP_WASM=0
CHECK_ONLY=0
REQUIRE_WASM_BUILD=0

usage() {
  cat <<'EOF'
Usage: scripts/web/check-nsh.sh [options]

Options:
  --skip-wasm           Skip Wasm32 check/build step
  --check-only          Run cargo check --target wasm32-unknown-unknown instead of build.sh
  --require-wasm-build  Fail if wasm-bindgen, wasm-opt >= 120, or pinned NSH runtime is missing
  -h, --help            Show this help
EOF
}

while (($# > 0)); do
  case "$1" in
    --skip-wasm)
      SKIP_WASM=1
      shift
      ;;
    --check-only)
      CHECK_ONLY=1
      shift
      ;;
    --require-wasm-build)
      REQUIRE_WASM_BUILD=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

wasm_opt_supported() {
  local bin="$1"
  [[ -x "$bin" ]] || return 1
  local ver
  ver="$("$bin" --version 2>/dev/null | grep -oE '[0-9]+' | head -n 1 || true)"
  [[ -n "$ver" && "$ver" -ge 120 ]]
}

has_wasm_opt() {
  if [[ -n "${WASM_OPT:-}" ]]; then
    wasm_opt_supported "$WASM_OPT"
    return $?
  fi
  if command -v wasm-opt >/dev/null 2>&1; then
    if wasm_opt_supported "$(command -v wasm-opt)"; then
      return 0
    fi
  fi
  local candidate
  shopt -s nullglob
  for candidate in "$HOME"/.cache/giligili-web/binaryen-*/bin/wasm-opt; do
    if wasm_opt_supported "$candidate"; then
      shopt -u nullglob
      return 0
    fi
  done
  shopt -u nullglob
  return 1
}

if ! command -v node >/dev/null 2>&1; then
  echo "[check-nsh] Missing node (>= 22 required)" >&2
  exit 1
fi
NODE_MAJOR="$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0)"
if ! [[ "$NODE_MAJOR" =~ ^[0-9]+$ ]] || (( NODE_MAJOR < 22 )); then
  echo "[check-nsh] Node.js >= 22 is required (found $(node -v 2>/dev/null || echo unknown))" >&2
  exit 1
fi

echo "[check-nsh] 1/4 Running host unit tests..."
cargo test --manifest-path "$APP_DIR/Cargo.toml"

BUILT_WASM=0
if (( SKIP_WASM == 0 )); then
  if (( CHECK_ONLY == 1 )); then
    echo "[check-nsh] 2/4 Running wasm32 cargo check..."
    RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--cfg getrandom_backend=\"custom\"" \
      cargo check --manifest-path "$APP_DIR/Cargo.toml" --target wasm32-unknown-unknown
  elif command -v wasm-bindgen >/dev/null 2>&1 && has_wasm_opt && [[ -f "$NSH_JS" ]]; then
    echo "[check-nsh] 2/4 Building NSH WebAssembly bundle via apps/web/nsh/build.sh..."
    bash "$APP_DIR/build.sh"
    BUILT_WASM=1
  else
    if (( REQUIRE_WASM_BUILD == 1 )); then
      echo "[check-nsh] Missing wasm-bindgen, wasm-opt >= 120, or $NSH_JS for full Wasm build." >&2
      exit 1
    fi
    echo "[check-nsh] 2/4 Full Wasm toolchain unavailable; falling back to wasm32 cargo check..."
    RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--cfg getrandom_backend=\"custom\"" \
      cargo check --manifest-path "$APP_DIR/Cargo.toml" --target wasm32-unknown-unknown
  fi
else
  echo "[check-nsh] 2/4 Skipping Wasm32 check/build (--skip-wasm)."
fi

echo "[check-nsh] 3/4 Running Node server and media module tests..."
node --test "$APP_DIR/server.test.mjs" "$APP_DIR/web/media-modules.test.mjs"

echo "[check-nsh] 4/4 Running live server smoke test..."
TMP_SMOKE_DIST=""
cleanup() {
  if [[ -n "$TMP_SMOKE_DIST" ]]; then
    rm -rf "$TMP_SMOKE_DIST"
  fi
}
trap cleanup EXIT

SMOKE_DIST="$APP_DIR/dist"
EXPECT_WASM=0
if (( BUILT_WASM == 1 )) || [[ -f "$APP_DIR/dist/giligili-nsh.wasm" ]]; then
  EXPECT_WASM=1
fi
if [[ ! -f "$SMOKE_DIST/index.html" ]]; then
  TMP_SMOKE_DIST="$(mktemp -d)"
  cp "$APP_DIR/web/index.html" "$TMP_SMOKE_DIST/index.html"
  SMOKE_DIST="$TMP_SMOKE_DIST"
  EXPECT_WASM=0
fi

node --input-type=module - "$APP_DIR/server.mjs" "$SMOKE_DIST" "$EXPECT_WASM" <<'JS'
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import net from "node:net";

const [serverPath, distDir, expectWasmFlag] = process.argv.slice(2);
const expectWasm = expectWasmFlag === "1";

async function findFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      srv.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

async function waitForHealthz(baseUrl, child, timeoutMs = 10000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`Test server exited prematurely with code ${child.exitCode}`);
    }
    try {
      const res = await fetch(`${baseUrl}/healthz`);
      if (res.ok) {
        return await res.json();
      }
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for /healthz");
}

async function stopChild(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  await new Promise((resolve) => {
    const timer = setTimeout(() => {
      try {
        child.kill("SIGKILL");
      } catch {}
    }, 2000);
    timer.unref();
    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
    try {
      child.kill("SIGTERM");
    } catch {
      clearTimeout(timer);
      resolve();
    }
  });
}

const port = await findFreePort();
const passcode = randomBytes(12).toString("hex");
const baseUrl = `http://127.0.0.1:${port}`;
let stderrBuf = "";

const child = spawn(
  process.execPath,
  [
    serverPath,
    "--host",
    "127.0.0.1",
    "--port",
    String(port),
    "--dist",
    distDir,
    "--passcode",
    passcode,
  ],
  { stdio: ["ignore", "pipe", "pipe"] },
);
child.stderr.on("data", (chunk) => {
  stderrBuf += chunk.toString("utf8");
});

try {
  const health = await waitForHealthz(baseUrl, child);
  assert.equal(health.ok, true, "healthz ok must be true");
  assert.equal(health.gateEnabled, true, "healthz gateEnabled must be true");
  assert.equal(typeof health.wasmBytes, "number", "healthz wasmBytes must be a number");
  if (expectWasm) {
    assert.ok(health.wasmBytes > 0, "healthz wasmBytes must be > 0 after Wasm build");
  }

  const unauthProxy = await fetch(`${baseUrl}/bili-api/proxy`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ target: "api", method: "GET", path: "/x/web-interface/nav" }),
  });
  assert.equal(unauthProxy.status, 401, "unauthenticated /bili-api/proxy must return 401");

  const unauthRoot = await fetch(`${baseUrl}/`, { redirect: "manual" });
  assert.equal(unauthRoot.status, 302, "unauthenticated GET / must redirect to gate");
  assert.ok(
    (unauthRoot.headers.get("location") || "").startsWith("/_gate"),
    "redirect location must point to /_gate",
  );

  const loginRes = await fetch(`${baseUrl}/_gate/login`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ passcode, next: "/" }),
  });
  assert.equal(loginRes.status, 200, "/_gate/login must succeed with valid passcode");
  const setCookie = loginRes.headers.get("set-cookie") || "";
  const cookieMatch = setCookie.match(/(giligili_gate=[^;]+)/);
  assert.ok(cookieMatch, "/_gate/login must set giligili_gate cookie");
  const gateCookie = cookieMatch[1];

  const rootRes = await fetch(`${baseUrl}/`, { headers: { Cookie: gateCookie } });
  assert.equal(rootRes.status, 200, "authenticated GET / must return 200");
  assert.ok(
    (rootRes.headers.get("content-type") || "").includes("text/html"),
    "GET / must return text/html",
  );

  const spaRes = await fetch(`${baseUrl}/video/BV1xx411c7mD`, {
    headers: { Cookie: gateCookie },
  });
  assert.equal(spaRes.status, 200, "authenticated SPA fallback route must return 200");
  assert.ok(
    (spaRes.headers.get("content-type") || "").includes("text/html"),
    "SPA fallback must return text/html",
  );

  const forbiddenMedia = await fetch(`${baseUrl}/bili-media/evil.example/a.mp4`, {
    headers: { Cookie: gateCookie },
  });
  assert.equal(forbiddenMedia.status, 403, "forbidden media host must return 403");
} catch (err) {
  if (stderrBuf) {
    console.error("[check-nsh] server stderr:\n" + stderrBuf);
  }
  throw err;
} finally {
  await stopChild(child);
}
JS

echo "[check-nsh] All checks passed."
