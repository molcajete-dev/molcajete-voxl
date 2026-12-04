# syntax=docker/dockerfile:1.7
#
# molcajete-voxl image: external voxl plugin server with embedded web player.
#
#   docker build -t molcajete-voxl .
#
# CARGO_PROFILE=release (default) produces smaller release binaries.
# Use `--build-arg CARGO_PROFILE=profiling` to keep line tables for CPU profiling.

ARG RUST_VERSION=1.94
ARG DEBIAN_SUITE=trixie
ARG BUN_VERSION=1.4.0

# ---------------------------------------------------------------------------
FROM oven/bun:${BUN_VERSION} AS web-build
WORKDIR /src/web
COPY web/package.json web/bun.lock ./
RUN bun install --frozen-lockfile
COPY web/ ./
RUN set -eux; \
    bun run typecheck; \
    bun run build; \
    mkdir -p /out; \
    cp -r dist /out/web; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS server-build
ARG CARGO_PROFILE=release
WORKDIR /src
COPY . .
COPY --from=web-build /out/web /src/web/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    cargo build --locked --profile "${CARGO_PROFILE}"; \
    mkdir -p /out/bin; \
    cp "target/${CARGO_PROFILE}/molcajete-voxl" /out/bin/; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM debian:${DEBIAN_SUITE}-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin molcajete
LABEL org.opencontainers.image.source="https://github.com/molcajete-dev/molcajete-voxl" \
      org.opencontainers.image.url="https://github.com/molcajete-dev/molcajete-voxl" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.vendor="molcajete-dev" \
      org.opencontainers.image.title="molcajete-voxl" \
      org.opencontainers.image.description="voxl external protocol plugin for molcajete"
COPY --from=server-build /out/bin/molcajete-voxl /usr/local/bin/molcajete-voxl
ENTRYPOINT ["/usr/bin/tini", "--"]
ENV MOLCAJETE_VOXL_LISTEN=0.0.0.0:4832
USER molcajete
EXPOSE 4832
CMD ["molcajete-voxl"]
