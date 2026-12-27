# Tallyset server and dashboard. Run as an unprivileged user on a distroless base; data in /data.
#
#   docker run --rm -i -v tallyset:/data ghcr.io/bloopdex/tallyset admin bootstrap   (password on standard input)
#   docker run -v tallyset:/data -p 8470:8470 -v ./tls:/tls:ro \
#     -e TALLYSET_TLS_CERT=/tls/cert.pem -e TALLYSET_TLS_KEY=/tls/key.pem ghcr.io/bloopdex/tallyset
#
# Behind a TLS-terminating proxy instead: `... ghcr.io/bloopdex/tallyset serve --allow-plaintext`.
# See docs/operations.md.

FROM node:26-bookworm-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --ignore-scripts
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p tallyset-cli && mkdir /data

FROM gcr.io/distroless/cc-debian12:nonroot
LABEL org.opencontainers.image.source="https://github.com/bloopdex/tallyset" \
      org.opencontainers.image.description="Tallyset: configuration delivery with per-instance adoption tracking" \
      org.opencontainers.image.licenses="Apache-2.0"
COPY --from=build /src/target/release/tallyset /usr/local/bin/tallyset
COPY --from=web /src/web/dist /usr/share/tallyset/web
COPY --from=build --chown=65532:65532 /data /data
ENV TALLYSET_DATA=/data TALLYSET_WEB=/usr/share/tallyset/web TALLYSET_LISTEN=0.0.0.0:8470
VOLUME /data
EXPOSE 8470
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/tallyset"]
CMD ["serve"]
