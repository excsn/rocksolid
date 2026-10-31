use std::collections::HashMap;

use rocksolid::cf_store::{CFOperations, RocksDbCFStore};
use rocksolid::config::{BaseCfConfig, RocksDbCFStoreConfig, RocksDbStoreConfig};
use rocksolid::store::{DefaultCFOperations, RocksDbStore};
use rocksolid::stats::CfStatsSnapshot;
use rocksolid::tx::cf_optimistic_tx_store::{CFOptimisticTxnConfig, RocksDbCFOptimisticTxnStore, RocksDbCFOptimisticTxnStoreConfig};

const DEFAULT_CF: &str = rocksdb::DEFAULT_COLUMN_FAMILY_NAME;
const CF_A: &str = "a";

fn config(path: &std::path::Path, enable_statistics: Option<bool>) -> RocksDbCFStoreConfig {
  let mut column_family_configs = HashMap::new();
  column_family_configs.insert(DEFAULT_CF.to_string(), BaseCfConfig::default());
  column_family_configs.insert(CF_A.to_string(), BaseCfConfig::default());
  RocksDbCFStoreConfig {
    path: path.to_str().unwrap().to_string(),
    create_if_missing: true,
    column_family_configs,
    column_families_to_open: vec![DEFAULT_CF.to_string(), CF_A.to_string()],
    enable_statistics,
    ..Default::default()
  }
}

fn cf<'a>(column_families: &'a [CfStatsSnapshot], name: &str) -> &'a CfStatsSnapshot {
  column_families.iter().find(|c| c.name == name).unwrap()
}

#[test]
fn lists_every_column_family_sorted_by_name() {
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbCFStore::open(config(dir.path(), None)).unwrap();
  let names: Vec<_> = store.stats_snapshot().unwrap().column_families.into_iter().map(|c| c.name).collect();
  assert_eq!(names, vec![CF_A.to_string(), DEFAULT_CF.to_string()]);
}

#[test]
fn a_write_shows_in_memtable_and_wal_then_a_flush_moves_it_to_l0() {
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbCFStore::open(config(dir.path(), None)).unwrap();
  let empty = store.stats_snapshot().unwrap();
  assert_eq!(cf(&empty.column_families, CF_A).l0_files, 0);
  assert_eq!(cf(&empty.column_families, CF_A).live_sst_bytes, 0);

  store.put(CF_A, "key", &"value".repeat(1000)).unwrap();
  let written = store.stats_snapshot().unwrap();
  assert!(written.wal_total_bytes > 0, "{written:?}");
  assert!(cf(&written.column_families, CF_A).memtable_bytes > cf(&empty.column_families, CF_A).memtable_bytes);

  store.flush_cf(CF_A).unwrap();
  let flushed = store.stats_snapshot().unwrap();
  let flushed_cf = cf(&flushed.column_families, CF_A);
  assert_eq!(flushed_cf.l0_files, 1);
  assert!(flushed_cf.live_sst_bytes > 0, "{flushed_cf:?}");
  assert_eq!(cf(&flushed.column_families, DEFAULT_CF).l0_files, 0);
  assert!(!flushed.write_stall_active);
}

#[test]
fn block_cache_counters_are_absent_without_statistics() {
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbCFStore::open(config(dir.path(), None)).unwrap();
  assert_eq!(store.stats_snapshot().unwrap().block_cache, None);
}

#[test]
fn block_cache_counters_follow_reads_with_statistics_enabled() {
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbCFStore::open(config(dir.path(), Some(true))).unwrap();
  store.put(CF_A, "key", &"value".to_string()).unwrap();
  store.flush_cf(CF_A).unwrap();
  let before = store.stats_snapshot().unwrap().block_cache.expect("statistics are on");

  let read: Option<String> = store.get(CF_A, "key").unwrap();
  assert_eq!(read.as_deref(), Some("value"));
  let after = store.stats_snapshot().unwrap().block_cache.unwrap();
  assert!(after.hits + after.misses > before.hits + before.misses, "{before:?} then {after:?}");
}

#[test]
fn the_default_cf_store_reports_the_default_column_family() {
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbStore::open(RocksDbStoreConfig {
    path: dir.path().to_str().unwrap().to_string(),
    create_if_missing: true,
    ..Default::default()
  })
  .unwrap();
  store.put("key", &"value".to_string()).unwrap();
  let snapshot = store.stats_snapshot().unwrap();
  assert!(cf(&snapshot.column_families, DEFAULT_CF).memtable_bytes > 0);
}

#[test]
fn the_optimistic_store_reports_like_the_others() {
  let dir = tempfile::tempdir().unwrap();
  let mut column_family_configs = HashMap::new();
  column_family_configs.insert(DEFAULT_CF.to_string(), CFOptimisticTxnConfig::default());
  let store = RocksDbCFOptimisticTxnStore::open(RocksDbCFOptimisticTxnStoreConfig {
    path: dir.path().to_str().unwrap().to_string(),
    create_if_missing: true,
    column_families_to_open: vec![DEFAULT_CF.to_string()],
    column_family_configs,
    ..Default::default()
  })
  .unwrap();
  let snapshot = store.stats_snapshot().unwrap();
  assert_eq!(snapshot.column_families.len(), 1);
  assert_eq!(cf(&snapshot.column_families, DEFAULT_CF).l0_files, 0);
}
