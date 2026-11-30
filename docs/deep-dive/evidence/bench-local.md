# tiny-eye benchmark — data on local disk

> **Run:** 2026-11-30 12:29 UTC · commit `a7483863e1` · GitHub Actions, `ubuntu24` 20261122.23.1 runner ([run 46419035718](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/46419035718)) · 4 logical CPUs (Intel(R) Xeon(R) 6975P-C), 15 GB RAM, linux

Engine: DuckDB v2.0.1, 4 DuckDB threads, durability `wal` (fsync per group). HTTP API in process, 4 concurrent remote-write clients.

Data: 2620 series (2000 counters, 500 gauges, 120 histogram buckets), 6 h at a 15 s scrape interval.

## Ingest (Prometheus remote-write over HTTP)

| Samples | Seconds | Samples/s | Request p50 ms | p99 ms |
| ---: | ---: | ---: | ---: | ---: |
| 3668000 | 2.8 | 1326754 | 15.3 | 26.1 |

## Write path

| Step | Result |
| :--- | :--- |
| Flush of the whole backfill (sort, Parquet, PUT, envelope) | 1.1 s |
| Checkpoint (apply envelope to DuckLake) | 67 ms |
| L0: points files / bytes / bytes per sample | 7 / 1466004 / 0.40 |
| Series table bytes | 46750 |
| Compaction (all hours, all tables) | 8 file groups in 2.1 s |
| L1: points files / bytes / bytes per sample | 7 / 1559873 / 0.43 |

## Queries (HTTP round trip, 10 runs after one warm-up)

### 6 h range, step 60 s, L0 files

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1209.5 | 1298.4 | 1298.4 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1013.6 | 1061.7 | 1061.7 |
| `error ratio formula (2 queries)` | 1023 | 1051.6 | 1122.7 | 1122.7 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 119.7 | 184.6 | 184.6 |
| `max by (job) (gauge)` | 3410 | 180.0 | 218.4 | 218.4 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 35.8 | 36.7 | 36.7 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 672.0 | 692.4 | 692.4 |

### 6 h range, step 60 s, after compaction (L1)

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3410 | 1008.4 | 1061.2 | 1061.2 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3410 | 1012.1 | 1080.2 | 1080.2 |
| `error ratio formula (2 queries)` | 1023 | 1048.3 | 1109.7 | 1109.7 |
| `histogram_quantile(0.99, … by (job, le))` | 3410 | 123.8 | 183.2 | 183.2 |
| `max by (job) (gauge)` | 3410 | 181.0 | 221.7 | 221.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 341 | 35.0 | 36.2 | 36.2 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 715.1 | 724.4 | 724.4 |

### last 1 h, step 15 s, last 10 min only in the hot tail

| Panel | Points | p50 ms | p95 ms | max ms |
| :--- | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 2410 | 400.6 | 416.6 | 416.6 |
| `topk(10, sum by (route) (rate(…[5m])))` | 2410 | 403.3 | 422.9 | 422.9 |
| `error ratio formula (2 queries)` | 723 | 383.1 | 393.2 | 393.2 |
| `histogram_quantile(0.99, … by (job, le))` | 2410 | 71.7 | 74.3 | 74.3 |
| `max by (job) (gauge)` | 2410 | 84.5 | 88.7 | 88.7 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 241 | 32.9 | 35.9 | 35.9 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 148.3 | 173.2 | 173.2 |

## Materialized panels

The 6 timeseries panels above with `materialize: true` (resolution 15 s, settle 5 min). Reads use the UI's default step for a 6 h range (120 s), in process, 10 runs after one warm-up each. "Equal" compares every point with the raw query on the same grid (relative 1e-9).

| Step | Result |
| :--- | :--- |
| Catch-up over 6 h (once; the background loop never backfills) | 62490 points in 6.7 s |
| One background tick (one new 15 s step for every panel) | 44 points in 295 ms |

| Panel | Points | Raw p50 ms | Materialized p50 / p95 ms | Faster (p50) | Stored / computed steps | Equal |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `sum by (job) (rate(http_requests_total[5m]))` | 1810 | 823.8 | 107.3 / 109.6 | 7.7× | 1780 / 3 | yes |
| `topk(10, sum by (route) (rate(…[5m])))` | 1810 | 818.1 | 107.6 / 163.2 | 7.6× | 1780 / 3 | yes |
| `error ratio formula (2 queries)` | 543 | 959.9 | 151.6 / 204.2 | 6.3× | 534 / 3 | yes |
| `histogram_quantile(0.99, … by (job, le))` | 1810 | 108.5 | 83.9 / 86.3 | 1.3× | 1780 / 3 | yes |
| `max by (job) (gauge)` | 1810 | 172.0 | 70.3 / 93.9 | 2.4× | 1780 / 3 | yes |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 181 | 37.8 | 63.4 / 67.0 | 0.6× | 178 / 3 | yes |

### Read cost against range (`sum by (job) (rate(…[5m]))`, the UI's default step for each range)

| Range | Step | Points | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: | ---: | ---: |
| 1 h | 15 s | 2410 | 402.2 | 100.6 | 4.0× |
| 3 h | 60 s | 1810 | 499.4 | 90.8 | 5.5× |
| 6 h | 120 s | 1810 | 810.3 | 102.9 | 7.9× |

### Coverage after uptime (6 h read of `sum by (job) (rate(…))`)

| Panel stored for | Raw p50 ms | Materialized p50 ms | Faster |
| :--- | ---: | ---: | ---: |
| 0 h (just added) | 794.9 | 856.8 | 0.9× |
| 1 h | 802.7 | 819.4 | 1.0× |
| 6 h | 805.9 | 105.0 | 7.7× |

### Ad-hoc queries (6 h, relative time, no step: what an agent or `curl` sends)

| Query | p50 ms | Store used |
| :--- | ---: | :--- |
| same query as the panel, other `id` and `title` | 81.7 | yes |
| different query (`window: 4m`) | 822.1 | no (computed raw) |

### Background cost and storage

| Measure | Result |
| :--- | :--- |
| One background tick, 8 panels (p50 of 10) | 397 ms every 15 s (2.6 % of one connection's time) |
| Per panel per tick | 50 ms |
| Stored points / file size | 65394 / 1.6 MB (24.2 bytes per point) |

### Memory and disk bounds

The background task keeps one slice in flight and writes it straight to the store, so nothing accumulates in the process. Bounds (config `materialize.*`): at most 64 panels, 1000000 stored points per panel (oldest steps dropped past it), 200000 points per slice.

| Measure | Result |
| :--- | :--- |
| Process RSS before / after 240 more ticks (1 h of steps) | 498 MB / 543 MB (peak 619 MB, change +45 MB) |
| Tick p50 / max over those ticks | 266 / 424 ms |
| Stored points before / after | 65394 / 67188 |
| Worst case the config allows | 64 panels x 1000000 points x ~24 B = 1536 MB of store |

## Traces (OTLP/HTTP protobuf)

119988 spans ingested and flushed 11 times in 1.4 s (84331 spans/s); 33.5 bytes per span on L0.

### Trace lookup by id, 11 L0 files (11 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 19.5 | 20.4 | — |
| absent | 0 | 17.9 | 19.6 | — |

### Trace lookup by id, after compaction (1 span files)

| Trace id | Spans | p50 ms | p95 ms | GETs, cold caches |
| :--- | ---: | ---: | ---: | ---: |
| present | 6 | 22.4 | 23.6 | — |
| absent | 0 | 15.6 | 16.6 | — |

**Caveats.** Synthetic counters rise linearly, so bytes per sample (0.4) is far below real data (the research measured ~6 B/sample on random walks; measure on real exporter data before sizing). L1 is slightly larger than L0 because compaction adds `positive_delta`. Panel timings are with warm DuckDB caches (`enable_external_file_cache`); the GET column is measured with caches off.

Reproduce: `make bench` (local disk) or `make bench-s3` (MinIO). Numbers are from one run on one machine; MinIO runs on the same host, so S3 latency here is ~1 ms, not a real region's ~20–50 ms.
