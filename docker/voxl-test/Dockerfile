# syntax=docker/dockerfile:1.7
#
# Headless Xvfb + openbox + xterm/xclock test target running tembo/voxl.

ARG RUST_VERSION=1.94
ARG DEBIAN_SUITE=trixie

FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS builder
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      pkg-config clang libclang-dev libx264-dev libyuv-dev libopus-dev esbuild \
 && rm -rf /var/lib/apt/lists/*
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo install voxl-server --locked --no-default-features

FROM debian:${DEBIAN_SUITE}-slim AS runtime
RUN set -eux; \
    apt-get update; \
    X264_PKG="$(apt-cache search --names-only '^libx264-[0-9]+$' | awk '{print $1}' | head -n1)"; \
    YUV_PKG="$(apt-cache search --names-only '^libyuv[0-9]*$' | awk '{print $1}' | head -n1)"; \
    apt-get install -y --no-install-recommends \
      "$X264_PKG" "$YUV_PKG" libopus0 ca-certificates \
      xvfb openbox xterm x11-apps fonts-dejavu-core fonts-nanum tini; \
    rm -rf /var/lib/apt/lists/*; \
    mkdir -p /tmp/.X11-unix; \
    chmod 1777 /tmp/.X11-unix; \
    useradd --create-home --uid 10001 --shell /bin/bash voxl; \
    mkdir -p /home/voxl/Downloads; \
    printf 'Hello from voxl test container!\n' > /home/voxl/Downloads/hello.txt; \
    chown -R voxl:voxl /home/voxl

COPY --from=builder /usr/local/cargo/bin/voxl /usr/local/bin/voxl
COPY entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 755 /usr/local/bin/entrypoint.sh

USER voxl
WORKDIR /home/voxl
ENV HOME=/home/voxl LANG=C.utf8 LC_ALL=C.utf8
EXPOSE 6901
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["/usr/local/bin/entrypoint.sh"]
