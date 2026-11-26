FROM rust:1-trixie AS build
ARG VERSION="dev"
ENV VERSION=${VERSION}
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libfontconfig-dev libfreetype-dev libwayland-dev libxcb1-dev libxkbcommon-x11-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY . .
RUN cargo build --release --locked

FROM debian:trixie-slim
ARG VERSION="dev"
ENV VERSION=${VERSION}
RUN apt-get update && apt-get install -y --no-install-recommends \
    git openssh-client ca-certificates \
    libfontconfig1 libfreetype6 libwayland-client0 libxcb1 libxkbcommon-x11-0 \
    libvulkan1 mesa-vulkan-drivers \
    fonts-noto-core fonts-noto-mono fonts-noto-color-emoji \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/gitrsui /usr/local/bin/gitrsui
CMD ["gitrsui"]
