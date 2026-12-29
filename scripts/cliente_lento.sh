#!/usr/bin/env bash
# Demuestra que un cliente con subida lenta no frena a los demas.
# Manda un pedido grande despacio (--limit-rate) y, mientras tanto, mide cuanto
# tarda un pedido normal a /health: tiene que tardar milisegundos. Si el servidor
# leyera las conexiones de a una, tardaria lo que dura la subida lenta.
# El pedido grande no es una solicitud valida, asi que no guarda nada: el
# servidor lo lee entero y responde 400.
#
# Uso: ./cliente_lento.sh [RATE=50k] [URL=http://localhost:8080]
# El servidor tiene que estar corriendo (cargo run) en otra terminal.
set -u
RATE=${1:-50k}
URL=${2:-http://localhost:8080}
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT

# 1. Genero un archivo grande (~1.4 MB), para que la subida tarde lo suficiente
#    como para notar un bloqueo.
{
  echo "solid big"
  for _ in $(seq 1 15000); do
    printf 'facet normal 0 0 -1\n outer loop\n  vertex 0 0 0\n  vertex 10 0 0\n  vertex 0 10 0\n endloop\nendfacet\n'
  done
  echo "endsolid big"
} > "$DIR/grande.stl"
echo "STL de prueba: $(du -h "$DIR/grande.stl" | cut -f1)"

# 2. Medida de referencia: cuanto tarda /health con el servidor tranquilo.
curl -s -o /dev/null -w "referencia (servidor tranquilo) -> %{time_total}s\n" "$URL/api/v1/health"

# 3. Lanzo la subida lenta en segundo plano.
echo "Lanzando subida lenta a $RATE ..."
curl -s -o /dev/null -w "subida lenta -> HTTP %{http_code} en %{time_total}s\n" \
  --limit-rate "$RATE" -X POST "$URL/api/v1/print-requests" \
  --data-binary "@$DIR/grande.stl" &
LENTO_PID=$!

# 4. Mientras el lento sube, mido un pedido normal.
sleep 1
curl -s -o /dev/null -w "pedido normal (con cliente lento activo) -> %{time_total}s\n" "$URL/api/v1/health"

wait "$LENTO_PID"
