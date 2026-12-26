# Build and test environment for FlashPostgre (Rust + GPUI).
#
#   docker build -t flashpostgre-dev .
#   docker run --rm -v "$PWD:/work" -v flashpostgre-target:/cache -v flashpostgre-cargo:/usr/local/cargo/registry flashpostgre-dev cargo test
#
# The image carries the system libraries GPUI links against on Linux, plus
# mingw-w64 so the Windows target can be type-checked from Linux.
FROM rust:1-bookworm

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      pkg-config \
      libssl-dev \
      libfontconfig1-dev \
      libfreetype-dev \
      libxkbcommon-dev \
      libxkbcommon-x11-dev \
      libwayland-dev \
      libx11-xcb-dev \
      libxcb1-dev \
      libxcb-render0-dev \
      libxcb-shape0-dev \
      libxcb-xfixes0-dev \
      libvulkan-dev \
      libasound2-dev \
      libzstd-dev \
      mingw-w64 \
      cmake \
      clang \
 && rm -rf /var/lib/apt/lists/*

RUN rustup target add x86_64-pc-windows-gnu

ENV CARGO_TARGET_DIR=/cache/target \
    CARGO_TERM_COLOR=always \
    RUST_BACKTRACE=1

WORKDIR /work
