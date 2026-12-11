# Results

*2026-12-11*
- 2 CPUs
- 2 GB RAM
- 20s slices alternating servers
- No cache
- Median of 5 rounds

CPU ms/req: CPU time the server's container spent per answered request (lower is better).
CPU cores: average cores busy during the slice, out of 2. avg/peak MiB: container memory sampled during the slice.

| Scenario | Server | req/s | p50 ms | p95 ms | p99 ms | CPU ms/req | CPU cores | avg MiB | peak MiB | bytes |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| thumb | tiamat | 119.6 | 32 | 45 | 67 | 14 | 1.67 | 52 | 56 | 11760 |
| thumb | imgproxy | 46 | 87 | 113 | 149 | 23.9 | 1.08 | 57 | 61 | 11890 |
| thumb | thumbor | 78.4 | 47 | 86 | 126 | 14.4 | 1.11 | 99 | 99 | 11776 |
| large_webp | tiamat | 19.2 | 207 | 216 | 237 | 103.1 | 1.97 | 72 | 83 | 125166 |
| large_webp | imgproxy | 13.6 | 292 | 376 | 425 | 127.7 | 1.74 | 101 | 107 | 125378 |
| large_webp | thumbor | 15.7 | 258 | 411 | 449 | 105.5 | 1.67 | 111 | 113 | 125212 |
| avif | tiamat | 38.9 | 102 | 109 | 117 | 50.9 | 1.97 | 86 | 93 | 16353 |
| avif | imgproxy | 30.8 | 129 | 181 | 230 | 54.5 | 1.66 | 97 | 104 | 19761 |
| avif | thumbor | 12.3 | 322 | 368 | 397 | 148 | 1.83 | 113 | 113 | 18231 |
| smart | tiamat | 85.7 | 46 | 56 | 75 | 20.6 | 1.73 | 58 | 61 | 16572 |
| smart | imgproxy | 40.5 | 96 | 134 | 169 | 31.6 | 1.28 | 60 | 64 | 16702 |
| smart | thumbor | 9.4 | 425 | 664 | 691 | 196.9 | 1.86 | 195 | 254 | 17162 |
| gif | tiamat | 11.8 | 337 | 352 | 381 | 168 | 1.99 | 48 | 53 | 437726 |
| gif | imgproxy | 6.7 | 598 | 739 | 767 | 263.5 | 1.76 | 87 | 92 | 499591 |
| gif | thumbor | 11.1 | 357 | 572 | 607 | 161.6 | 1.79 | 110 | 114 | 434650 |

| Server | boot ms | idle MiB | image MB |
|---|--:|--:|--:|
| tiamat | 188 | 10 | 866 |
| imgproxy | 310 | 18 | 392 |
| thumbor | 262 | 57 | 3569 |

## Samples

| tribal-face-paint.jpg | space.jpg | hangover-math.gif |
|:-:|:-:|:-:|
| <a href="images/tribal-face-paint.jpg"><img src="images/tribal-face-paint.jpg" width="240"></a><br>854.2 KB | <a href="images/space.jpg"><img src="images/space.jpg" width="240"></a><br>1811.1 KB | <a href="images/hangover-math.gif"><img src="images/hangover-math.gif" width="240"></a><br>1729.2 KB |

| Scenario | tiamat | imgproxy | thumbor |
|---|:-:|:-:|:-:|
| **thumb**<br>tribal-face-paint.jpg -> fill 300x200, JPEG q80 | <a href="samples/thumb-tiamat.jpg"><img src="samples/thumb-tiamat.jpg" width="300"></a><br>11.5 KB | <a href="samples/thumb-imgproxy.jpg"><img src="samples/thumb-imgproxy.jpg" width="300"></a><br>11.6 KB | <a href="samples/thumb-thumbor.jpg"><img src="samples/thumb-thumbor.jpg" width="300"></a><br>11.5 KB |
| **large_webp**<br>space.jpg -> fit 1200px wide, WebP q80 | <a href="samples/large_webp-tiamat.webp"><img src="samples/large_webp-tiamat.webp" width="300"></a><br>122.2 KB | <a href="samples/large_webp-imgproxy.webp"><img src="samples/large_webp-imgproxy.webp" width="300"></a><br>122.4 KB | <a href="samples/large_webp-thumbor.webp"><img src="samples/large_webp-thumbor.webp" width="300"></a><br>122.3 KB |
| **avif**<br>tribal-face-paint.jpg -> fill 600x400, AVIF q60 | <a href="samples/avif-tiamat.avif"><img src="samples/avif-tiamat.avif" width="300"></a><br>16.0 KB | <a href="samples/avif-imgproxy.avif"><img src="samples/avif-imgproxy.avif" width="300"></a><br>19.3 KB | <a href="samples/avif-thumbor.avif"><img src="samples/avif-thumbor.avif" width="300"></a><br>17.8 KB |
| **smart**<br>tribal-face-paint.jpg -> smart crop 300x300, JPEG q80 | <a href="samples/smart-tiamat.jpg"><img src="samples/smart-tiamat.jpg" width="300"></a><br>16.2 KB | <a href="samples/smart-imgproxy.jpg"><img src="samples/smart-imgproxy.jpg" width="300"></a><br>16.3 KB | <a href="samples/smart-thumbor.jpg"><img src="samples/smart-thumbor.jpg" width="300"></a><br>16.8 KB |
| **gif**<br>hangover-math.gif -> fit 200px wide, every frame | <a href="samples/gif-tiamat.gif"><img src="samples/gif-tiamat.gif" width="200"></a><br>427.5 KB | <a href="samples/gif-imgproxy.gif"><img src="samples/gif-imgproxy.gif" width="200"></a><br>487.9 KB | <a href="samples/gif-thumbor.gif"><img src="samples/gif-thumbor.gif" width="200"></a><br>424.5 KB |
