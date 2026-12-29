#!/usr/bin/env bash
# Crea una solicitud con un modelo 3D, con los mismos pasos que la página:
# crear la solicitud, subir el archivo en segmentos de 64 KB y confirmar el envío.
# Uso: ./subir_solicitud.sh ARCHIVO [NOMBRE=Prueba] [EMAIL=prueba@example.com] [URL=http://localhost:8080]
set -euo pipefail
ARCHIVO=${1:?"Uso: $0 ARCHIVO [NOMBRE] [EMAIL] [URL]"}
NOMBRE=${2:-Prueba}
EMAIL=${3:-prueba@example.com}
API=${4:-http://localhost:8080}/api/v1
SEGMENTO=65536
SEG_TMP=$(mktemp)
trap 'rm -f "$SEG_TMP"' EXIT

# Hace un POST y devuelve la respuesta. Si el servidor responde un error, lo muestra y corta.
post() {
  local ruta=$1 respuesta codigo
  shift
  respuesta=$(curl -sS -w $'\n%{http_code}' -X POST "$API$ruta" "$@")
  codigo=${respuesta##*$'\n'}
  respuesta=${respuesta%$'\n'*}
  if [[ $codigo != 2* ]]; then
    echo "POST $ruta -> HTTP $codigo: $respuesta" >&2
    return 1
  fi
  echo "$respuesta"
}

solicitud=$(post /print-requests \
  --data-urlencode "name=$NOMBRE" \
  --data-urlencode "email=$EMAIL" \
  --data-urlencode "description=Solicitud de prueba" \
  -d "params_unknown=true")
id=$(grep -oE '"id":[0-9]+' <<<"$solicitud" | head -n 1 | cut -d: -f2)
ticket=$(grep -oE 'LMA-[0-9]{4}-[0-9]{2}-[0-9]+' <<<"$solicitud" | head -n 1)

tamano=$(wc -c <"$ARCHIVO" | tr -d ' ')
transferencia=$(post /transfers/upload \
  -d "print_request_id=$id" -d "total_size=$tamano" -d "copies=1" \
  --data-urlencode "name=$(basename "$ARCHIVO")")
transfer_id=$(grep -oE '"transfer_id":"[^"]+"' <<<"$transferencia" | cut -d'"' -f4)

# Cada segmento es [número: u16][largo del id: u16][id][bytes], en big-endian.
u16() { printf "\\x$(printf %02x $(($1 / 256)))\\x$(printf %02x $(($1 % 256)))"; }
for ((n = 0; n * SEGMENTO < tamano; n++)); do
  {
    u16 "$n"
    u16 "${#transfer_id}"
    printf %s "$transfer_id"
    dd if="$ARCHIVO" bs=$SEGMENTO skip="$n" count=1 2>/dev/null
  } >"$SEG_TMP"
  post /transfers/upload/chunk -H "Content-Type: application/octet-stream" \
    --data-binary "@$SEG_TMP" >/dev/null
done

post "/print-requests/$id/submitted" >/dev/null
echo "Solicitud $ticket enviada ($EMAIL)"
