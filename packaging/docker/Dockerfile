FROM rust:1.85-alpine AS builder
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --target x86_64-unknown-linux-musl

FROM alpine:3.21
RUN apk add --no-cache ca-certificates bash curl
WORKDIR /app
COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/aimen /usr/local/bin/aimen
COPY manifests /app/manifests
COPY config.example.toml /app/config.toml
EXPOSE 18780
VOLUME ["/var/lib/aimen"]
ENTRYPOINT ["/usr/local/bin/aimen", "--config", "/app/config.toml"]
