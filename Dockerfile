# syntax=docker/dockerfile:1
#
# oxrtc's images, made from the release archives and nothing else: the binary
# that is in the image is the very one the archive of the same release holds
# (its checksum is read from SHA256SUMS before it is unpacked).
#
#   python scripts/release_local.py --out dist          # or a release's assets, in dist/
#   docker buildx build --target plain  -t oxrtc .
#   docker buildx build --target ffmpeg -t oxrtc:ffmpeg .
#   docker buildx build --platform linux/amd64,linux/arm64,linux/arm/v7 ...
#
# plain   oxrtc and oxrtc-exec on a distroless base (glibc, the certificates
#         authorities, no shell): for sources an FFmpeg is not needed for.
# ffmpeg  the same on Debian 13 with its FFmpeg 7.1 (a line the CI tests) for
#         transcodes, stills and FFmpeg sources.
#
# The configuration is /config/oxrtc.yaml. Ports: 1984/tcp the API and the web
# interface, 8554/tcp RTSP, 8555 UDP and TCP WebRTC media. docs/PACKAGING.md.

# The bases, by digest: the image of a release does not change under it.
# Dependabot (.github/dependabot.yml) proposes the next ones.
ARG DISTROLESS=gcr.io/distroless/cc-debian13:nonroot@sha256:29ee70762214fe8190cea04ef1c0a84a8365879e047ce8f911ae5a5ab2355fa2
ARG DEBIAN=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

# The archive of the image's architecture, checked, unpacked. It runs on the
# build machine's own architecture: nothing of it is emulated.
FROM --platform=$BUILDPLATFORM ${DEBIAN} AS unpack
ARG TARGETARCH
ARG TARGETVARIANT
COPY dist/ /dist/
RUN set -eu; \
    case "${TARGETARCH}${TARGETVARIANT}" in \
      amd64)   platform=linux-amd64 ;; \
      arm64)   platform=linux-arm64 ;; \
      armv7)   platform=linux-armv7 ;; \
      armv6)   platform=linux-armv6 ;; \
      *) echo "no release archive for linux/${TARGETARCH}${TARGETVARIANT}" >&2; exit 1 ;; \
    esac; \
    cd /dist; \
    set -- oxrtc-*-"$platform".tar.gz; \
    test "$#" -eq 1 && test -f "$1"; \
    grep -F " $1" SHA256SUMS | sha256sum -c -; \
    mkdir -p /unpack /config; \
    tar -xzf "$1" -C /unpack --strip-components=1; \
    chmod 0755 /unpack/oxrtc /unpack/oxrtc-exec; \
    chown -R 65532:65532 /config

FROM ${DEBIAN} AS ffmpeg
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="oxrtc" \
      org.opencontainers.image.description="A real-time media gateway for IP cameras, with FFmpeg" \
      org.opencontainers.image.source="https://github.com/iyotee/oxrtc" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"
RUN set -eu; \
    apt-get update; \
    apt-get install -y --no-install-recommends ffmpeg ca-certificates; \
    rm -rf /var/lib/apt/lists/*; \
    groupadd --system --gid 65532 oxrtc; \
    useradd --system --uid 65532 --gid 65532 --home-dir /config --no-create-home --shell /usr/sbin/nologin oxrtc
COPY --from=unpack /unpack/oxrtc /unpack/oxrtc-exec /usr/local/bin/
COPY --from=unpack --chown=65532:65532 /config /config
COPY --from=unpack /unpack/LICENSE-MIT /unpack/LICENSE-APACHE /unpack/THIRD_PARTY_NOTICES.txt /usr/share/doc/oxrtc/
USER 65532:65532
WORKDIR /config
VOLUME /config
EXPOSE 1984/tcp 8554/tcp 8555/tcp 8555/udp
ENTRYPOINT ["/usr/local/bin/oxrtc"]
CMD ["-config", "/config/oxrtc.yaml"]

# Last, so that a build with no --target is the plain image.
FROM ${DISTROLESS} AS plain
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="oxrtc" \
      org.opencontainers.image.description="A real-time media gateway for IP cameras" \
      org.opencontainers.image.source="https://github.com/iyotee/oxrtc" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"
COPY --from=unpack /unpack/oxrtc /unpack/oxrtc-exec /usr/local/bin/
COPY --from=unpack --chown=65532:65532 /config /config
COPY --from=unpack /unpack/LICENSE-MIT /unpack/LICENSE-APACHE /unpack/THIRD_PARTY_NOTICES.txt /usr/share/doc/oxrtc/
USER 65532:65532
WORKDIR /config
VOLUME /config
EXPOSE 1984/tcp 8554/tcp 8555/tcp 8555/udp
ENTRYPOINT ["/usr/local/bin/oxrtc"]
CMD ["-config", "/config/oxrtc.yaml"]
