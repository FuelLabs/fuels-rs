use std::{collections::BTreeMap, num::NonZeroU64, path::PathBuf, time::Duration};

pub use fuel_core_chain_config::{ChainConfig, StateConfig};
use fuel_types::AssetId;

#[derive(Clone, Debug)]
pub enum Trigger {
    Instant,
    Never,
    Interval { block_time: Duration },
    Open { period: Duration },
}

#[cfg(feature = "fuel-core-lib")]
impl From<Trigger> for fuel_core_poa::Trigger {
    fn from(value: Trigger) -> Self {
        match value {
            Trigger::Instant => fuel_core_poa::Trigger::Instant,
            Trigger::Never => fuel_core_poa::Trigger::Never,
            Trigger::Interval { block_time } => fuel_core_poa::Trigger::Interval { block_time },
            Trigger::Open { period } => fuel_core_poa::Trigger::Open { period },
        }
    }
}

#[derive(Clone, Debug)]
pub enum DbType {
    InMemory,
    RocksDb(Option<PathBuf>),
}

#[cfg(feature = "fuel-core-lib")]
impl From<DbType> for fuel_core::service::DbType {
    fn from(value: DbType) -> Self {
        match value {
            DbType::InMemory => fuel_core::service::DbType::InMemory,
            DbType::RocksDb(..) => fuel_core::service::DbType::RocksDb,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NodeConfig {
    pub max_database_cache_size: Option<usize>,
    pub database_type: DbType,
    pub utxo_validation: bool,
    pub historical_execution: bool,
    pub debug: bool,
    pub block_production: Trigger,
    pub vm_backtrace: bool,
    pub silent: bool,
    pub starting_gas_price: u64,
    pub graphql_request_body_bytes_limit: u64,
    /// Assets other than the base asset that can pay fees, with their price in smallest units per
    /// smallest unit of the base asset. The node quotes them once it has produced a block.
    pub fee_asset_rates: BTreeMap<AssetId, NonZeroU64>,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            max_database_cache_size: None,
            database_type: DbType::InMemory,
            utxo_validation: true,
            historical_execution: false,
            debug: true,
            block_production: Trigger::Instant,
            vm_backtrace: false,
            silent: true,
            starting_gas_price: 1,
            graphql_request_body_bytes_limit: u64::MAX,
            fee_asset_rates: BTreeMap::new(),
        }
    }
}
