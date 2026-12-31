use fuel_tx::{AssetId, Output, Receipt, UtxoId};
use fuel_types::Nonce;
use fuels_core::types::{
    Address,
    coin::Coin,
    coin_type::CoinType,
    coin_type_id::CoinTypeId,
    errors::{Error, Result, error},
    input::Input,
    transaction_builders::TransactionBuilder,
};
use itertools::{Either, Itertools};

use crate::provider::Provider;

pub fn extract_message_nonce(receipts: &[Receipt]) -> Option<Nonce> {
    receipts.iter().find_map(|m| m.nonce()).copied()
}

pub async fn calculate_missing_fee_asset_amount(
    tb: &impl TransactionBuilder,
    available_amount: u128,
    reserved_amount: u128,
    fee_asset_id: &AssetId,
    base_asset_id: &AssetId,
    provider: &Provider,
) -> Result<u128> {
    let max_fee: u128 = match tb.max_fee() {
        Some(max_fee) => max_fee,
        None => tb.estimate_max_fee(provider).await?,
    }
    .into();

    let total_used = max_fee + reserved_amount;
    let missing_amount = if total_used > available_amount {
        total_used - available_amount
    } else if !has_input_of(tb, fee_asset_id, base_asset_id) {
        // A tx needs to have at least 1 spendable input, and the change output of the fee asset
        // needs an input of the same asset
        1
    } else {
        0
    };

    Ok(missing_amount)
}

pub fn available_fee_assets_and_amount(
    tb: &impl TransactionBuilder,
    fee_asset_id: &AssetId,
    base_asset_id: &AssetId,
) -> (Vec<CoinTypeId>, u128) {
    let mut sum = 0u128;
    let iter =
        tb.inputs()
            .iter()
            .filter_map(|input| match input {
                Input::ResourceSigned { resource, .. }
                | Input::ResourcePredicate { resource, .. } => match resource {
                    CoinType::Coin(Coin {
                        amount, asset_id, ..
                    }) if asset_id == fee_asset_id => {
                        sum += u128::from(*amount);
                        resource.id()
                    }
                    CoinType::Message(message) => {
                        if fee_asset_id == base_asset_id && message.data.is_empty() {
                            sum += u128::from(message.amount);

                            resource.id()
                        } else {
                            None
                        }
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect_vec();

    (iter, sum)
}

pub fn split_into_utxo_ids_and_nonces(
    excluded_coins: Option<Vec<CoinTypeId>>,
) -> (Vec<UtxoId>, Vec<Nonce>) {
    excluded_coins
        .map(|excluded_coins| {
            excluded_coins
                .iter()
                .partition_map(|coin_id| match coin_id {
                    CoinTypeId::UtxoId(utxo_id) => Either::Left(*utxo_id),
                    CoinTypeId::Nonce(nonce) => Either::Right(*nonce),
                })
        })
        .unwrap_or_default()
}

fn has_input_of(tb: &impl TransactionBuilder, asset_id: &AssetId, base_asset_id: &AssetId) -> bool {
    tb.inputs().iter().any(|input| match input {
        Input::ResourceSigned { resource } | Input::ResourcePredicate { resource, .. } => {
            resource.asset_id(*base_asset_id) == Some(*asset_id)
        }
        Input::Contract { .. } => false,
    })
}

pub fn add_change_if_needed(tb: &mut impl TransactionBuilder, address: Address, asset_id: AssetId) {
    let is_change_present = tb.outputs().iter().any(|output| {
        matches!(output , Output::Change { asset_id: change_asset_id , .. }
                                        if *change_asset_id == asset_id)
    });

    if !is_change_present {
        tb.outputs_mut().push(Output::change(address, 0, asset_id));
    }
}

pub(crate) fn try_provider_error() -> Error {
    error!(
        Other,
        "no provider available. Make sure to use `set_provider`"
    )
}
