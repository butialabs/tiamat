#!/bin/sh
: "${COMPOSE_FILE:=compose-dev.yml}"; export COMPOSE_FILE
B=${B:-http://localhost:8080}
fail=0
check() {
  want=$1; host=$2; path=$3; shift 3
  got=$(curl -s -o /dev/null -w '%{http_code} %{content_type}' -H "Host: $host" "$@" "$B$path")
  case "$got" in
    "$want"*) echo "ok   $got  $host$path" ;;
    *) echo "FAIL $got (want $want)  $host$path"; fail=1 ;;
  esac
}
sign() { docker compose exec -T tiamat tiamat sign -site "$1" "$2" | head -1; }

S=$(sign site "rs:fill:300:200/g:face/samples/person.jpg")
check "200 image/avif" i.site.com "$S" -H "Accept: image/avif,image/webp"
check "200 image/webp" i.site.com "$S" -H "Accept: image/webp"
check "200 image/jpeg" i.site.com "$S"
check "200 image/jpeg" i.site.com "$(sign site 'pr:thumb/samples/example.jpg')"
check "200 video/mp4"  i.site.com "$(sign site 'w:200/samples/earth.gif@mp4')"
check "200 video/webm" i.site.com "$(sign site 'w:200/samples/earth.gif@webm')"
check "200 image/gif"  i.site.com "$(sign site 'rs:fill:200:120/samples/earth.gif@gif')"
check "200 image/jpeg" i.site.com "$(sign site 'w:320/vt:p:50/samples/video.mp4@jpg')"
check "404"            i.site.com "$(sign site 'w:200/samples/missing.jpg')"
check "403"            i.site.com "/_/w:200/samples/example.jpg"
check "403"            i.site.com "$(sign site 'w:200/samples/example.jpg' | sed 's/w:200/w:201/')"
check "200 image/jpeg" i.teste.com "/i/_/w:200/samples/example.jpg"
check "200 image/jpeg" ambiente.com "/i/_/w:200/samples/example.jpg"
check "200 image/jpeg" i.teste.com "/i/_/w:200/plain/local:///samples/example.jpg"
check "200 image/jpeg" i.site.com "$(sign site 'w:200/plain/s3://site-media/uploads/samples/example.jpg@jpg')"
check "400"            i.site.com "$(sign site 'w:200/plain/s3://other/uploads/samples/example.jpg@jpg')"
check "200 image/jpeg" i.site.com "$(sign site 'w:200/wmu:czM6Ly9zaXRlLW1lZGlhL3VwbG9hZHMvd20vbG9nby5wbmc/wmr:45/samples/example.jpg@jpg')"
check "400"            i.site.com "$(sign site 'w:200/wmu:czM6Ly9vdGhlci91cGxvYWRzL3dtL2xvZ28ucG5n/samples/example.jpg@jpg')"
check "404"            other.com "/i/_/w:200/samples/example.jpg"

check "200 image/avif" i.site.com "$S?fmt=avif"
check "200 image/webp" i.site.com "$S?fmt=webp" -H "Accept: image/avif"
check "200 image/jpeg" i.site.com "$S?fmt=orig" -H "Accept: image/avif"
check "400"            i.site.com "$S?utm_source=x"
H=$(curl -s -D - -o /dev/null -H "Host: i.site.com" "$B$S?fmt=webp" | tr -d '\r')
for want in "cdn-cache-control: max-age=" "cache-tag: tiamat,site:site,src:" "stale-while-revalidate" "last-modified:"; do
  echo "$H" | grep -qi "$want" && echo "ok   header $want" || { echo "FAIL header $want"; fail=1; }
done
echo "$H" | grep -qi "^vary:" && { echo "FAIL vary present with ?fmt="; fail=1; } || echo "ok   no Vary with ?fmt="

ET=$(curl -s -D - -o /dev/null -H "Host: i.site.com" "$B$S" | tr -d '\r' | awk -F': ' 'tolower($1)=="etag"{print $2}')
check "304" i.site.com "$S" -H "If-None-Match: $ET"
exit $fail
