mod common;

use common::setup_logging;

use rocksdb::Options as RocksDbOptions;
use rocksolid::tuner::Tunable;
use rocksolid::tuner::profiles::CacheBudget;
use rocksolid::{RocksDbCFStore, RocksDbCFStoreConfig, TuningProfile};

/// The `key=value` pairs of the default column family in the newest OPTIONS file RocksDB wrote to `dir`.
fn default_cf_options(dir: &std::path::Path) -> std::collections::HashMap<String, String> {
  let newest = std::fs::read_dir(dir)
    .unwrap()
    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
    .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("OPTIONS-")))
    .max()
    .expect("RocksDB wrote no OPTIONS file");
  let text = std::fs::read_to_string(newest).unwrap();
  text
    .lines()
    .skip_while(|line| line.trim() != "[CFOptions \"default\"]")
    .skip(1)
    .take_while(|line| !line.trim_start().starts_with('['))
    .filter_map(|line| line.trim().split_once('='))
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect()
}

#[test]
fn memory_saver_keeps_its_write_buffers_and_file_sizes() {
  setup_logging();
  let dir = tempfile::tempdir().unwrap();
  let config = RocksDbCFStoreConfig {
    path: dir.path().to_string_lossy().into_owned(),
    create_if_missing: true,
    db_tuning_profile: Some(TuningProfile::MemorySaver {
      total_mem_mb: 256,
      cache: CacheBudget::default(),
      db_write_buffer_manager_fraction: 0.25,
      expected_cf_count_for_write_buffers: 1,
      enable_light_compression: false,
      io_cap: None,
    }),
    column_families_to_open: vec![rocksolid::rocksdb::DEFAULT_COLUMN_FAMILY_NAME.to_string()],
    ..Default::default()
  };
  let store = RocksDbCFStore::open(config).unwrap();
  let options = default_cf_options(dir.path());
  drop(store);
  let number = |key: &str| -> u64 { options.get(key).unwrap_or_else(|| panic!("no {key} in OPTIONS")).parse().unwrap() };
  assert_eq!(number("write_buffer_size"), 4 * 1024 * 1024);
  assert_eq!(number("max_write_buffer_number"), 2);
  assert!(number("target_file_size_base") > 0, "target_file_size_base is 0");
  assert!(number("max_bytes_for_level_base") > 0, "max_bytes_for_level_base is 0");
  assert!(number("max_compaction_bytes") > 0, "max_compaction_bytes is 0");
}

#[test]
fn test_tunable_locking_behavior() {
  setup_logging();

  // `set_` applies the option and locks its key.
  let mut opts = Tunable::new(RocksDbOptions::default());
  opts.set_max_open_files(100);
  assert!(opts.is_locked("db_max_open_files"));
  // Other keys are unaffected.
  assert!(!opts.is_locked("db_max_background_jobs"));

  // `tune_` on a locked key is a no-op and leaves the lock in place.
  opts.tune_set_max_open_files(200);
  assert!(opts.is_locked("db_max_open_files"));

  // `tune_` on an unlocked key applies the option but does not lock it,
  // so a later `set_` still applies (and locks).
  let mut opts2 = Tunable::new(RocksDbOptions::default());
  opts2.tune_set_max_open_files(50);
  assert!(!opts2.is_locked("db_max_open_files"));
  opts2.set_max_open_files(75);
  assert!(opts2.is_locked("db_max_open_files"));
}

// `use_fsync` is the one option with both a Tunable setter and a getter on
// `rocksdb::Options`, so it lets us verify the actual values, not just the
// lock bookkeeping.
#[test]
fn test_tunable_locked_value_is_not_overwritten() {
  setup_logging();

  // A `tune_` after a `set_` must not overwrite the value.
  let mut opts = Tunable::new(RocksDbOptions::default());
  opts.set_use_fsync(true); // locks "db_use_fsync"
  opts.tune_set_use_fsync(false); // must be a no-op
  assert!(opts.inner.get_use_fsync(), "tune_ overwrote a locked option value");

  // A `tune_` on an unlocked key must actually apply the value.
  let mut opts2 = Tunable::new(RocksDbOptions::default());
  assert!(!opts2.inner.get_use_fsync()); // default is false
  opts2.tune_set_use_fsync(true);
  assert!(
    opts2.inner.get_use_fsync(),
    "tune_ failed to apply an unlocked option value"
  );
  assert!(!opts2.is_locked("db_use_fsync")); // tune_ does not lock

  // `into_inner` hands back the customized raw options.
  let raw = opts.into_inner();
  assert!(raw.get_use_fsync());
}
