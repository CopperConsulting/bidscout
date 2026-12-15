# bidscout — container image (Docker and Podman, same file).
#
#   docker build -t bidscout .
#   docker run --rm bidscout --help
#   podman build -t bidscout .
#   podman run --rm bidscout --help
#
# No secrets, keys, or models are baked into this image. AI defaults to
# rules-only; local models (Ollama) are opt-in only and are never required.
# The registry in data/ is writable by the non-root runtime user so
# discover/add/check can update it inside the container; mount a volume
# over /app/data to persist it.

# ---- build stage ----
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

# ---- final stage: minimal runtime, non-root ----
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home bidscout
WORKDIR /app
COPY --from=build /src/target/release/bidscout /usr/local/bin/bidscout
COPY --chown=10001:10001 data ./data
USER 10001:10001
ENTRYPOINT ["bidscout"]
CMD ["--help"]
