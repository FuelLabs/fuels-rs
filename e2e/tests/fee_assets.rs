use std::time::Duration;

use fuels::{
    accounts::signers::private_key::PrivateKeySigner,
    prelude::*,
    programs::calls::Execution,
    tx::Receipt,
    types::{coin::Coin, transaction::Transaction},
};

const FEE_ASSET: AssetId = AssetId::new([42; 32]);
const FEE_ASSET_RATE: u64 = 5;

abigen!(Contract(
    name = "MyContract",
    abi = "e2e/sway/contracts/contract_test/out/release/contract_test-abi.json"
));

/// Returns a wallet that holds only the base asset and one that holds only the fee asset.
async fn setup_wallets(enable_fee_assets: bool) -> Result<(Wallet, Wallet)> {
    let base_signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let fee_asset_signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins: Vec<Coin> = [
        setup_single_asset_coins(base_signer.address(), AssetId::zeroed(), 5, 1_000_000_000),
        setup_single_asset_coins(fee_asset_signer.address(), FEE_ASSET, 5, 1_000_000_000),
    ]
    .concat();

    let mut node_config = NodeConfig {
        starting_gas_price: 1000,
        ..NodeConfig::default()
    };
    if enable_fee_assets {
        node_config
            .fee_asset_rates
            .insert(FEE_ASSET, FEE_ASSET_RATE.try_into().unwrap());
    }
    let provider = setup_test_provider(coins, vec![], Some(node_config), None).await?;

    provider.produce_blocks(1, None).await?;
    if enable_fee_assets {
        tokio::time::timeout(Duration::from_secs(10), async {
            while provider.fee_asset_quotes(1).await.unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the node quotes the fee asset");
    }

    Ok((
        Wallet::new(base_signer, provider.clone()),
        Wallet::new(fee_asset_signer, provider),
    ))
}

fn fee_asset_policies() -> TxPolicies {
    TxPolicies::default().with_fee_asset(FEE_ASSET)
}

async fn deploy_contract(wallet: &Wallet) -> Result<ContractId> {
    Ok(Contract::load_from(
        "sway/contracts/contract_test/out/release/contract_test.bin",
        LoadConfiguration::default(),
    )?
    .deploy(wallet, TxPolicies::default())
    .await?
    .contract_id)
}

#[tokio::test]
async fn transfers_pay_the_fee_in_the_fee_asset() -> Result<()> {
    let (base_wallet, wallet) = setup_wallets(true).await?;
    let provider = wallet.provider();

    let quote = provider.fee_asset_quotes(1).await?.pop().unwrap();
    let base_gas_price = provider.estimate_gas_price(1).await?.gas_price;
    assert_eq!(quote.asset_id, FEE_ASSET);
    assert_eq!(quote.gas_price, FEE_ASSET_RATE * base_gas_price);

    let balance = wallet.get_asset_balance(&FEE_ASSET).await?;
    let amount = 100;
    let tip = 7;
    let to = base_wallet.address();
    // ANCHOR: fee_asset
    let tx_policies = TxPolicies::default()
        .with_fee_asset(FEE_ASSET)
        .with_tip(tip);
    let response = wallet.transfer(to, amount, FEE_ASSET, tx_policies).await?;
    // ANCHOR_END: fee_asset

    let total_fee = response.tx_status.total_fee;
    assert!(total_fee > tip);
    assert_eq!(
        wallet.get_asset_balance(&FEE_ASSET).await?,
        balance - u128::from(amount) - u128::from(total_fee)
    );

    // Assets other than the fee asset can be transferred too.
    let base_asset_id = AssetId::zeroed();
    base_wallet
        .transfer(wallet.address(), 500, base_asset_id, TxPolicies::default())
        .await?;
    wallet
        .transfer(
            base_wallet.address(),
            200,
            base_asset_id,
            fee_asset_policies(),
        )
        .await?;
    assert_eq!(wallet.get_asset_balance(&base_asset_id).await?, 300);

    let balance = wallet.get_asset_balance(&FEE_ASSET).await?;
    let withdrawal = wallet
        .withdraw_to_base_layer(Address::zeroed(), 300, fee_asset_policies())
        .await?;
    assert_eq!(wallet.get_asset_balance(&base_asset_id).await?, 0);
    assert_eq!(
        wallet.get_asset_balance(&FEE_ASSET).await?,
        balance - u128::from(withdrawal.tx_status.total_fee)
    );

    Ok(())
}

#[tokio::test]
async fn contract_calls_pay_the_fee_in_the_fee_asset() -> Result<()> {
    let (base_wallet, wallet) = setup_wallets(true).await?;
    let provider = wallet.provider();
    let contract_id = deploy_contract(&base_wallet).await?;
    let balance = wallet.get_asset_balance(&FEE_ASSET).await?;

    let forwarded = 1_000;
    let call = || {
        MyContract::new(contract_id, wallet.clone())
            .methods()
            .get_msg_amount()
            .with_tx_policies(fee_asset_policies())
            .call_params(
                CallParameters::default()
                    .with_asset_id(FEE_ASSET)
                    .with_amount(forwarded),
            )
    };

    let cost = call()?
        .estimate_transaction_cost(Some(0.0), Some(1))
        .await?;
    assert_eq!(cost.fee_asset_id, FEE_ASSET);
    assert_eq!(
        cost.gas_price,
        provider.fee_asset_quotes(1).await?[0].gas_price
    );

    let simulated = call()?.simulate(Execution::realistic()).await?;
    assert_eq!(simulated.value, forwarded);

    let read = MyContract::new(contract_id, wallet.clone())
        .methods()
        .get_msg_amount()
        .with_tx_policies(fee_asset_policies())
        .simulate(Execution::state_read_only())
        .await?;
    assert_eq!(read.value, 0);

    let response = call()?.call().await?;
    assert_eq!(response.value, forwarded);
    assert_eq!(response.tx_status.total_fee, cost.total_fee);
    assert_eq!(
        wallet.get_asset_balance(&FEE_ASSET).await?,
        balance - u128::from(forwarded) - u128::from(cost.total_fee)
    );

    let transfer = wallet
        .force_transfer_to_contract(contract_id, 10, FEE_ASSET, fee_asset_policies())
        .await?;
    assert!(
        transfer
            .tx_status
            .receipts
            .iter()
            .any(|receipt| matches!(receipt, Receipt::Transfer { amount: 10, .. }))
    );

    Ok(())
}

#[tokio::test]
async fn built_transactions_name_their_fee_asset() -> Result<()> {
    let (_, wallet) = setup_wallets(true).await?;
    let provider = wallet.provider();

    let mut tb = ScriptTransactionBuilder::default().with_tx_policies(fee_asset_policies());
    wallet.add_witnesses(&mut tb)?;
    wallet.adjust_for_fee(&mut tb, 0).await?;
    let tx = tb.build(provider).await?;

    assert_eq!(tx.fee_asset_id(&AssetId::zeroed())?, FEE_ASSET);
    let status = provider.send_transaction_and_await_commit(tx).await?;
    status.check(None)?;
    assert!(status.total_fee() > 0);

    Ok(())
}

#[tokio::test]
async fn unsupported_fee_assets_are_rejected() -> Result<()> {
    let (_, wallet) = setup_wallets(false).await?;

    let err = wallet
        .transfer(Address::zeroed(), 1, FEE_ASSET, fee_asset_policies())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("does not quote"), "{err}");

    let err = Contract::load_from(
        "sway/contracts/contract_test/out/release/contract_test.bin",
        LoadConfiguration::default(),
    )?
    .deploy(&wallet, fee_asset_policies())
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("only script transactions"),
        "{err}"
    );

    Ok(())
}
