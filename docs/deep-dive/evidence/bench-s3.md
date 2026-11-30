# tiny-eye benchmark — data on S3 (MinIO, same host)

> **Run:** 2026-11-30 12:35 UTC · commit `a7483863e1` · GitHub Actions, `ubuntu24` 20261122.23.1 runner ([run 46419035718](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/46419035718)) · 4 logical CPUs (Intel(R) Xeon(R) 6975P-C), 15 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 2.6 | 1392229 | 14.2 | 23.2 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.1 s |
| Checkpoint (apply envelope to DuckLake) | 95 ms |
| L0: points files / bytes / bytes per sample | 7 / 1479055 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.0 s |
| L1: points files / bytes / bytes per sample | 7 / 1573303 / 0.43 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 975.2 | 1031.7 | 1031.7 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 990.3 | 1054.1 | 1054.1 |
| `error ratio formula (2 queries)` | 1023 | 1031.5 | 1102.7 | 1102.7 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 117.0 | 179.5 | 179.5 |
| `max by (job) (gauge)` | 3410 | 185.7 | 224.3 | 224.3 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 32.8 | 35.3 | 35.3 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 666.6 | 712.1 | 712.1 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 997.7 | 1065.1 | 1065.1 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1010.5 | 1085.4 | 1085.4 |
| `error ratio formula (2 queries)` | 1023 | 1032.7 | 1110.3 | 1110.3 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 121.7 | 183.7 | 183.7 |
| `max by (job) (gauge)` | 3410 | 191.5 | 221.5 | 221.5 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 34.7 | 38.6 | 38.6 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 673.6 | 701.3 | 701.3 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 399.5 | 420.4 | 420.4 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 405.6 | 436.8 | 436.8 |
| `error ratio formula (2 queries)` | 723 | 375.2 | 394.6 | 394.6 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 71.1 | 73.8 | 73.8 |
| `max by (job) (gauge)` | 2410 | 92.5 | 117.4 | 117.4 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 32.1 | 32.8 | 32.8 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 146.1 | 171.5 | 171.5 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 6.6 s |
| One background tick (one new 15 s step for every panel) | 44 points in 295 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1810 | 810.3 | 104.8 / 110.4 | 7.7× | 1780 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1810 | 812.4 | 106.1 / 150.9 | 7.7× | 1780 / 3 | yes |
| `error ratio formula (2 queries)` | 543 | 939.4 | 147.4 / 202.0 | 6.4× | 534 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1810 | 106.7 | 81.6 / 85.8 | 1.3× | 1780 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 170.0 | 69.0 / 71.2 | 2.5× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 181 | 34.6 | 59.0 / 62.4 | 0.6× | 178 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 412.2 | 79.4 | 5.2× |
| 3 h | 60 s | 1810 | 490.4 | 98.2 | 5.0× |
| 6 h | 120 s | 1810 | 805.1 | 105.8 | 7.6× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 837.5 | 809.4 | 1.0× |
| 1 h | 853.6 | 811.7 | 1.1× |
| 6 h | 851.0 | 105.5 | 8.1× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 94.4 | yes |
| different query (`window: 4m`) | 879.9 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 423 ms every 15 s (2.8 % of one connection's time) |
| Per panel per tick | 53 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 430 MB / 278 MB (peak 444 MB, change -153 MB) |
| Tick p50 / max over those ticks | 262 / 433 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.4 s (82934 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 19.0 | 19.5 | 24 |
| absent | 0 | 16.5 | 17.0 | 22 |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 20.6 | 22.2 | 15 |
| absent | 0 | 14.8 | 15.4 | 2 |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
