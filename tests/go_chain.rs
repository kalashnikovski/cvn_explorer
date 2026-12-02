//! The explorer counts coins itself: rewards, fees, the vault and the sweep.
//! These tests hold its counting against the Go node's own, on a chain the
//! Go node wrote, block by block. The chain has transfers with and without
//! fees, a reward shared between three addresses, a miner that claims less
//! than it may, coins swept once and twice, a small coin set aside whole,
//! and blocks after the last reward where the miner has only the vault's
//! payout.

mod common;

use std::collections::BTreeMap;

use common::{After, go_chain};
use cvn_explorer::answers;
use cvn_explorer::index::Index;

/// Holds the index against what the Go node held after a block.
fn assert_holds_what_the_node_held(index: &Index, after: &After) {
    let at = format!("after block {}", after.height);
    let tip = index.tip().unwrap().unwrap();
    assert_eq!(tip.height, after.height, "{at}");
    assert_eq!(tip.hash, after.tip_hash, "{at}");
    assert_eq!(tip.vault_units, after.vault_units, "the vault {at}");
    assert_eq!(
        tip.set_aside_units, after.set_aside_units,
        "what is set aside {at}"
    );

    let mut ours: BTreeMap<String, i64> = BTreeMap::new();
    let mut statement = index
        .conn()
        .prepare("SELECT address, balance_units FROM addresses WHERE balance_units > 0")
        .unwrap();
    let mut rows = statement.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        ours.insert(row.get(0).unwrap(), row.get(1).unwrap());
    }
    let theirs: BTreeMap<String, i64> = after
        .balances
        .iter()
        .filter(|(_, units)| **units > 0)
        .map(|(address, units)| (address.clone(), *units))
        .collect();
    assert_eq!(ours, theirs, "every balance {at}");

    // The node also counts the first block's output, made out to nobody
    // for nought. The explorer does not hold it as a coin.
    let coins: i64 = index
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM outputs WHERE spent_height IS NULL AND gone_height IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(coins + 1, after.coin_count, "the number of coins {at}");

    assert_eq!(
        index.recount().unwrap(),
        Vec::<String>::new(),
        "the running figures {at}"
    );
}

fn split_key(key: &str) -> (&str, i64) {
    let (id, index) = key.rsplit_once('_').unwrap();
    (id, index.parse().unwrap())
}

#[test]
fn after_every_block_the_index_holds_what_the_go_node_held() {
    let chain = go_chain();
    let mut index = Index::in_memory(chain.rules.clone()).unwrap();
    index.append(std::slice::from_ref(&chain.genesis)).unwrap();
    assert_holds_what_the_node_held(&index, &chain.after_genesis);

    for entry in &chain.blocks {
        index.append(std::slice::from_ref(&entry.block)).unwrap();
        let after = &entry.after;
        assert_holds_what_the_node_held(&index, after);

        // Every coin the block made or its sweep changed is held exactly as
        // the node held it: amount, what is set aside on it, age, owner.
        for coin in &after.coins_written {
            let (id, idx) = split_key(&coin.key);
            let held: (String, i64, i64, i64) = index
                .conn()
                .query_row(
                    "SELECT address, amount_units, set_aside_units, age FROM outputs
                     WHERE tx_id = ?1 AND idx = ?2 AND spent_height IS NULL AND gone_height IS NULL",
                    rusqlite::params![id, idx],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap_or_else(|_| panic!("coin {} is not held as unspent after block {}", coin.key, after.height));
            assert_eq!(
                held,
                (
                    coin.recipient.clone(),
                    coin.amount_units,
                    coin.held_units,
                    coin.age
                ),
                "coin {} after block {}",
                coin.key,
                after.height
            );
        }
        // Every coin the block took away is no longer held as unspent.
        for key in &after.coins_removed {
            let (id, idx) = split_key(key);
            let still: i64 = index
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM outputs WHERE tx_id = ?1 AND idx = ?2 AND spent_height IS NULL AND gone_height IS NULL",
                    rusqlite::params![id, idx],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                still, 0,
                "coin {key} is still held as unspent after block {}",
                after.height
            );
        }
    }
}

#[test]
fn the_chain_has_what_these_tests_are_meant_to_try() {
    // If the chain were ever made again without sweeps or vault payouts,
    // the test above would pass and prove little. This one would fail.
    let chain = go_chain();
    let index = chain.index();
    let count = |sql: &str| -> i64 { index.conn().query_row(sql, [], |row| row.get(0)).unwrap() };
    assert!(count("SELECT COUNT(*) FROM sweeps") > 50, "coins swept");
    assert!(
        count("SELECT COUNT(*) FROM sweeps WHERE before_set_aside_units > 0") > 5,
        "fifths that went to the vault"
    );
    assert!(
        count("SELECT COUNT(*) FROM sweeps WHERE stays = 0") >= 1,
        "a small coin taken whole"
    );
    assert!(
        count("SELECT COUNT(*) FROM outputs WHERE spent_height IS NOT NULL") >= 8,
        "coins spent"
    );
    assert!(
        count("SELECT COUNT(*) FROM blocks WHERE vault_payout_units > 0") > 20,
        "blocks the vault paid into"
    );
    assert!(
        count("SELECT COUNT(*) FROM blocks WHERE unclaimed_units > 0") >= 2,
        "rewards left unclaimed"
    );
    assert!(
        count("SELECT COUNT(*) FROM blocks WHERE fee_units > 0") >= 4,
        "blocks with fees"
    );
    assert!(
        count("SELECT COUNT(*) FROM blocks WHERE reward_units = 0 AND height > 0") >= 10,
        "blocks after the last reward"
    );
    assert_eq!(
        count("SELECT MAX(output_count) FROM txs WHERE is_reward = 1"),
        3,
        "a reward shared between three"
    );
}

#[test]
fn taking_blocks_out_one_by_one_leaves_what_the_node_held_before_each() {
    let chain = go_chain();
    let mut index = chain.index();
    for height in (0..100).rev() {
        index.replace(height, &[]).unwrap();
        assert_holds_what_the_node_held(&index, chain.after(height));
    }
    // And with the first block out too, nothing at all is left.
    index.replace(-1, &[]).unwrap();
    assert_eq!(common::everything_in(&index), Vec::<String>::new());
}

#[test]
fn an_index_that_went_forward_and_back_is_the_same_as_one_that_only_went_forward() {
    let chain = go_chain();
    let blocks = chain.all_blocks();
    for stop in [22, 45, 60, 91, 96] {
        let mut straight = Index::in_memory(chain.rules.clone()).unwrap();
        straight.append(&blocks[..=stop]).unwrap();

        let mut wandered = chain.index();
        wandered.replace(stop as i64, &[]).unwrap();
        assert_eq!(
            common::everything_in(&wandered),
            common::everything_in(&straight),
            "back to block {stop}"
        );

        // And forward again to the end.
        wandered.append(&blocks[stop + 1..]).unwrap();
        assert_eq!(
            common::everything_in(&wandered),
            common::everything_in(&chain.index()),
            "forward again from {stop}"
        );
    }
}

#[test]
fn supply_is_what_the_schedule_issued_and_circulating_is_that_less_the_vault() {
    let chain = go_chain();
    let index = chain.index();
    let tip = index.tip().unwrap().unwrap();
    let supply = answers::supply(&chain.rules, &tip);

    // On this small economy: 30 blocks at 50, 30 at 25, 30 at 12.5, then none.
    assert_eq!(
        supply.issued_units,
        30 * 5_000_000_000 + 30 * 2_500_000_000 + 30 * 1_250_000_000
    );
    assert_eq!(supply.max_units, supply.issued_units);
    assert_eq!(supply.vault_units, chain.after(100).vault_units);
    assert_eq!(supply.set_aside_units, chain.after(100).set_aside_units);
    assert_eq!(
        supply.circulating_units,
        supply.issued_units - supply.vault_units
    );
    // Circulating is exactly what the node says all addresses hold.
    let held: i64 = chain.after(100).balances.values().sum();
    assert_eq!(supply.circulating_units, held);
    assert_eq!(supply.height, 100);
}

#[test]
fn a_block_that_would_break_the_sum_is_not_stored() {
    let chain = go_chain();
    let blocks = chain.all_blocks();
    let mut index = Index::in_memory(chain.rules.clone()).unwrap();
    index.append(&blocks[..=40]).unwrap();
    let before = common::everything_in(&index);

    // The node's block 41 with more paid to its miner than the node
    // allowed. A node would refuse it; if one were ever handed out, the
    // index must not take it.
    let mut greedy = blocks[41].clone();
    greedy.transactions[0].outputs[0].amount_units += 100_000_001;
    let refused = index.append(std::slice::from_ref(&greedy)).unwrap_err();
    assert!(format!("{refused:#}").contains("more than"), "{refused:#}");
    assert_eq!(
        common::everything_in(&index),
        before,
        "a refused block leaves nothing behind"
    );

    // A block in which a transfer spends the same coin twice.
    let mut twice = blocks[45].clone();
    let mut again = twice.transactions[1].clone();
    again.id.push('b');
    twice.transactions.push(again);
    let mut on_44 = Index::in_memory(chain.rules.clone()).unwrap();
    on_44.append(&blocks[..=44]).unwrap();
    let refused = on_44.append(std::slice::from_ref(&twice)).unwrap_err();
    assert!(
        format!("{refused:#}").contains("does not hold as unspent"),
        "{refused:#}"
    );
    assert_eq!(common::height_of(&on_44), 44);

    // A transfer that states another worth for the coin it spends than the
    // coin has. Block 45 spends a swept coin: its amount and the fifth set
    // aside on it together.
    let mut misstated = blocks[45].clone();
    misstated.transactions[1].inputs[0].amount_units -= 1;
    let refused = on_44.append(std::slice::from_ref(&misstated)).unwrap_err();
    assert!(
        format!("{refused:#}").contains("for a coin the index holds at"),
        "{refused:#}"
    );
    assert_eq!(common::height_of(&on_44), 44);
    on_44.append(std::slice::from_ref(&blocks[45])).unwrap();

    index.append(&blocks[41..]).unwrap();
    assert_eq!(common::height_of(&index), 100);
}
