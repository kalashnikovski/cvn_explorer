//! Every page and every JSON answer, asked for exactly as a browser or a
//! tracker would ask, of an index that holds the chain the Go node wrote.
//! The figures are held against the node's own where it gave them.

mod common;

use std::sync::Arc;

use common::*;
use cvn_explorer::answers::Snapshot;
use cvn_explorer::index::Index;
use cvn_explorer::web::{Reply, Site, SyncStatus, route};
use serde_json::Value;

/// The time every request in these tests is made at.
const NOW: i64 = 1_800_000_000;

/// An explorer whose node answered a moment ago and is at this height.
fn in_step_at(node_height: i64) -> SyncStatus {
    SyncStatus {
        node_height: Some(node_height),
        node_answered_time: Some(NOW - 2),
        problem: None,
    }
}

struct Served {
    chain: GoChain,
    index: Index,
    snapshot: Option<Arc<Snapshot>>,
}

fn served() -> Served {
    let chain = go_chain();
    let index = chain.index();
    let snapshot = Snapshot::build(index.conn(), &chain.rules)
        .unwrap()
        .map(Arc::new);
    Served {
        chain,
        index,
        snapshot,
    }
}

impl Served {
    fn get(&self, address: &str) -> Reply {
        self.get_with(address, in_step_at(100))
    }

    /// The same request, with the explorer standing as `status` says.
    fn get_with(&self, address: &str, status: SyncStatus) -> Reply {
        let (path, query) = address.split_once('?').unwrap_or((address, ""));
        let site = Site {
            rules: &self.chain.rules,
            snapshot: self.snapshot.clone(),
            status,
            now: NOW,
        };
        route(&site, self.index.conn(), path, query)
    }

    fn json(&self, address: &str) -> Value {
        let reply = self.get(address);
        assert_eq!(reply.status, 200, "{address}: {}", reply.body);
        assert!(
            reply.content_type.starts_with("application/json"),
            "{address}"
        );
        serde_json::from_str(&reply.body)
            .unwrap_or_else(|error| panic!("{address} is not JSON: {error}"))
    }

    fn page(&self, address: &str) -> String {
        let reply = self.get(address);
        assert_eq!(reply.status, 200, "{address}");
        assert!(reply.content_type.starts_with("text/html"), "{address}");
        assert!(reply.body.starts_with("<!doctype html>"), "{address}");
        reply.body
    }

    /// The address that mined the first block: it holds most of the coins.
    fn main_miner(&self) -> String {
        self.chain.blocks[0].block.transactions[0].witness.clone()
    }
}

fn units(value: &Value, field: &str) -> i64 {
    value[field]
        .as_i64()
        .unwrap_or_else(|| panic!("{field} is not a whole number in {value}"))
}

/// Every `x_units` figure must stand beside an `x` that is the same amount
/// in CVN.
fn assert_amounts_come_in_pairs(value: &Value) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                if let Some(base) = name.strip_suffix("_units") {
                    let text = fields.get(base).and_then(Value::as_str);
                    // `vault_payout_units` in the network answer stands
                    // alone, as the specification writes it.
                    if base != "vault_payout" || text.is_some() {
                        assert_eq!(
                            text.map(str::to_string),
                            Some(cvn_explorer::rules::cvn(field.as_i64().unwrap())),
                            "{name} and {base}"
                        );
                    }
                }
                assert_amounts_come_in_pairs(field);
            }
        }
        Value::Array(items) => items.iter().for_each(assert_amounts_come_in_pairs),
        _ => {}
    }
}

#[test]
fn supply_is_answered_in_the_shape_trackers_were_promised() {
    let served = served();
    let supply = served.json("/api/supply");
    let names: Vec<&str> = supply
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        names,
        [
            "height",
            "time",
            "issued_units",
            "issued",
            "vault_units",
            "vault",
            "set_aside_units",
            "set_aside",
            "circulating_units",
            "circulating",
            "max_units",
            "max"
        ]
    );
    let after = served.chain.after(100);
    assert_eq!(units(&supply, "height"), 100);
    assert_eq!(
        units(&supply, "time"),
        served.chain.blocks[99].block.timestamp
    );
    assert_eq!(units(&supply, "issued_units"), 262_500_000_000);
    assert_eq!(supply["issued"], "2625");
    assert_eq!(units(&supply, "vault_units"), after.vault_units);
    assert_eq!(units(&supply, "set_aside_units"), after.set_aside_units);
    assert_eq!(
        units(&supply, "circulating_units"),
        262_500_000_000 - after.vault_units
    );
    assert_amounts_come_in_pairs(&supply);

    // The plain forms: one number with decimals and nothing else.
    for (figure, field) in [
        ("circulating", "circulating_units"),
        ("total", "issued_units"),
        ("max", "max_units"),
    ] {
        let reply = served.get(&format!("/api/supply/{figure}"));
        assert_eq!(reply.status, 200);
        let number: f64 = reply
            .body
            .parse()
            .unwrap_or_else(|_| panic!("{figure}: {:?} is not one number", reply.body));
        assert!(reply.body.contains('.'), "{figure} has decimals");
        assert_eq!(
            (number * 1e8).round() as i64,
            units(&supply, field),
            "{figure}"
        );
        let _: Value = serde_json::from_str(&reply.body).unwrap();
    }
    assert_eq!(served.get("/api/supply/burned").status, 404);
}

#[test]
fn network_figures_are_answered_in_the_shape_calculators_were_promised() {
    let served = served();
    let network = served.json("/api/network");
    let names: Vec<&str> = network
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        names,
        [
            "network",
            "algorithm",
            "height",
            "block_hash",
            "time",
            "difficulty",
            "hashrate",
            "hashrate_blocks",
            "target_block_seconds",
            "average_block_seconds",
            "reward_units",
            "reward",
            "vault_payout_units",
            "next_halving_height",
            "blocks_per_day"
        ]
    );
    let blocks = &served.chain.blocks;
    assert_eq!(network["network"], "devnet");
    assert_eq!(network["algorithm"], "RandomX (CVN settings)");
    assert_eq!(network["block_hash"], blocks[99].block.hash.as_str());
    assert_eq!(units(&network, "difficulty"), blocks[99].block.difficulty);
    assert_eq!(units(&network, "target_block_seconds"), 45);
    assert_eq!(units(&network, "blocks_per_day"), 1920);

    // Speed: the difficulties of the last 120 blocks added up (here all
    // 100, the first block of all left out), divided by the seconds
    // between the first and last of them.
    let work: i64 = blocks.iter().map(|entry| entry.block.difficulty).sum();
    let seconds = blocks[99].block.timestamp - blocks[0].block.timestamp;
    assert_eq!(units(&network, "hashrate_blocks"), 100);
    assert_eq!(units(&network, "hashrate"), work / seconds);
    let average = network["average_block_seconds"].as_f64().unwrap();
    assert!((average - seconds as f64 / 99.0).abs() < 0.051, "{average}");

    // The reward is new coins only. On this economy none are issued after
    // block 90, and what the vault adds is given beside it.
    assert_eq!(units(&network, "reward_units"), 0);
    assert_eq!(network["reward"], "0");
    assert_eq!(
        units(&network, "vault_payout_units"),
        served.chain.after(100).vault_units / 50
    );
    assert!(network["next_halving_height"].is_null());
}

#[test]
fn the_next_reward_and_halving_are_given_while_coins_are_still_issued() {
    let chain = go_chain();
    let mut index = Index::in_memory(chain.rules.clone()).unwrap();
    index.append(&chain.all_blocks()[..=30]).unwrap();
    let snapshot = Snapshot::build(index.conn(), &chain.rules)
        .unwrap()
        .unwrap();
    // Block 30 is the last at 50 CVN on this economy; the next issues 25,
    // and the halving after that one comes at block 61.
    assert_eq!(snapshot.network.reward_units, 2_500_000_000);
    assert_eq!(snapshot.network.next_halving_height, Some(31));
    index.append(&chain.all_blocks()[31..=31]).unwrap();
    let snapshot = Snapshot::build(index.conn(), &chain.rules)
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.network.next_halving_height, Some(61));
}

#[test]
fn a_block_is_found_by_height_and_by_identifier_with_everyone_its_reward_pays() {
    let served = served();
    // Block 40: "a reward shared between three addresses, as a pool pays".
    let entry = &served.chain.blocks[39];
    let by_height = served.json("/api/block/40");
    let by_hash = served.json(&format!("/api/block/{}", entry.block.hash));
    assert_eq!(by_height, by_hash);
    assert_eq!(by_height["hash"], entry.block.hash.as_str());
    assert_eq!(by_height["previous_hash"], entry.block.prev_hash.as_str());
    assert_eq!(
        by_height["next_hash"],
        served.chain.blocks[40].block.hash.as_str()
    );
    assert_eq!(units(&by_height, "blocks_on_top"), 60);
    assert_eq!(units(&by_height, "time"), entry.block.timestamp);
    assert_eq!(units(&by_height, "difficulty"), entry.block.difficulty);
    assert_eq!(
        by_height["miner"],
        entry.block.transactions[0].witness.as_str()
    );

    let paid = by_height["reward_outputs"].as_array().unwrap();
    assert_eq!(paid.len(), 3);
    for (place, output) in entry.block.transactions[0].outputs.iter().enumerate() {
        assert_eq!(paid[place]["address"], output.recipient.as_str());
        assert_eq!(units(&paid[place], "amount_units"), output.amount_units);
    }
    let total: i64 = paid
        .iter()
        .map(|output| units(output, "amount_units"))
        .sum();
    assert_eq!(units(&by_height, "paid_units"), total);
    // New coins and what the vault added are told apart, and together with
    // the fees they are what the miner could claim.
    assert_eq!(units(&by_height, "reward_units"), 2_500_000_000);
    assert_eq!(
        units(&by_height, "vault_payout_units"),
        0,
        "the vault was still empty"
    );
    // Block 43 comes after two miners left coins to the vault. The vault
    // adds a fiftieth of itself, on this economy, to that block's reward.
    let paid_from_vault = served.json("/api/block/43");
    assert_eq!(
        units(&paid_from_vault, "vault_payout_units"),
        served.chain.after(42).vault_units / 50
    );
    assert!(units(&paid_from_vault, "vault_payout_units") > 0);
    for block in [
        &by_height,
        &paid_from_vault,
        &served.json("/api/block/22"),
        &served.json("/api/block/95"),
    ] {
        assert_eq!(
            units(block, "reward_units")
                + units(block, "vault_payout_units")
                + units(block, "fees_units"),
            units(block, "paid_units") + units(block, "unclaimed_units"),
            "what a block's miner could claim is what it claimed and what it left"
        );
    }
    assert_eq!(units(&by_height, "vault_units"), entry.after.vault_units);
    assert_amounts_come_in_pairs(&by_height);

    // Block 42: "a miner that claims nothing at all".
    let unclaimed = served.json("/api/block/42");
    assert_eq!(unclaimed["reward_outputs"].as_array().unwrap().len(), 0);
    assert_eq!(units(&unclaimed, "paid_units"), 0);
    assert!(units(&unclaimed, "unclaimed_units") >= 2_500_000_000);

    // The newest block has nothing after it, the first nothing before.
    assert!(served.json("/api/block/100")["next_hash"].is_null());
    let first = served.json("/api/block/0");
    assert!(first["previous_hash"].is_null());
    assert!(
        first["statement"]
            .as_str()
            .unwrap()
            .starts_with("CVN genesis")
    );

    assert_eq!(served.get("/api/block/101").status, 404);
    assert_eq!(
        served
            .get(&format!("/api/block/{}", "ab".repeat(32)))
            .status,
        404
    );
}

#[test]
fn blocks_are_listed_newest_first_a_page_at_a_time() {
    let served = served();
    let first = served.json("/api/blocks?limit=30");
    let blocks = first["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 30);
    assert_eq!(units(&blocks[0], "height"), 100);
    assert_eq!(units(&blocks[29], "height"), 71);
    assert_eq!(units(&first, "next_before"), 71);
    assert_eq!(units(&first, "tip_height"), 100);

    let mut seen = Vec::new();
    let mut address = "/api/blocks?limit=30".to_string();
    loop {
        let page = served.json(&address);
        seen.extend(
            page["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| units(block, "height")),
        );
        match page["next_before"].as_i64() {
            Some(before) => address = format!("/api/blocks?before={before}&limit=30"),
            None => break,
        }
    }
    assert_eq!(seen, (0..=100).rev().collect::<Vec<i64>>());

    let pool_block = &served.json("/api/blocks?before=41&limit=1")["blocks"][0];
    assert_eq!(
        (
            units(pool_block, "height"),
            units(pool_block, "paid_addresses")
        ),
        (40, 3)
    );
}

#[test]
fn a_transfer_is_found_with_the_blocks_on_top_of_it_what_it_spent_and_what_it_paid() {
    let served = served();
    // Block 22: "a transfer that pays a fee, with change and three small coins".
    let block = &served.chain.blocks[21].block;
    let transfer = &block.transactions[1];
    let found = served.json(&format!("/api/tx/{}", transfer.id));
    assert_eq!(found["id"], transfer.id.as_str());
    assert_eq!(found["is_reward"], false);
    assert_eq!(units(&found, "block_height"), 22);
    assert_eq!(found["block_hash"], block.hash.as_str());
    assert_eq!(units(&found, "blocks_on_top"), 78);
    assert_eq!(units(&found, "position"), 1);
    assert_eq!(units(&found, "fee_units"), transfer.fee_units);
    assert_eq!(found["signer"], transfer.witness.as_str());

    let inputs = found["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["tx_id"], transfer.inputs[0].source_tx_id.as_str());
    assert_eq!(
        units(&inputs[0], "amount_units"),
        transfer.inputs[0].amount_units
    );
    assert_eq!(inputs[0]["address"], transfer.witness.as_str());

    let outputs = found["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), transfer.outputs.len());
    for (place, output) in transfer.outputs.iter().enumerate() {
        assert_eq!(units(&outputs[place], "index"), place as i64);
        assert_eq!(outputs[place]["address"], output.recipient.as_str());
        assert_eq!(units(&outputs[place], "amount_units"), output.amount_units);
    }
    assert_eq!(
        units(&found, "spent_units") - units(&found, "paid_units"),
        units(&found, "fee_units")
    );
    assert_amounts_come_in_pairs(&found);

    // The coin it spent, the reward of block 1, says what spent it.
    let spent = served.json(&format!("/api/tx/{}", transfer.inputs[0].source_tx_id));
    assert_eq!(spent["is_reward"], true);
    assert_eq!(spent["outputs"][0]["state"], "spent");
    assert_eq!(spent["outputs"][0]["spent_by"], transfer.id.as_str());
    assert_eq!(units(&spent["outputs"][0], "spent_at_height"), 22);

    assert_eq!(served.get("/api/tx/TX_nothing_of_the_kind").status, 404);
}

#[test]
fn a_swept_coin_shows_what_is_set_aside_on_it_and_until_which_block() {
    let served = served();
    // Every coin the node held at the end with something set aside on it
    // must be shown so, with the block after which it goes to the vault:
    // 25 blocks, on this economy, after the sweep that set it aside.
    let mut swept: Vec<&GoCoin> = Vec::new();
    for entry in &served.chain.blocks {
        for coin in &entry.after.coins_written {
            if coin.held_units > 0 {
                swept.push(coin);
            }
        }
    }
    let mut shown = 0;
    for coin in swept {
        let (id, index) = coin.key.rsplit_once('_').unwrap();
        let output =
            &served.json(&format!("/api/tx/{id}"))["outputs"][index.parse::<usize>().unwrap()];
        if output["state"] != "unspent" {
            continue; // spent, or swept again, later in the chain
        }
        let held: (i64, i64) = served
            .index
            .conn()
            .query_row(
                "SELECT set_aside_units, age FROM outputs WHERE tx_id = ?1 AND idx = ?2",
                rusqlite::params![id, index],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        if held.1 != coin.age {
            continue; // an earlier sweep of a coin swept twice
        }
        assert_eq!(
            units(output, "set_aside_units"),
            coin.held_units,
            "{}",
            coin.key
        );
        assert_eq!(
            units(output, "sweep_at_height"),
            coin.age + 25,
            "{}",
            coin.key
        );
        shown += 1;
    }
    assert!(shown > 20, "only {shown} swept coins were looked at");

    // The address that mined most of the chain holds such coins. Its page
    // says how much of its balance is set aside, and lists them.
    let miner = served.main_miner();
    let address = served.json(&format!("/api/address/{miner}?coins_limit=500"));
    assert_eq!(
        units(&address, "balance_units"),
        served.chain.after(100).balances[&miner]
    );
    assert!(units(&address, "set_aside_units") > 0);
    assert!(units(&address, "taken_by_vault_units") > 0);
    let coins = address["coins"].as_array().unwrap();
    assert_eq!(coins.len() as i64, units(&address, "coin_count"));
    let worth: i64 = coins.iter().map(|coin| units(coin, "amount_units")).sum();
    let set_aside: i64 = coins
        .iter()
        .map(|coin| units(coin, "set_aside_units"))
        .sum();
    assert_eq!(
        worth,
        units(&address, "balance_units"),
        "the coins add up to the balance"
    );
    assert_eq!(set_aside, units(&address, "set_aside_units"));
    assert!(
        coins
            .iter()
            .all(|coin| units(coin, "sweep_at_height") > units(coin, "height"))
    );
    assert_amounts_come_in_pairs(&address);

    // All addresses together: what is set aside on them is the chain's total.
    let total: i64 = served
        .chain
        .after(100)
        .balances
        .keys()
        .filter(|address| address.starts_with("CVN_"))
        .map(|address| {
            units(
                &served.json(&format!("/api/address/{address}")),
                "set_aside_units",
            )
        })
        .sum();
    assert_eq!(total, served.chain.after(100).set_aside_units);
}

#[test]
fn an_addresss_transactions_come_a_page_at_a_time_newest_first_with_none_missed() {
    let served = served();
    let miner = served.main_miner();
    let first = served.json(&format!("/api/address/{miner}?limit=7"));
    let count = units(&first, "transaction_count");
    assert!(count > 60, "{count}");
    assert_eq!(first["transactions"].as_array().unwrap().len(), 7);

    let mut seen: Vec<(i64, String)> = Vec::new();
    let mut address = format!("/api/address/{miner}?limit=7");
    let mut pages = 0;
    loop {
        let page = served.json(&address);
        for line in page["transactions"].as_array().unwrap() {
            seen.push((
                units(line, "seq"),
                line["tx_id"].as_str().unwrap().to_string(),
            ));
        }
        pages += 1;
        match page["next_before"].as_i64() {
            Some(before) => address = format!("/api/address/{miner}?before={before}&limit=7"),
            None => break,
        }
    }
    assert_eq!(seen.len() as i64, count);
    assert_eq!(pages, (count + 6) / 7);
    assert!(
        seen.windows(2).all(|pair| pair[0].0 > pair[1].0),
        "newest first, none twice"
    );

    // What it received less what it spent, over every transaction, is its
    // balance, plus what sweeps sent from its coins to the vault.
    let all = served.json(&format!("/api/address/{miner}?limit=500"));
    let received: i64 = all["transactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| units(line, "received_units"))
        .sum();
    let sent: i64 = all["transactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| units(line, "sent_units"))
        .sum();
    assert_eq!(
        received - sent,
        units(&all, "balance_units") + units(&all, "taken_by_vault_units")
    );
    assert_eq!(units(&all, "mined_blocks"), {
        let blocks = &served.chain.blocks;
        blocks
            .iter()
            .filter(|entry| entry.block.transactions[0].witness == miner)
            .count() as i64
    });

    // An address of the right shape that the chain never paid is answered
    // with nought, not refused: an exchange asks about addresses before
    // anything arrives at them.
    let unseen = served.json(&format!("/api/address/{ANNA}"));
    assert_eq!(unseen["seen"], false);
    assert_eq!(units(&unseen, "balance_units"), 0);
    assert_eq!(served.get("/api/address/not_an_address").status, 404);
}

#[test]
fn the_largest_balances_are_listed_with_their_share_of_circulating_supply() {
    let served = served();
    let list = served.json("/api/richlist");
    let lines = list["addresses"].as_array().unwrap();
    let after = served.chain.after(100);
    assert_eq!(lines.len(), 3);
    assert_eq!(units(&list, "addresses_with_coins"), 3);
    assert_eq!(
        units(&list, "circulating_units"),
        262_500_000_000 - after.vault_units
    );
    for (place, line) in lines.iter().enumerate() {
        assert_eq!(units(line, "rank"), place as i64 + 1);
        assert_eq!(
            units(line, "balance_units"),
            after.balances[line["address"].as_str().unwrap()]
        );
    }
    assert!(
        lines
            .windows(2)
            .all(|pair| units(&pair[0], "balance_units") >= units(&pair[1], "balance_units"))
    );
    // Everything in circulation is held by someone, so the shares make 100.
    let shares: f64 = lines
        .iter()
        .map(|line| line["share_percent"].as_f64().unwrap())
        .sum();
    assert!((shares - 100.0).abs() < 0.001, "{shares}");
    assert_eq!(
        served.json("/api/richlist?limit=2")["addresses"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_amounts_come_in_pairs(&list);
}

#[test]
fn the_addresses_that_mined_the_most_blocks_are_counted_over_a_day_and_a_week() {
    let served = served();
    let miners = served.json("/api/miners");
    let blocks = &served.chain.blocks;
    let newest = blocks[99].block.timestamp;
    for (period, seconds) in [("day", 86_400), ("week", 7 * 86_400)] {
        let answer = &miners[period];
        let within: Vec<&str> = blocks
            .iter()
            .filter(|entry| entry.block.timestamp > newest - seconds)
            .map(|entry| entry.block.transactions[0].witness.as_str())
            .collect();
        assert_eq!(units(answer, "blocks"), within.len() as i64, "{period}");
        let lines = answer["miners"].as_array().unwrap();
        let counted: i64 = lines.iter().map(|line| units(line, "blocks")).sum();
        assert_eq!(counted, within.len() as i64, "{period}");
        for line in lines {
            let address = line["address"].as_str().unwrap();
            assert_eq!(
                units(line, "blocks"),
                within.iter().filter(|miner| **miner == address).count() as i64
            );
        }
        assert!(
            lines
                .windows(2)
                .all(|pair| units(&pair[0], "blocks") >= units(&pair[1], "blocks"))
        );
    }
    assert_eq!(units(&miners["week"], "blocks"), 100);
}

#[test]
fn a_block_older_than_a_day_counts_for_the_week_and_not_for_the_day() {
    // Thirty blocks three hours apart: the newest eight are within a day of
    // the newest block's date, and all thirty within a week. Anna mined the
    // first twenty, Dan the last ten.
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 20);
    grow(&mut chain, "d", DAN, 10);
    for block in chain.iter_mut().skip(1) {
        block.timestamp = 1_800_000_000 + block.height * 3 * 3600;
        block.transactions[0].timestamp = block.timestamp;
    }
    let rules = cvn_explorer::rules::Rules::launch("devnet");
    let mut index = Index::in_memory(rules.clone()).unwrap();
    index.append(&chain).unwrap();
    let snapshot = Snapshot::build(index.conn(), &rules).unwrap().unwrap();

    let day = &snapshot.miners.day;
    assert_eq!((day.blocks, day.miner_count), (8, 1));
    assert_eq!(
        (
            day.miners[0].address.as_str(),
            day.miners[0].blocks,
            day.miners[0].share_percent
        ),
        (DAN, 8, 100.0)
    );
    let week = &snapshot.miners.week;
    assert_eq!((week.blocks, week.miner_count), (30, 2));
    assert_eq!(
        (week.miners[0].address.as_str(), week.miners[0].blocks),
        (ANNA, 20)
    );
    assert_eq!(
        (week.miners[1].address.as_str(), week.miners[1].blocks),
        (DAN, 10)
    );
    assert!((week.miners[0].share_percent - 66.6667).abs() < 0.0001);
}

#[test]
fn every_page_is_served_and_shows_the_same_figures() {
    let served = served();
    let miner = served.main_miner();
    let pool_block = &served.chain.blocks[39].block;
    let transfer = &served.chain.blocks[21].block.transactions[1];

    let home = served.page("/");
    assert!(home.contains("Newest blocks") && home.contains("href=\"/block/100\""));
    assert!(home.contains("2,625 CVN"), "issued so far");
    assert!(home.contains("name=\"q\""), "the search box");
    assert!(home.contains("coins have no value"));

    let blocks = served.page("/blocks");
    assert!(blocks.contains("href=\"/block/51\"") && !blocks.contains("href=\"/block/50\""));
    assert!(blocks.contains("href=\"/blocks?before=51\""));
    assert!(
        served
            .page("/blocks?before=51")
            .contains("href=\"/block/50\"")
    );

    for address in [
        "/block/40".to_string(),
        format!("/block/{}", pool_block.hash),
    ] {
        let page = served.page(&address);
        assert!(page.contains("Block 40") && page.contains(&pool_block.hash));
        for output in &pool_block.transactions[0].outputs {
            assert!(
                page.contains(&output.recipient),
                "every address the reward pays is on the page"
            );
        }
        assert!(page.contains("3 addresses"));
    }

    let page = served.page(&format!("/tx/{}", transfer.id));
    assert!(page.contains(&transfer.id) && page.contains("href=\"/block/22\""));
    assert!(page.contains("Blocks on top of it</th><td>78</td>"));
    assert!(page.contains("0.001 CVN"), "its fee");

    let page = served.page(&format!("/address/{miner}"));
    assert!(
        page.contains(&miner) && page.contains("Its coins") && page.contains("Its transactions")
    );
    assert!(page.contains("Of which set aside by a sweep"));
    assert!(page.contains("Older transactions"));
    assert!(page.contains(&cvn_explorer::rules::cvn_grouped(
        served.chain.after(100).balances[&miner]
    )));
    assert!(
        served
            .page(&format!("/address/{ANNA}"))
            .contains("never paid this address")
    );

    let page = served.page("/richlist");
    assert!(page.contains(&miner) && page.contains("3 addresses hold coins"));
    let page = served.page("/miners");
    assert!(
        page.contains("The last day") && page.contains("The last week") && page.contains(&miner)
    );
    assert!(served.page("/api").contains("/api/supply"));
    assert_eq!(
        served.get("/style.css").content_type,
        "text/css; charset=utf-8"
    );
}

#[test]
fn the_search_box_takes_a_height_an_identifier_or_an_address() {
    let served = served();
    let block = &served.chain.blocks[21].block;
    let transfer = &block.transactions[1];
    let miner = served.main_miner();
    let goes_to = |text: &str| -> Option<String> {
        let reply = served.get(&format!("/search?q={text}"));
        assert!(
            reply.status == 303 || reply.status == 404,
            "{text}: {}",
            reply.status
        );
        reply.location
    };
    assert_eq!(goes_to("22").as_deref(), Some("/block/22"));
    assert_eq!(
        goes_to("%2322").as_deref(),
        Some("/block/22"),
        "a height written #22"
    );
    assert_eq!(
        goes_to("+22+").as_deref(),
        Some("/block/22"),
        "spaces around it"
    );
    assert_eq!(goes_to(&block.hash).as_deref(), Some("/block/22"));
    assert_eq!(
        goes_to(&block.hash.to_uppercase()).as_deref(),
        Some("/block/22")
    );
    assert_eq!(goes_to(&transfer.id), Some(format!("/tx/{}", transfer.id)));
    assert_eq!(
        goes_to(transfer.id.trim_start_matches("TX_")),
        Some(format!("/tx/{}", transfer.id)),
        "without its first part"
    );
    assert_eq!(
        goes_to(&block.transactions[0].id),
        Some(format!("/tx/{}", block.transactions[0].id))
    );
    assert_eq!(goes_to(&miner), Some(format!("/address/{miner}")));
    assert_eq!(
        goes_to(ANNA),
        Some(format!("/address/{ANNA}")),
        "an address not yet paid still has a page"
    );
    assert_eq!(goes_to("101"), None);
    assert_eq!(goes_to("hello"), None);
    assert_eq!(goes_to(""), None);

    let found = served.json(&format!("/api/search?q={}", block.hash));
    assert_eq!(
        (found["kind"].as_str(), found["height"].as_i64()),
        (Some("block"), Some(22))
    );
    assert!(served.json("/api/search?q=hello")["kind"].is_null());
}

#[test]
fn what_is_not_held_is_refused_plainly_and_nothing_typed_becomes_part_of_a_page() {
    let served = served();
    for address in [
        "/nothing",
        "/block/999999",
        "/block/<script>alert(1)</script>",
        "/tx/\"><script>alert(1)</script>",
        "/address/CVN_<b>",
        "/api/block/<script>",
        "/api/nothing",
        "/search?q=<script>alert(1)</script>",
        "/search?q=%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "/block/40/extra",
    ] {
        let reply = served.get(address);
        assert_eq!(reply.status, 404, "{address}");
        assert!(
            !reply.body.contains("<script>") && !reply.body.contains("<b>"),
            "{address}"
        );
    }
    let refused: Value = serde_json::from_str(&served.get("/api/tx/TX_none").body).unwrap();
    assert!(refused["error"].is_string());
}

#[test]
fn before_the_first_block_arrives_every_answer_says_so() {
    let chain = go_chain();
    let index = Index::in_memory(chain.rules.clone()).unwrap();
    let snapshot = Snapshot::build(index.conn(), &chain.rules).unwrap();
    assert!(snapshot.is_none());
    let site = Site {
        rules: &chain.rules,
        snapshot: None,
        status: SyncStatus::default(),
        now: NOW,
    };
    for address in [
        "/",
        "/blocks",
        "/api/supply",
        "/api/network",
        "/api/block/0",
        "/richlist",
    ] {
        assert_eq!(
            route(&site, index.conn(), address, "").status,
            503,
            "{address}"
        );
    }
    // The list of addresses for programs, and whether the explorer is in
    // step, are answered even then.
    assert_eq!(route(&site, index.conn(), "/api", "").status, 200);
    let status: Value =
        serde_json::from_str(&route(&site, index.conn(), "/api/status", "").body).unwrap();
    assert_eq!(status["in_step"], false);
    assert!(status["index_height"].is_null());
    assert!(
        status["problem"]
            .as_str()
            .unwrap()
            .contains("has not heard from its node yet")
    );
}

/// The pages a visitor can arrive at without passing the first page.
const EVERY_KIND_OF_PAGE: [&str; 6] = ["/", "/blocks", "/block/40", "/richlist", "/miners", "/api"];

#[test]
fn an_explorer_in_step_with_its_node_says_so_and_warns_of_nothing() {
    let served = served();
    let status = served.json("/api/status");
    assert_eq!(status["in_step"], true);
    assert!(status["problem"].is_null());
    assert_eq!(status["index_height"], 100);
    assert_eq!(status["node_height"], 100);
    for address in EVERY_KIND_OF_PAGE {
        assert!(
            !served.page(address).contains("class=\"warn\""),
            "{address}"
        );
    }
    // A node one or two blocks ahead for a moment is still in step.
    let status: Value =
        serde_json::from_str(&served.get_with("/api/status", in_step_at(102)).body).unwrap();
    assert_eq!(status["in_step"], true);
}

#[test]
fn every_page_says_at_its_top_when_what_it_shows_may_be_old_or_wrong() {
    let served = served();
    let transfer = served.chain.blocks[21].block.transactions[1].id.clone();
    let miner = served.main_miner();
    let mut pages: Vec<String> = EVERY_KIND_OF_PAGE
        .iter()
        .map(|page| page.to_string())
        .collect();
    pages.push(format!("/tx/{transfer}"));
    pages.push(format!("/address/{miner}"));

    let problem = "At block 100 the explorer counts 1 CVN in the vault and its node counts 2.";
    let cases = [
        (
            "the explorer is far behind its node",
            in_step_at(180),
            "catching up with its node: it holds 100 of 180 blocks",
        ),
        (
            "something is wrong",
            SyncStatus {
                problem: Some(problem.to_string()),
                ..in_step_at(100)
            },
            "may be old or wrong. At block 100 the explorer counts 1 CVN",
        ),
        (
            "the node has not been heard from for ten minutes",
            SyncStatus {
                node_answered_time: Some(NOW - 600),
                ..in_step_at(100)
            },
            "has not heard from its node for 10 minutes",
        ),
        (
            "the node is behind the explorer",
            in_step_at(90),
            "is at block 90, behind the 100 blocks the explorer already holds",
        ),
    ];
    for (case, status, sentence) in cases {
        for page in &pages {
            let reply = served.get_with(page, status.clone());
            assert_eq!(reply.status, 200, "{page} when {case}");
            assert!(
                reply.body.contains("class=\"warn\""),
                "{page} carries no warning when {case}"
            );
            assert!(reply.body.contains(sentence), "{page} when {case}");
        }
        let answer: Value =
            serde_json::from_str(&served.get_with("/api/status", status.clone()).body).unwrap();
        assert_eq!(answer["in_step"], false, "when {case}");
        assert!(
            answer["problem"].as_str().unwrap().contains(sentence),
            "when {case}"
        );
        // The figures themselves are still answered: each says the block it
        // was worked out at, and a tracker can ask /api/status.
        assert_eq!(served.get_with("/api/supply", status).status, 200);
    }
}

#[test]
fn asking_for_coins_far_past_the_end_of_an_address_gives_none() {
    let served = served();
    let miner = served.main_miner();
    let far = served.json(&format!(
        "/api/address/{miner}?coins_offset=900000000000000000"
    ));
    assert_eq!(far["coins"].as_array().unwrap().len(), 0);
    assert!(units(&far, "coin_count") > 50);
    // The second page of coins carries on where the first stopped.
    let first = served.json(&format!("/api/address/{miner}?coins_limit=10"));
    let second = served.json(&format!(
        "/api/address/{miner}?coins_limit=10&coins_offset=10"
    ));
    let all = served.json(&format!("/api/address/{miner}?coins_limit=20"));
    let mut joined = first["coins"].as_array().unwrap().clone();
    joined.extend(second["coins"].as_array().unwrap().iter().cloned());
    assert_eq!(&joined, all["coins"].as_array().unwrap());
    let heights: Vec<i64> = joined.iter().map(|coin| units(coin, "height")).collect();
    assert!(
        heights.windows(2).all(|pair| pair[0] <= pair[1]),
        "oldest first"
    );
}

#[test]
fn a_pools_block_shows_all_fifty_addresses_its_reward_pays() {
    // A pool's block pays up to 50 addresses in the reward itself. Every
    // one of them must be on the block's page and in its JSON, in order,
    // and each must find the block in its own list.
    let addresses: Vec<String> = (0..50).map(|n| format!("CVN_{n:048x}")).collect();
    let pays: Vec<(&str, i64)> = addresses
        .iter()
        .map(|address| (address.as_str(), 100_000_000))
        .collect();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 3);
    let pool_block = block_on(chain.last().unwrap(), "p", BEN, &pays, vec![]);
    chain.push(pool_block);
    grow(&mut chain, "a", ANNA, 2);

    let rules = cvn_explorer::rules::Rules::launch("devnet");
    let mut index = Index::in_memory(rules.clone()).unwrap();
    index.append(&chain).unwrap();
    let snapshot = Snapshot::build(index.conn(), &rules).unwrap().map(Arc::new);
    let site = Site {
        rules: &rules,
        snapshot,
        status: in_step_at(6),
        now: NOW,
    };

    let block: Value =
        serde_json::from_str(&route(&site, index.conn(), "/api/block/4", "").body).unwrap();
    let paid = block["reward_outputs"].as_array().unwrap();
    assert_eq!(paid.len(), 50);
    for (place, address) in addresses.iter().enumerate() {
        assert_eq!(paid[place]["address"], address.as_str());
        assert_eq!(units(&paid[place], "amount_units"), 100_000_000);
    }
    assert_eq!(
        block["miner"], BEN,
        "the block is the pool's, whoever it pays"
    );
    assert_eq!(units(&block, "paid_units"), 50 * 100_000_000);
    // The pool claimed 50 CVN of new coins as fifty payments of 1 CVN.
    assert_eq!(units(&block, "unclaimed_units"), 0);

    let page = route(&site, index.conn(), "/block/4", "").body;
    assert!(page.contains("50 addresses"));
    for address in &addresses {
        assert!(
            page.contains(address.as_str()),
            "{address} is not on the block's page"
        );
    }

    let reward = route(
        &site,
        index.conn(),
        &format!("/api/tx/{}", reward_id("p", 4)),
        "",
    );
    let reward: Value = serde_json::from_str(&reward.body).unwrap();
    assert_eq!(reward["outputs"].as_array().unwrap().len(), 50);

    let one = route(
        &site,
        index.conn(),
        &format!("/api/address/{}", addresses[37]),
        "",
    );
    let one: Value = serde_json::from_str(&one.body).unwrap();
    assert_eq!(units(&one, "balance_units"), 100_000_000);
    assert_eq!(one["transactions"][0]["tx_id"], reward_id("p", 4).as_str());
    assert_eq!(
        units(&one, "mined_blocks"),
        0,
        "being paid by a pool is not mining the block"
    );

    let listed: Value =
        serde_json::from_str(&route(&site, index.conn(), "/api/blocks", "limit=10").body).unwrap();
    let line = listed["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| line["height"] == 4)
        .unwrap();
    assert_eq!(units(line, "paid_addresses"), 50);
    let miners: Value =
        serde_json::from_str(&route(&site, index.conn(), "/api/miners", "").body).unwrap();
    let ben = miners["day"]["miners"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| line["address"] == BEN)
        .unwrap();
    assert_eq!(units(ben, "blocks"), 1);
}
