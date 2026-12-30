#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"

HOST="${HOST:-127.0.0.1}"
PORT="${PORT:-8787}"
DIST_DIR="${NSH_DIST_DIR:-$SCRIPT_DIR/dist}"
PASSCODE="${GILIGILI_PASSCODE:-}"
ALLOW_PUBLIC="${ALLOW_PUBLIC:-0}"
TRUST_PROXY="${TRUST_PROXY:-0}"
ALLOWED_ORIGIN="${ALLOWED_ORIGIN:-}"
DO_BUILD=0

usage() {
  cat <<'EOF'
Usage: apps/web/nsh/start.sh [options]

Options:
  --lan                      Bind 0.0.0.0 with LAN IP guard enabled
  --host <addr>              Bind address (default: 127.0.0.1, or HOST env)
  --port <port>              Listen port (default: 8787, or PORT env)
  --passcode <secret>        Enable family passcode gate (or GILIGILI_PASSCODE env)
  --build                    Build dist/ via build.sh before starting
  --allow-public             Allow non-LAN client IPs (or ALLOW_PUBLIC=1)
  --trust-proxy              Trust X-Forwarded-For/Proto (or TRUST_PROXY=1)
  --allowed-origin <origin>  Allow a single explicit CORS origin
  --dist <dir>               Static dist directory (default: apps/web/nsh/dist)
  -h, --help                 Show this help
EOF
}

is_truthy() {
  case "$(printf '%s' "${1:-}" | tr '[:upper:]' '[:lower:]')" in
    1|true|yes) return 0 ;;
    *) return 1 ;;
  esac
}

while (($# > 0)); do
  case "$1" in
    --lan)
      HOST="0.0.0.0"
      shift
      ;;
    --host)
      (($# >= 2)) || { echo "Missing value after --host" >&2; exit 1; }
      HOST="$2"
      shift 2
      ;;
    --host=*)
      HOST="${1#*=}"
      shift
      ;;
    --port)
      (($# >= 2)) || { echo "Missing value after --port" >&2; exit 1; }
      PORT="$2"
      shift 2
      ;;
    --port=*)
      PORT="${1#*=}"
      shift
      ;;
    --passcode)
      (($# >= 2)) || { echo "Missing value after --passcode" >&2; exit 1; }
      PASSCODE="$2"
      shift 2
      ;;
    --passcode=*)
      PASSCODE="${1#*=}"
      shift
      ;;
    --dist)
      (($# >= 2)) || { echo "Missing value after --dist" >&2; exit 1; }
      DIST_DIR="$2"
      shift 2
      ;;
    --dist=*)
      DIST_DIR="${1#*=}"
      shift
      ;;
    --build)
      DO_BUILD=1
      shift
      ;;
    --allow-public)
      ALLOW_PUBLIC=1
      shift
      ;;
    --allow-public=*)
      ALLOW_PUBLIC="${1#*=}"
      shift
      ;;
    --trust-proxy)
      TRUST_PROXY=1
      shift
      ;;
    --trust-proxy=*)
      TRUST_PROXY="${1#*=}"
      shift
      ;;
    --allowed-origin)
      (($# >= 2)) || { echo "Missing value after --allowed-origin" >&2; exit 1; }
      ALLOWED_ORIGIN="$2"
      shift 2
      ;;
    --allowed-origin=*)
      ALLOWED_ORIGIN="${1#*=}"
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

if ! [[ "$PORT" =~ ^[0-9]+$ ]] || (( PORT < 1 || PORT > 65535 )); then
  echo "Invalid port: $PORT (expected 1-65535)" >&2
  exit 1
fi

if ! command -v node >/dev/null 2>&1; then
  echo "Node.js >= 22 is required, but 'node' was not found in PATH." >&2
  exit 1
fi

NODE_VERSION="$(node -v 2>/dev/null || true)"
NODE_MAJOR="$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0)"
if ! [[ "$NODE_MAJOR" =~ ^[0-9]+$ ]] || (( NODE_MAJOR < 22 )); then
  echo "Node.js >= 22 is required (found ${NODE_VERSION:-unknown})." >&2
  exit 1
fi

DIST_DIR="$(node -e 'const p=require("node:path"); console.log(p.resolve(process.argv[1]));' "$DIST_DIR")"

if (( DO_BUILD == 1 )) || [[ ! -f "$DIST_DIR/giligili-nsh.wasm" ]]; then
  if [[ "$DIST_DIR" != "$SCRIPT_DIR/dist" ]] && (( DO_BUILD == 0 )); then
    echo "Missing $DIST_DIR/giligili-nsh.wasm. Pass --build or build dist/ first." >&2
    exit 1
  fi
  NSH_JS="$ROOT_DIR/outputs/mobile/build/sources/nsh-runtime/crates/nsh-platform-web/web/nsh.js"
  if [[ ! -f "$NSH_JS" ]]; then
    echo "Missing pinned NSH runtime at $NSH_JS." >&2
    echo "Checkout it first: rev=\$(tr -d '[:space:]' < scripts/mobile/nsh.rev) && bash scripts/mobile/nsh-checkout outputs/mobile/build/sources/nsh-runtime \"\$rev\" && git -C outputs/mobile/build/sources/nsh-runtime apply patches/nsh/core-test-id.patch" >&2
    exit 1
  fi
  echo "[giligili-web] Building NSH WebAssembly bundle..."
  bash "$SCRIPT_DIR/build.sh"
  DIST_DIR="$SCRIPT_DIR/dist"
fi

if [[ ! -f "$DIST_DIR/giligili-nsh.wasm" ]]; then
  echo "Build finished without $DIST_DIR/giligili-nsh.wasm" >&2
  exit 1
fi

echo "GiliGili NSH Web"
if [[ "$HOST" == "0.0.0.0" || "$HOST" == "::" ]]; then
  echo "  本机访问:   http://127.0.0.1:${PORT}"
  LAN_IPS="$(node -e '
    const os = require("node:os");
    const seen = new Set();
    for (const list of Object.values(os.networkInterfaces())) {
      for (const info of list || []) {
        if (info.family !== "IPv4" || info.internal) continue;
        const [a, b] = info.address.split(".").map((n) => Number.parseInt(n, 10));
        const isLan =
          a === 10 ||
          (a === 172 && b >= 16 && b <= 31) ||
          (a === 192 && b === 168) ||
          (a === 100 && b >= 64 && b <= 127);
        if (isLan) seen.add(info.address);
      }
    }
    for (const ip of seen) console.log(ip);
  ')"
  if [[ -n "$LAN_IPS" ]]; then
    while IFS= read -r ip; do
      [[ -z "$ip" ]] && continue
      echo "  局域网访问: http://${ip}:${PORT}  (TV 模式: http://${ip}:${PORT}/?device=tv)"
    done <<< "$LAN_IPS"
  else
    echo "  局域网访问: 未检测到可用局域网 IPv4，请使用主机局域网 IP:${PORT}"
  fi
else
  echo "  访问地址:   http://${HOST}:${PORT}"
fi

if is_truthy "$ALLOW_PUBLIC"; then
  echo "  访问范围:   允许公网 IP (--allow-public，请务必配置反向代理 HTTPS 与访问口令)"
else
  echo "  访问范围:   仅限局域网/回环地址"
fi

if [[ -n "$PASSCODE" ]]; then
  echo "  访问口令:   已启用"
else
  echo "  访问口令:   未启用"
fi

export HOST
export PORT
export NSH_DIST_DIR="$DIST_DIR"
export GILIGILI_PASSCODE="$PASSCODE"
export ALLOW_PUBLIC
export TRUST_PROXY
export ALLOWED_ORIGIN

exec node "$SCRIPT_DIR/server.mjs"
