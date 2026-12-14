# Share-nothing fleet — proof of concept

> **Run:** 2026-12-14 18:39 UTC · commit `e62b54c168` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 49355503427](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/49355503427)) · 4 logical CPUs (AMD EPYC 7763 64-Core Processor), 16 GB RAM, linux

Every node keeps its own DuckLake catalog and object prefix and publishes a copy of its catalog; a read-only viewer attaches all copies and queries them as one. Compared against a baseline node that holds every region's data in one catalog. Storage: MinIO on the same host (S3 API, ~1 ms per request). DuckDB v2.0.1.

## Data

3 regions, each 745 series (500 counters, 125 gauges, 120 histogram buckets) over 6 h at 15 s, and 6000 traces × 6 spans: 3218400 samples and 108000 spans in total. Every region's series carry `cluster=<region>`. The baseline node received the same requests. All nodes flushed, checkpointed and compacted (one L1 file per table and hour).

## Publish (each node, after compaction)

| Node | Copy ms | Gzip ms | PUT ms (both) | Snapshot bytes | Gzipped bytes |
| :--- | ---: | ---: | ---: | ---: | ---: |
| region-0 | 33 | 2 | 25 | 5255168 | 43276 |
| region-1 | 35 | 2 | 27 | 5255168 | 43300 |
| region-2 | 34 | 2 | 24 | 5255168 | 43292 |

## Viewer: attach and refresh (3 snapshots)

The viewer reaches object storage through a TCP proxy that delays each direction by half the round trip (chunks stay pipelined, bandwidth is not limited): a laptop that far from the buckets.

| Round trip | Mode | First download ms | First attach + views ms | Refresh download ms | Refresh attach + swap ms |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 0 ms | attached from object storage | — | 140 | — | 137 |
| 0 ms | downloaded, attached locally | 26 | 95 | 16 | 97 |
| 50 ms | attached from object storage | — | 1723 | — | 1722 |
| 50 ms | downloaded, attached locally | 183 | 101 | 174 | 97 |
| 150 ms | attached from object storage | — | 4741 | — | 4743 |
| 150 ms | downloaded, attached locally | 484 | 100 | 478 | 100 |

## Queries: viewer against the baseline node

Every query ran on the baseline node (one catalog with every region's data, next to the bucket) and on the viewer (UNION ALL over 3 attached catalogs). "First" runs with DuckDB's caches empty (counting the previous query's GETs switches them off, which empties them), so it is what a panel costs the first time; p50 is over 10 warm runs. Results equal to the baseline on every viewer configuration: **yes** (relative tolerance 1e-9; trace rows compared without the `region` column, which the viewer reports per source region and the baseline as `all`).

| Query | Rows | GETs, caches off: baseline / viewer | Baseline p50 ms | 0 ms, remote: first / p50 | 0 ms, downloaded: first / p50 | 50 ms, remote: first / p50 | 50 ms, downloaded: first / p50 | 150 ms, remote: first / p50 | 150 ms, downloaded: first / p50 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3510 | 46 / 84 | 1029.2 | 1228 / 1032 | 1206 / 1035 | 2236 / 1042 | 1479 / 1048 | 4275 / 1048 | 2041 / 1032 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3510 | 46 / 84 | 1008.8 | 1062 / 1043 | 1053 / 1040 | 1927 / 1041 | 1925 / 1051 | 3406 / 1046 | 3405 / 1036 |
| `error ratio formula (2 queries)` | 1053 | 92 / 168 | 1170.3 | 1112 / 1202 | 1108 / 1201 | 1863 / 1211 | 1916 / 1212 | 3428 / 1218 | 3319 / 1209 |
| `histogram_quantile(0.99, … by (job, le))` | 3510 | 46 / 84 | 284.5 | 374 / 295 | 375 / 301 | 1165 / 302 | 1149 / 297 | 2628 / 296 | 2625 / 294 |
| `max by (job) (gauge)` | 3510 | 46 / 84 | 189.2 | 217 / 198 | 220 / 195 | 880 / 199 | 886 / 201 | 2206 / 201 | 2211 / 205 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 1053 | 38 / 101 | 45.0 | 74 / 64 | 78 / 64 | 778 / 66 | 755 / 65 | 2081 / 67 | 2089 / 65 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 46 / 84 | 693.3 | 777 / 709 | 774 / 705 | 1551 / 708 | 1497 / 711 | 3071 / 715 | 2907 / 707 |
| `trace by id, present` | 6 | 15 / 14 | 20.8 | 44 / 33 | 44 / 32 | 203 / 34 | 203 / 33 | 505 / 33 | 507 / 33 |
| `trace by id, absent` | 0 | 2 / 6 | 16.2 | 38 / 30 | 37 / 29 | 202 / 31 | 202 / 29 | 507 / 30 | 502 / 31 |

## Freshness: one new sample from region-0 to the viewer (no added round trip)

| Step | ms |
| :--- | ---: |
| Flush (Parquet + PUT + envelope) | 19 |
| Checkpoint (register in the node's catalog) | 46 |
| Publish: copy catalog + gzip | 35 |
| Publish: PUT | 24 |
| Viewer refresh: download 3 snapshots | 16 |
| Viewer refresh: attach + swap views | 109 |
| **Work on the path** | **248** |

Visible on the viewer before: no; after: yes. The lag a user sees is set by the intervals, not this work: at most `flush_interval` + `checkpoint_interval` + publish interval + viewer refresh interval.


## Catalog growth on one node (240 flush + checkpoint cycles, each one scrape of every series)

| After | Files in catalog | DuckLake snapshots | Snapshot bytes | Gzipped bytes | Copy + gzip ms | PUT ms | Viewer refresh ms |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 flushes | 11 | 17 | 5255168 | 43718 | 51 | 26 | 126 |
| 60 flushes | 131 | 77 | 5255168 | 52135 | 35 | 25 | 156 |
| 120 flushes | 251 | 137 | 5255168 | 59079 | 36 | 25 | 127 |
| 180 flushes | 371 | 197 | 5255168 | 65391 | 35 | 25 | 131 |
| 240 flushes | 491 | 257 | 5255168 | 73062 | 41 | 24 | 128 |
| then compaction + snapshot expiry | 9 | 1 | 4993024 | 47183 | 56 | 24 | 139 |

Reproduce: `make fleet-poc` (MinIO) or `cargo run --release -p server --bin tiny-eye-fleet` (local disk). One run on one machine, under whatever else the machine was doing; compare the viewer with the baseline of the same run.

