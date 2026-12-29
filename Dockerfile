FROM rust:1.85-slim-bookworm AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked --bin zragy-mcp

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 zragy

COPY --from=builder /src/target/release/zragy-mcp /usr/local/bin/zragy-mcp
RUN chmod 755 /usr/local/bin/zragy-mcp

USER zragy
ENV HOME=/home/zragy

ENTRYPOINT ["/usr/local/bin/zragy-mcp"]
