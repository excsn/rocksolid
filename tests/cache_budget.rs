mod common;

use std::collections::HashMap;
use std::sync::Arc;

use common::setup_logging;
use rocksolid::config::BaseCfConfig;
use rocksolid::rocksdb::{Cache, properties};
use rocksolid::tuner::profiles::CacheBudget;
use rocksolid::{CFOperations, RocksDbCFStore, RocksDbCFStoreConfig, StoreError, TuningProfile};

const SERIES: &str = "series";
const MB: u64 = 1024 * 1024;

fn memory_saver() -> TuningProfile {
  saving(CacheBudget::default().with_block_cache_fraction(0.5).with_row_cache_fraction(0.0), 0.25)
}

fn saving(cache: CacheBudget, write_buffer_fraction: f64) -> TuningProfile {
  TuningProfile::MemorySaver {
    total_mem_mb: 80,
    cache,
    db_write_buffer_manager_fraction: write_buffer_fraction,
    expected_cf_count_for_write_buffers: 2,
    enable_light_compression: false,
    io_cap: None,
  }
}

/// The default CF on the DB profile and `series` on a profile of its own.
fn config(dir: &tempfile::TempDir) -> RocksDbCFStoreConfig {
  let series = BaseCfConfig {
    tuning_profile: Some(TuningProfile::TimeSeries { mem_budget_mb_per_cf_hint: 8, cf_use_fifo_compaction: false, cf_fifo_compaction_total_size_mb: None, enable_zstd_compression: false, io_cap: None }),
    ..Default::default()
  };
  RocksDbCFStoreConfig {
    path: dir.path().to_string_lossy().into_owned(),
    create_if_missing: true,
    db_tuning_profile: Some(memory_saver()),
    column_family_configs: HashMap::from([(SERIES.to_string(), series)]),
    column_families_to_open: vec![rocksolid::rocksdb::DEFAULT_COLUMN_FAMILY_NAME.to_string(), SERIES.to_string()],
    ..Default::default()
  }
}

fn fill(store: &RocksDbCFStore, cf: &str) {
  for at in 0..10u32 {
    store.put(cf, format!("/ns/a/{at:02}"), &at).unwrap();
  }
  store.put(cf, "/ns/b/00".to_string(), &99u32).unwrap();
}

fn held(store: &RocksDbCFStore, cf: &str) -> Vec<String> {
  (0..10u32).map(|at| format!("/ns/a/{at:02}")).chain(["/ns/b/00".to_string()]).filter(|key| store.get::<_, u32>(cf, key.clone()).unwrap().is_some()).collect()
}

#[test]
fn the_block_cache_fraction_is_one_block_cache_shared_by_every_column_family() {
  setup_logging();
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbCFStore::open(config(&dir)).unwrap();
  let db = store.db_raw();
  for cf in [rocksolid::rocksdb::DEFAULT_COLUMN_FAMILY_NAME, SERIES] {
    let handle = db.cf_handle(cf).unwrap();
    assert_eq!(db.property_int_value_cf(&handle, properties::BLOCK_CACHE_CAPACITY).unwrap(), Some(40 * MB), "{cf}");
  }
}

#[test]
fn a_profile_leaves_range_deletes_working_in_every_column_family() {
  setup_logging();
  let dir = tempfile::tempdir().unwrap();
  let store = RocksDbCFStore::open(config(&dir)).unwrap();
  for cf in [rocksolid::rocksdb::DEFAULT_COLUMN_FAMILY_NAME, SERIES] {
    fill(&store, cf);
    store.delete_range(cf, "/ns/a/".to_string(), "/ns/a0".to_string()).unwrap();
    assert_eq!(held(&store, cf), ["/ns/b/00"], "{cf}");
  }
  fill(&store, SERIES);
  let mut batch = store.batch_writer_multi_cf();
  batch.delete_range_in(SERIES, "/ns/a/".to_string(), "/ns/a0".to_string()).unwrap();
  batch.commit().unwrap();
  assert_eq!(held(&store, SERIES), ["/ns/b/00"]);
}

#[test]
fn a_store_given_a_row_cache_refuses_range_deletes_and_says_why() {
  setup_logging();
  let dir = tempfile::tempdir().unwrap();
  let config = RocksDbCFStoreConfig {
    custom_options_db_and_cf: Some(Arc::new(|db, _| {
      db.set_row_cache(&Cache::new_lru_cache(8 * MB as usize));
    })),
    ..config(&dir)
  };
  let store = RocksDbCFStore::open(config).unwrap();
  fill(&store, SERIES);
  let refused = store.delete_range(SERIES, "/ns/a/".to_string(), "/ns/a0".to_string()).unwrap_err();
  assert!(matches!(&refused, StoreError::InvalidConfiguration(message) if message.contains("row cache")), "{refused:?}");
  let mut batch = store.batch_writer(SERIES);
  let refused = batch.delete_range("/ns/a/".to_string(), "/ns/a0".to_string()).err();
  batch.discard();
  assert!(matches!(&refused, Some(StoreError::InvalidConfiguration(message)) if message.contains("row cache")), "{refused:?}");
  assert_eq!(held(&store, SERIES).len(), 11, "nothing was deleted");
}

#[test]
fn a_row_cache_fraction_gives_the_store_a_row_cache_that_refuses_range_deletes() {
  setup_logging();
  let dir = tempfile::tempdir().unwrap();
  let config = RocksDbCFStoreConfig { db_tuning_profile: Some(saving(CacheBudget::default().with_block_cache_fraction(0.5).with_row_cache_fraction(0.1), 0.25)), ..config(&dir) };
  let store = RocksDbCFStore::open(config).unwrap();
  fill(&store, SERIES);
  let refused = store.delete_range(SERIES, "/ns/a/".to_string(), "/ns/a0".to_string()).unwrap_err();
  assert!(matches!(&refused, StoreError::InvalidConfiguration(message) if message.contains("row cache")), "{refused:?}");
}

#[test]
fn a_budget_past_its_whole_is_refused_at_open_naming_its_parts() {
  setup_logging();
  let dir = tempfile::tempdir().unwrap();
  let config = RocksDbCFStoreConfig { db_tuning_profile: Some(saving(CacheBudget::default().with_block_cache_fraction(0.6).with_row_cache_fraction(0.2), 0.3)), ..config(&dir) };
  let refused = RocksDbCFStore::open(config).err().expect("opened");
  assert!(matches!(&refused, StoreError::InvalidConfiguration(message) if message.contains("0.6") && message.contains("0.2") && message.contains("0.3")), "{refused:?}");
}
