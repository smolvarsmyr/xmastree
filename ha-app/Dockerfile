# The app is one static binary, built by GitHub Actions for every architecture and
# attached to the GitHub release matching the app version, so installing only downloads it.
ARG BUILD_FROM=alpine:3.22
FROM ${BUILD_FROM}

ARG BUILD_ARCH=amd64
ARG BUILD_VERSION

RUN apk add --no-cache ca-certificates \
    && wget -q -O /usr/bin/xmastree-cli \
       "https://github.com/smolvarsmyr/xmastree/releases/download/ha-app-v${BUILD_VERSION}/xmastree-cli-${BUILD_ARCH}" \
    && chmod +x /usr/bin/xmastree-cli \
    && /usr/bin/xmastree-cli help > /dev/null

# Start the program directly. Home Assistant may build on its own base image, whose s6-overlay
# /init only works as process 1; Home Assistant runs a small init as process 1 instead, so that
# entrypoint must not be used.
ENTRYPOINT ["/usr/bin/xmastree-cli"]
CMD ["serve", "--addon"]
