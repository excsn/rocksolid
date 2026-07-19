//! Integration tests for `IterationControlDecision::SeekTo` — the forward-seek control
//! decision that lets a control fn jump the cursor ahead instead of walking one key at a time.
//!
//! Fixture (all keys in `ITER_CF`, values are their own key string):
//! ```text
//!   p/000          <- kept
//!   p/100/a        <- descendant subtree; a single SeekTo skips the whole block
//!   p/100/b
//!   p/100/c
//!   p/200          <- kept
//!   p/300          <- kept
//! ```
//! Byte-ordering note: `p/101` sorts after every `p/100/…` key but before `p/200`, so
//! `SeekTo(b"p/101")` on the first `p/100/` key lands the cursor on `p/200`.

mod common;

use common::setup_logging;
use parking_lot::Mutex;
use rocksolid::cf_store::{CFOperations, RocksDbCFStore};
use rocksolid::config::{BaseCfConfig, RocksDbCFStoreConfig};
use rocksolid::error::StoreResult;
use rocksolid::iter::{IterConfig, IterationResult};
use rocksolid::types::IterationControlDecision;
use rocksolid::{deserialize_kv, serialize_value};
use std::collections::HashMap;
use std::sync::Arc;
use tempfile::TempDir;

const DEFAULT_CF_NAME: &str = rocksdb::DEFAULT_COLUMN_FAMILY_NAME;
const ITER_CF_NAME: &str = "iter_cf";

const KEYS: &[&str] = &["p/000", "p/100/a", "p/100/b", "p/100/c", "p/200", "p/300"];

fn setup_store(test_name: &str) -> (TempDir, RocksDbCFStore) {
  setup_logging();
  let temp_dir = TempDir::new().unwrap();
  let db_path_str = temp_dir.path().join(test_name).to_str().unwrap().to_string();

  let mut cf_configs = HashMap::new();
  cf_configs.insert(DEFAULT_CF_NAME.to_string(), BaseCfConfig::default());
  cf_configs.insert(ITER_CF_NAME.to_string(), BaseCfConfig::default());

  let config = RocksDbCFStoreConfig {
    path: db_path_str,
    create_if_missing: true,
    column_families_to_open: vec![DEFAULT_CF_NAME.to_string(), ITER_CF_NAME.to_string()],
    column_family_configs: cf_configs,
    ..Default::default()
  };
  let store = RocksDbCFStore::open(config).unwrap();
  (temp_dir, store)
}

fn populate(store: &RocksDbCFStore) -> StoreResult<()> {
  for k in KEYS {
    store.put_raw(ITER_CF_NAME, k.to_string(), k.as_bytes())?;
  }
  Ok(())
}

/// A control fn that records every key it is invoked on, and — on the first key belonging to
/// the `p/100/` subtree — issues a `SeekTo(b"p/101")` to jump past the whole subtree.
fn subtree_skipping_control(
  visited: Arc<Mutex<Vec<String>>>,
) -> Box<dyn FnMut(&[u8], &[u8], usize) -> IterationControlDecision> {
  Box::new(move |key: &[u8], _v: &[u8], _idx: usize| {
    let key_str = String::from_utf8_lossy(key).to_string();
    visited.lock().push(key_str.clone());
    if key_str.starts_with("p/100/") {
      IterationControlDecision::SeekTo(b"p/101".to_vec())
    } else {
      IterationControlDecision::Keep
    }
  })
}

// ---------------------------------------------------------------------------
// Raw mode
// ---------------------------------------------------------------------------
#[test]
fn seek_raw_skips_subtree() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_raw_skips_subtree");
  populate(&store)?;
  let visited = Arc::new(Mutex::new(Vec::new()));

  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(subtree_skipping_control(visited.clone())),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };

  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
  // The control fn must have seen the subtree exactly once (the seek jumped over b and c).
  let visited = visited.lock();
  let subtree_hits: Vec<_> = visited.iter().filter(|k| k.starts_with("p/100/")).collect();
  assert_eq!(subtree_hits, vec!["p/100/a"], "seek should skip p/100/b and p/100/c");
  assert_eq!(*visited, vec!["p/000", "p/100/a", "p/200", "p/300"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// Deserialize mode
// ---------------------------------------------------------------------------
#[test]
fn seek_deserialize_skips_subtree() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_deserialize_skips_subtree");
  // Deserialize mode needs msgpack-encoded values, so store structured (String) values.
  for k in KEYS {
    store.put(ITER_CF_NAME, k.to_string(), &k.to_string())?;
  }
  let visited = Arc::new(Mutex::new(Vec::new()));

  let config = IterConfig::new_deserializing(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(subtree_skipping_control(visited.clone())),
    Box::new(|k, v| deserialize_kv::<String, String>(k, v)),
  );

  let kept: Vec<String> = match store.iterate::<String, String, String>(config)? {
    IterationResult::DeserializedItems(iter) => iter.map(Result::unwrap).map(|(k, _)| k).collect(),
    _ => panic!("expected DeserializedItems"),
  };

  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
  assert_eq!(*visited.lock(), vec!["p/000", "p/100/a", "p/200", "p/300"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// ControlOnly mode
// ---------------------------------------------------------------------------
#[test]
fn seek_control_only_skips_subtree() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_control_only_skips_subtree");
  populate(&store)?;
  let visited = Arc::new(Mutex::new(Vec::new()));

  let config = IterConfig::new_control_only(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    subtree_skipping_control(visited.clone()),
  );

  match store.iterate::<String, (), ()>(config)? {
    IterationResult::EffectCompleted => {}
    _ => panic!("expected EffectCompleted"),
  }

  assert_eq!(*visited.lock(), vec!["p/000", "p/100/a", "p/200", "p/300"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// Seek lands exactly on an existing key (>= target is inclusive)
// ---------------------------------------------------------------------------
#[test]
fn seek_target_is_inclusive() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_target_is_inclusive");
  populate(&store)?;

  // On p/000, seek straight to p/200 (an existing key). It must be yielded.
  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
      if key == b"p/000" {
        IterationControlDecision::SeekTo(b"p/200".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };
  // p/000 seeks (not kept), lands on p/200 inclusive.
  assert_eq!(kept, vec!["p/200", "p/300"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// Seek past the active prefix ends iteration (composes with implicit prefix-Stop)
// ---------------------------------------------------------------------------
#[test]
fn seek_past_prefix_stops() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_past_prefix_stops");
  populate(&store)?;

  // On p/200, seek to "q" which is beyond the "p/" prefix. Iteration must terminate.
  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
      if key == b"p/200" {
        IterationControlDecision::SeekTo(b"q".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };
  // Everything before p/200 is kept; the seek past the prefix stops the scan.
  assert_eq!(kept, vec!["p/000", "p/100/a", "p/100/b", "p/100/c"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// Non-advancing / backward seek is treated as Stop (guarantees termination)
// ---------------------------------------------------------------------------
#[test]
fn seek_backward_treated_as_stop() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_backward_treated_as_stop");
  populate(&store)?;

  // On p/200 (forward scan), seek BACKWARD to p/000. Must be treated as Stop, not loop forever.
  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
      if key == b"p/200" {
        IterationControlDecision::SeekTo(b"p/000".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };
  assert_eq!(kept, vec!["p/000", "p/100/a", "p/100/b", "p/100/c"]);
  Ok(())
}

#[test]
fn seek_in_place_treated_as_stop() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_in_place_treated_as_stop");
  populate(&store)?;

  // Seeking to the CURRENT key does not advance → Stop.
  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
      if key == b"p/100/a" {
        IterationControlDecision::SeekTo(b"p/100/a".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };
  assert_eq!(kept, vec!["p/000"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// Reverse iteration seeks toward smaller keys
// ---------------------------------------------------------------------------
#[test]
fn seek_reverse_skips_subtree() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_reverse_skips_subtree");
  populate(&store)?;
  let visited = Arc::new(Mutex::new(Vec::new()));

  // Reverse order: p/300, p/200, p/100/c, p/100/b, p/100/a, p/000.
  // On the first p/100/ key (p/100/c), seek to "p/100" (< all p/100/… keys) → lands on p/000.
  let visited_c = visited.clone();
  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    None,
    Some("p/300".to_string()), // start at the top for a From-based reverse scan
    true,
    Some(Box::new(move |key: &[u8], _v: &[u8], _idx: usize| {
      let key_str = String::from_utf8_lossy(key).to_string();
      visited_c.lock().push(key_str.clone());
      if key_str.starts_with("p/100/") {
        IterationControlDecision::SeekTo(b"p/100".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };

  assert_eq!(kept, vec!["p/300", "p/200", "p/000"]);
  let visited = visited.lock();
  let subtree_hits: Vec<_> = visited.iter().filter(|k| k.starts_with("p/100/")).collect();
  assert_eq!(subtree_hits, vec!["p/100/c"], "reverse seek should skip p/100/b and p/100/a");
  Ok(())
}

// ---------------------------------------------------------------------------
// Seek with no prefix (general/start-based iterator path)
// ---------------------------------------------------------------------------
#[test]
fn seek_no_prefix_general_iterator() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_no_prefix_general_iterator");
  populate(&store)?;

  // Full forward scan (no prefix), skip the subtree via seek.
  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    None,
    None,
    false,
    Some(Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
      if key.starts_with(b"p/100/") {
        IterationControlDecision::SeekTo(b"p/101".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  let kept: Vec<String> = match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => iter
      .map(Result::unwrap)
      .map(|(k, _)| String::from_utf8(k).unwrap())
      .collect(),
    _ => panic!("expected RawItems"),
  };
  assert_eq!(kept, vec!["p/000", "p/200", "p/300"]);
  Ok(())
}

// ---------------------------------------------------------------------------
// Sanity: the same value bytes round-trip (guards the raw value path)
// ---------------------------------------------------------------------------
#[test]
fn seek_preserves_values() -> StoreResult<()> {
  let (_dir, store) = setup_store("seek_preserves_values");
  // store structured values this time
  for (i, k) in KEYS.iter().enumerate() {
    store.put(ITER_CF_NAME, k.to_string(), &(i as u32))?;
  }

  let config = IterConfig::new_raw(
    ITER_CF_NAME.to_string(),
    Some("p/".to_string()),
    None,
    false,
    Some(Box::new(|key: &[u8], _v: &[u8], _idx: usize| {
      if key.starts_with(b"p/100/") {
        IterationControlDecision::SeekTo(b"p/101".to_vec())
      } else {
        IterationControlDecision::Keep
      }
    })),
  );

  match store.iterate::<String, Vec<u8>, Vec<u8>>(config)? {
    IterationResult::RawItems(iter) => {
      let rows: Vec<(String, Vec<u8>)> = iter
        .map(Result::unwrap)
        .map(|(k, v)| (String::from_utf8(k).unwrap(), v))
        .collect();
      assert_eq!(rows.len(), 3);
      // p/200 is index 4 in KEYS → value 4u32
      let (k, v) = &rows[1];
      assert_eq!(k, "p/200");
      assert_eq!(v, &serialize_value(&4u32).unwrap());
    }
    _ => panic!("expected RawItems"),
  }
  Ok(())
}
