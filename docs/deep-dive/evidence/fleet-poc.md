# Share-nothing fleet — proof of concept

> **Run:** 2026-12-07 12:44 UTC · commit `daa0f0972e` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 47818111350](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/47818111350)) · 4 logical CPUs (AMD EPYC 9V74 80-Core Processor), 16 GB RAM, linux

Every node keeps its own DuckLake catalog and object prefix and publishes a copy of its catalog; a read-only viewer attaches all copies and queries them as one. Compared against a baseline node that holds every region's data in one catalog. Storage: MinIO on the same host (S3 API, ~1 ms per request). DuckDB v2.0.1.

## Data

3 regions, each 745 series (500 counters, 125 gauges, 120 histogram buckets) over 6 h at 15 s, and 6000 traces × 6 spans: 3218400 samples and 108000 spans in total. Every region's series carry `cluster=<region>`. The baseline node received the same requests. All nodes flushed, checkpointed and compacted (one L1 file per table and hour).

## Publish (each node, after compaction)

| Node | Copy ms | Gzip ms | PUT ms (both) | Snapshot bytes | Gzipped bytes |
| :--- | ---: | ---: | ---: | ---: | ---: |
| region-0 | 50 | 1 | 36 | 5255168 | 43268 |
| region-1 | 50 | 1 | 44 | 5255168 | 43320 |
| region-2 | 113 | 1 | 41 | 5255168 | 43251 |

## Viewer: attach and refresh (3 snapshots)

The viewer reaches object storage through a TCP proxy that delays each direction by half the round trip (chunks stay pipelined, bandwidth is not limited): a laptop that far from the buckets.

| Round trip | Mode | First download ms | First attach + views ms | Refresh download ms | Refresh attach + swap ms |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 0 ms | attached from object storage | — | 106 | — | 111 |
| 0 ms | downloaded, attached locally | 22 | 78 | 11 | 80 |
| 50 ms | attached from object storage | — | 1711 | — | 1715 |
| 50 ms | downloaded, attached locally | 175 | 76 | 171 | 79 |
| 150 ms | attached from object storage | — | 4717 | — | 4706 |
| 150 ms | downloaded, attached locally | 484 | 81 | 469 | 80 |

## Queries: viewer against the baseline node

Every query ran on the baseline node (one catalog with every region's data, next to the bucket) and on the viewer (UNION ALL over 3 attached catalogs). "First" runs with DuckDB's caches empty (counting the previous query's GETs switches them off, which empties them), so it is what a panel costs the first time; p50 is over 10 warm runs. Results equal to the baseline on every viewer configuration: **yes** (relative tolerance 1e-9; trace rows compared without the `region` column, which the viewer reports per source region and the baseline as `all`).

| Query | Rows | GETs, caches off: baseline / viewer | Baseline p50 ms | 0 ms, remote: first / p50 | 0 ms, downloaded: first / p50 | 50 ms, remote: first / p50 | 50 ms, downloaded: first / p50 | 150 ms, remote: first / p50 | 150 ms, downloaded: first / p50 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3510 | 47 / 87 | 871.3 | 979 / 841 | 969 / 842 | 2034 / 842 | 1214 / 835 | 4118 / 849 | 1864 / 852 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3510 | 47 / 87 | 865.3 | 928 / 877 | 849 / 850 | 1729 / 847 | 1740 / 849 | 3068 / 877 | 3231 / 871 |
| `error ratio formula (2 queries)` | 1053 | 94 / 174 | 967.9 | 905 / 994 | 922 / 987 | 1800 / 986 | 1696 / 962 | 3242 / 1006 | 3610 / 993 |
| `histogram_quantile(0.99, … by (job, le))` | 3510 | 47 / 87 | 228.4 | 319 / 241 | 329 / 240 | 1103 / 237 | 1121 / 234 | 2439 / 252 | 2575 / 247 |
| `max by (job) (gauge)` | 3510 | 47 / 87 | 153.4 | 182 / 162 | 181 / 164 | 839 / 161 | 844 / 156 | 2175 / 165 | 2171 / 164 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 1053 | 41 / 103 | 38.1 | 73 / 55 | 64 / 53 | 761 / 53 | 741 / 51 | 2056 / 61 | 2056 / 55 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 47 / 87 | 573.6 | 651 / 575 | 625 / 587 | 1450 / 584 | 1415 / 574 | 2977 / 598 | 2778 / 595 |
| `trace by id, present` | 6 | 15 / 14 | 18.6 | 35 / 28 | 38 / 28 | 198 / 28 | 195 / 27 | 500 / 30 | 497 / 28 |
| `trace by id, absent` | 0 | 2 / 6 | 13.2 | 35 / 27 | 41 / 26 | 197 / 26 | 197 / 25 | 496 / 26 | 497 / 24 |

## Freshness: one new sample from region-0 to the viewer (no added round trip)

| Step | ms |
| :--- | ---: |
| Flush (Parquet + PUT + envelope) | 16 |
| Checkpoint (register in the node's catalog) | 37 |
| Publish: copy catalog + gzip | 104 |
| Publish: PUT | 42 |
| Viewer refresh: download 3 snapshots | 18 |
| Viewer refresh: attach + swap views | 87 |
| **Work on the path** | **304** |

Visible on the viewer before: no; after: yes. The lag a user sees is set by the intervals, not this work: at most `flush_interval` + `checkpoint_interval` + publish interval + viewer refresh interval.


## Catalog growth on one node (240 flush + checkpoint cycles, each one scrape of every series)

| After | Files in catalog | DuckLake snapshots | Snapshot bytes | Gzipped bytes | Copy + gzip ms | PUT ms | Viewer refresh ms |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 flushes | 11 | 17 | 5255168 | 43760 | 96 | 45 | 103 |
| 60 flushes | 131 | 77 | 5255168 | 52183 | 42 | 42 | 135 |
| 120 flushes | 251 | 137 | 5255168 | 58991 | 47 | 35 | 112 |
| 180 flushes | 371 | 197 | 5255168 | 65466 | 42 | 78 | 110 |
| 240 flushes | 491 | 257 | 5255168 | 73122 | 75 | 36 | 114 |
| then compaction + snapshot expiry | 9 | 1 | 4993024 | 47178 | 164 | 43 | 111 |

Reproduce: `make fleet-poc` (MinIO) or `cargo run --release -p server --bin tiny-eye-fleet` (local disk). One run on one machine, under whatever else the machine was doing; compare the viewer with the baseline of the same run.

