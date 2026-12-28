# Share-nothing fleet — proof of concept

> **Run:** 2026-12-28 10:44 UTC · commit `14a67b670c` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 52276066185](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/52276066185)) · 4 logical CPUs (INTEL(R) XEON(R) PLATINUM 8573C), 16 GB RAM, linux

Every node keeps its own DuckLake catalog and object prefix and publishes a copy of its catalog; a read-only viewer attaches all copies and queries them as one. Compared against a baseline node that holds every region's data in one catalog. Storage: MinIO on the same host (S3 API, ~1 ms per request). DuckDB v2.0.1.

## Data

3 regions, each 745 series (500 counters, 125 gauges, 120 histogram buckets) over 6 h at 15 s, and 6000 traces × 6 spans: 3218400 samples and 108000 spans in total. Every region's series carry `cluster=<region>`. The baseline node received the same requests. All nodes flushed, checkpointed and compacted (one L1 file per table and hour).

## Publish (each node, after compaction)

| Node | Copy ms | Gzip ms | PUT ms (both) | Snapshot bytes | Gzipped bytes |
| :--- | ---: | ---: | ---: | ---: | ---: |
| region-0 | 60 | 2 | 51 | 5255168 | 43253 |
| region-1 | 54 | 2 | 45 | 5255168 | 43190 |
| region-2 | 64 | 2 | 53 | 5255168 | 43230 |

## Viewer: attach and refresh (3 snapshots)

The viewer reaches object storage through a TCP proxy that delays each direction by half the round trip (chunks stay pipelined, bandwidth is not limited): a laptop that far from the buckets.

| Round trip | Mode | First download ms | First attach + views ms | Refresh download ms | Refresh attach + swap ms |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 0 ms | attached from object storage | — | 144 | — | 145 |
| 0 ms | downloaded, attached locally | 24 | 105 | 18 | 103 |
| 50 ms | attached from object storage | — | 1742 | — | 1739 |
| 50 ms | downloaded, attached locally | 183 | 107 | 173 | 107 |
| 150 ms | attached from object storage | — | 4774 | — | 4758 |
| 150 ms | downloaded, attached locally | 476 | 111 | 476 | 109 |

## Queries: viewer against the baseline node

Every query ran on the baseline node (one catalog with every region's data, next to the bucket) and on the viewer (UNION ALL over 3 attached catalogs). "First" runs with DuckDB's caches empty (counting the previous query's GETs switches them off, which empties them), so it is what a panel costs the first time; p50 is over 10 warm runs. Results equal to the baseline on every viewer configuration: **yes** (relative tolerance 1e-9; trace rows compared without the `region` column, which the viewer reports per source region and the baseline as `all`).

| Query | Rows | GETs, caches off: baseline / viewer | Baseline p50 ms | 0 ms, remote: first / p50 | 0 ms, downloaded: first / p50 | 50 ms, remote: first / p50 | 50 ms, downloaded: first / p50 | 150 ms, remote: first / p50 | 150 ms, downloaded: first / p50 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3510 | 47 / 87 | 1061.1 | 1203 / 1046 | 1208 / 1056 | 2248 / 1059 | 1418 / 1063 | 4279 / 1075 | 2033 / 1063 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3510 | 47 / 87 | 1038.5 | 1085 / 1055 | 1082 / 1062 | 1917 / 1065 | 1921 / 1067 | 3419 / 1076 | 3409 / 1077 |
| `error ratio formula (2 queries)` | 1053 | 94 / 174 | 1151.0 | 1143 / 1187 | 1134 / 1180 | 1906 / 1199 | 2038 / 1205 | 3456 / 1200 | 3604 / 1193 |
| `histogram_quantile(0.99, … by (job, le))` | 3510 | 47 / 87 | 285.3 | 364 / 304 | 360 / 305 | 1162 / 305 | 1156 / 307 | 2627 / 310 | 2639 / 307 |
| `max by (job) (gauge)` | 3510 | 47 / 87 | 195.8 | 234 / 206 | 229 / 207 | 913 / 211 | 929 / 210 | 2221 / 211 | 2206 / 208 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 1053 | 41 / 101 | 45.1 | 91 / 68 | 80 / 67 | 786 / 68 | 762 / 69 | 2085 / 73 | 2086 / 67 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 47 / 87 | 724.0 | 783 / 742 | 794 / 740 | 1561 / 745 | 1563 / 746 | 3092 / 751 | 3065 / 733 |
| `trace by id, present` | 6 | 15 / 14 | 22.1 | 48 / 37 | 45 / 35 | 209 / 37 | 210 / 37 | 508 / 37 | 504 / 35 |
| `trace by id, absent` | 0 | 2 / 6 | 16.4 | 43 / 35 | 39 / 33 | 204 / 34 | 207 / 34 | 510 / 34 | 508 / 33 |

## Freshness: one new sample from region-0 to the viewer (no added round trip)

| Step | ms |
| :--- | ---: |
| Flush (Parquet + PUT + envelope) | 21 |
| Checkpoint (register in the node's catalog) | 47 |
| Publish: copy catalog + gzip | 60 |
| Publish: PUT | 51 |
| Viewer refresh: download 3 snapshots | 19 |
| Viewer refresh: attach + swap views | 118 |
| **Work on the path** | **315** |

Visible on the viewer before: no; after: yes. The lag a user sees is set by the intervals, not this work: at most `flush_interval` + `checkpoint_interval` + publish interval + viewer refresh interval.


## Catalog growth on one node (240 flush + checkpoint cycles, each one scrape of every series)

| After | Files in catalog | DuckLake snapshots | Snapshot bytes | Gzipped bytes | Copy + gzip ms | PUT ms | Viewer refresh ms |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 flushes | 11 | 17 | 5255168 | 43688 | 67 | 51 | 130 |
| 60 flushes | 131 | 77 | 5255168 | 52198 | 62 | 51 | 149 |
| 120 flushes | 251 | 137 | 5255168 | 59014 | 64 | 154 | 144 |
| 180 flushes | 371 | 197 | 5255168 | 65440 | 62 | 52 | 138 |
| 240 flushes | 491 | 257 | 5255168 | 72974 | 66 | 51 | 146 |
| then compaction + snapshot expiry | 9 | 1 | 4993024 | 47090 | 74 | 52 | 144 |

Reproduce: `make fleet-poc` (MinIO) or `cargo run --release -p server --bin tiny-eye-fleet` (local disk). One run on one machine, under whatever else the machine was doing; compare the viewer with the baseline of the same run.

