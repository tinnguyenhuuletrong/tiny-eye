# tiny-eye benchmark — data on S3 (MinIO, same host)

> **Run:** 2026-12-14 18:32 UTC · commit `e62b54c168` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 49355503427](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/49355503427)) · 4 logical CPUs (AMD EPYC 7763 64-Core Processor), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 3.7 | 987266 | 20.1 | 33.8 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.4 s |
| Checkpoint (apply envelope to DuckLake) | 121 ms |
| L0: points files / bytes / bytes per sample | 7 / 1471089 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.7 s |
| L1: points files / bytes / bytes per sample | 7 / 1565583 / 0.43 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1307.0 | 1400.2 | 1400.2 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1315.6 | 1413.2 | 1413.2 |
| `error ratio formula (2 queries)` | 1023 | 1398.0 | 1447.3 | 1447.3 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 152.4 | 255.7 | 255.7 |
| `max by (job) (gauge)` | 3410 | 241.8 | 299.7 | 299.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 42.5 | 43.2 | 43.2 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 870.9 | 928.7 | 928.7 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1354.1 | 1437.3 | 1437.3 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1362.6 | 1438.4 | 1438.4 |
| `error ratio formula (2 queries)` | 1023 | 1432.1 | 1495.6 | 1495.6 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 153.2 | 263.3 | 263.3 |
| `max by (job) (gauge)` | 3410 | 242.3 | 314.0 | 314.0 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 43.0 | 45.2 | 45.2 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 898.2 | 940.5 | 940.5 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 562.6 | 596.8 | 596.8 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 569.2 | 580.2 | 580.2 |
| `error ratio formula (2 queries)` | 723 | 529.8 | 585.2 | 585.2 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 89.7 | 96.6 | 96.6 |
| `max by (job) (gauge)` | 2410 | 115.8 | 141.6 | 141.6 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 42.4 | 43.6 | 43.6 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 189.9 | 238.9 | 238.9 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 8.8 s |
| One background tick (one new 15 s step for every panel) | 44 points in 374 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1800 | 1104.6 | 80.4 / 82.9 | 13.7× | 1770 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1800 | 1099.7 | 81.0 / 168.8 | 13.6× | 1770 / 3 | yes |
| `error ratio formula (2 queries)` | 540 | 1210.0 | 108.2 / 110.9 | 11.2× | 531 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1800 | 139.0 | 59.0 / 59.8 | 2.4× | 1770 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 220.3 | 49.6 / 51.4 | 4.4× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 180 | 44.1 | 43.4 / 45.2 | 1.0× | 177 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 523.0 | 134.7 | 3.9× |
| 3 h | 60 s | 1810 | 634.1 | 81.4 | 7.8× |
| 6 h | 120 s | 1800 | 1106.6 | 79.9 | 13.9× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 1080.4 | 1138.3 | 0.9× |
| 1 h | 1082.6 | 1082.9 | 1.0× |
| 6 h | 1099.6 | 80.6 | 13.6× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 118.9 | yes |
| different query (`window: 4m`) | 1116.1 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 532 ms every 15 s (3.5 % of one connection's time) |
| Per panel per tick | 66 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 418 MB / 305 MB (peak 442 MB, change -113 MB) |
| Tick p50 / max over those ticks | 331 / 538 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.8 s (66481 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 23.6 | 24.5 | 24 |
| absent | 0 | 21.0 | 21.9 | 22 |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 27.7 | 29.6 | 15 |
| absent | 0 | 19.5 | 20.4 | 2 |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
