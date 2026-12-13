# Cloudflare

## 1. Cache Rule

Tiamat URLs often lack a cacheable extension (`a.jpg@webp`, `/info/...`), so add a rule under Caching > Cache Rules:

- When: `http.host in {"i.site.com" "i.teste.com"}` (path prefix: `http.host eq "ambiente.com" and starts_with(http.request.uri.path, "/i/")`)
- Cache eligibility: Eligible for cache
- Edge TTL: use cache-control header if present
- Browser TTL: respect origin

Tiamat sends `Cache-Control`, `CDN-Cache-Control` (edge only), `ETag`/`Last-Modified` and `Cache-Tag`, which Cloudflare strips.

## 2. AVIF/WebP per browser

Cloudflare ignores `Vary: Accept` by default. Use one of these.

A (recommended): add a vary to the same Cache Rule.

```json
"vary": {
  "default": { "action": "bypass" },
  "headers": { "accept": { "action": "normalize", "media_types": ["image/avif", "image/webp"] } }
}
```

B: set `?fmt=` with Transform Rules > Rewrite URL (query, static), in this order:

| When | Query |
|---|---|
| `http.host in {"i.site.com"} and any(http.request.headers["accept"][*] contains "image/avif")` | `fmt=avif` |
| `http.host in {"i.site.com"} and not any(http.request.headers["accept"][*] contains "image/avif") and any(http.request.headers["accept"][*] contains "image/webp")` | `fmt=webp` |
| `http.host in {"i.site.com"} and not any(http.request.headers["accept"][*] contains "image/webp") and not any(http.request.headers["accept"][*] contains "image/avif")` | `fmt=orig` |

Values must be in the site's `auto_formats`. With `strict_query` (default) any other query param gets 400, so strip marketing params with a rewrite or turn `strict_query` off.

## 3. Turn off

Polish, Mirage, Rocket Loader, Email Obfuscation and Image Transformations on Tiamat hosts (Configuration Rules).

## 4. Purge

Tag of an original: `src:` + first 16 hex chars of `sha256("<site>|<path>")`. Also printed by `tiamat sign` and returned by `/info` (`cache_tag`).

```php
function tiamat_cache_tag(string $site, string $path): string {
    return 'src:' . substr(hash('sha256', $site . '|' . ltrim($path, '/')), 0, 16);
}
```

```sh
curl "https://api.cloudflare.com/client/v4/zones/$ZONE_ID/purge_cache" \
  -H "Authorization: Bearer $CLOUDFLARE_API_TOKEN" \
  --json '{"tags": ["src:3f2a9c0d1e2b4a5f"]}'
```

`site:<name>` purges a whole site; `fallback` purges placeholder responses.

## Other CDNs

Fastly honours `Vary: Accept`. For tags set `cache_tag_header: Surrogate-Key`.

CloudFront does not vary on `Accept` by itself: add `Accept` to the **cache policy**. Forwarding it only in an origin request policy can serve a cached AVIF to browsers that can't decode it. Alternatively, set `?fmt=` at the edge (as in 2B) and include `fmt` in the cache policy's query strings.

## Check

```sh
curl -sI -H "Accept: image/avif" https://i.site.com/<sig>/w:400/a.jpg | grep -iE "content-type|cf-cache-status"
```

The second request should be a `HIT` with the same `content-type`.
