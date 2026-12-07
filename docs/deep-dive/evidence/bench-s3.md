# tiny-eye benchmark — data on S3 (MinIO, same host)

> **Run:** 2026-12-07 12:38 UTC · commit `daa0f0972e` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 47818111350](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/47818111350)) · 4 logical CPUs (AMD EPYC 9V74 80-Core Processor), 16 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 3.3 | 1110883 | 18.5 | 36.1 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.2 s |
| Checkpoint (apply envelope to DuckLake) | 105 ms |
| L0: points files / bytes / bytes per sample | 7 / 1463503 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.7 s |
| L1: points files / bytes / bytes per sample | 7 / 1557326 / 0.42 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1032.4 | 1155.0 | 1155.0 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1056.4 | 1177.5 | 1177.5 |
| `error ratio formula (2 queries)` | 1023 | 1127.3 | 1210.1 | 1210.1 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 124.7 | 231.7 | 231.7 |
| `max by (job) (gauge)` | 3410 | 196.4 | 266.7 | 266.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 37.0 | 38.8 | 38.8 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 704.5 | 754.8 | 754.8 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1090.9 | 1166.0 | 1166.0 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1111.2 | 1187.4 | 1187.4 |
| `error ratio formula (2 queries)` | 1023 | 1140.2 | 1248.2 | 1248.2 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 133.0 | 240.8 | 240.8 |
| `max by (job) (gauge)` | 3410 | 198.7 | 255.4 | 255.4 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 38.4 | 39.8 | 39.8 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 707.1 | 784.6 | 784.6 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 459.5 | 490.1 | 490.1 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 462.6 | 481.5 | 481.5 |
| `error ratio formula (2 queries)` | 723 | 422.2 | 468.5 | 468.5 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 75.8 | 78.1 | 78.1 |
| `max by (job) (gauge)` | 2410 | 102.1 | 138.5 | 138.5 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 36.7 | 40.9 | 40.9 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 152.8 | 193.2 | 193.2 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 7.5 s |
| One background tick (one new 15 s step for every panel) | 44 points in 306 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1800 | 909.3 | 73.0 / 159.1 | 12.4× | 1770 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1800 | 866.7 | 70.0 / 77.8 | 12.4× | 1770 / 3 | yes |
| `error ratio formula (2 queries)` | 540 | 1016.2 | 91.7 / 166.6 | 11.1× | 531 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1800 | 112.7 | 51.3 / 79.3 | 2.2× | 1770 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 177.0 | 44.3 / 45.6 | 4.0× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 180 | 39.9 | 39.2 / 40.1 | 1.0× | 177 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 464.0 | 84.0 | 5.5× |
| 3 h | 60 s | 1810 | 539.3 | 124.6 | 4.3× |
| 6 h | 120 s | 1800 | 870.4 | 67.8 | 12.8× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 846.6 | 945.7 | 0.9× |
| 1 h | 857.4 | 889.9 | 1.0× |
| 6 h | 884.4 | 69.1 | 12.8× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 91.7 | yes |
| different query (`window: 4m`) | 865.1 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 445 ms every 15 s (3.0 % of one connection's time) |
| Per panel per tick | 56 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 411 MB / 308 MB (peak 414 MB, change -102 MB) |
| Tick p50 / max over those ticks | 311 / 828 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 2.1 s (56627 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 20.8 | 22.7 | 24 |
| absent | 0 | 18.5 | 21.1 | 22 |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 21.9 | 23.4 | 15 |
| absent | 0 | 16.2 | 17.9 | 2 |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
