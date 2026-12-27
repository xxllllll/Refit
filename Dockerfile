# Refit — multi-stage static build producing a single `refit` binary
# with the Chinese SPA embedded via rust-embed.
#
# Stage 1: Build React 19 / Vite 6 SPA (native BUILDPLATFORM, arch-independent)
# Stage 2: Compile static Rust binary (musl + rustls + bundled SQLite)
# Stage 3: Minimal Alpine runtime with ca-certificates & Asia/Shanghai tzdata

# ---- Stage 1: build the web UI ----
FROM --platform=$BUILDPLATFORM node:22-alpine AS web
WORKDIR /web
RUN npm install -g pnpm@12
COPY web/package.json web/pnpm-lock.yaml* web/pnpm-workspace.yaml* web/.npmrc* ./
RUN pnpm install --frozen-lockfile || pnpm install
COPY web/ ./
RUN pnpm build

# ---- Stage 2: build the Rust binary ----
FROM rust:1.92-alpine AS build
ARG TARGETARCH
WORKDIR /src
# musl-dev & gcc are required for compiling bundled libsqlite3-sys;
# all TLS uses pure-Rust rustls so no OpenSSL headers are needed.
RUN apk add --no-cache musl-dev gcc pkgconfig

# Copy manifests & lockfile first for dependency caching
COPY Cargo.toml Cargo.lock* ./
COPY crates/protocol/Cargo.toml crates/protocol/Cargo.toml
COPY crates/engine/Cargo.toml crates/engine/Cargo.toml
COPY crates/server/Cargo.toml crates/server/Cargo.toml

# Copy actual sources and built frontend assets
COPY crates ./crates
COPY --from=web /web/dist ./web/dist

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target,id=refit-target-${TARGETARCH} \
    if [ -f Cargo.lock ]; then \
        cargo build --release --locked --bin refit; \
    else \
        cargo build --release --bin refit; \
    fi \
    && cp target/release/refit /out-refit

# ---- Stage 3: minimal runtime ----
FROM alpine:3.21
RUN apk add --no-cache ca-certificates tzdata \
    && cp /usr/share/zoneinfo/Asia/Shanghai /etc/localtime \
    && echo "Asia/Shanghai" > /etc/timezone \
    && mkdir -p /data

COPY --from=build /out-refit /usr/local/bin/refit

VOLUME /data
ENV TZ="Asia/Shanghai" \
    REFIT_ADDR="0.0.0.0:8080" \
    REFIT_DATA_DIR="/data" \
    RUST_LOG="info,refit=info"

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/refit"]
CMD ["server"]
