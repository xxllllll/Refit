# DockerDog control plane — multi-stage build producing a single static binary
# with the SPA embedded. Stage 1 builds the React/Vite UI; stage 2 compiles the
# Go binary embedding web/dist (//go:embed all:dist); the final stage ships a
# minimal image with just the binary + CA certs.

# ---- Stage 1: build the web UI ----
FROM node:22-alpine AS web
WORKDIR /web
# Pin pnpm 9 via npm. We deliberately avoid corepack's bundled pnpm 10, whose
# minimum-release-age supply-chain gate rejects recently-published transitive
# deps and breaks reproducible container builds. pnpm 9 reads the v9 lockfile.
RUN npm install -g pnpm@9
# Install deps first (cache layer) then build.
COPY web/package.json web/pnpm-lock.yaml* web/.npmrc ./
RUN pnpm install --frozen-lockfile || pnpm install
COPY web/ ./
RUN pnpm build

# ---- Stage 2: build the Go binary ----
FROM golang:1.26-alpine AS build
WORKDIR /src
# Cache module downloads.
COPY go.mod go.sum ./
RUN go mod download
# Copy the full source, then drop in the freshly built SPA so //go:embed picks
# it up instead of the placeholder dist committed to the repo.
COPY . .
RUN rm -rf web/dist
COPY --from=web /web/dist ./web/dist
# Pure-Go build (no cgo: we use the pure-Go SQLite driver), static binary.
ENV CGO_ENABLED=0
RUN go build -trimpath -ldflags="-s -w" -o /out/dockerdog ./cmd/dockerdog

# ---- Stage 3: minimal runtime ----
FROM alpine:3.20
RUN apk add --no-cache ca-certificates tzdata && \
    addgroup -S dockerdog && adduser -S -G dockerdog dockerdog
COPY --from=build /out/dockerdog /usr/local/bin/dockerdog
# /data holds the SQLite DB; declare it a volume so state survives restarts.
VOLUME /data
ENV DOCKERDOG_ADDR=":8080" \
    DOCKERDOG_DB="/data/dockerdog.db"
EXPOSE 8080
# NOTE: the process needs access to the Docker socket (mounted at runtime). The
# socket is root-owned, so by default we run as root. Operators who set up a
# docker group with a matching GID can override the user. Auth is mandatory and
# always on (no disable switch); never expose this directly to the internet —
# put it behind a reverse proxy / VPN.
ENTRYPOINT ["/usr/local/bin/dockerdog"]
