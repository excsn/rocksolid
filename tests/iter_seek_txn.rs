//! Exercises `IterationControlDecision::SeekTo` through the **transactional** iterate
//! factories, so the shared `SeekableRows` trait is verified over `Transaction` /
//! `TransactionDB` / `OptimisticTransactionDB` handles (not just a plain `DB`):
//!
//! * `RocksDbCFTxnStore` / `RocksDbCFOptimisticTxnStore` `CFOperations::iterate`
//!   → the `tx/macros.rs` factory (committed reads).
//! * `TransactionContext::iterate` → the `tx/context.rs` factory (read-your-own-writes).
//! * `OptimisticTransactionContext::iterate` → the `tx/optimistic_context.rs` factory.

mod common;

use common::setup_logging;
use rocksolid::cf_store::CFOperations;
use rocksolid::iter::{IterConfig, IterationResult};
use rocksolid::tx::cf_optimistic_tx_store::{RocksDbCFOptimisticTxnStore, RocksDbCFOptimisticTxnStoreConfig};
use rocksolid::tx::cf_tx_store::{RocksDbCFTxnStore, RocksDbTransactionalStoreConfig, TransactionalEngine};
use rocksolid::tx::tx_store::{RocksDbTxnStore, RocksDbTxnStoreConfig};
use rocksolid::types::IterationControlDecision;
use std::collections::HashMap;
use tempfile::TempDir;

const CF: &str = "scan_cf";
const KEYS: &[&str] = &["p/000", "p/100/a", "p/100/b", "p/100/c", "p/200", "p/300"];

fn skip_subtree_control() -> Box<dyn FnMut(&[u8], &[u8], usize) -> IterationControlDecision> {
  Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
    if key.starts_with(b"p/100/") {
      IterationControlDecision::SeekTo(b"p/101".to_vec())
    } else {
      IterationControlDecision::Keep
    }
  })
}

fn seek_config<'a>(cf_name: &str) -> IterConfig<'a, String, Vec<u8>, Vec<u8>> {
  IterConfig::new_raw(
    cf_name.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(skip_subtree_control()),
  )
}

fn raw_keys(result: IterationResult<'_, Vec<u8>, Vec<u8>>) -> Vec<String> {
  match result {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  }
}

// --- Committed-read iterate via CFOperations (tx/macros.rs factory) ---

#[test]
fn seek_optimistic_cf_store() {
  setup_logging();
  let temp_dir = TempDir::new().unwrap();
  let db_path = temp_dir.path().join("seek_opt_cf");

  let mut cf_configs = HashMap::new();
  cf_configs.insert(CF.to_string(), Default::default());
  let config = RocksDbCFOptimisticTxnStoreConfig {
    path: db_path.to_str().unwrap().to_string(),
    create_if_missing: true,
    column_families_to_open: vec![rocksdb::DEFAULT_COLUMN_FAMILY_NAME.to_string(), CF.to_string()],
    column_family_configs: cf_configs,
    ..Default::default()
  };
  let store = RocksDbCFOptimisticTxnStore::open(config).unwrap();

  for k in KEYS {
    store.put_raw(CF, k.to_string(), k.as_bytes()).unwrap();
  }

  let kept = raw_keys(store.iterate::<String, Vec<u8>, Vec<u8>>(seek_config(CF)).unwrap());
  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
}

#[test]
fn seek_pessimistic_cf_store() {
  setup_logging();
  let temp_dir = TempDir::new().unwrap();
  let db_path = temp_dir.path().join("seek_pess_cf");

  let config = RocksDbTransactionalStoreConfig {
    path: db_path.to_str().unwrap().to_string(),
    create_if_missing: true,
    column_families_to_open: vec![rocksdb::DEFAULT_COLUMN_FAMILY_NAME.to_string(), CF.to_string()],
    engine: TransactionalEngine::Pessimistic(Default::default()),
    ..Default::default()
  };
  let store = RocksDbCFTxnStore::open(config).unwrap();

  for k in KEYS {
    store.put_raw(CF, k.to_string(), k.as_bytes()).unwrap();
  }

  let kept = raw_keys(store.iterate::<String, Vec<u8>, Vec<u8>>(seek_config(CF)).unwrap());
  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
}

// --- Read-your-own-writes iterate via transaction contexts ---

#[test]
fn seek_optimistic_context_ryow() {
  setup_logging();
  let temp_dir = TempDir::new().unwrap();
  let db_path = temp_dir.path().join("seek_opt_ctx");

  let mut cf_configs = HashMap::new();
  cf_configs.insert(CF.to_string(), Default::default());
  let config = RocksDbCFOptimisticTxnStoreConfig {
    path: db_path.to_str().unwrap().to_string(),
    create_if_missing: true,
    column_families_to_open: vec![rocksdb::DEFAULT_COLUMN_FAMILY_NAME.to_string(), CF.to_string()],
    column_family_configs: cf_configs,
    ..Default::default()
  };
  let store = RocksDbCFOptimisticTxnStore::open(config).unwrap();

  let ctx = store.transaction_context();
  for k in KEYS {
    ctx.put_cf_raw(CF, k.to_string(), k.as_bytes()).unwrap();
  }
  // Seek over the transaction's own uncommitted writes.
  let kept = raw_keys(ctx.iterate::<String, Vec<u8>, Vec<u8>>(seek_config(CF)).unwrap());
  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
  ctx.rollback().unwrap();
}

#[test]
fn seek_pessimistic_context_ryow() {
  setup_logging();
  let temp_dir = TempDir::new().unwrap();
  let db_path = temp_dir.path().join("seek_pess_ctx");

  // The pessimistic TransactionContext (tx/context.rs) is created from the default-CF wrapper.
  let config = RocksDbTxnStoreConfig {
    path: db_path.to_str().unwrap().to_string(),
    create_if_missing: true,
    ..Default::default()
  };
  let store = RocksDbTxnStore::open(config).unwrap();

  let mut ctx = store.transaction_context();
  for k in KEYS {
    ctx.set_raw(k.to_string(), k.as_bytes()).unwrap();
  }
  // Scan the default CF over the transaction's own uncommitted writes.
  let kept = raw_keys(
    ctx
      .iterate::<String, Vec<u8>, Vec<u8>>(seek_config(rocksdb::DEFAULT_COLUMN_FAMILY_NAME))
      .unwrap(),
  );
  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
  ctx.rollback().unwrap();
}
