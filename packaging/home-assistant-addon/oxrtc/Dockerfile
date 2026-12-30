ARG BUILD_FROM=ghcr.io/home-assistant/base-debian:trixie
ARG OXRTC_IMAGE=ghcr.io/iyotee/oxrtc:0.3.0-ffmpeg
FROM ${OXRTC_IMAGE} AS oxrtc
FROM ${BUILD_FROM}
COPY --from=oxrtc /usr/local/bin/oxrtc /usr/local/bin/oxrtc-exec /usr/local/bin/
# hadolint ignore=DL3008
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg && rm -rf /var/lib/apt/lists/*
