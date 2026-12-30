ARG RUST_IMAGE=rust:1.100.0-bookworm

FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS builder

ARG WASM_BINDGEN_VERSION=0.2.130
ARG WASM_BINDGEN_SHA256=9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f
ARG BINARYEN_VERSION=version_134.a
ARG BINARYEN_SHA256=1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd

RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates curl git python3 && \
    rm -rf /var/lib/apt/lists/* && \
    rustup target add wasm32-unknown-unknown

RUN set -eux; \
    arch="$(uname -m)"; \
    mkdir -p /opt/binaryen; \
    case "$arch" in \
      x86_64) \
        curl -fsSL --retry 3 "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${WASM_BINDGEN_VERSION}/wasm-bindgen-${WASM_BINDGEN_VERSION}-x86_64-unknown-linux-musl.tar.gz" -o /tmp/wasm-bindgen.tar.gz; \
        printf '%s  %s\n' "${WASM_BINDGEN_SHA256}" /tmp/wasm-bindgen.tar.gz | sha256sum --check; \
        tar -xzf /tmp/wasm-bindgen.tar.gz -C /usr/local/bin --strip-components=1 "wasm-bindgen-${WASM_BINDGEN_VERSION}-x86_64-unknown-linux-musl/wasm-bindgen"; \
        rm -f /tmp/wasm-bindgen.tar.gz; \
        curl -fsSL --retry 3 "https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN_VERSION}/binaryen-${BINARYEN_VERSION}-x86_64-linux.tar.gz" -o /tmp/binaryen.tar.gz; \
        printf '%s  %s\n' "${BINARYEN_SHA256}" /tmp/binaryen.tar.gz | sha256sum --check; \
        tar -xzf /tmp/binaryen.tar.gz -C /opt/binaryen --strip-components=1; \
        rm -f /tmp/binaryen.tar.gz; \
        ;; \
      aarch64|arm64) \
        if curl -fsSL --retry 3 "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${WASM_BINDGEN_VERSION}/wasm-bindgen-${WASM_BINDGEN_VERSION}-aarch64-unknown-linux-musl.tar.gz" -o /tmp/wasm-bindgen.tar.gz; then \
          tar -xzf /tmp/wasm-bindgen.tar.gz -C /usr/local/bin --strip-components=1 "wasm-bindgen-${WASM_BINDGEN_VERSION}-aarch64-unknown-linux-musl/wasm-bindgen"; \
          rm -f /tmp/wasm-bindgen.tar.gz; \
        else \
          cargo install --locked wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}"; \
        fi; \
        curl -fsSL --retry 3 "https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN_VERSION}/binaryen-${BINARYEN_VERSION}-aarch64-linux.tar.gz" -o /tmp/binaryen.tar.gz; \
        tar -xzf /tmp/binaryen.tar.gz -C /opt/binaryen --strip-components=1; \
        rm -f /tmp/binaryen.tar.gz; \
        ;; \
      *) \
        echo "Unsupported build architecture: $arch" >&2; \
        exit 1; \
        ;; \
    esac

ENV PATH="/opt/binaryen/bin:${PATH}"

WORKDIR /src

COPY scripts/mobile/nsh.rev scripts/mobile/nsh-checkout scripts/mobile/

RUN rev="$(tr -d '[:space:]' < scripts/mobile/nsh.rev)" && \
    mkdir -p outputs/mobile/build/sources && \
    bash scripts/mobile/nsh-checkout outputs/mobile/build/sources/nsh-runtime "$rev"

COPY Cargo.toml ./
COPY apps/mobile/Cargo.toml apps/mobile/Cargo.toml
COPY assets assets
COPY shared/app-core shared/app-core
COPY shared/danmaku-core shared/danmaku-core
COPY shared/media-core shared/media-core
COPY shared/ui-model shared/ui-model
COPY ui/nsh ui/nsh
COPY apps/web/demo apps/web/demo
COPY apps/web/nsh/Cargo.toml apps/web/nsh/Cargo.lock apps/web/nsh/build.rs apps/web/nsh/build.sh apps/web/nsh/
COPY apps/web/nsh/src apps/web/nsh/src
COPY apps/web/nsh/web apps/web/nsh/web

RUN bash apps/web/nsh/build.sh

FROM ${RUST_IMAGE} AS server
WORKDIR /src
COPY Cargo.toml ./
COPY shared/app-core shared/app-core
COPY shared/media-core shared/media-core
COPY shared/storage shared/storage
COPY shared/adapter/src/bilibili/wire.rs shared/adapter/src/bilibili/wire.rs
COPY apps/web/server/Cargo.toml apps/web/server/Cargo.lock apps/web/server/
COPY apps/web/server/src apps/web/server/src
RUN cargo build --release --locked --manifest-path apps/web/server/Cargo.toml

FROM debian:bookworm-slim AS runtime-base
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates curl && \
    rm -rf /var/lib/apt/lists/*
COPY --from=server /src/apps/web/server/target/release/giligili-web /usr/local/bin/giligili-web
WORKDIR /app
RUN install -d -m 0700 -o 1000 -g 1000 /data
ENV HOST=0.0.0.0 PORT=8787 NSH_DIST_DIR=/app/dist GILIGILI_WEB_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD curl -fsS "http://127.0.0.1:${PORT}/healthz" | grep -Eq '"wasmBytes":[1-9][0-9]*'
USER 1000:1000
CMD ["giligili-web", "--no-open"]

FROM runtime-base AS runtime-prebuilt
COPY apps/web/nsh/dist /app/dist

FROM runtime-base AS runtime
COPY --from=builder /src/apps/web/nsh/dist /app/dist
