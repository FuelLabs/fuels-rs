use std::time::Duration;

use fuel_asm::{RegId, op};
use fuels::{
    accounts::{predicate::Predicate, signers::private_key::PrivateKeySigner},
    prelude::*,
    programs::calls::{CallHandler, Execution},
    tx::{ConsensusParameters, FuelTransaction, Receipt},
    types::{
        DryRun, DryRunner,
        coin::Coin,
        output::Output,
        transaction::{ScriptTransaction, Transaction},
    },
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
    let coins = [
        setup_single_asset_coins(base_signer.address(), AssetId::zeroed(), 5, 1_000_000_000),
        setup_single_asset_coins(fee_asset_signer.address(), FEE_ASSET, 5, 1_000_000_000),
    ]
    .concat();
    let provider = setup_provider(coins, 1000, enable_fee_assets).await?;

    Ok((
        Wallet::new(base_signer, provider.clone()),
        Wallet::new(fee_asset_signer, provider),
    ))
}

async fn setup_provider(
    coins: Vec<Coin>,
    starting_gas_price: u64,
    enable_fee_assets: bool,
) -> Result<Provider> {
    let mut node_config = NodeConfig {
        starting_gas_price,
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

    Ok(provider)
}

fn return_one() -> Vec<u8> {
    op::ret(RegId::ONE).to_bytes().to_vec()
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

#[tokio::test]
async fn withdrawals_return_the_change_to_the_sender() -> Result<()> {
    let (base_wallet, wallet) = setup_wallets(true).await?;
    let base_asset_id = AssetId::zeroed();
    let recipient = Address::from([7; 32]);

    base_wallet
        .transfer(wallet.address(), 500, base_asset_id, TxPolicies::default())
        .await?;
    wallet
        .withdraw_to_base_layer(recipient, 300, fee_asset_policies())
        .await?;
    assert_eq!(wallet.get_asset_balance(&base_asset_id).await?, 200);

    let balance = base_wallet.get_asset_balance(&base_asset_id).await?;
    let withdrawal = base_wallet
        .withdraw_to_base_layer(recipient, 300, TxPolicies::default())
        .await?;
    assert_eq!(
        base_wallet.get_asset_balance(&base_asset_id).await?,
        balance - 300 - u128::from(withdrawal.tx_status.total_fee)
    );
    assert!(withdrawal.tx_status.receipts.iter().any(
        |receipt| matches!(receipt, Receipt::MessageOut { recipient: r, .. } if *r == recipient)
    ));

    let on_fuel = wallet
        .provider()
        .get_asset_balance(&recipient, &base_asset_id)
        .await?;
    assert_eq!(on_fuel, 0);

    Ok(())
}

#[tokio::test]
async fn funding_covers_an_explicit_max_fee() -> Result<()> {
    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let base_asset_id = AssetId::zeroed();
    let coins = [
        setup_single_asset_coins(signer.address(), FEE_ASSET, 10, 1_000),
        setup_single_asset_coins(signer.address(), base_asset_id, 10, 1_000),
    ]
    .concat();
    let provider = setup_provider(coins, 1000, true).await?;
    let wallet = Wallet::new(signer, provider);

    for (asset_id, tx_policies) in [
        (FEE_ASSET, fee_asset_policies()),
        (base_asset_id, TxPolicies::default()),
    ] {
        wallet
            .transfer(
                Address::zeroed(),
                1,
                asset_id,
                tx_policies.with_max_fee(4_000),
            )
            .await?;
    }

    Ok(())
}

#[tokio::test]
async fn funding_covers_the_cost_of_the_added_inputs() -> Result<()> {
    let mut predicate = Predicate::from_code(return_one());
    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins = setup_single_asset_coins(signer.address(), FEE_ASSET, 1, 1_000_000_000);
    let provider = setup_provider(coins, 10_000_000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());
    predicate.set_provider(provider.clone());

    // One coin covers the fee of an empty transaction, but not the fee of spending that coin too.
    let gas_price = provider.fee_asset_quotes(5).await?[0].gas_price;
    let coin = Output::coin(predicate.address(), gas_price / 250_000, FEE_ASSET);
    let mut tb = ScriptTransactionBuilder::default()
        .with_tx_policies(fee_asset_policies())
        .with_outputs(vec![coin; 20]);
    wallet.add_witnesses(&mut tb)?;
    wallet
        .adjust_for_fee(&mut tb, u128::from(20 * gas_price / 250_000))
        .await?;
    let tx = tb.build(&provider).await?;
    provider
        .send_transaction_and_await_commit(tx)
        .await?
        .check(None)?;

    // The node picks the coins at random, so try more than once.
    for _ in 0..10 {
        let mut tb = ScriptTransactionBuilder::default().with_tx_policies(fee_asset_policies());
        predicate.adjust_for_fee(&mut tb, 0).await?;
        let tx = tb.build(&provider).await?;

        let funded: u64 = tx.inputs().iter().filter_map(|input| input.amount()).sum();
        assert!(funded >= tx.max_fee().unwrap());
    }

    Ok(())
}

#[tokio::test]
async fn max_fee_covers_the_signed_transaction() -> Result<()> {
    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins = setup_single_asset_coins(signer.address(), FEE_ASSET, 3, 1_000);
    let provider = setup_provider(coins, 10_000_000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());

    let inputs = wallet
        .get_asset_inputs_for_amount(FEE_ASSET, 3_000, None)
        .await?;
    assert_eq!(inputs.len(), 3);
    let outputs = wallet.get_asset_outputs_for_amount(Address::zeroed(), FEE_ASSET, 1);
    let mut tb = ScriptTransactionBuilder::prepare_transfer(inputs, outputs, fee_asset_policies());
    wallet.add_witnesses(&mut tb)?;
    let tx = tb.build(&provider).await?;

    let gas_price = provider.fee_asset_quotes(5).await?[0].gas_price;
    let fee = tx
        .fee_checked_from_tx(&provider.consensus_parameters().await?, gas_price)
        .unwrap();
    assert!(tx.max_fee().unwrap() >= fee.max_fee());

    Ok(())
}

#[tokio::test]
async fn funding_covers_custom_coin_outputs() -> Result<()> {
    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let base_signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins = [
        setup_single_asset_coins(signer.address(), FEE_ASSET, 10, 1_000),
        setup_single_asset_coins(base_signer.address(), AssetId::zeroed(), 5, 1_000_000_000),
    ]
    .concat();
    let provider = setup_provider(coins, 1000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());
    let contract_id = deploy_contract(&Wallet::new(base_signer, provider.clone())).await?;

    let recipient = Address::from([7; 32]);
    let output = Output::coin(recipient, 1_000, FEE_ASSET);

    let inputs = wallet
        .get_asset_inputs_for_amount(FEE_ASSET, 1_000, None)
        .await?;
    let tx = CallHandler::<_, _, ()>::new_script_call(
        return_one(),
        Ok(vec![]),
        wallet.clone(),
        Default::default(),
    )
    .with_inputs(inputs)
    .with_outputs(vec![output])
    .with_tx_policies(fee_asset_policies())
    .build_tx()
    .await?;
    provider
        .send_transaction_and_await_commit(tx)
        .await?
        .check(None)?;

    MyContract::new(contract_id, wallet.clone())
        .methods()
        .get_msg_amount()
        .with_outputs(vec![output])
        .with_tx_policies(fee_asset_policies())
        .call()
        .await?;

    assert_eq!(
        provider.get_asset_balance(&recipient, &FEE_ASSET).await?,
        2_000
    );

    Ok(())
}

#[tokio::test]
async fn a_balance_that_exactly_covers_the_fee_is_enough() -> Result<()> {
    async fn build_tx(amount: u64) -> Result<(ScriptTransaction, Provider)> {
        let signer = PrivateKeySigner::random(&mut rand::thread_rng());
        let coins = setup_single_asset_coins(signer.address(), FEE_ASSET, 1, amount);
        let provider = setup_provider(coins, 10_000_000, true).await?;
        let wallet = Wallet::new(signer, provider.clone());

        let mut tb = ScriptTransactionBuilder::default().with_tx_policies(fee_asset_policies());
        wallet.add_witnesses(&mut tb)?;
        wallet.adjust_for_fee(&mut tb, 0).await?;

        Ok((tb.build(&provider).await?, provider))
    }

    let (tx, _) = build_tx(1_000_000_000).await?;
    let (tx, provider) = build_tx(tx.max_fee().unwrap()).await?;
    provider
        .send_transaction_and_await_commit(tx)
        .await?
        .check(None)?;

    Ok(())
}

#[tokio::test]
async fn coin_outputs_can_exceed_the_inputs_before_funding() -> Result<()> {
    const COIN: u64 = 1_000_000_000;

    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let base_asset_id = AssetId::zeroed();
    let coins = [
        setup_single_asset_coins(signer.address(), FEE_ASSET, 20, COIN),
        setup_single_asset_coins(signer.address(), base_asset_id, 20, COIN),
    ]
    .concat();
    let provider = setup_provider(coins, 1000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());

    for (asset_id, tx_policies) in [
        (FEE_ASSET, fee_asset_policies()),
        (base_asset_id, TxPolicies::default()),
    ] {
        for (num_inputs, amount, tx_policies) in [
            (0, COIN + 1, tx_policies),
            (1, COIN + 1, tx_policies),
            (1, COIN, tx_policies.with_tip(50)),
        ] {
            let inputs = wallet
                .get_asset_inputs_for_amount(asset_id, 1, None)
                .await?
                .into_iter()
                .take(num_inputs)
                .collect();
            let tx = CallHandler::<_, _, ()>::new_script_call(
                return_one(),
                Ok(vec![]),
                wallet.clone(),
                Default::default(),
            )
            .with_inputs(inputs)
            .with_outputs(vec![Output::coin(Address::zeroed(), amount, asset_id)])
            .with_tx_policies(tx_policies)
            .build_tx()
            .await?;
            provider
                .send_transaction_and_await_commit(tx)
                .await?
                .check(None)?;
        }
    }

    Ok(())
}

#[tokio::test]
async fn funding_uses_the_max_fee_of_the_signed_transaction() -> Result<()> {
    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins = setup_single_asset_coins(signer.address(), FEE_ASSET, 4, 10_000);
    let provider = setup_provider(coins, 10_000_000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());

    let mut inputs = wallet
        .get_asset_inputs_for_amount(FEE_ASSET, 30_000, None)
        .await?;
    inputs.truncate(3);
    let outputs = wallet.get_asset_outputs_for_amount(Address::zeroed(), FEE_ASSET, 1);
    let mut tb = ScriptTransactionBuilder::prepare_transfer(inputs, outputs, fee_asset_policies());
    wallet.add_witnesses(&mut tb)?;

    let max_fee = tb.clone().build(&provider).await?.max_fee().unwrap();
    assert_eq!(tb.estimate_max_fee(&provider).await?, max_fee);

    // One unit more than the three inputs can cover.
    wallet
        .adjust_for_fee(&mut tb, u128::from(30_000 - max_fee + 1))
        .await?;
    assert_eq!(tb.inputs().len(), 4);

    Ok(())
}

/// A provider whose fee asset gas price went up after funding.
struct RaisedPrice(Provider);

#[async_trait::async_trait]
impl DryRunner for RaisedPrice {
    async fn dry_run(&self, tx: FuelTransaction) -> Result<DryRun> {
        DryRunner::dry_run(&self.0, tx).await
    }

    async fn estimate_gas_price(&self, block_horizon: u32) -> Result<u64> {
        DryRunner::estimate_gas_price(&self.0, block_horizon).await
    }

    async fn estimate_fee_asset_gas_price(&self, asset_id: AssetId, horizon: u32) -> Result<u64> {
        let gas_price = self
            .0
            .estimate_fee_asset_gas_price(asset_id, horizon)
            .await?;
        Ok(10 * gas_price)
    }

    async fn consensus_parameters(&self) -> Result<ConsensusParameters> {
        DryRunner::consensus_parameters(&self.0).await
    }

    async fn estimate_predicates(
        &self,
        tx: &FuelTransaction,
        version: Option<u32>,
    ) -> Result<FuelTransaction> {
        DryRunner::estimate_predicates(&self.0, tx, version).await
    }
}

#[tokio::test]
async fn a_price_change_after_funding_does_not_raise_the_fee() -> Result<()> {
    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins = setup_single_asset_coins(signer.address(), FEE_ASSET, 1, 1_000);
    let provider = setup_provider(coins, 10_000_000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());

    let mut tb = ScriptTransactionBuilder::default().with_tx_policies(fee_asset_policies());
    wallet.add_witnesses(&mut tb)?;
    wallet.adjust_for_fee(&mut tb, 0).await?;
    let tx = tb.build(RaisedPrice(provider.clone())).await?;
    assert!(tx.max_fee().unwrap() <= 1_000);
    provider
        .send_transaction_and_await_commit(tx)
        .await?
        .check(None)?;

    Ok(())
}

#[tokio::test]
async fn funding_large_balances_does_not_overflow() -> Result<()> {
    const UNIT: u64 = 1_000_000_000_000_000_000;

    let signer = PrivateKeySigner::random(&mut rand::thread_rng());
    let coins = [
        setup_single_asset_coins(signer.address(), FEE_ASSET, 1, 10 * UNIT),
        setup_single_asset_coins(signer.address(), FEE_ASSET, 1, 3 * UNIT),
    ]
    .concat();
    let provider = setup_provider(coins, 1000, true).await?;
    let wallet = Wallet::new(signer, provider.clone());

    let inputs = wallet
        .get_asset_inputs_for_amount(FEE_ASSET, 10 * u128::from(UNIT), None)
        .await?
        .into_iter()
        .filter(|input| input.amount() == Some(10 * UNIT))
        .collect();
    let tx = CallHandler::<_, _, ()>::new_script_call(
        return_one(),
        Ok(vec![]),
        wallet.clone(),
        Default::default(),
    )
    .with_inputs(inputs)
    .with_outputs(vec![Output::coin(Address::zeroed(), 11 * UNIT, FEE_ASSET)])
    .with_tx_policies(fee_asset_policies())
    .build_tx()
    .await?;
    provider
        .send_transaction_and_await_commit(tx)
        .await?
        .check(None)?;

    Ok(())
}
