# syntax=docker/dockerfile:1.7
#
# upbeat-web — multi-stage build.
#   1. builder: compiles the Leptos front-end to WASM and the axum server
#   2. runtime: Ubuntu 24.04 with sox, flac, ffmpeg and Python 3.12 (tidal-dl-ng
#      requires >=3.12,<3.13, which Debian bookworm/trixie do not ship)

ARG RUST_VERSION=1
FROM rust:${RUST_VERSION}-bookworm AS builder
WORKDIR /src

RUN rustup target add wasm32-unknown-unknown

# wasm-bindgen CLI must match the wasm-bindgen crate version in Cargo.lock
COPY Cargo.lock ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    WBG=$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/"/,"",$3); print $3; exit}' Cargo.lock) && \
    echo "installing wasm-bindgen-cli $WBG" && \
    cargo install --locked wasm-bindgen-cli --version "$WBG"

COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    ./scripts/build-web.sh release && \
    cargo build --release --locked -p upbeat-web && \
    cp target/release/upbeat-web /usr/local/bin/upbeat-web

# ---------------------------------------------------------------------------
FROM ubuntu:24.04 AS runtime
ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
        sox libsox-fmt-all flac ffmpeg \
        python3 python3-venv python3-pip \
        ca-certificates tini git \
    && rm -rf /var/lib/apt/lists/*

# tidal-dl-ng: upstream was removed from PyPI/GitHub, so the default is a
# maintained fork. Override with --build-arg TIDAL_DL_NG_SPEC=... or pass an
# empty value to skip it (it can still be installed later from Settings).
# The sed fixes a bare `from config import` in the fork's cli.py/gui.py.
ARG TIDAL_DL_NG_SPEC="git+https://github.com/r3ferrei/tidal-dl-ng-1.git"
RUN if [ -n "$TIDAL_DL_NG_SPEC" ]; then \
        python3 -m venv /opt/tidal && \
        /opt/tidal/bin/pip install --no-cache-dir --disable-pip-version-check "$TIDAL_DL_NG_SPEC" && \
        sed -i 's/^from config import /from tidal_dl_ng.config import /' \
            /opt/tidal/lib/python3*/site-packages/tidal_dl_ng/*.py && \
        ln -s /opt/tidal/bin/tidal-dl-ng /usr/local/bin/tidal-dl-ng && \
        HOME=/tmp tidal-dl-ng --help > /dev/null ; \
    else echo "tidal-dl-ng not bundled (install it from Settings)"; fi

COPY --from=builder /usr/local/bin/upbeat-web /usr/local/bin/upbeat-web

ENV UPBEAT_DATA_DIR=/data \
    UPBEAT_INBOX_DIR=/music/inbox \
    UPBEAT_OUTPUT_DIR=/music/output \
    UPBEAT_BIND=0.0.0.0:8080 \
    RUST_LOG=info
RUN mkdir -p /data /music/inbox /music/output
VOLUME ["/data", "/music"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
    CMD python3 -c "import urllib.request,sys; urllib.request.urlopen('http://127.0.0.1:8080/api/stats', timeout=4)" || exit 1
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["upbeat-web"]
