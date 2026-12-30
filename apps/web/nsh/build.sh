#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../../.." && pwd)"
DIST_DIR="$SCRIPT_DIR/dist"
NSH_WEB_DIR="$ROOT_DIR/outputs/mobile/build/sources/nsh-runtime/crates/nsh-platform-web/web"

if [[ ! -f "$NSH_WEB_DIR/nsh.js" ]]; then
  echo "Missing nsh.js at $NSH_WEB_DIR/nsh.js" >&2
  exit 1
fi

if ! command -v wasm-bindgen >/dev/null 2>&1; then
  echo "Missing wasm-bindgen CLI in PATH" >&2
  exit 1
fi

wasm_opt_supported() {
  local bin="$1"
  [[ -x "$bin" ]] || return 1
  local ver
  ver="$("$bin" --version 2>/dev/null | grep -oE '[0-9]+' | head -n 1 || true)"
  [[ -n "$ver" && "$ver" -ge 120 ]]
}

resolve_wasm_opt() {
  if [[ -n "${WASM_OPT:-}" ]]; then
    if wasm_opt_supported "$WASM_OPT"; then
      printf '%s\n' "$WASM_OPT"
      return 0
    fi
    echo "Configured WASM_OPT=$WASM_OPT is missing or older than Binaryen 120" >&2
    return 1
  fi
  if command -v wasm-opt >/dev/null 2>&1; then
    local path_bin
    path_bin="$(command -v wasm-opt)"
    if wasm_opt_supported "$path_bin"; then
      printf '%s\n' "$path_bin"
      return 0
    fi
  fi
  local candidate
  shopt -s nullglob
  for candidate in "$HOME"/.cache/giligili-web/binaryen-*/bin/wasm-opt; do
    if wasm_opt_supported "$candidate"; then
      shopt -u nullglob
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  shopt -u nullglob
  echo "Missing Binaryen wasm-opt >= 120 (required for Asyncify). Set WASM_OPT, add wasm-opt to PATH, or install under \$HOME/.cache/giligili-web/binaryen-*/bin/wasm-opt." >&2
  return 1
}

WASM_OPT_BIN="$(resolve_wasm_opt)"

if [[ ${1:-} == --check-tools ]]; then
  exit 0
fi

export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--cfg getrandom_backend=\"custom\""

cargo build \
  --manifest-path "$SCRIPT_DIR/Cargo.toml" \
  --target wasm32-unknown-unknown \
  --release

TARGET_DIR="$(
  python3 -c 'import json, subprocess, sys
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--manifest-path", sys.argv[1], "--format-version", "1", "--no-deps"]))
print(meta["target_directory"])' "$SCRIPT_DIR/Cargo.toml"
)"

RAW_WASM="$TARGET_DIR/wasm32-unknown-unknown/release/giligili_nsh.wasm"
if [[ ! -f "$RAW_WASM" ]]; then
  echo "Expected compiled Wasm binary at $RAW_WASM" >&2
  exit 1
fi

TMP_BG="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_BG"
}
trap cleanup EXIT

REMOVELIST_FILE="$TMP_BG/asyncify-removelist.txt"
ASYNCIFY_WASM="$TMP_BG/giligili_nsh_asyncify.wasm"

python3 - "$RAW_WASM" "$REMOVELIST_FILE" <<'PY'
import pathlib
import re
import sys

EXCLUDED_CRATES = {
    "nsh_core",
    "nsh_base",
    "nsh_engine",
    "nsh_platform_web",
    "ui_nsh_widgets",
    "taffy",
    "skrifa",
    "read_fonts",
    "harfrust",
    "font_types",
    "fontdb",
    "wuff",
    "brotli_decompressor",
    "usvg",
    "resvg",
    "tiny_skia",
    "tiny_skia_path",
    "roxmltree",
    "svgtypes",
    "simplecss",
    "kurbo",
    "pico_args",
    "image",
    "image_webp",
    "zune_jpeg",
    "zune_core",
    "png",
    "gif",
    "imagesize",
    "weezl",
    "miniz_oxide",
    "fdeflate",
    "flate2",
    "color_quant",
    "moxcms",
    "regex",
    "regex_automata",
    "regex_syntax",
    "aho_corasick",
    "markdown",
    "html5ever",
    "xml5ever",
    "markup5ever",
    "markup5ever_rcdom",
    "tendril",
    "string_cache",
    "serde",
    "serde_core",
    "serde_json",
    "giligili_demo",
    "chrono",
    "url",
    "idna",
    "idna_adapter",
    "icu_properties",
    "icu_normalizer",
    "icu_collections",
    "icu_locale_core",
    "icu_provider",
    "unicode_bidi",
    "unicode_linebreak",
    "unicode_properties",
    "unicode_script",
    "unicode_segmentation",
    "unicode_width",
    "unicode_ident",
    "unicode_vo",
    "qrcode",
    "rqrr",
    "material_colors",
    "sha2",
    "wasm_bindgen",
    "js_sys",
    "compiler_builtins",
    "base64",
    "data_url",
    "memchr",
    "semver",
    "bytes",
    "crossbeam_channel",
}

EXCLUDED_SUBMODS = {
    ("core", "fmt"),
    ("core", "num"),
    ("core", "time"),
    ("core", "str"),
    ("alloc", "fmt"),
    ("alloc", "rc"),
    ("alloc", "raw_vec"),
    ("alloc", "str"),
    ("alloc", "string"),
    ("ui_nsh", "kit"),
    ("ui_nsh", "theme"),
    ("ui_nsh", "layouts"),
    ("ui_nsh", "stage"),
    ("ui_nsh", "policy"),
}

EXCLUDED_EXACT = {
    "giligili_fiber_count",
    "giligili_fiber_take_next",
    "giligili_fiber_stack_top",
    "giligili_fiber_asyncify_data",
    "giligili_fiber_prepare_enter",
    "giligili_fiber_on_suspend",
    "giligili_fiber_current_slot",
    "giligili_fiber_has_pending",
}

data = pathlib.Path(sys.argv[1]).read_bytes()
if data[:8] != b"\x00asm\x01\x00\x00\x00":
    raise SystemExit("Invalid Wasm header")

def read_leb_u32(buf, pos):
    result = 0
    shift = 0
    while True:
        byte = buf[pos]
        pos += 1
        result |= (byte & 0x7F) << shift
        if (byte & 0x80) == 0:
            return result, pos
        shift += 7

pos = 8
n = len(data)
num_imported_funcs = 0
func_names = []
while pos < n:
    sec_id = data[pos]
    pos += 1
    sec_len, payload_start = read_leb_u32(data, pos)
    sec_end = payload_start + sec_len
    if sec_id == 2:
        cnt, q = read_leb_u32(data, payload_start)
        for _ in range(cnt):
            ml, q = read_leb_u32(data, q)
            q += ml
            nl, q = read_leb_u32(data, q)
            q += nl
            kind = data[q]
            q += 1
            if kind == 0:
                num_imported_funcs += 1
                _, q = read_leb_u32(data, q)
            elif kind == 1:
                q += 1
                fl = data[q]
                q += 1
                _, q = read_leb_u32(data, q)
                if fl & 1:
                    _, q = read_leb_u32(data, q)
            elif kind == 2:
                fl = data[q]
                q += 1
                _, q = read_leb_u32(data, q)
                if fl & 1:
                    _, q = read_leb_u32(data, q)
            elif kind == 3:
                q += 2
    elif sec_id == 0:
        name_len, name_start = read_leb_u32(data, payload_start)
        sec_name = data[name_start:name_start + name_len].decode("utf-8", errors="replace")
        q = name_start + name_len
        if sec_name == "name":
            while q < sec_end:
                sub = data[q]
                q += 1
                sub_len, sq = read_leb_u32(data, q)
                sub_end = sq + sub_len
                if sub == 1:
                    cnt, r = read_leb_u32(data, sq)
                    for _ in range(cnt):
                        idx, r = read_leb_u32(data, r)
                        fl, r = read_leb_u32(data, r)
                        fn = data[r:r + fl].decode("utf-8", errors="replace")
                        r += fl
                        func_names.append((idx, fn))
                q = sub_end
    pos = sec_end

pat = re.compile(r'Cs[A-Za-z0-9]+_(\d+)([A-Za-z_][A-Za-z0-9_]*)')
mod_pat = re.compile(r'^(\d+)([A-Za-z_][A-Za-z0-9_]*)')
removed = []
for idx, fn in func_names:
    if idx < num_imported_funcs:
        continue
    if fn in EXCLUDED_EXACT or fn.startswith(("nsh_", "__wbindgen_")):
        removed.append(fn)
        continue
    m = pat.search(fn)
    if not m:
        continue
    crate_len = int(m.group(1))
    crate = m.group(2)[:crate_len]
    if crate in EXCLUDED_CRATES:
        removed.append(fn)
        continue
    rest = m.group(2)[crate_len:]
    m2 = mod_pat.match(rest)
    if m2:
        mod_name = m2.group(2)[:int(m2.group(1))]
        if (crate, mod_name) in EXCLUDED_SUBMODS:
            removed.append(fn)
            continue
        if crate == "core" and mod_name == "ptr" and "9drop_glue" in rest:
            removed.append(fn)
            continue

removed_set = set(removed)
if "giligili_fiber_step" in removed_set:
    raise SystemExit("Asyncify removelist must never exclude giligili_fiber_step")
for idx, fn in func_names:
    if idx < num_imported_funcs:
        continue
    m = pat.search(fn)
    if not m:
        continue
    crate = m.group(2)[:int(m.group(1))]
    if crate in ("giligili_nsh", "app_core", "nsh_client") and fn in removed_set:
        raise SystemExit(f"Asyncify removelist excluded protected {crate} symbol: {fn}")

pathlib.Path(sys.argv[2]).write_text(",".join(removed), encoding="utf-8")
PY

"$WASM_OPT_BIN" --asyncify \
  --enable-bulk-memory \
  --enable-nontrapping-float-to-int \
  --enable-sign-ext \
  --enable-mutable-globals \
  --enable-multivalue \
  --enable-reference-types \
  --pass-arg=asyncify-imports@giligili_host.giligili_bili_request \
  --pass-arg="asyncify-removelist@@$REMOVELIST_FILE" \
  "$RAW_WASM" \
  -o "$ASYNCIFY_WASM"

wasm-bindgen \
  --target web \
  --no-typescript \
  --omit-default-module-path \
  --keep-lld-exports \
  --out-dir "$TMP_BG" \
  --out-name giligili-nsh \
  "$ASYNCIFY_WASM"

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

python3 - "$TMP_BG/giligili-nsh.js" "$DIST_DIR/nsh-bindgen.js" <<'PY'
import pathlib
import re
import sys

src = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
if "function __wbg_get_imports(" not in src or "function __wbg_finalize_init(" not in src:
    raise SystemExit("Unexpected wasm-bindgen glue structure")

host_block = """const __giligiliTextDecoder = new TextDecoder();
const __giligiliTextEncoder = new TextEncoder();

const __giligiliSlotStates = new Map();
const __giligiliSlotReplies = new Map();
const __giligiliResumeQueue = [];
let __giligiliActiveSlot = -1;
let __giligiliDrainScheduled = false;
let __giligiliDrainTimer = false;
let __giligiliResumeScheduled = false;
let __giligiliFallbackReply = new Uint8Array(0);
let __giligiliHostHooks = null;

function __giligiliEncodeReply(obj) {
    return __giligiliTextEncoder.encode(JSON.stringify(obj));
}

function __giligiliGetSlotState(slot) {
    let st = __giligiliSlotStates.get(slot);
    if (!st) {
        st = { active: false, sp: 0, dataPtr: 0, pendingReq: null };
        __giligiliSlotStates.set(slot, st);
    }
    return st;
}

function __giligiliScheduleDrain(deferMacro) {
    if (deferMacro) {
        if (__giligiliDrainTimer) return;
        __giligiliDrainTimer = true;
        setTimeout(() => {
            __giligiliDrainTimer = false;
            __giligiliDrainJobs();
        }, 0);
        return;
    }
    if (__giligiliDrainScheduled) return;
    __giligiliDrainScheduled = true;
    queueMicrotask(() => {
        __giligiliDrainScheduled = false;
        __giligiliDrainJobs();
    });
}

function __giligiliScheduleResume() {
    if (__giligiliResumeScheduled) return;
    __giligiliResumeScheduled = true;
    queueMicrotask(() => {
        __giligiliResumeScheduled = false;
        __giligiliPumpResumes();
    });
}

function __giligiliStartFetch(slot, reqJson) {
    (async () => {
        let replyBytes;
        try {
            const req = JSON.parse(reqJson);
            const base = String(req.apiBase || "/bili-api").replace(/\\/+$/, "");
            const headers = { "Content-Type": "application/json" };
            if (base === "/bili-api") {
                const session = sessionStorage.getItem("gili.web.session");
                if (session) headers["X-Gili-Session"] = session;
            }
            const res = await fetch(`${base}/proxy`, {
                method: "POST",
                redirect: "error",
                headers,
                credentials: "same-origin",
                body: reqJson,
            });
            const text = await res.text();
            if (res.ok && text) {
                replyBytes = __giligiliTextEncoder.encode(text);
            } else {
                let preserved = false;
                if (text) {
                    try {
                        const parsed = JSON.parse(text);
                        if (
                            parsed &&
                            typeof parsed === "object" &&
                            typeof parsed.ok === "boolean" &&
                            typeof parsed.status === "number" &&
                            typeof parsed.body === "string"
                        ) {
                            replyBytes = __giligiliTextEncoder.encode(text);
                            preserved = true;
                        }
                    } catch {}
                }
                if (!preserved) {
                    replyBytes = __giligiliEncodeReply({
                        ok: false,
                        status: res.status || 0,
                        body: text || "",
                        error: `Proxy HTTP ${res.status || 0}`,
                    });
                }
            }
        } catch (err) {
            replyBytes = __giligiliEncodeReply({
                ok: false,
                status: 0,
                body: "",
                error: String(err && err.message ? err.message : err),
            });
        }
        __giligiliSlotReplies.set(slot, replyBytes);
        __giligiliResumeQueue.push(slot);
        __giligiliScheduleResume();
    })();
}

function __giligiliStepFiber(slot, isResume) {
    if (!wasm || !wasm.__stack_pointer || !wasm.giligili_fiber_step) return;
    if (__giligiliActiveSlot !== -1) {
        if (isResume) {
            __giligiliResumeQueue.push(slot);
            __giligiliScheduleResume();
        }
        return;
    }
    const st = __giligiliGetSlotState(slot);
    if (!isResume) {
        const stackTop = wasm.giligili_fiber_stack_top(slot) >>> 0;
        const dataPtr = wasm.giligili_fiber_asyncify_data(slot) >>> 0;
        if (!stackTop || !dataPtr) return;
        st.active = true;
        st.sp = stackTop | 0;
        st.dataPtr = dataPtr;
        st.pendingReq = null;
        __giligiliSlotReplies.set(slot, new Uint8Array(0));
    } else if (!st.active) {
        return;
    }

    const savedMainSp = wasm.__stack_pointer.value;
    let pendingReq = null;
    let suspended = false;
    let completed = false;
    __giligiliActiveSlot = slot;
    try {
        wasm.giligili_fiber_prepare_enter(slot);
        wasm.__stack_pointer.value = st.sp;
        if (isResume) {
            wasm.asyncify_start_rewind(st.dataPtr);
        }
        wasm.giligili_fiber_step(slot);
        const state = wasm.asyncify_get_state();
        if (state === 1) {
            st.sp = wasm.__stack_pointer.value;
            wasm.__stack_pointer.value = savedMainSp;
            wasm.asyncify_stop_unwind();
            wasm.giligili_fiber_on_suspend(slot);
            pendingReq = st.pendingReq;
            st.pendingReq = null;
            suspended = true;
        } else {
            wasm.__stack_pointer.value = savedMainSp;
            if (state === 2) {
                wasm.asyncify_stop_rewind();
            }
            st.active = false;
            st.sp = 0;
            st.pendingReq = null;
            __giligiliSlotReplies.delete(slot);
            completed = true;
        }
    } catch (err) {
        wasm.__stack_pointer.value = savedMainSp;
        try {
            const state = wasm.asyncify_get_state();
            if (state === 1) wasm.asyncify_stop_unwind();
            else if (state === 2) wasm.asyncify_stop_rewind();
        } catch {}
        try {
            wasm.giligili_fiber_on_suspend(slot);
        } catch {}
        st.active = false;
        st.sp = 0;
        st.pendingReq = null;
        __giligiliSlotReplies.delete(slot);
        console.error("[giligili-fiber] fiber step failed:", err);
    } finally {
        __giligiliActiveSlot = -1;
    }

    if (suspended) {
        if (pendingReq !== null) {
            __giligiliStartFetch(slot, pendingReq);
        } else {
            __giligiliSlotReplies.set(
                slot,
                __giligiliEncodeReply({
                    ok: false,
                    status: 0,
                    body: "",
                    error: "Missing pending proxy request payload",
                }),
            );
            __giligiliResumeQueue.push(slot);
            __giligiliScheduleResume();
        }
    } else if (completed && isResume) {
        if (wasm && wasm.giligili_fiber_has_pending && wasm.giligili_fiber_has_pending()) {
            __giligiliScheduleDrain(false);
        }
    }
}

function __giligiliDrainJobs() {
    if (!wasm || !wasm.giligili_fiber_take_next || __giligiliActiveSlot !== -1) return;
    const maxBatch = Math.max(1, (wasm.giligili_fiber_count ? wasm.giligili_fiber_count() : 4) | 0);
    let launched = 0;
    while (launched < maxBatch) {
        const slot = wasm.giligili_fiber_take_next();
        if (slot < 0) break;
        launched += 1;
        __giligiliStepFiber(slot, false);
    }
    if (wasm.giligili_fiber_has_pending && wasm.giligili_fiber_has_pending()) {
        if (launched >= maxBatch) {
            __giligiliScheduleDrain(true);
        }
    }
}

function __giligiliPumpResumes() {
    if (!wasm || __giligiliActiveSlot !== -1) return;
    while (__giligiliResumeQueue.length > 0) {
        const slot = __giligiliResumeQueue.shift();
        __giligiliStepFiber(slot, true);
    }
    if (wasm.giligili_fiber_has_pending && wasm.giligili_fiber_has_pending()) {
        __giligiliScheduleDrain(false);
    }
}

const __giligiliHost = {
    giligili_notify_jobs() {
        __giligiliScheduleDrain(false);
    },
    giligili_bili_request(ptr, len) {
        if (!wasm || !wasm.memory) {
            __giligiliFallbackReply = __giligiliEncodeReply({
                ok: false,
                status: 0,
                body: "",
                error: "Wasm memory unavailable",
            });
            return __giligiliFallbackReply.byteLength;
        }
        const state = wasm.asyncify_get_state ? wasm.asyncify_get_state() : 0;
        const slot = __giligiliActiveSlot >= 0
            ? __giligiliActiveSlot
            : (wasm.giligili_fiber_current_slot ? wasm.giligili_fiber_current_slot() : -1);
        if (state === 2) {
            wasm.asyncify_stop_rewind();
            const reply = slot >= 0 ? __giligiliSlotReplies.get(slot) : __giligiliFallbackReply;
            return reply ? reply.byteLength : 0;
        }
        if (slot < 0) {
            __giligiliFallbackReply = __giligiliEncodeReply({
                ok: false,
                status: 0,
                body: "",
                error: "Proxy request invoked outside fiber executor",
            });
            return __giligiliFallbackReply.byteLength;
        }
        const st = __giligiliGetSlotState(slot);
        try {
            st.pendingReq = __giligiliTextDecoder.decode(
                new Uint8Array(wasm.memory.buffer, ptr >>> 0, len >>> 0),
            );
        } catch (err) {
            const errBytes = __giligiliEncodeReply({
                ok: false,
                status: 0,
                body: "",
                error: String(err && err.message ? err.message : err),
            });
            __giligiliSlotReplies.set(slot, errBytes);
            return errBytes.byteLength;
        }
        wasm.asyncify_start_unwind(st.dataPtr);
        return 0;
    },
    giligili_bili_read(outPtr, outLen) {
        if (!wasm || !wasm.memory || outLen <= 0) return;
        const slot = __giligiliActiveSlot >= 0
            ? __giligiliActiveSlot
            : (wasm.giligili_fiber_current_slot ? wasm.giligili_fiber_current_slot() : -1);
        const reply = (slot >= 0 ? __giligiliSlotReplies.get(slot) : null) || __giligiliFallbackReply;
        if (!reply || reply.byteLength === 0) return;
        const dest = new Uint8Array(wasm.memory.buffer, outPtr >>> 0, outLen >>> 0);
        dest.set(reply.subarray(0, Math.min(outLen >>> 0, reply.byteLength)));
    },
    setHooks(hooks) {
        __giligiliHostHooks = hooks && typeof hooks === "object" ? hooks : null;
    },
    getHooks() {
        return __giligiliHostHooks;
    },
    getWasm() {
        return wasm;
    },
};
"""

out_lines = [host_block]
pattern = re.compile(r'^import\s+\*\s+as\s+([A-Za-z0-9_$]+)\s+from\s+["\']([^"\']+)["\']\s*;?\s*$')
for line in src.splitlines():
    m = pattern.match(line.strip())
    if m and not m.group(2).startswith((".", "/")):
        binding, mod_name = m.group(1), m.group(2)
        if mod_name == "giligili_host":
            out_lines.append(f"const {binding} = __giligiliHost;")
        else:
            out_lines.append(f"const {binding} = {{}};")
    else:
        out_lines.append(line)

out_lines.append("export { __wbg_get_imports as __nsh_imports, __wbg_finalize_init as __nsh_finalize, __giligiliHost };")
pathlib.Path(sys.argv[2]).write_text("\n".join(out_lines) + "\n", encoding="utf-8")
PY

if [[ -d "$TMP_BG/snippets" ]]; then
  cp -a "$TMP_BG/snippets" "$DIST_DIR/snippets"
fi

BG_WASM="$TMP_BG/giligili-nsh_bg.wasm"
"$WASM_OPT_BIN" -Oz \
  --enable-reference-types \
  --enable-bulk-memory \
  --enable-nontrapping-float-to-int \
  --enable-sign-ext \
  --enable-mutable-globals \
  --enable-multivalue \
  "$BG_WASM" \
  -o "$DIST_DIR/giligili-nsh.wasm"

cp "$NSH_WEB_DIR/nsh.js" "$DIST_DIR/nsh.js"
cp "$SCRIPT_DIR/web/index.html" "$DIST_DIR/index.html"
dist_files=(giligili-nsh.wasm nsh.js nsh-bindgen.js index.html)
shopt -s nullglob
for js_file in "$SCRIPT_DIR"/web/*.js; do
  base="$(basename "$js_file")"
  case "$base" in
    *.test.js) continue ;;
  esac
  cp "$js_file" "$DIST_DIR/$base"
  dist_files+=("$base")
done
shopt -u nullglob

for file in "${dist_files[@]}"; do
  chmod 0644 "$DIST_DIR/$file"
done

if command -v node >/dev/null 2>&1; then
  node --check "$DIST_DIR/nsh-bindgen.js"
  node - "$DIST_DIR/giligili-nsh.wasm" <<'JS'
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[2]));
const stub = {};
for (const imp of WebAssembly.Module.imports(mod)) {
  stub[imp.module] = stub[imp.module] || {};
  if (imp.kind === "function") stub[imp.module][imp.name] = () => 0;
  else if (imp.kind === "memory") stub[imp.module][imp.name] = new WebAssembly.Memory({ initial: 1 });
  else if (imp.kind === "table") stub[imp.module][imp.name] = new WebAssembly.Table({ initial: 1, element: "anyfunc" });
}
const inst = new WebAssembly.Instance(mod, stub);
const requiredExports = [
  "__stack_pointer",
  "asyncify_start_unwind",
  "asyncify_stop_unwind",
  "asyncify_start_rewind",
  "asyncify_stop_rewind",
  "asyncify_get_state",
  "giligili_fiber_count",
  "giligili_fiber_take_next",
  "giligili_fiber_stack_top",
  "giligili_fiber_asyncify_data",
  "giligili_fiber_prepare_enter",
  "giligili_fiber_on_suspend",
  "giligili_fiber_step",
  "giligili_fiber_current_slot",
  "giligili_fiber_has_pending",
];
for (const name of requiredExports) {
  if (!(name in inst.exports)) {
    throw new Error(`Missing required Wasm export: ${name}`);
  }
}
if (!(inst.exports.__stack_pointer instanceof WebAssembly.Global)) {
  throw new Error("__stack_pointer must be exported as a WebAssembly.Global");
}
const initialSp = inst.exports.__stack_pointer.value;
inst.exports.__stack_pointer.value = initialSp - 16;
if (inst.exports.__stack_pointer.value !== initialSp - 16) {
  throw new Error("__stack_pointer must be mutable");
}
inst.exports.__stack_pointer.value = initialSp;
if (inst.exports.asyncify_get_state() !== 0) {
  throw new Error("Expected initial asyncify_get_state() === 0");
}
if (inst.exports.giligili_fiber_count() < 1) {
  throw new Error("Expected giligili_fiber_count() >= 1");
}
const tbl = inst.exports.__wbindgen_externrefs;
if (tbl) {
  const off = tbl.grow(4);
  tbl.set(off, undefined);
  tbl.set(off + 1, { ok: true });
}
JS
fi

for file in "${dist_files[@]}"; do
  raw_bytes="$(wc -c < "$DIST_DIR/$file" | tr -d ' ')"
  gz_bytes="$(gzip -c "$DIST_DIR/$file" | wc -c | tr -d ' ')"
  printf "[nsh-web] %-22s raw=%10s B   gzip=%10s B\n" "$file" "$raw_bytes" "$gz_bytes"
done
