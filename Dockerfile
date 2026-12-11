# syntax=docker/dockerfile:1

ARG RUST_VERSION=1.100
ARG DEBIAN=trixie

FROM rust:${RUST_VERSION}-${DEBIAN} AS deps
RUN apt-get update && apt-get install -y --no-install-recommends libvips-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src

FROM deps AS build
ARG VERSION=dev
COPY Cargo.toml Cargo.lock build.rs ./
COPY vips ./vips
COPY smart/facefinder ./smart/facefinder
COPY webui/static ./webui/static
COPY webui/templates ./webui/templates
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    TIAMAT_VERSION=${VERSION} cargo build --release --locked \
    && mkdir -p /out && cp target/release/tiamat /out/tiamat

FROM debian:${DEBIAN}-slim AS runtime
LABEL org.opencontainers.image.licenses="AGPL-3.0-only"
RUN apt-get update && apt-get install -y --no-install-recommends \
      libvips42t64 libheif-plugin-aomenc libheif-plugin-dav1d \
      ffmpeg gifsicle libjemalloc2 fonts-dejavu-core ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && ln -s /usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2 /usr/local/lib/libjemalloc.so.2
COPY docker/policy.xml /etc/ImageMagick-7/policy.xml
COPY --from=build --chmod=0755 /out/tiamat /usr/local/bin/tiamat
COPY LICENSE NOTICE /usr/share/doc/tiamat/

ENV LD_PRELOAD=/usr/local/lib/libjemalloc.so.2 \
    OMP_NUM_THREADS=1 \
    MALLOC_CONF=background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:1000 \
    TIAMAT_CONFIG=/etc/tiamat/tiamat.yaml \
    VIPS_WARNING=0

USER nobody
EXPOSE 8080
EXPOSE 8081
HEALTHCHECK --interval=30s --timeout=3s CMD ["tiamat", "healthcheck"]
ENTRYPOINT ["tiamat"]
CMD ["serve"]
