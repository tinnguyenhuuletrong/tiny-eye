# Share-nothing fleet — proof of concept

> **Run:** 2026-11-30 12:40 UTC · commit `a7483863e1` · GitHub Actions, `ubuntu24` 20261122.23.1 runner ([run 46419035718](https://github.com/tinnguyenhuuletrong/tiny-eye/actions/runs/46419035718)) · 4 logical CPUs (Intel(R) Xeon(R) 6975P-C), 15 GB RAM, linux

Every node keeps its own DuckLake catalog and object prefix and publishes a copy of its catalog; a read-only viewer attaches all copies and queries them as one. Compared against a baseline node that holds every region's data in one catalog. Storage: MinIO on the same host (S3 API, ~1 ms per request). DuckDB v2.0.1.

## Data

3 regions, each 745 series (500 counters, 125 gauges, 120 histogram buckets) over 6 h at 15 s, and 6000 traces × 6 spans: 3218400 samples and 108000 spans in total. Every region's series carry `cluster=<region>`. The baseline node received the same requests. All nodes flushed, checkpointed and compacted (one L1 file per table and hour).

## Publish (each node, after compaction)

| Node | Copy ms | Gzip ms | PUT ms (both) | Snapshot bytes | Gzipped bytes |
| :--- | ---: | ---: | ---: | ---: | ---: |
| region-0 | 25 | 1 | 21 | 5255168 | 43322 |
| region-1 | 26 | 2 | 21 | 5255168 | 43291 |
| region-2 | 24 | 1 | 21 | 5255168 | 43282 |

## Viewer: attach and refresh (3 snapshots)

The viewer reaches object storage through a TCP proxy that delays each direction by half the round trip (chunks stay pipelined, bandwidth is not limited): a laptop that far from the buckets.

| Round trip | Mode | First download ms | First attach + views ms | Refresh download ms | Refresh attach + swap ms |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 0 ms | attached from object storage | — | 105 | — | 103 |
| 0 ms | downloaded, attached locally | 14 | 74 | 11 | 75 |
| 50 ms | attached from object storage | — | 1731 | — | 1718 |
| 50 ms | downloaded, attached locally | 182 | 76 | 175 | 80 |
| 150 ms | attached from object storage | — | 4735 | — | 4724 |
| 150 ms | downloaded, attached locally | 477 | 79 | 474 | 80 |

## Queries: viewer against the baseline node

Every query ran on the baseline node (one catalog with every region's data, next to the bucket) and on the viewer (UNION ALL over 3 attached catalogs). "First" runs with DuckDB's caches empty (counting the previous query's GETs switches them off, which empties them), so it is what a panel costs the first time; p50 is over 10 warm runs. Results equal to the baseline on every viewer configuration: **yes** (relative tolerance 1e-9; trace rows compared without the `region` column, which the viewer reports per source region and the baseline as `all`).

| Query | Rows | GETs, caches off: baseline / viewer | Baseline p50 ms | 0 ms, remote: first / p50 | 0 ms, downloaded: first / p50 | 50 ms, remote: first / p50 | 50 ms, downloaded: first / p50 | 150 ms, remote: first / p50 | 150 ms, downloaded: first / p50 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `sum by (job) (rate(http_requests_total[5m]))` | 3510 | 46 / 84 | 794.2 | 930 / 776 | 904 / 791 | 1966 / 802 | 1173 / 805 | 3988 / 795 | 1772 / 801 |
| `topk(10, sum by (route) (rate(…[5m])))` | 3510 | 46 / 84 | 786.3 | 813 / 805 | 814 / 808 | 1649 / 818 | 1634 / 828 | 3161 / 818 | 3147 / 805 |
| `error ratio formula (2 queries)` | 1053 | 92 / 168 | 857.6 | 880 / 905 | 859 / 893 | 1655 / 903 | 1669 / 926 | 3014 / 889 | 3340 / 886 |
| `histogram_quantile(0.99, … by (job, le))` | 3510 | 46 / 84 | 213.4 | 284 / 227 | 289 / 233 | 1076 / 234 | 1092 / 236 | 2402 / 237 | 2566 / 230 |
| `max by (job) (gauge)` | 3510 | 46 / 84 | 146.3 | 172 / 157 | 172 / 157 | 852 / 163 | 852 / 160 | 2165 / 159 | 2159 / 158 |
| `one series: rate(…{instance="10.0.0.1:9100"})` | 1053 | 39 / 101 | 34.0 | 63 / 50 | 62 / 53 | 752 / 53 | 773 / 52 | 2052 / 53 | 2052 / 51 |
| `table: sum by (code) (increase(…[$__range]))` | 2 | 46 / 84 | 560.3 | 590 / 566 | 604 / 560 | 1396 / 590 | 1356 / 571 | 2897 / 584 | 2883 / 585 |
| `trace by id, present` | 6 | 15 / 14 | 16.3 | 37 / 26 | 39 / 28 | 202 / 28 | 201 / 29 | 513 / 28 | 503 / 28 |
| `trace by id, absent` | 0 | 2 / 6 | 12.2 | 32 / 25 | 33 / 26 | 198 / 26 | 199 / 26 | 498 / 26 | 497 / 25 |

## Freshness: one new sample from region-0 to the viewer (no added round trip)

| Step | ms |
| :--- | ---: |
| Flush (Parquet + PUT + envelope) | 16 |
| Checkpoint (register in the node's catalog) | 31 |
| Publish: copy catalog + gzip | 23 |
| Publish: PUT | 21 |
| Viewer refresh: download 3 snapshots | 17 |
| Viewer refresh: attach + swap views | 84 |
| **Work on the path** | **192** |

Visible on the viewer before: no; after: yes. The lag a user sees is set by the intervals, not this work: at most `flush_interval` + `checkpoint_interval` + publish interval + viewer refresh interval.


## Catalog growth on one node (240 flush + checkpoint cycles, each one scrape of every series)

| After | Files in catalog | DuckLake snapshots | Snapshot bytes | Gzipped bytes | Copy + gzip ms | PUT ms | Viewer refresh ms |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 flushes | 11 | 17 | 5255168 | 43603 | 35 | 21 | 99 |
| 60 flushes | 131 | 77 | 5255168 | 52227 | 26 | 20 | 122 |
| 120 flushes | 251 | 137 | 5255168 | 59005 | 27 | 21 | 103 |
| 180 flushes | 371 | 197 | 5255168 | 65344 | 27 | 21 | 107 |
| 240 flushes | 491 | 257 | 5255168 | 72890 | 33 | 22 | 101 |
| then compaction + snapshot expiry | 9 | 1 | 4993024 | 47168 | 36 | 20 | 106 |

Reproduce: `make fleet-poc` (MinIO) or `cargo run --release -p server --bin tiny-eye-fleet` (local disk). One run on one machine, under whatever else the machine was doing; compare the viewer with the baseline of the same run.

