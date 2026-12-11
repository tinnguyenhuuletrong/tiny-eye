#!/usr/bin/env bash
# Proves both OTLP transports end to end while the demo runs (make demo, make demo-app, traffic):
# shop-api sends over gRPC and payments over HTTP (see app/launch.ts). For each service, counts
# the spans, log lines and request-count samples tiny-eye stored in the last 10 minutes, and
# fails if any is zero. Needs curl and jq. TINY_EYE_URL defaults to http://127.0.0.1:7070.
set -euo pipefail
url="${TINY_EYE_URL:-http://127.0.0.1:7070}"

query() { curl -sf "$url/api/v1/query" -H 'Content-Type: application/json' -d "$1"; }

# One number per service: the sum of a 1-minute-step series over the last 10 minutes.
per_service() {
  query "$1" | jq -r --arg by "$2" '[.series[] | {k: .labels[$by], v: ([.points[][1]] | add)}] | map({(.k): .v}) | add // {}'
}

spans=$(per_service '{"tqs":"3","id":"spans","kind":"timeseries","time":{"from":"-10m","step":"1m"},
  "queries":[{"name":"s","spans":[{"field":"span_kind","op":">=","value":0}],"measure":{"op":"count"},"agg":{"by":["service_name"]}}]}' service_name)
logs=$(per_service '{"tqs":"3","id":"logs","kind":"timeseries","time":{"from":"-10m","step":"1m"},
  "queries":[{"name":"l","logs":[{"field":"severity_number","op":">=","value":0}],"measure":{"op":"count"},"agg":{"by":["service_name"]}}]}' service_name)
reqs=$(per_service '{"tqs":"3","id":"reqs","kind":"timeseries","time":{"from":"-10m","step":"1m"},
  "queries":[{"name":"r","metric":"http_server_request_duration_count","fn":{"op":"last"},"agg":{"op":"sum","by":["job"]}}]}' job)

fail=0
printf '%-10s %-14s %8s %8s %18s\n' service transport spans logs "requests (counter)"
for svc in shop-api:gRPC payments:HTTP/protobuf; do
  name=${svc%%:*} transport=${svc#*:}
  s=$(jq -r --arg k "$name" '.[$k] // 0' <<<"$spans")
  l=$(jq -r --arg k "$name" '.[$k] // 0' <<<"$logs")
  r=$(jq -r --arg k "$name" '.[$k] // 0' <<<"$reqs")
  printf '%-10s %-14s %8.0f %8.0f %18.0f\n' "$name" "$transport" "$s" "$l" "$r"
  for v in "$s" "$l" "$r"; do
    [[ $(jq -n "$v > 0") == true ]] || fail=1
  done
done
if [[ $fail == 1 ]]; then
  echo "FAIL: a service has no spans, logs or metrics in the last 10 minutes (is make demo-app running with traffic?)" >&2
  exit 1
fi
echo "OK: both transports delivered traces, logs and metrics"
