# tiny-eye benchmark — data on S3 (MinIO, same host)

> **Run:** 2026-12-21 09:54 UTC · commit `160473c6dc` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 50773779566](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/50773779566)) · 4 logical CPUs (AMD EPYC 9V45 96-Core Processor), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 2.4 | 1516829 | 13.1 | 29.3 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 0.9 s |
| Checkpoint (apply envelope to DuckLake) | 82 ms |
| L0: points files / bytes / bytes per sample | 7 / 1464844 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 1.7 s |
| L1: points files / bytes / bytes per sample | 7 / 1556314 / 0.42 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 752.2 | 833.1 | 833.1 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 762.6 | 855.7 | 855.7 |
| `error ratio formula (2 queries)` | 1023 | 816.9 | 922.8 | 922.8 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 91.2 | 174.7 | 174.7 |
| `max by (job) (gauge)` | 3410 | 148.4 | 196.8 | 196.8 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 26.3 | 27.1 | 27.1 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 582.4 | 617.9 | 617.9 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 789.7 | 857.3 | 857.3 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 783.7 | 833.7 | 833.7 |
| `error ratio formula (2 queries)` | 1023 | 827.4 | 949.6 | 949.6 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 97.2 | 180.6 | 180.6 |
| `max by (job) (gauge)` | 3410 | 149.2 | 202.4 | 202.4 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 27.8 | 29.3 | 29.3 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 559.5 | 684.4 | 684.4 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 313.3 | 330.8 | 330.8 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 310.6 | 314.0 | 314.0 |
| `error ratio formula (2 queries)` | 723 | 299.9 | 377.5 | 377.5 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 57.6 | 60.0 | 60.0 |
| `max by (job) (gauge)` | 2410 | 71.9 | 127.2 | 127.2 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 27.6 | 29.0 | 29.0 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 114.5 | 146.1 | 146.1 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 5.1 s |
| One background tick (one new 15 s step for every panel) | 44 points in 248 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1800 | 641.6 | 56.2 / 57.3 | 11.4× | 1770 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1800 | 667.1 | 56.7 / 61.0 | 11.8× | 1770 / 3 | yes |
| `error ratio formula (2 queries)` | 540 | 740.8 | 73.4 / 168.4 | 10.1× | 531 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1800 | 85.5 | 38.8 / 40.7 | 2.2× | 1770 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 133.5 | 34.7 / 35.4 | 3.8× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 180 | 29.1 | 28.2 / 30.8 | 1.0× | 177 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 304.0 | 62.0 | 4.9× |
| 3 h | 60 s | 1810 | 406.9 | 55.4 | 7.3× |
| 6 h | 120 s | 1800 | 637.1 | 54.2 | 11.8× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 618.9 | 703.5 | 0.9× |
| 1 h | 681.6 | 649.9 | 1.0× |
| 6 h | 637.9 | 55.4 | 11.5× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 77.5 | yes |
| different query (`window: 4m`) | 664.8 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 329 ms every 15 s (2.2 % of one connection's time) |
| Per panel per tick | 41 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 442 MB / 294 MB (peak 442 MB, change -148 MB) |
| Tick p50 / max over those ticks | 215 / 346 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.3 s (93392 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 16.0 | 16.5 | 24 |
| absent | 0 | 14.0 | 14.8 | 22 |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 18.1 | 21.6 | 15 |
| absent | 0 | 13.1 | 13.8 | 2 |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
