# tiny-eye benchmark — data on local disk

> **Run:** 2026-12-07 12:32 UTC · commit `daa0f0972e` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 47818111350](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/47818111350)) · 4 logical CPUs (AMD EPYC 9V74 80-Core Processor), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 8.2 | 445284 | 18.1 | 350.3 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.1 s |
| Checkpoint (apply envelope to DuckLake) | 74 ms |
| L0: points files / bytes / bytes per sample | 7 / 1471089 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.2 s |
| L1: points files / bytes / bytes per sample | 7 / 1565583 / 0.43 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1032.3 | 1121.7 | 1121.7 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1052.5 | 1133.2 | 1133.2 |
| `error ratio formula (2 queries)` | 1023 | 1083.6 | 1197.6 | 1197.6 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 120.3 | 227.4 | 227.4 |
| `max by (job) (gauge)` | 3410 | 181.4 | 246.6 | 246.6 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 35.3 | 38.8 | 38.8 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 693.5 | 735.7 | 735.7 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1064.6 | 1175.2 | 1175.2 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1067.9 | 1179.6 | 1179.6 |
| `error ratio formula (2 queries)` | 1023 | 1117.3 | 1245.9 | 1245.9 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 127.1 | 242.9 | 242.9 |
| `max by (job) (gauge)` | 3410 | 194.3 | 253.7 | 253.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 36.7 | 39.0 | 39.0 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 726.3 | 771.6 | 771.6 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 443.1 | 458.1 | 458.1 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 448.8 | 453.5 | 453.5 |
| `error ratio formula (2 queries)` | 723 | 435.5 | 457.8 | 457.8 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 74.6 | 109.1 | 109.1 |
| `max by (job) (gauge)` | 2410 | 87.3 | 90.2 | 90.2 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 35.2 | 36.7 | 36.7 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 174.6 | 191.2 | 191.2 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 7.3 s |
| One background tick (one new 15 s step for every panel) | 44 points in 311 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1800 | 854.1 | 69.4 / 146.7 | 12.3× | 1770 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1800 | 852.5 | 69.3 / 154.4 | 12.3× | 1770 / 3 | yes |
| `error ratio formula (2 queries)` | 540 | 965.8 | 89.6 / 176.4 | 10.8× | 531 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1800 | 108.9 | 47.4 / 76.1 | 2.3× | 1770 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 169.1 | 41.4 / 43.6 | 4.1× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 180 | 35.1 | 34.8 / 37.5 | 1.0× | 177 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 443.5 | 89.2 | 5.0× |
| 3 h | 60 s | 1810 | 515.7 | 69.4 | 7.4× |
| 6 h | 120 s | 1800 | 856.3 | 66.9 | 12.8× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 952.7 | 916.4 | 1.0× |
| 1 h | 859.0 | 862.2 | 1.0× |
| 6 h | 859.5 | 69.3 | 12.4× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 88.0 | yes |
| different query (`window: 4m`) | 932.5 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 565 ms every 15 s (3.8 % of one connection's time) |
| Per panel per tick | 71 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 515 MB / 520 MB (peak 642 MB, change +4 MB) |
| Tick p50 / max over those ticks | 324 / 730 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 2.5 s (48390 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 23.7 | 24.2 | — |
| absent | 0 | 19.9 | 21.2 | — |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 26.9 | 28.0 | — |
| absent | 0 | 20.3 | 21.0 | — |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
