FROM rust:1.85-bookworm AS builder

WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY . .

RUN cargo build --release --locked -p flashmap-cli

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgcc-s1 libssl3 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/flashmap /usr/local/bin/flashmap

WORKDIR /workspace
USER nobody:nogroup

ENTRYPOINT ["/usr/local/bin/flashmap", "mcp"]
