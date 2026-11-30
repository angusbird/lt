# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The Linux image CI's checks run in, and a contributor's too:
#
#   docker build -t lt-ci -f ci/Dockerfile .
#   docker run --rm -v "$PWD:/work" -w /work --user "$(id -u):$(id -g)" lt-ci ci/check.sh
#
# The toolchain is the one `rust-toolchain.toml` pins, with clippy and rustfmt; git and procps
# (`ps`, `pgrep`), which the tests use; a C compiler, which a dependency's build script needs;
# and cargo-deny, at a pinned version checked by its sha256. No `gh`: the tests stand a fake
# in for it. The tools are
# installed for any user (the image is run as the caller, so the files it writes in the
# checkout are the caller's, and a test of a directory it may not write in is not passed by
# a root that may write anywhere).
# Its context is the checkout, of which it reads `rust-toolchain.toml` alone
# (`ci/Dockerfile.dockerignore`).
FROM debian:bookworm-slim

ARG RUSTUP_VERSION=1.28.2
ARG CARGO_DENY_VERSION=0.22.2
ARG CARGO_DENY_SHA256_X86_64=9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf
ARG CARGO_DENY_SHA256_AARCH64=e35a08517fd126a360361b316af76fbbbb55e608ce765010a9b5a537851b80fd

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git gcc libc6-dev procps \
    && rm -rf /var/lib/apt/lists/*

ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH

COPY rust-toolchain.toml /opt/toolchain/rust-toolchain.toml

RUN set -eu; \
    arch=$(uname -m); \
    curl --proto '=https' --tlsv1.2 -fsSLo /tmp/rustup-init \
        "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${arch}-unknown-linux-gnu/rustup-init"; \
    curl --proto '=https' --tlsv1.2 -fsSLo /tmp/rustup-init.sha256 \
        "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${arch}-unknown-linux-gnu/rustup-init.sha256"; \
    echo "$(cut -d' ' -f1 /tmp/rustup-init.sha256)  /tmp/rustup-init" | sha256sum -c -; \
    chmod +x /tmp/rustup-init; \
    /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain none; \
    rm /tmp/rustup-init /tmp/rustup-init.sha256; \
    cd /opt/toolchain && rustup toolchain install; \
    case $arch in \
        x86_64) sum=$CARGO_DENY_SHA256_X86_64 ;; \
        aarch64) sum=$CARGO_DENY_SHA256_AARCH64 ;; \
    esac; \
    name="cargo-deny-${CARGO_DENY_VERSION}-${arch}-unknown-linux-musl"; \
    curl --proto '=https' --tlsv1.2 -fsSLo /tmp/deny.tar.gz \
        "https://github.com/EmbarkStudios/cargo-deny/releases/download/${CARGO_DENY_VERSION}/${name}.tar.gz"; \
    echo "$sum  /tmp/deny.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/deny.tar.gz -C /tmp; \
    mv "/tmp/${name}/cargo-deny" /opt/cargo/bin/; \
    rm -rf /tmp/deny.tar.gz "/tmp/${name}"; \
    chmod -R a+rX /opt/rustup /opt/cargo

# The registry and git caches are written where the caller can: a directory of its own, which
# CI keeps between runs.
ENV CARGO_HOME=/tmp/cargo-home PATH=/opt/cargo/bin:$PATH HOME=/tmp/home
RUN mkdir -m 1777 /tmp/cargo-home /tmp/home
