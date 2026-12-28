# tiny-eye benchmark — data on local disk

> **Run:** 2026-12-28 10:30 UTC · commit `14a67b670c` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 52276066185](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/52276066185)) · 4 logical CPUs (INTEL(R) XEON(R) PLATINUM 8573C), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 3.8 | 962924 | 20.9 | 37.6 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.4 s |
| Checkpoint (apply envelope to DuckLake) | 86 ms |
| L0: points files / bytes / bytes per sample | 7 / 1468368 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.7 s |
| L1: points files / bytes / bytes per sample | 7 / 1562412 / 0.43 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1612.2 | 1661.0 | 1661.0 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1343.5 | 1384.5 | 1384.5 |
| `error ratio formula (2 queries)` | 1023 | 1405.9 | 1431.7 | 1431.7 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 154.0 | 222.2 | 222.2 |
| `max by (job) (gauge)` | 3410 | 236.8 | 282.2 | 282.2 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 45.4 | 49.1 | 49.1 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 900.4 | 928.1 | 928.1 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1363.8 | 1428.6 | 1428.6 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1391.3 | 1411.1 | 1411.1 |
| `error ratio formula (2 queries)` | 1023 | 1416.8 | 1469.5 | 1469.5 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 157.4 | 222.1 | 222.1 |
| `max by (job) (gauge)` | 3410 | 236.3 | 281.9 | 281.9 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 44.4 | 48.4 | 48.4 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 944.0 | 961.9 | 961.9 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 543.7 | 579.8 | 579.8 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 551.1 | 569.8 | 569.8 |
| `error ratio formula (2 queries)` | 723 | 520.8 | 530.6 | 530.6 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 94.5 | 104.6 | 104.6 |
| `max by (job) (gauge)` | 2410 | 108.4 | 115.2 | 115.2 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 44.0 | 45.5 | 45.5 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 213.4 | 220.2 | 220.2 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 8.9 s |
| One background tick (one new 15 s step for every panel) | 44 points in 391 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1800 | 1122.1 | 88.0 / 139.3 | 12.8× | 1770 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1800 | 1108.0 | 88.3 / 146.1 | 12.5× | 1770 / 3 | yes |
| `error ratio formula (2 queries)` | 540 | 1256.6 | 114.3 / 177.0 | 11.0× | 531 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1800 | 142.8 | 64.2 / 83.0 | 2.2× | 1770 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 228.8 | 56.7 / 94.9 | 4.0× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 180 | 48.0 | 46.8 / 48.2 | 1.0× | 177 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 532.0 | 122.1 | 4.4× |
| 3 h | 60 s | 1810 | 649.7 | 88.6 | 7.3× |
| 6 h | 120 s | 1800 | 1124.0 | 88.2 | 12.7× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 1134.3 | 1103.7 | 1.0× |
| 1 h | 1106.5 | 1059.8 | 1.0× |
| 6 h | 1109.6 | 86.2 | 12.9× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 111.9 | yes |
| different query (`window: 4m`) | 1138.0 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 551 ms every 15 s (3.7 % of one connection's time) |
| Per panel per tick | 69 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 607 MB / 573 MB (peak 607 MB, change -33 MB) |
| Tick p50 / max over those ticks | 349 / 581 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.9 s (62397 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 26.0 | 26.7 | — |
| absent | 0 | 23.4 | 23.8 | — |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 29.0 | 32.4 | — |
| absent | 0 | 21.4 | 26.8 | — |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
