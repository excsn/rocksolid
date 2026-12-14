# Changelog

## Unreleased

*   **`RocksDbCFStore::with_sync_writes`** makes every write through the store, batch commits included, wait for the WAL to reach the disk before it returns. `write_options` returns the options those writes use.
*   **`MemorySaver` keeps its write buffers and file sizes.** The profile no longer calls `optimize_level_style_compaction(0)`, which left every column family with 64 KB memtables and `target_file_size_base`, `max_bytes_for_level_base` and `max_compaction_bytes` at 0.

## 3.2.0

### Breaking

*   **`db_block_cache_fraction` gives way to `cache: CacheBudget`** on `MemorySaver` and `RealTime`. `MemorySaver` and `RealTime` turned the old fraction into a row cache, which scans never read and which made RocksDB refuse every range delete. Write `cache: CacheBudget::default().with_block_cache_fraction(x)` where `db_block_cache_fraction: x` was.

### Changes

*   **`block_cache_fraction` is a block cache**: one LRU cache installed on every column family's block-based table, including column families tuned by another profile.
*   **`row_cache_fraction` is the row cache**, 0 by default. `Tunable::has_row_cache` says whether one was set, by a profile or by `custom_options_db_and_cf`.
*   **A budget past its whole is refused.** Opening a store whose block cache, row cache and write buffer fractions add up past 1.0 returns `StoreError::InvalidConfiguration` naming the three.
*   **A refused range delete says why.** On a store with a row cache, `delete_range` returns `StoreError::InvalidConfiguration` naming the row cache instead of RocksDB's "Not implemented". The batch writers' `delete_range` and `delete_range_in` do the same.

## 3.1.0

*   **`stats_snapshot`** on `RocksDbCFStore`, `RocksDbStore`, `RocksDbCFOptimisticTxnStore` and `RocksDbOptimisticTxnStore` returns a `DbStatsSnapshot`: WAL size, write stall and block cache counters for the database, then pending compaction, memtable, live SST, L0 file and block cache usage figures per column family.
*   **`rust-rocksdb` 0.54**, which wraps RocksDB 11.12.0, up from 0.51 and 11.1.2.

## 3.0.0

RockSolid now builds on [`rust-rocksdb`](https://github.com/zaidoon1/rust-rocksdb) 0.51 instead of the `rocksdb` crate 0.24. The `rocksdb` crate's last release was 2025-08-10; `rust-rocksdb` is the actively maintained fork, tracks RocksDB releases regularly, and keeps a rolling MSRV. This moves the bundled engine from RocksDB 10.4.2 to 11.1.2.

### Breaking

*   **Backing crate changed.** RockSolid depends on `rust-rocksdb` 0.51, aliased to the name `rocksdb`. Source paths are unaffected: `use rocksolid::rocksdb::...` and every RockSolid signature naming a RocksDB type read exactly as before. Type *identity* has changed, however, so a `rocksolid::rocksdb::Options` is no longer the same type as one from the old `rocksdb` crate.
*   **A separate `rocksdb` dependency is now a hard conflict.** `rust-librocksdb-sys` and `librocksdb-sys` both declare `links = "rocksdb"`, so Cargo refuses any dependency graph containing both. Crates that declared their own `rocksdb` alongside RockSolid must drop it and use the `rocksolid::rocksdb` re-export. See `MIGRATION.md`.
*   **`matchit` upgraded from 0.8 to 0.9.** `matchit` is part of RockSolid's public API: `matchit::Params` appears in every merge and compaction-filter route handler signature, and the crate is re-exported as `rocksolid::matchit`. Route pattern syntax is unchanged (`{name}` for named parameters, `{*name}` for catch-all), but 0.9 tightened the conflict rules, so a pattern set that inserted cleanly under 0.8 may now be rejected as ambiguous. In particular, catch-all parameters are treated as conflicting with suffixed route parameters.
*   **MSRV is now 1.91.0**, inherited from `rust-rocksdb` 0.51.
*   **A C++20 compiler is required** (GCC >= 11, Clang >= 10, Visual Studio >= 2019). RocksDB has required this since 10.7.0, and the requirement applies to the host building RockSolid.
*   **`--all-features` is no longer a valid build.** The new `bindgen-runtime` and `bindgen-static` features are mutually exclusive, and enabling both panics `clang-sys`'s build script. Use `--features full` as the everything build.

### On-disk format

*   New SST files are written with `format_version=7`, up from 6, following the RocksDB 10.11.0 default change. RockSolid does not set `format_version` explicitly, so this is inherited.
*   Existing databases open unchanged. RocksDB reads all older table formats down to `format_version=2`.
*   **Downgrade reaches RockSolid 2.7.0 and no further, and this has not been tested.** `format_version=7` has been readable since RocksDB 10.4.0 and 2.7.0 wraps 10.4.2, so the path should work, but the claim rests on RocksDB's documented format support rather than an observed round-trip. Verify against a copy before relying on it. Earlier 2.x releases pinned to `rocksdb` 0.22 (RocksDB 8.10.0) definitely cannot read what 3.0.0 writes.
*   Enabling `separate_key_value_in_data_block` (new in RocksDB 11.0.0) through the `custom_options_*` escape hatch is a one-way door: earlier RocksDB versions reject files written with it.

### Behavior changes inherited from RocksDB

*   **The default block cache is now HyperClockCache instead of LRUCache** (RocksDB 10.7.0), applying whenever `block_cache` is left unset, which is every RockSolid store. Upstream notes this "could expose previously hidden memory or resource leaks". Watch RSS before promoting to production, particularly with the `LatestValue` and `RealTime` profiles, which pin index and filter blocks in cache.
*   `CompactionOptionsUniversal::reduce_file_locking` now defaults to `true` (RocksDB 11.0.0), affecting the `SparseBitmap` profile when universal compaction is enabled.
*   `enforce_write_buffer_manager_during_recovery` now defaults to `true` (RocksDB 11.1.0), so memory is bounded during WAL replay as well as steady state. Relevant to the `MemorySaver` and `RealTime` profiles on databases with a large pinned WAL.
*   `decouple_partitioned_filters` now defaults to `true` in `BlockBasedTableOptions` (RocksDB 10.6.0).
*   SST file size validation now always runs in parallel at DB open (RocksDB 10.5.0). A database that has been silently limping may now surface an error or quarantine a column family at open.

### Fixed

*   **`--no-default-features` now compiles.** `multi-threaded-cf` is forwarded on the dependency line rather than only through the RockSolid feature, matching the `Arc<BoundColumnFamily>` shape the CF-handle API has always assumed. The RockSolid `multi-threaded-cf` feature is retained for source compatibility and is now a no-op.
*   Fixed the `compaction_filter_routing` example, which used matchit 0.7 route syntax (`*any`, `:setting_name`) against matchit 0.8 and stored a key that no `/`-rooted route could match.
*   Fixed the `cf_store_operations` example, which passed `Vec<u8>` as the value type to `find_from` expecting raw bytes; it now uses `IterConfig::new_raw`.
*   Corrected documentation that claimed `TransactionDB` exposes no flush APIs, that `Decision` has `ChangeValue` and `RemoveAndSkipUntil` variants, and that showed matchit 0.7 route syntax.

### Added

*   `bindgen-runtime` (in `default`) and `bindgen-static` features selecting how `libclang` is located at build time.
*   Pass-through features for `jemalloc`, `io-uring`, `mt_static`, `lto`, `rtti`, `malloc-usable-size` and `zstd-static-linking-only`.
*   `tests/comparator.rs` covering natural-lexicographical, natural and bytewise ordering, including that ordering survives a close and reopen cycle.

### Upstream fixes worth noting

*   RocksDB 11.0.0 fixes longstanding failures reading and compacting old database directories containing range deletions (likely written by versions before 5.19.0).
*   RocksDB 11.0.0 fixes a WritePrepared/WriteUnprepared `TransactionDB` corruption with `two_write_queues=true` where sequence numbers could go backwards during recovery.
*   RocksDB 10.9.0 fixes archived WAL files being incorrectly deleted when `WAL_ttl_seconds > 0` and the system clock moves backwards.
