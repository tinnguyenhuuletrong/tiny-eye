# Share-nothing fleet — proof of concept

> **Run:** 2026-12-21 09:58 UTC · commit `160473c6dc` · GitHub Actions, `ubuntu24` 20261129.29.1 runner ([run 50773779566](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/50773779566)) · 4 logical CPUs (AMD EPYC 9V45 96-Core Processor), 16 GB RAM, linux

Every node keeps its own DuckLake catalog and object prefix and publishes a copy of its catalog; a read-only viewer attaches all copies and queries them as one. Compared against a baseline node that holds every region's data in one catalog. Storage: MinIO on the same host (S3 API, ~1 ms per request). DuckDB v2.0.1.

## Data

3 regions, each 745 series (500 counters, 125 gauges, 120 histogram buckets) over 6 h at 15 s, and 6000 traces × 6 spans: 3218400 samples and 108000 spans in total. Every region's series carry `cluster=<region>`. The baseline node received the same requests. All nodes flushed, checkpointed and compacted (one L1 file per table and hour).

## Publish (each node, after compaction)

| Node | Copy ms | Gzip ms | PUT ms (both) | Snapshot bytes | Gzipped bytes |
| :--- | ---: | ---: | ---: | ---: | ---: |
| region-0 | 41 | 1 | 36 | 5255168 | 43325 |
| region-1 | 30 | 1 | 30 | 5255168 | 43263 |
| region-2 | 39 | 1 | 37 | 5255168 | 43217 |

## Viewer: attach and refresh (3 snapshots)

The viewer reaches object storage through a TCP proxy that delays each direction by half the round trip (chunks stay pipelined, bandwidth is not limited): a laptop that far from the buckets.

| Round trip | Mode | First download ms | First attach + views ms | Refresh download ms | Refresh attach + swap ms |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 0 ms | attached from object storage | — | 93 | — | 85 |
| 0 ms | downloaded, attached locally | 16 | 62 | 9 | 63 |
| 50 ms | attached from object storage | — | 1664 | — | 1665 |
| 50 ms | downloaded, attached locally | 174 | 72 | 167 | 66 |
| 150 ms | attached from object storage | — | 4676 | — | 4672 |
| 150 ms | downloaded, attached locally | 477 | 64 | 464 | 63 |

## Queries: viewer against the baseline node

Every query ran on the baseline node (one catalog with every region's data, next to the bucket) and on the viewer (UNION ALL over 3 attached catalogs). "First" runs with DuckDB's caches empty (counting the previous query's GETs switches them off, which empties them), so it is what a panel costs the first time; p50 is over 10 warm runs. Results equal to the baseline on every viewer configuration: **yes** (relative tolerance 1e-9; trace rows compared without the `region` column, which the viewer reports per source region and the baseline as `all`).

| Query | Rows | GETs, caches off: baseline / viewer | Baseline p50 ms | 0 ms, remote: first / p50 | 0 ms, downloaded: first / p50 | 50 ms, remote: first / p50 | 50 ms, downloaded: first / p50 | 150 ms, remote: first / p50 | 150 ms, downloaded: first / p50 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3510 | 44 / 78 | 640.7 | 738 / 610 | 719 / 591 | 1738 / 612 | 982 / 617 | 3776 / 618 | 1572 / 642 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3510 | 44 / 78 | 612.3 | 623 / 622 | 612 / 614 | 1282 / 627 | 1278 / 638 | 2668 / 625 | 2669 / 624 |
| `error ratio formula (2 queries)` | 1053 | 88 / 156 | 738.4 | 648 / 729 | 679 / 734 | 1337 / 730 | 1291 / 735 | 3015 / 741 | 2672 / 763 |
| `histogram_quantile(0.99, … by (job, le))` | 3510 | 44 / 78 | 163.4 | 250 / 175 | 249 / 178 | 853 / 178 | 940 / 176 | 2188 / 183 | 2180 / 181 |
| `max by (job) (gauge)` | 3510 | 44 / 78 | 114.0 | 131 / 118 | 136 / 125 | 720 / 121 | 697 / 126 | 1811 / 125 | 1815 / 123 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 1053 | 38 / 97 | 29.2 | 51 / 40 | 50 / 41 | 617 / 41 | 620 / 41 | 1725 / 44 | 1728 / 41 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 44 / 78 | 468.4 | 459 / 419 | 468 / 452 | 1131 / 441 | 1166 / 441 | 2467 / 499 | 2310 / 447 |
| `trace by id, present` | 6 | 15 / 14 | 13.4 | 31 / 22 | 32 / 22 | 188 / 21 | 205 / 22 | 494 / 22 | 493 / 22 |
| `trace by id, absent` | 0 | 2 / 6 | 9.7 | 27 / 19 | 31 / 20 | 188 / 20 | 188 / 19 | 487 / 20 | 486 / 20 |

## Freshness: one new sample from region-0 to the viewer (no added round trip)

| Step | ms |
| :--- | ---: |
| Flush (Parquet + PUT + envelope) | 14 |
| Checkpoint (register in the node's catalog) | 32 |
| Publish: copy catalog + gzip | 30 |
| Publish: PUT | 37 |
| Viewer refresh: download 3 snapshots | 15 |
| Viewer refresh: attach + swap views | 77 |
| **Work on the path** | **204** |

Visible on the viewer before: no; after: yes. The lag a user sees is set by the intervals, not this work: at most `flush_interval` + `checkpoint_interval` + publish interval + viewer refresh interval.


## Catalog growth on one node (240 flush + checkpoint cycles, each one scrape of every series)

| After | Files in catalog | DuckLake snapshots | Snapshot bytes | Gzipped bytes | Copy + gzip ms | PUT ms | Viewer refresh ms |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 flushes | 11 | 17 | 5255168 | 43670 | 54 | 36 | 84 |
| 60 flushes | 131 | 77 | 5255168 | 52272 | 40 | 29 | 84 |
| 120 flushes | 251 | 137 | 5255168 | 59088 | 34 | 37 | 97 |
| 180 flushes | 371 | 197 | 5255168 | 65416 | 41 | 33 | 83 |
| 240 flushes | 491 | 257 | 5255168 | 73030 | 39 | 36 | 86 |
| then compaction + snapshot expiry | 10 | 1 | 4993024 | 47409 | 29 | 31 | 85 |

Reproduce: `make fleet-poc` (MinIO) or `cargo run --release -p server --bin tiny-eye-fleet` (local disk). One run on one machine, under whatever else the machine was doing; compare the viewer with the baseline of the same run.

