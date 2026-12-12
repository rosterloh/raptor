# raptor server image, built from the repo root:
#   docker build -f docker/Dockerfile -t raptor .
# Same features as the .deb: the embedded web console and OTLP export.

FROM rust:1.100-trixie AS build
WORKDIR /src
# Must equal raptor-ui's `dioxus = "=0.7.10"` (and mise.toml).
ARG DIOXUS_CLI_VERSION=0.7.10
RUN curl -L --proto '=https' --tlsv1.2 -sSf \
      https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash \
 && cargo binstall -y --locked dioxus-cli@${DIOXUS_CLI_VERSION}
COPY . .
# rustup installs the toolchain and wasm target pinned in rust-toolchain.toml.
# embed-ui embeds the whole dx output dir, so clear stale hashed assets first.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    rm -rf target/dx/raptor-ui/release \
 && dx build --release --package raptor-ui \
 && cargo build --release -p raptor --features embed-ui,otel \
 && cp target/release/raptor /usr/local/bin/raptor

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /var/lib/raptor raptor \
 && mkdir -p /var/lib/raptor/artifacts /etc/raptor \
 && chown -R raptor:raptor /var/lib/raptor
COPY --from=build /usr/local/bin/raptor /usr/local/bin/raptor
USER raptor
WORKDIR /var/lib/raptor
ENV RAPTOR_BIND=0.0.0.0:8088 \
    RAPTOR_DATABASE_URL=sqlite:///var/lib/raptor/raptor.db?mode=rwc \
    RAPTOR_ARTIFACT_DIR=/var/lib/raptor/artifacts
VOLUME /var/lib/raptor
EXPOSE 8088
ENTRYPOINT ["raptor"]
# The file is optional: without it, config comes from RAPTOR_* variables only.
CMD ["serve", "--config", "/etc/raptor/raptor.toml"]
