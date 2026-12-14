# tiny-eye benchmark — data on local disk

> **Run:** 2026-12-14 18:25 UTC · commit `e62b54c168` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 49355503427](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/49355503427)) · 4 logical CPUs (AMD EPYC 7763 64-Core Processor), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 3.6 | 1014249 | 19.5 | 33.3 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.3 s |
| Checkpoint (apply envelope to DuckLake) | 80 ms |
| L0: points files / bytes / bytes per sample | 7 / 1460252 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.7 s |
| L1: points files / bytes / bytes per sample | 7 / 1553251 / 0.42 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1275.8 | 1379.0 | 1379.0 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1308.3 | 1396.7 | 1396.7 |
| `error ratio formula (2 queries)` | 1023 | 1400.7 | 1456.6 | 1456.6 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 146.1 | 249.5 | 249.5 |
| `max by (job) (gauge)` | 3410 | 223.7 | 302.6 | 302.6 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 41.7 | 42.8 | 42.8 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 849.4 | 866.3 | 866.3 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1324.8 | 1416.6 | 1416.6 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1363.2 | 1436.1 | 1436.1 |
| `error ratio formula (2 queries)` | 1023 | 1428.9 | 1467.6 | 1467.6 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 155.6 | 249.0 | 249.0 |
| `max by (job) (gauge)` | 3410 | 227.4 | 307.8 | 307.8 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 42.7 | 44.5 | 44.5 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 891.8 | 944.2 | 944.2 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 548.1 | 607.0 | 607.0 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 567.8 | 593.8 | 593.8 |
| `error ratio formula (2 queries)` | 723 | 534.3 | 540.9 | 540.9 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 88.8 | 92.7 | 92.7 |
| `max by (job) (gauge)` | 2410 | 107.8 | 141.4 | 141.4 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 41.9 | 44.1 | 44.1 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 193.1 | 203.6 | 203.6 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 8.7 s |
| One background tick (one new 15 s step for every panel) | 44 points in 494 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1810 | 1093.7 | 126.1 / 202.8 | 8.7× | 1780 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1810 | 1091.6 | 127.6 / 206.3 | 8.6× | 1780 / 3 | yes |
| `error ratio formula (2 queries)` | 543 | 1240.4 | 180.5 / 273.1 | 6.9× | 534 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1810 | 134.8 | 101.7 / 198.8 | 1.3× | 1780 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 211.0 | 84.4 / 87.2 | 2.5× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 181 | 44.6 | 76.9 / 79.7 | 0.6× | 178 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 532.9 | 119.4 | 4.5× |
| 3 h | 60 s | 1810 | 631.5 | 82.5 | 7.7× |
| 6 h | 120 s | 1810 | 1079.4 | 125.2 | 8.6× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 1073.8 | 1194.9 | 0.9× |
| 1 h | 1106.5 | 1096.1 | 1.0× |
| 6 h | 1101.3 | 128.1 | 8.6× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 103.6 | yes |
| different query (`window: 4m`) | 1135.5 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 530 ms every 15 s (3.5 % of one connection's time) |
| Per panel per tick | 66 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 652 MB / 496 MB (peak 652 MB, change -156 MB) |
| Tick p50 / max over those ticks | 332 / 538 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.7 s (69338 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 23.7 | 29.4 | — |
| absent | 0 | 21.5 | 22.7 | — |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 28.7 | 30.9 | — |
| absent | 0 | 19.7 | 22.1 | — |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
