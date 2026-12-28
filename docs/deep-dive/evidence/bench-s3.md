# tiny-eye benchmark — data on S3 (MinIO, same host)

> **Run:** 2026-12-28 10:37 UTC · commit `14a67b670c` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 52276066185](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/52276066185)) · 4 logical CPUs (INTEL(R) XEON(R) PLATINUM 8573C), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 3.9 | 928847 | 21.8 | 45.3 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.5 s |
| Checkpoint (apply envelope to DuckLake) | 132 ms |
| L0: points files / bytes / bytes per sample | 7 / 1463738 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.8 s |
| L1: points files / bytes / bytes per sample | 7 / 1558164 / 0.42 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1314.9 | 1376.2 | 1376.2 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1342.0 | 1392.3 | 1392.3 |
| `error ratio formula (2 queries)` | 1023 | 1399.5 | 1464.9 | 1464.9 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 158.3 | 231.9 | 231.9 |
| `max by (job) (gauge)` | 3410 | 250.1 | 295.9 | 295.9 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 44.2 | 45.5 | 45.5 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 905.4 | 935.5 | 935.5 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1384.8 | 1420.7 | 1420.7 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1384.0 | 1441.6 | 1441.6 |
| `error ratio formula (2 queries)` | 1023 | 1431.5 | 1497.0 | 1497.0 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 160.5 | 246.9 | 246.9 |
| `max by (job) (gauge)` | 3410 | 259.1 | 302.8 | 302.8 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 48.3 | 49.8 | 49.8 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 930.3 | 946.8 | 946.8 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 555.3 | 574.4 | 574.4 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 553.8 | 575.9 | 575.9 |
| `error ratio formula (2 queries)` | 723 | 532.3 | 537.5 | 537.5 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 96.7 | 100.1 | 100.1 |
| `max by (job) (gauge)` | 2410 | 127.7 | 147.1 | 147.1 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 46.8 | 48.7 | 48.7 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 197.3 | 228.2 | 228.2 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 8.9 s |
| One background tick (one new 15 s step for every panel) | 44 points in 472 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1810 | 1124.3 | 139.1 / 143.2 | 8.1× | 1780 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1810 | 1113.6 | 138.2 / 141.7 | 8.1× | 1780 / 3 | yes |
| `error ratio formula (2 queries)` | 543 | 1275.2 | 195.1 / 257.9 | 6.5× | 534 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1810 | 143.8 | 109.5 / 112.3 | 1.3× | 1780 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 234.5 | 90.7 / 92.8 | 2.6× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 181 | 47.5 | 80.0 / 120.1 | 0.6× | 178 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 524.7 | 124.1 | 4.2× |
| 3 h | 60 s | 1810 | 647.4 | 88.5 | 7.3× |
| 6 h | 120 s | 1810 | 1122.0 | 138.6 | 8.1× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 1132.0 | 1111.4 | 1.0× |
| 1 h | 1144.1 | 1089.2 | 1.1× |
| 6 h | 1105.1 | 135.1 | 8.2× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 108.9 | yes |
| different query (`window: 4m`) | 1118.1 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 556 ms every 15 s (3.7 % of one connection's time) |
| Per panel per tick | 69 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 272 MB / 318 MB (peak 421 MB, change +46 MB) |
| Tick p50 / max over those ticks | 342 / 554 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 2.0 s (60883 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 25.1 | 27.0 | 24 |
| absent | 0 | 22.7 | 23.4 | 22 |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 28.0 | 29.8 | 15 |
| absent | 0 | 20.9 | 21.3 | 2 |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
