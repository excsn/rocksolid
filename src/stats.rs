//! A typed snapshot of what RocksDB reports about a database and its column
//! families. RockSolid only reads the values; recording them is up to the caller.

/// One read of a database's statistics.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DbStatsSnapshot {
  /// Size of the live WAL files. Archived WAL files are not counted.
  pub wal_total_bytes: u64,
  /// Writes are stopped or delayed. RocksDB tracks this per database.
  pub write_stall_active: bool,
  /// Block cache hits and misses since open across the database. `None` unless
  /// statistics are enabled, which has a CPU cost.
  pub block_cache: Option<BlockCacheCounters>,
  /// One entry per opened column family, sorted by name.
  pub column_families: Vec<CfStatsSnapshot>,
}

/// One column family's part of a [`DbStatsSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CfStatsSnapshot {
  pub name: String,
  /// Estimated bytes compaction has to rewrite to bring every level within its target.
  pub pending_compaction_bytes: u64,
  /// Active, unflushed and pinned memtables.
  pub memtable_bytes: u64,
  /// SST files of the current version.
  pub live_sst_bytes: u64,
  pub l0_files: u64,
  /// Column families can share a block cache, so these can overlap. `None`
  /// when the column family has no block cache.
  pub block_cache_usage_bytes: Option<u64>,
}

/// Block cache counters read from the database's statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockCacheCounters {
  pub hits: u64,
  pub misses: u64,
}

/// `text` is the value of `rocksdb.options-statistics`, with one line per
/// ticker such as `rocksdb.block.cache.hit COUNT : 12`.
pub(crate) fn parse_block_cache_counters(text: &str) -> Option<BlockCacheCounters> {
  let ticker = |name: &str| {
    text.lines().find_map(|line| {
      let (ticker, count) = line.split_once(" COUNT : ")?;
      (ticker == name).then(|| count.trim().parse::<u64>().ok()).flatten()
    })
  };
  Some(BlockCacheCounters {
    hits: ticker("rocksdb.block.cache.hit")?,
    misses: ticker("rocksdb.block.cache.miss")?,
  })
}

/// `DBCommon`'s inner type is not public, so this cannot be a generic function.
macro_rules! read_stats_snapshot {
  ($store:expr, $db:expr, $cf_names:expr) => {{
    use rocksdb::{WalFileType, properties};
    use $crate::error::StoreError;
    use $crate::stats::{CfStatsSnapshot, DbStatsSnapshot, parse_block_cache_counters};

    let db = $db;
    let wal_files = db.get_sorted_wal_files().map_err(StoreError::RocksDb)?;
    let wal_total_bytes = wal_files
      .iter()
      .filter(|file| matches!(file.file_type(), WalFileType::AliveLogFile))
      .map(|file| file.size_file_bytes())
      .sum();

    let stopped = db.property_int_value(properties::IS_WRITE_STOPPED).map_err(StoreError::RocksDb)?;
    let delayed_rate = db.property_int_value(properties::ACTUAL_DELAYED_WRITE_RATE).map_err(StoreError::RocksDb)?;
    let write_stall_active = stopped.unwrap_or(0) != 0 || delayed_rate.unwrap_or(0) != 0;

    let block_cache = db
      .property_value(properties::OPTIONS_STATISTICS)
      .map_err(StoreError::RocksDb)?
      .as_deref()
      .and_then(parse_block_cache_counters);

    let mut names: Vec<&String> = $cf_names.collect();
    names.sort();
    let mut column_families = Vec::with_capacity(names.len());
    for name in names {
      let handle = $store.get_cf_handle(name)?;
      column_families.push(CfStatsSnapshot {
        name: name.clone(),
        pending_compaction_bytes: db
          .property_int_value_cf(&handle, properties::ESTIMATE_PENDING_COMPACTION_BYTES)
          .map_err(StoreError::RocksDb)?
          .unwrap_or(0),
        memtable_bytes: db
          .property_int_value_cf(&handle, properties::SIZE_ALL_MEM_TABLES)
          .map_err(StoreError::RocksDb)?
          .unwrap_or(0),
        live_sst_bytes: db
          .property_int_value_cf(&handle, properties::LIVE_SST_FILES_SIZE)
          .map_err(StoreError::RocksDb)?
          .unwrap_or(0),
        l0_files: db
          .property_int_value_cf(&handle, properties::num_files_at_level(0))
          .map_err(StoreError::RocksDb)?
          .unwrap_or(0),
        block_cache_usage_bytes: db
          .property_int_value_cf(&handle, properties::BLOCK_CACHE_USAGE)
          .map_err(StoreError::RocksDb)?,
      });
    }

    Ok(DbStatsSnapshot {
      wal_total_bytes,
      write_stall_active,
      block_cache,
      column_families,
    })
  }};
}

pub(crate) use read_stats_snapshot;

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_hits_and_misses_from_the_statistics_text() {
    let text = "rocksdb.block.cache.add COUNT : 9\nrocksdb.block.cache.hit COUNT : 12\nrocksdb.block.cache.miss COUNT : 3\nrocksdb.db.get.micros P50 : 1.0\n";
    assert_eq!(parse_block_cache_counters(text), Some(BlockCacheCounters { hits: 12, misses: 3 }));
  }

  #[test]
  fn a_ticker_that_only_shares_a_prefix_does_not_count() {
    assert_eq!(parse_block_cache_counters("rocksdb.block.cache.hit.extra COUNT : 12\nrocksdb.block.cache.miss COUNT : 3\n"), None);
  }

  #[test]
  fn missing_tickers_mean_no_counters() {
    assert_eq!(parse_block_cache_counters(""), None);
  }
}
