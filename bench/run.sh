#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"
DUR=${1:-15}
CONC=${2:-4}
WARM=3s
NET=tiamat-bench
OHA=ghcr.io/hatoo/oha:latest
COMPOSE="docker compose -f compose.yml"
OUT=results
ROUNDS=${ROUNDS:-3}
ALL="${SERVERS:-tiamat imgproxy thumbor}"
mkdir -p "$OUT"

INPUTS=(tribal-face-paint.jpg space.jpg hangover-math.gif)
for I in "${INPUTS[@]}"; do [ -f "images/$I" ] || { echo "missing bench/images/$I" >&2; exit 1; }; done

read -ra SCENARIOS <<< "${SCENARIOS:-thumb large_webp avif smart gif}"

url() {
  case "$1:$2" in
    tiamat:thumb)         echo "/_/rs:fill:300:200/q:80/tribal-face-paint.jpg@jpg" ;;
    tiamat:large_webp)    echo "/_/rs:fit:1200:0/q:80/space.jpg@webp" ;;
    tiamat:avif)          echo "/_/rs:fill:600:400/q:60/tribal-face-paint.jpg@avif" ;;
    tiamat:smart)         echo "/_/rs:fill:300:300/g:sm/q:80/tribal-face-paint.jpg@jpg" ;;
    tiamat:gif)           echo "/_/rs:fit:200:0/hangover-math.gif@gif" ;;
    imgproxy:thumb)      echo "/insecure/rs:fill:300:200/q:80/plain/local:///tribal-face-paint.jpg@jpg" ;;
    imgproxy:large_webp) echo "/insecure/rs:fit:1200:0/q:80/plain/local:///space.jpg@webp" ;;
    imgproxy:avif)       echo "/insecure/rs:fill:600:400/q:60/plain/local:///tribal-face-paint.jpg@avif" ;;
    imgproxy:smart)      echo "/insecure/rs:fill:300:300/g:sm/q:80/plain/local:///tribal-face-paint.jpg@jpg" ;;
    imgproxy:gif)        echo "/insecure/rs:fit:200:0/plain/local:///hangover-math.gif@gif" ;;
    thumbor:thumb)       echo "/unsafe/300x200/filters:quality(80)/tribal-face-paint.jpg" ;;
    thumbor:large_webp)  echo "/unsafe/1200x0/filters:format(webp):quality(80)/space.jpg" ;;
    thumbor:avif)        echo "/unsafe/600x400/filters:format(avif):quality(60)/tribal-face-paint.jpg" ;;
    thumbor:smart)       echo "/unsafe/300x300/smart/filters:quality(80)/tribal-face-paint.jpg" ;;
    thumbor:gif)         echo "/unsafe/200x0/hangover-math.gif" ;;
  esac
}
inner() { case $1 in tiamat) echo "http://tiamat:8080" ;; imgproxy) echo "http://imgproxy:8080" ;; thumbor) echo "http://thumbor:8888" ;; esac; }
outer() { case $1 in tiamat) echo "http://localhost:18080" ;; imgproxy) echo "http://localhost:18081" ;; thumbor) echo "http://localhost:18082" ;; esac; }

SAMPLES=samples
mkdir -p "$SAMPLES"

desc() {
  case $1 in
    thumb)      echo "tribal-face-paint.jpg -> fill 300x200, JPEG q80" ;;
    large_webp) echo "space.jpg -> fit 1200px wide, WebP q80" ;;
    avif)       echo "tribal-face-paint.jpg -> fill 600x400, AVIF q60" ;;
    smart)      echo "tribal-face-paint.jpg -> smart crop 300x300, JPEG q80" ;;
    gif)        echo "hangover-math.gif -> fit 200px wide, every frame" ;;
  esac
}
ext() { case $1 in image/jpeg*) echo jpg ;; image/webp*) echo webp ;; image/avif*) echo avif ;; image/gif*) echo gif ;; image/png*) echo png ;; *) echo bin ;; esac; }
kb() { awk -v b="$(wc -c < "$1")" 'BEGIN { printf "%.1f KB", b / 1024 }'; }
cell() {
  echo "<a href=\"$1\"><img src=\"$1\" width=\"$2\"></a><br>$(kb "$1")"
}

save_samples() {
  local S=$1 SC code ctype
  for SC in "${SCENARIOS[@]}"; do
    rm -f "$SAMPLES/$SC-$S".*
    read -r code ctype < <(curl -s -o "$SAMPLES/.tmp" -w '%{http_code} %{content_type}\n' "$(outer "$S")$(url "$S" "$SC")")
    if [ "$code" = 200 ]; then mv "$SAMPLES/.tmp" "$SAMPLES/$SC-$S.$(ext "$ctype")"; else rm -f "$SAMPLES/.tmp"; fi
  done
  echo "== $S: samples saved"
}

samples_md() {
  local I SC S f
  echo "## Samples"
  echo
  echo "The inputs and what each server returned for every scenario, at the settings above. Click an image for the full file; all of them are in [samples/](samples/)."
  echo
  echo "| $(printf '%s | ' "${INPUTS[@]}" | sed 's/ | $//') |"
  echo "|$(printf ':-:|%.0s' "${INPUTS[@]}")"
  echo "| $(for I in "${INPUTS[@]}"; do printf '%s | ' "$(cell "images/$I" 240)"; done | sed 's/ | $//') |"
  echo
  echo "| Scenario | $(printf '%s | ' "${LIST[@]}" | sed 's/ | $//') |"
  echo "|---|$(printf ':-:|%.0s' "${LIST[@]}")"
  for SC in "${SCENARIOS[@]}"; do
    local row="| **$SC**<br>$(desc "$SC") |"
    for S in "${LIST[@]}"; do
      f=$(ls "$SAMPLES/$SC-$S".* 2>/dev/null | head -1 || true)
      if [ -n "$f" ]; then row+=" $(cell "$f" "$([ "$SC" = gif ] && echo 200 || echo 300)") |"; else row+=" — |"; fi
    done
    echo "$row"
  done
}
mem_mib() {
  docker stats --no-stream --format '{{.MemUsage}}' "$1" | awk '{
    v=$1; u=v; gsub(/[0-9.]/,"",u); gsub(/[^0-9.]/,"",v);
    if (u=="GiB") v*=1024; else if (u=="KiB") v/=1024; else if (u=="B") v/=1048576;
    printf "%.0f", v }'
}

cpu_usec() {
  docker exec "$1" sh -c 'grep "^usage_usec" /sys/fs/cgroup/cpu.stat' | awk '{print $2}'
}

oha() { docker run --rm --cpuset-cpus 8-11 --network "$NET" "$OHA" "$@"; } # off the servers' CPUs

boot_server() {
  local S=$1
  $COMPOSE up -d --force-recreate --no-deps "$S" >/dev/null
  local C; C=$($COMPOSE ps -q "$S")
  local t0; t0=$(date +%s%N)
  until [ "$(curl -s -o /dev/null -w '%{http_code}' "$(outer "$S")$(url "$S" thumb)")" = 200 ]; do sleep 0.05; done
  local boot=$(( ($(date +%s%N) - t0) / 1000000 ))
  sleep 2
  local idle; idle=$(mem_mib "$C")
  local img; img=$(docker image inspect --format '{{.Size}}' "$(docker inspect --format '{{.Config.Image}}' "$C")")
  jq -n --arg s "$S" --argjson boot "$boot" --argjson idle "$idle" --argjson img "$img" \
    '{server:$s, boot_ms:$boot, idle_mib:$idle, image_bytes:$img}' > "$OUT/$S-meta.json"
  echo "== $S: boot ${boot} ms, idle ${idle} MiB"
}

bench_one() {
  local S=$1 SC=$2 D="$OUT/r$3"
  mkdir -p "$D"
  local C; C=$($COMPOSE ps -q "$S")
  local U; U="$(inner "$S")$(url "$S" "$SC")"
  local code ctype bytes
  read -r code ctype bytes < <(curl -s -o /dev/null -w '%{http_code} %{content_type} %{size_download}\n' "$(outer "$S")$(url "$S" "$SC")")
  if [ "$code" != 200 ]; then
    echo "   $S $SC: HTTP $code, skipped"
    jq -n --arg sc "$SC" --arg code "$code" '{scenario:$sc, error:("HTTP "+$code)}' > "$D/$S-$SC.json"
    return
  fi
  oha -z "$WARM" -c "$CONC" --no-tui --output-format quiet "$U" >/dev/null

  local cpu0; cpu0=$(cpu_usec "$C")
  ( while :; do mem_mib "$C" 2>/dev/null || echo 0; echo; done ) > "$OUT/.mem" &
  local MP=$!
  oha -z "${DUR}s" -w -c "$CONC" --no-tui --output-format json "$U" > "$OUT/.oha.json"
  kill "$MP" 2>/dev/null; wait "$MP" 2>/dev/null || true
  local cpu1; cpu1=$(cpu_usec "$C")
  local peak avg # memory samples taken during the slice
  read -r peak avg < <(grep -E '^[0-9]+$' "$OUT/.mem" | awk '{ s += $1; if ($1 > m) m = $1 } END { printf "%d %.0f\n", m, (NR ? s / NR : 0) }')

  jq --arg sc "$SC" --arg ct "$ctype" --argjson bytes "$bytes" --argjson peak "${peak:-0}" --argjson avg "${avg:-0}" \
     --argjson cpu "$(( cpu1 - cpu0 ))" '{
      scenario: $sc, content_type: $ct, bytes: $bytes, peak_mib: $peak, avg_mib: $avg,
      cpu_cores: ($cpu / 1e6 / .summary.total),
      cpu_ms_req: ($cpu / 1e3 / ([.statusCodeDistribution[]] | add)),
      rps: .summary.requestsPerSec,
      ok: ((.statusCodeDistribution["200"] // 0)),
      total: ([.statusCodeDistribution[]] | add),
      p50_ms: ((.latencyPercentiles.p50 // 0) * 1000),
      p95_ms: ((.latencyPercentiles.p95 // 0) * 1000),
      p99_ms: ((.latencyPercentiles.p99 // 0) * 1000) }' "$OUT/.oha.json" > "$D/$S-$SC.json"
  jq -r --arg s "$S" '"   \($s) \(.scenario): \(.rps*10|floor/10) req/s  p95 \(.p95_ms|round) ms  CPU \(.cpu_ms_req*10|round/10) ms/req, \(.cpu_cores*100|round/100) cores  mem \(.avg_mib)/\(.peak_mib) MiB  \(.ok)/\(.total) ok"' "$D/$S-$SC.json"
}

$COMPOSE build tiamat >/dev/null
$COMPOSE down --remove-orphans >/dev/null 2>&1 || true
rm -rf "$OUT"/r* "$OUT"/*-meta.json
read -ra LIST <<< "$ALL"

for S in "${LIST[@]}"; do boot_server "$S"; save_samples "$S"; done

if [ -n "${SAMPLES_ONLY:-}" ]; then
  $COMPOSE down >/dev/null 2>&1 || true
  { sed "/^## Samples$/,\$d" results.md; samples_md; } > results.md.tmp && mv results.md.tmp results.md
  cat results.md
  exit 0
fi
for R in $(seq 1 "$ROUNDS"); do
  echo "== round $R"
  for SC in "${SCENARIOS[@]}"; do
    for i in "${!LIST[@]}"; do # rotate who goes first
      bench_one "${LIST[$(( (i + R - 1) % ${#LIST[@]} ))]}" "$SC" "$R"
    done
  done
done
$COMPOSE down >/dev/null 2>&1 || true
rm -f "$OUT/.mem" "$OUT/.oha.json"
MED='def med: sort | .[(length-1)/2|floor];'
{
  echo "# Results"
  echo
  echo "$(date -u +%Y-%m-%d) · host: $(docker info --format '{{.NCPU}} CPUs, {{.OperatingSystem}}') · per server: 2 pinned CPUs, 2 GB · oha ${CONC} connections, ${DUR}s slices alternating servers, no cache · median of ${ROUNDS} rounds"
  echo
  echo "CPU ms/req: CPU time the server's container spent per answered request (lower is cheaper to run). CPU cores: average cores busy during the slice, out of 2. avg/peak MiB: container memory sampled during the slice."
  echo
  echo "| Scenario | Server | req/s | p50 ms | p95 ms | p99 ms | CPU ms/req | CPU cores | avg MiB | peak MiB | bytes |"
  echo "|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|"
  for SC in "${SCENARIOS[@]}"; do for S in "${LIST[@]}"; do
    ls "$OUT"/r*/"$S-$SC.json" >/dev/null 2>&1 || continue
    jq -rs --arg s "$S" "$MED"'
      if any(.[]; .error) then "| \(.[0].scenario) | \($s) | \([.[] | .error // empty][0]) | | | | | | | | |"
      else {sc: .[0].scenario, bytes: .[0].bytes, rps: (map(.rps)|med), p50: (map(.p50_ms)|med),
            p95: (map(.p95_ms)|med), p99: (map(.p99_ms)|med), peak: (map(.peak_mib)|med),
            avg: (map(.avg_mib)|med), cores: (map(.cpu_cores)|med), cms: (map(.cpu_ms_req)|med)}
        | "| \(.sc) | \($s) | \(.rps*10|round/10) | \(.p50|round) | \(.p95|round) | \(.p99|round) | \(.cms*10|round/10) | \(.cores*100|round/100) | \(.avg) | \(.peak) | \(.bytes) |" end' \
      "$OUT"/r*/"$S-$SC.json"
  done; done
  echo
  echo "| Server | boot ms | idle MiB | image MB |"
  echo "|---|--:|--:|--:|"
  for S in "${LIST[@]}"; do
    [ -f "$OUT/$S-meta.json" ] || continue
    jq -r '"| \(.server) | \(.boot_ms) | \(.idle_mib) | \(.image_bytes/1000000|floor) |"' "$OUT/$S-meta.json"
  done
  echo
  samples_md
} > results.md
cat results.md
