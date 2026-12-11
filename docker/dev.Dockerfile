ARG RUST_VERSION=1.100
FROM rust:${RUST_VERSION}-trixie
RUN apt-get update && apt-get install -y --no-install-recommends \
      libvips-dev libheif-plugin-aomenc libheif-plugin-dav1d \
      ffmpeg gifsicle fonts-dejavu-core libvips-tools imagemagick pkg-config \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add rustfmt clippy
COPY docker/policy.xml /etc/ImageMagick-7/policy.xml
WORKDIR /src
