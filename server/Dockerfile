# syntax=docker/dockerfile:1
# Build from the repository root:  docker build -f server/Dockerfile .
# Compiles in the official Rust image, runs on distroless (binary + glibc, no shell).

FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
# Only the server is built here: drop the desktop app (Tauri) from the workspace so its
# dependencies aren't needed.
RUN sed -i 's/, "src-tauri"//' Cargo.toml
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release -p design-desk-server \
 && cp target/release/design-desk-server /design-desk-server \
 && mkdir -p /data

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /design-desk-server /design-desk-server
# Owned by the distroless "nonroot" user (65532) so a fresh volume is writable.
COPY --from=build --chown=65532:65532 /data /data
ENV DD_ADDR=0.0.0.0:8080 \
    DD_DB=/data/design-desk.db
VOLUME ["/data"]
EXPOSE 8080
USER nonroot
HEALTHCHECK --interval=60s --timeout=5s --start-period=10s --retries=3 \
  CMD ["/design-desk-server", "healthcheck"]
ENTRYPOINT ["/design-desk-server"]
