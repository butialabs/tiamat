set -u
/tmp/tiamat serve -config testdata/tiamat.test.yaml > /tmp/server.log 2>&1 &
sleep 1
B=http://127.0.0.1:8080
t() {
  h=$1; p=$2; shift 2
  out=$(curl -s -o /tmp/out.bin -w '%{http_code} %{content_type} %{size_download}' -H "Host: $h" "$@" "$B$p")
  dims=$(vipsheader /tmp/out.bin 2>/dev/null | sed 's/.*: //' | cut -d, -f1)
  echo "$out | $dims | $h$p"
}
A="Accept: image/avif,image/webp,*/*"
t i.teste.com /i/_/rs:fill:300:200/samples/example.jpg
t i.teste.com /i/_/rs:fill:300:200/samples/example.jpg -H "$A"
t i.teste.com /i/_/rs:fit:400:400/samples/example.jpg -H "Accept: image/webp"
t i.teste.com /i/_/pr:thumb/samples/person.jpg
t i.teste.com /i/_/rs:fill:300:300/g:face/samples/person.jpg
t i.teste.com /i/_/w:500/samples/cmyk.jpg
t i.teste.com /i/_/w:500/samples/orient.jpg
t i.teste.com /i/_/w:200/samples/earth.gif
t i.teste.com /i/_/w:200/samples/earth.gif -H "$A"
t i.teste.com /i/_/w:200/samples/earth.gif@mp4
t i.teste.com /i/_/w:200/samples/earth.gif@webm
t i.teste.com /i/_/rs:fill:200:120/samples/earth.gif@gif
t i.teste.com /i/_/w:200/bl:1/samples/earth.gif@gif
t i.teste.com /i/_/w:300/samples/doc.pdf
t i.teste.com /i/_/w:300/pg:2/samples/doc.pdf@png
t i.teste.com /i/_/w:200/samples/art.psd
t i.teste.com /i/_/w:320/samples/video.mp4
t i.teste.com /i/_/w:320/vt:p:50/samples/video.webm
t i.teste.com /i/_/samples/logo.svg
t i.teste.com /i/_/w:300/samples/logo.svg@png
t i.teste.com /i/_/samples/evil.svg
t i.teste.com /i/_/w:100/samples/image.avif
t i.teste.com /i/_/w:100/samples/image.heic
t i.teste.com /i/_/w:100/samples/grad16.tif
t i.teste.com /i/_/rs:fill:150:150/rc:30/samples/alpha.png
t i.teste.com /i/_/w:300/bl:3/sa:0.2/br:20/co:1.2/samples/example.jpg
t i.teste.com /i/_/w:300/pix:10/gs/samples/example.jpg
t i.teste.com /i/_/w:300/pd:20/bg:ff0000/samples/example.jpg
t i.teste.com /i/_/rs:fit:400:400:0:1/samples/example.jpg@png
t i.teste.com /i/_/w:300/t:10/rot:90/fl:1/samples/example.jpg
t i.teste.com /i/_/c:0.5:0.5:noea/w:200/samples/example.jpg
t i.teste.com /i/_/w:300/wmt:VGlhbWF0/samples/example.jpg
t i.teste.com /i/_/w:300/wmu:d20vbG9nby5wbmc/samples/example.jpg
t i.teste.com /i/_/w:300/wmu:d20vbG9nby5wbmc/wm:1:re:0.05:10/wms:40/samples/example.jpg
t i.teste.com /i/_/w:300/wmu:d20vbG9nby5wbmc/wm:1:ch/wms:40/samples/earth.gif
t i.teste.com /i/_/w:300/wmu:d20vbG9nby5wbmc/wm:1:ce/wmr:45/wmsh:3/samples/example.jpg
t i.teste.com /i/_/w:300/mb:3000/samples/person.jpg
t i.teste.com /i/_/raw:1/samples/example.jpg
t i.teste.com /i/_/w:100/samples/bomb.png
t i.teste.com /i/_/w:100/samples/bomb2.png
t i.teste.com /i/_/w:100/samples/missing.jpg
t i.teste.com /i/_/w:100/../tiamat.test.yaml
t i.teste.com /i/_/w:100/samples/%2e%2e/%2e%2e/tiamat.test.yaml
t i.teste.com /i/_/bogus:1/samples/example.jpg
t unknown.com /i/_/w:100/samples/example.jpg
t ambiente.com /i/_/w:100/samples/example.jpg
t i.site.com /_/w:100/samples/example.jpg
echo "--- info"
curl -s -H "Host: i.teste.com" $B/i/info/_/samples/person.jpg; echo
curl -s -H "Host: i.teste.com" $B/i/info/_/samples/video.mp4; echo
echo "--- headers"
curl -s -D - -o /dev/null -H "Host: i.teste.com" -H "$A" $B/i/_/rs:fill:300:200/samples/example.jpg | grep -iv "^date"
ET=$(curl -s -D - -o /dev/null -H "Host: i.teste.com" $B/i/_/w:100/samples/example.jpg | grep -i etag | cut -d' ' -f2 | tr -d '\r')
curl -s -o /dev/null -w "conditional: %{http_code}\n" -H "Host: i.teste.com" -H "If-None-Match: $ET" $B/i/_/w:100/samples/example.jpg
echo "--- evil svg output"; curl -s -H "Host: i.teste.com" $B/i/_/samples/evil.svg; echo
echo "--- server log errors"; grep -i '"level":"ERROR"' /tmp/server.log | head -5
