# tiny-eye benchmark — data on local disk

> **Run:** 2026-12-21 09:50 UTC · commit `160473c6dc` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 50773779566](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/50773779566)) · 4 logical CPUs (AMD EPYC 9V45 96-Core Processor), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 2.4 | 1523947 | 13.1 | 24.3 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 0.8 s |
| Checkpoint (apply envelope to DuckLake) | 54 ms |
| L0: points files / bytes / bytes per sample | 7 / 1476942 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 1.7 s |
| L1: points files / bytes / bytes per sample | 7 / 1569227 / 0.43 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 742.0 | 884.1 | 884.1 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 925.2 | 1030.2 | 1030.2 |
| `error ratio formula (2 queries)` | 1023 | 817.3 | 857.5 | 857.5 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 93.9 | 178.3 | 178.3 |
| `max by (job) (gauge)` | 3410 | 135.7 | 194.7 | 194.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 27.1 | 34.0 | 34.0 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 580.4 | 611.7 | 611.7 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 773.9 | 851.3 | 851.3 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 765.6 | 892.5 | 892.5 |
| `error ratio formula (2 queries)` | 1023 | 818.3 | 895.4 | 895.4 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 94.1 | 181.6 | 181.6 |
| `max by (job) (gauge)` | 3410 | 137.6 | 224.6 | 224.6 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 27.7 | 29.5 | 29.5 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 576.5 | 634.6 | 634.6 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 303.4 | 343.8 | 343.8 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 307.2 | 333.7 | 333.7 |
| `error ratio formula (2 queries)` | 723 | 294.9 | 342.4 | 342.4 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 55.7 | 98.6 | 98.6 |
| `max by (job) (gauge)` | 2410 | 66.7 | 70.7 | 70.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 26.8 | 27.4 | 27.4 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 122.0 | 148.8 | 148.8 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 5.1 s |
| One background tick (one new 15 s step for every panel) | 44 points in 233 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1800 | 655.3 | 54.8 / 122.3 | 12.0× | 1770 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1800 | 653.1 | 55.4 / 128.1 | 11.8× | 1770 / 3 | yes |
| `error ratio formula (2 queries)` | 540 | 715.2 | 72.8 / 80.4 | 9.8× | 531 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1800 | 85.6 | 39.5 / 64.1 | 2.2× | 1770 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 128.8 | 34.7 / 37.6 | 3.7× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 180 | 28.0 | 27.7 / 28.4 | 1.0× | 177 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 306.5 | 61.8 | 5.0× |
| 3 h | 60 s | 1810 | 417.3 | 55.3 | 7.5× |
| 6 h | 120 s | 1800 | 632.4 | 54.3 | 11.6× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 682.5 | 624.1 | 1.1× |
| 1 h | 639.2 | 673.0 | 0.9× |
| 6 h | 628.9 | 55.8 | 11.3× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 78.0 | yes |
| different query (`window: 4m`) | 680.6 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 337 ms every 15 s (2.2 % of one connection's time) |
| Per panel per tick | 42 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 630 MB / 539 MB (peak 671 MB, change -90 MB) |
| Tick p50 / max over those ticks | 217 / 359 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.2 s (98860 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 15.8 | 16.6 | — |
| absent | 0 | 13.9 | 14.1 | — |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 19.7 | 21.1 | — |
| absent | 0 | 14.6 | 22.5 | — |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
