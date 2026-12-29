# Imagen del backend LMA. Identica a Dockerfile.backend para builds por componente y raíz.
# Etapa 1: compila el backend Rust.
FROM rust:1.98.1-slim-bookworm AS backend-builder

WORKDIR /app
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY migrations ./migrations

RUN cargo build --release

# Etapa 2: ejecuta el backend (API + PrusaSlicer) como usuario sin privilegios.
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata prusa-slicer \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd -r lma -g 10001 \
    && useradd -r -g lma -u 10001 lma

WORKDIR /app
COPY --chown=lma:lma --from=backend-builder /app/target/release/proyecto-lma /app/proyecto-lma
COPY --chown=lma:lma slicer ./slicer

RUN mkdir -p /app/data/files \
    && chown -R 10001:10001 /app \
    && chmod -R 0775 /app/data

ENV HOST=0.0.0.0 \
    PORT=8080 \
    FILES_DIR=/app/data/files \
    SLICER_PROGRAM=prusa-slicer \
    SLICER_PROFILE=/app/slicer/config.ini \
    TZ=America/Argentina/Buenos_Aires

USER lma
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD ["/app/proyecto-lma", "healthcheck"]

CMD ["/app/proyecto-lma"]
