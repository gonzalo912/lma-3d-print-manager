#!/usr/bin/env bash
# Envía N solicitudes completas en paralelo (ver subir_solicitud.sh) y cuenta cuántas se guardan.
# Uso: ./carga_concurrente.sh [N=20] [ARCHIVO=STL de prueba] [URL=http://localhost:8080]
set -u
N=${1:-20}
ARCHIVO=${2:-}
URL=${3:-http://localhost:8080}
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT

if [[ -z $ARCHIVO ]]; then
  ARCHIVO="$DIR/pieza.stl"
  # STL ASCII mínimo y válido: un tetraedro de 10 mm
  cat > "$ARCHIVO" <<'EOF'
solid tetra
facet normal 0 0 -1
 outer loop
  vertex 0 0 0
  vertex 10 0 0
  vertex 0 10 0
 endloop
endfacet
facet normal 0 -1 0
 outer loop
  vertex 0 0 0
  vertex 0 0 10
  vertex 10 0 0
 endloop
endfacet
facet normal -1 0 0
 outer loop
  vertex 0 0 0
  vertex 0 10 0
  vertex 0 0 10
 endloop
endfacet
facet normal 0.577 0.577 0.577
 outer loop
  vertex 10 0 0
  vertex 0 0 10
  vertex 0 10 0
 endloop
endfacet
endsolid tetra
EOF
elif [[ ! -f $ARCHIVO ]]; then
  echo "No existe el archivo: $ARCHIVO" >&2
  exit 1
fi

SUBIR="$(dirname "$0")/subir_solicitud.sh"

echo "Lanzando $N solicitudes concurrentes a $URL ..."
inicio=$(date +%s%N)
for i in $(seq 1 "$N"); do
  bash "$SUBIR" "$ARCHIVO" "Cliente $i" "cliente$i@example.com" "$URL" >"$DIR/resp_$i.txt" 2>&1 &
done
wait
fin=$(date +%s%N)

cat "$DIR"/resp_*.txt
echo
echo "Completas: $(cat "$DIR"/resp_*.txt | grep -c '^Solicitud LMA-') de $N en $(((fin - inicio) / 1000000)) ms"
