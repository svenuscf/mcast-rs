FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo test --locked --jobs 4 && cargo build --release --locked --jobs 4

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends iproute2 tcpdump procps openssh-client \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/mcast-rs /usr/local/bin/mcast-rs
WORKDIR /work
ENV TERM=xterm-256color
ENTRYPOINT ["mcast-rs"]
