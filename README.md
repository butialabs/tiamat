# Tiamat
```
(`-')      _     (`-')  _ <-. (`-')   (`-')  _ (`-')      
( OO).->  (_)    (OO ).-/    \(OO )_  (OO ).-/ ( OO).->   
/    '._  ,-(`-')/ ,---.  ,--./  ,-.) / ,---.  /    '._   
|'--...__)| ( OO)| \ /`.\ |   `.'   | | \ /`.\ |'--...__) 
`--.  .--'|  |  )'-'|_.' ||  |'.'|  | '-'|_.' |`--.  .--' 
   |  |  (|  |_/(|  .-.  ||  |   |  |(|  .-.  |   |  |    
   |  |   |  |'->|  | |  ||  |   |  | |  | |  |   |  |    
   `--'   `--'   `--' `--'`--'   `--' `--' `--'   `--'
```

[![Website](https://img.shields.io/website?url=https%3A%2F%2Ftiamat.butialabs.com&label=website)](https://tiamat.butialabs.com)
[![CI](https://img.shields.io/github/actions/workflow/status/butialabs/tiamat/ci.yml?branch=main&label=CI)](https://github.com/butialabs/tiamat/actions/workflows/ci.yml)
[![Version](https://img.shields.io/github/v/tag/butialabs/tiamat?label=version)](https://github.com/butialabs/tiamat/tags)
[![Docker image](https://img.shields.io/badge/ghcr.io-butialabs%2Ftiamat-2496ed?logo=docker&logoColor=white)](https://github.com/orgs/butialabs/packages/container/package/tiamat)
[![Rust](https://img.shields.io/badge/rust-1.100%2B-b7410e?logo=rust)](Cargo.toml)
[![License](https://img.shields.io/github/license/butialabs/tiamat)](LICENSE)

On-the-fly image processor in Rust and libvips. One instance serves many hosts, each with its own source (S3, local directory or HTTP), keys and rules. It runs behind a CDN, so the result cache is optional.

**Test on [tiamat.butialabs.com](https://tiamat.butialabs.com)**

## Benchmark

Requests per second against imgproxy 4.0.27 and Thumbor 7.8.0, all in Docker on the same 2 pinned CPUs with 2 GB, the same images and equal settings (JPEG/WebP q80, AVIF q60, progressive JPEG, every GIF frame kept, no result cache):

| Scenario | Tiamat | imgproxy | Thumbor |
|---|--:|--:|--:|
| 12 MP JPEG -> 300x200 JPEG | **120** | 46.0 | 78.4 |
| 16 MP JPEG -> 1200px WebP | **19.2** | 13.6 | 15.7 |
| 12 MP JPEG -> 600x400 AVIF | **38.9** | 30.8 | 12.3 |
| Smart crop 300x300 | **85.7** | 40.5 | 9.4 |
| Animated GIF (33 frames) -> 200px GIF | **11.8** | 6.7 | 11.1 |

CPU time per image (lower is cheaper to run) and memory under load, average / peak:

| Scenario | Tiamat CPU | imgproxy CPU | Thumbor CPU | Tiamat MiB | imgproxy MiB | Thumbor MiB |
|---|--:|--:|--:|--:|--:|--:|
| 12 MP JPEG -> 300x200 JPEG | **14.0 ms** | 23.9 ms | 14.4 ms | **52 / 56** | 57 / 61 | 99 / 99 |
| 16 MP JPEG -> 1200px WebP | **103 ms** | 128 ms | 106 ms | **72 / 83** | 101 / 107 | 111 / 113 |
| 12 MP JPEG -> 600x400 AVIF | **50.9 ms** | 54.5 ms | 148 ms | **86 / 93** | 97 / 104 | 113 / 113 |
| Smart crop 300x300 | **20.6 ms** | 31.6 ms | 197 ms | **58 / 61** | 60 / 64 | 195 / 254 |
| Animated GIF -> 200px GIF | 168 ms | 264 ms | **162 ms** | **48 / 53** | 87 / 92 | 110 / 114 |

Full table, method and the images each server returned, side by side: [bench/results.md](bench/results.md#samples); reproduce with `./bench/run.sh`.

# Imgproxy Compatible

Put your imgproxy key and salt (same hex values) in `signing.keys` and its signed URLs keep working, as long as the image is inside the site's source:

| Source | Accepted, plain or base64 |
|---|---|
| `http` | URLs below `base_url` |
| `s3` | `s3://{bucket}/{prefix}/...` |
| `local` | `local:///...`, relative to `root` |

Any other source URL gets 400.

**Rotating keys:** `signing.keys` is a list and any pair verifies. Add the new pair to Tiamat and imgproxy, switch whatever signs your URLs, then remove the old pair once the old URLs are out of use. `tiamat sign` uses the first pair.

**Not compatible:**

- Encrypted paths: `/enc/` uses AES-256-GCM; generate them with `tiamat sign -encrypt`.
- `/info` signatures, which are kept separate from image signatures.
- Source URLs with a query string, and relative base64 sources (`IMGPROXY_BASE_URL`).
- Truncated signatures (`IMGPROXY_SIGNATURE_SIZE`).
- Options missing from the [table below](#url).
- Watermark:** `wm` opacity replaces the site's, the default position is the site's, `wmt` uses the site's font and color without Pango markup and `wmu` only works in presets when `encryption.required` is on.

# URL builders

- [PHP](url-builders/tiamat.php)
- [JavaScript](url-builders/tiamat.js)
- [Python](url-builders/tiamat.py)
- [Java](url-builders/Tiamat.java)
- [C#](url-builders/Tiamat.cs)
- [Ruby](url-builders/tiamat.rb)

## Run

```sh
docker run -p 8080:8080 \
  -v $PWD/tiamat.yaml:/etc/tiamat/tiamat.yaml:ro \
  -v /storage:/storage:ro \
  ghcr.io/butialabs/tiamat
```

| Command | |
|---|---|
| `tiamat serve -config tiamat.yaml` | Start the server. `SIGHUP` reloads sites. |
| `tiamat check -config tiamat.yaml` | Validate the config and open the sources. |
| `tiamat sign -site NAME "rs:fill:300:200/a.jpg"` | Print a signed URL and the source cache tag. Flags: `-encrypt`, `-expires 24h`, `-info`. |
| `tiamat genkey` | Print new signing and encryption keys. |

Every setting is in [tiamat.example.yaml](tiamat.example.yaml).

## WebUI

An optional page to edit, test and apply `tiamat.yaml`. It is off by default and always asks for a password.

| Env | Default | |
|---|---|---|
| `TIAMAT_WEBUI` | `false` | `1` turns it on |
| `TIAMAT_WEBUI_PASSWORD` | | required when on, at least 12 characters |
| `TIAMAT_WEBUI_LISTEN` | `:8081` | its own listener; never route it through the CDN |

## Sites

```yaml
sites:
  - name: site
    hosts: ["i.site.com"]                 # wildcards allowed: "*.cdn.site.com"
    source: { type: s3, bucket: site-media, prefix: uploads/ }
  - name: teste
    hosts: ["i.teste.com", "ambiente.com"]
    path_prefix: /i                       # ambiente.com/i/...
    source: { type: local, root: /storage/teste.com }
```

A URL only carries a relative path: `local` is confined to its root with cap-std (`..` and symlinks cannot leave it), `s3` to its prefix, `http` to its base URL (private IPs and cross-host redirects are refused). Unknown hosts get 404.

## URL

```
/{signature}/{option}/.../{path}[@format]
/{signature}/{options}/enc/{encrypted path}[@format]
/info/{signature}/{path}                  -> JSON (size, pages, faces, AI label...)
```

Signature: `base64url(HMAC-SHA256(key, salt + "/options/path"))`, or `_` when `allow_unsigned`. Without `@format`/`f:`, the format follows `Accept` (AVIF > WebP > original) with `Vary: Accept`, or `?fmt=` (see [CDN](#cdn)).

| Option | Example | |
|---|---|---|
| `rs` | `rs:fill:300:200:0:0` | type (`fit`, `fill`, `fill-down`, `force`, `auto`), width, height, enlarge, extend |
| `w`, `h`, `s`, `dpr` | `w:800`, `dpr:2` | |
| `el`, `ex` | `ex:1:no` | enlarge; extend with gravity |
| `g` | `g:sm`, `g:face`, `g:fp:0.3:0.6`, `g:fr:l:t:r:b`, `g:soea:10:10` | smart, faces, focal point, focal region, compass + offset |
| `c` | `c:0.5:0.5:ce` | crop (fractions ≤1 or source pixels) |
| `t`, `pd` | `t:10`, `pd:10:20` | trim, padding (CSS order) |
| `rot`, `fl`, `bg` | `rot:90`, `fl:1:0`, `bg:ffffff` | |
| `bl`, `sh`, `pix`, `br`, `co`, `sa`, `gs`, `rc` | `bl:3`, `rc:20` | blur, sharpen, pixelate, brightness, contrast, saturation, grayscale, round corners |
| `wm` | `wm:0.5:soea:10:10:0.2`, `wm:0` | watermark: opacity, position, x, y, scale. Offsets between -1 and 1 are fractions of the result. `re` tiles, `ch` is a chessboard; x and y are then the spacing |
| `wmu`, `wmt` | `wmu:{base64url}`, `wmt:{base64url}` | watermark image (in the site source), text |
| `wms`, `wmr`, `wmsh` | `wms:200:0`, `wmr:45`, `wmsh:3` | watermark size (`wm` scale wins), rotation, shadow blur |
| `q`, `fq`, `mb` | `q:75`, `fq:avif:55`, `mb:50000` | quality, per format, max bytes |
| `f` | `f:webp`, `a.jpg@avif` | jpeg, png, webp, avif, jxl, gif, mp4, webm (video needs `gif_to_mp4`) |
| `sm` | `sm:0` | keep metadata |
| `pr` | `pr:thumb` | preset |
| `pg`, `vt` | `pg:2`, `vt:5`, `vt:p:50` | PDF page, video frame (seconds or %) |
| `ma`, `exp`, `cb` | `ma:3600`, `exp:1767225600`, `cb:v2` | max-age, expiry, cache buster |
| `fb` | `fb:{base64url path}` | per-URL fallback |
| `raw` | `raw:1` | original bytes (`allow_raw`) |

Input: JPEG, PNG, WebP, GIF, AVIF, HEIC, JPEG XL, SVG (sanitized), TIFF, BMP, ICO, PDF, PSD, MP4, WebM, MOV. Output: JPEG, PNG, WebP, AVIF, JPEG XL, GIF, MP4 (H.264), WebM (VP9). Animations use the first frame's framing on every frame.

## CDN

- `Cache-Control` (browser, with `stale-while-revalidate`/`stale-if-error`), `CDN-Cache-Control` (edge only), `ETag`/`Last-Modified` with 304s.
- `Cache-Tag: tiamat,site:<name>,src:<hash>`. Every variant of an original shares `src:`.
- `?fmt=avif|webp|orig` for CDNs that ignore `Vary`; other query params get 400 (`strict_query`).
- Optional result cache per site: `disk` (LRU) or `s3`.

Cloudflare setup: [docs/cloudflare.md](docs/cloudflare.md).

## AI label

`ai_label: keep` (default) copies the IPTC `DigitalSourceType` from XMP or C2PA into the output as minimal XMP, even with `strip_metadata`, and adds `X-AI-Generated`. The C2PA manifest itself is lost on resize. `ai_label: strip` drops the label. Detection reads metadata only, not pixels.

## Development

Rust and libvips, built and tested in Docker:

```sh
docker build -t tiamat-dev -f docker/dev.Dockerfile .
./dev.sh cargo test
./dev.sh cargo clippy --all-targets -- -D warnings
docker compose -f compose-dev.yml up -d --build && sh testdata/e2e.sh
```

## License

[AGPL-3.0](LICENSE). Third-party notices: [NOTICE](NOTICE).
