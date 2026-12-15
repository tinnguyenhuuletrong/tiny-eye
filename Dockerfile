# syntax=docker/dockerfile:1
# tiny-eye: one binary with the web UI embedded, plus the pinned DuckDB extensions it loads.
#   docker build -t tiny-eye .
#   docker run -p 127.0.0.1:7070:7070 -p 127.0.0.1:4317:4317 -v tiny-eye-data:/data tiny-eye
# The /data volume is the config folder: tiny-eye.yaml (written on the first start, edit it in
# place or with TINY_EYE__SECTION__KEY variables), dashboards/, data/, and their git history.
#
# BINARY=source (default) compiles tiny-eye here. BINARY=dist takes the binary and extensions from
# release tarballs unpacked in release-bin/ (the release workflow: they are built natively there,
# so arm64 is not compiled under emulation).
ARG BINARY=source

# Node: the major version in .nvmrc (the current LTS).
FROM node:26-bookworm-slim AS ui
WORKDIR /src
COPY api ./api
COPY ui/package.json ui/package-lock.json ./ui/
RUN cd ui && npm ci --no-audit --no-fund
COPY ui ./ui
RUN cd ui && npm run build

FROM rust:1-bookworm AS build
# DuckDB's bundled C++ build is memory hungry: cap parallel jobs (raise on big builders) and skip
# debug info in the image build.
ARG BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${BUILD_JOBS} CARGO_PROFILE_RELEASE_DEBUG=false
WORKDIR /src
# The exact Rust version comes from rust-toolchain.toml; install it before the sources so this
# layer stays cached until the version is bumped.
COPY rust-toolchain.toml .
RUN rustup install
COPY . .
COPY --from=ui /src/ui/dist ./ui/dist
# One target cache per architecture (amd64 and arm64 build in parallel). Touching build.rs makes
# it run again, so the UI just copied in is embedded even when the cached target looks fresh.
ARG TARGETARCH
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,id=tiny-eye-target-${TARGETARCH} \
    touch crates/server/build.rs && \
    cargo build --release --bin tiny-eye && cp target/release/tiny-eye /tiny-eye

# DuckDB extensions pinned to the bundled DuckDB version (D12: shipped, never auto-installed).
FROM debian:bookworm-slim AS ext
ARG DUCKDB_VERSION=v2.0.1
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates && rm -rf /var/lib/apt/lists/*
# Each download is checked against tools.sha256, as `make ext` does (security #71).
COPY tools.sha256 /tools.sha256
RUN plat="linux_$(dpkg --print-architecture)" && mkdir -p "/ext/${DUCKDB_VERSION}/${plat}" && cd /ext && \
    for e in ducklake httpfs icu postgres_scanner; do \
      f="${DUCKDB_VERSION}/${plat}/${e}.duckdb_extension"; \
      curl -sSfL "https://extensions.duckdb.org/${f}.gz" | gunzip > "$f" && \
      grep -E "  duckdb_ext/${f}\$" /tools.sha256 | sed 's|  duckdb_ext/|  |' | sha256sum -c --quiet - || exit 1; \
    done

FROM scratch AS from-source
COPY --from=build /tiny-eye /out/tiny-eye
COPY --from=ext /ext /out/duckdb_ext

FROM scratch AS from-dist
ARG TARGETARCH
COPY release-bin/tiny-eye-linux-${TARGETARCH}/tiny-eye /out/tiny-eye
COPY release-bin/tiny-eye-linux-${TARGETARCH}/duckdb_ext /out/duckdb_ext

FROM from-${BINARY} AS bin

FROM debian:bookworm-slim
# git: the config folder's history (every saved change is a commit).
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates git && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /home/tinyeye tinyeye && mkdir -p /data && chown tinyeye /data
COPY --from=bin /out/tiny-eye /usr/local/bin/tiny-eye
COPY --from=bin /out/duckdb_ext /usr/local/bin/duckdb_ext
# The extensions sit next to the binary, where the default finds them. Listening on every
# interface is the one choice the image makes; the rest is in /data/tiny-eye.yaml, which the
# first start writes (dashboards/ beside it, data/ under it), like a Postgres data directory:
# TINY_EYE_HOME makes /data the default config folder.
ENV TINY_EYE_HOME=/data TINY_EYE__SERVER__LISTEN=0.0.0.0:7070
USER tinyeye
WORKDIR /data
VOLUME /data
# 7070: HTTP (API, web UI, OTLP/HTTP, remote-write, Loki); 4317: OTLP/gRPC (server.otlp_grpc_listen)
EXPOSE 7070 4317
ENTRYPOINT ["tiny-eye"]
