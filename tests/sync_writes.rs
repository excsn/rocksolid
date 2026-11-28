use std::collections::HashMap;

use rocksolid::cf_store::{CFOperations, RocksDbCFStore};
use rocksolid::config::{BaseCfConfig, RocksDbCFStoreConfig};

const DEFAULT_CF: &str = rocksdb::DEFAULT_COLUMN_FAMILY_NAME;
const CF_A: &str = "a";
const CF_B: &str = "b";

fn open(path: &std::path::Path) -> RocksDbCFStore {
  let mut column_family_configs = HashMap::new();
  for cf in [DEFAULT_CF, CF_A, CF_B] {
    column_family_configs.insert(cf.to_string(), BaseCfConfig::default());
  }
  RocksDbCFStore::open(RocksDbCFStoreConfig {
    path: path.to_str().unwrap().to_string(),
    create_if_missing: true,
    column_family_configs,
    column_families_to_open: vec![DEFAULT_CF.to_string(), CF_A.to_string(), CF_B.to_string()],
    enable_statistics: Some(true),
    ..Default::default()
  })
  .unwrap()
}

fn wal_syncs(store: &RocksDbCFStore) -> u64 {
  let stats = store.db_raw().property_value("rocksdb.options-statistics").unwrap().unwrap();
  stats
    .lines()
    .find(|l| l.starts_with("rocksdb.wal.synced "))
    .and_then(|l| l.rsplit(':').next())
    .map(|n| n.trim().parse().unwrap())
    .unwrap()
}

#[test]
fn writes_do_not_sync_the_wal_by_default() {
  let dir = tempfile::tempdir().unwrap();
  let store = open(dir.path());
  assert!(!store.sync_writes());
  store.put(CF_A, "k", &"v".to_string()).unwrap();
  store.delete(CF_A, "k").unwrap();
  let mut batch = store.batch_writer(CF_A);
  batch.set("k", &"v".to_string()).unwrap();
  batch.commit().unwrap();
  assert_eq!(wal_syncs(&store), 0);
}

#[test]
fn a_sync_writes_store_syncs_the_wal_on_every_put_and_delete() {
  let dir = tempfile::tempdir().unwrap();
  let store = open(dir.path()).with_sync_writes(true);
  store.put(CF_A, "k", &"v".to_string()).unwrap();
  assert_eq!(wal_syncs(&store), 1);
  store.put_raw(CF_A, "raw", b"v").unwrap();
  assert_eq!(wal_syncs(&store), 2);
  store.delete(CF_A, "k").unwrap();
  assert_eq!(wal_syncs(&store), 3);
}

#[test]
fn a_sync_writes_store_syncs_the_wal_on_every_batch_commit() {
  let dir = tempfile::tempdir().unwrap();
  let store = open(dir.path()).with_sync_writes(true);
  let mut batch = store.batch_writer(CF_A);
  batch.set("k1", &"v".to_string()).unwrap();
  batch.set("k2", &"v".to_string()).unwrap();
  batch.commit().unwrap();
  assert_eq!(wal_syncs(&store), 1);

  let mut multi = store.batch_writer_multi_cf();
  multi.set_in(CF_A, "k3", &"v".to_string()).unwrap();
  multi.set_in(CF_B, "k4", &"v".to_string()).unwrap();
  multi.commit().unwrap();
  assert_eq!(wal_syncs(&store), 2);
}

#[test]
fn a_sync_writes_store_syncs_the_wal_for_the_default_column_family() {
  let dir = tempfile::tempdir().unwrap();
  let store = open(dir.path()).with_sync_writes(true);
  store.put(DEFAULT_CF, "k", &"v".to_string()).unwrap();
  store.delete(DEFAULT_CF, "k").unwrap();
  assert_eq!(wal_syncs(&store), 2);
}
