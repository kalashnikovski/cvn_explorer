//! WHAT THE EXPLORER ANSWERS
//!
//! Each answer here is read from the index and is the same thing whether it
//! goes out as JSON or is laid out on a page. The JSON is exactly these
//! structures, field for field.
//!
//! Every amount is given twice: as a whole number of units (`_units`),
//! which is exact, and as text in CVN for people and for trackers that want
//! decimals. Every answer says the height and the date of the newest block
//! it was worked out at.
//!
//! Three choices were made by the maintainer on 2 December 2026 and are
//! built in here:
//!
//!   - circulating supply is what has been issued less the vault;
//!   - network speed is the difficulties of the last 120 blocks added up,
//!     divided by the seconds between the first and last of them;
//!   - the reward figure is new coins only, and what the vault adds is
//!     given beside it.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::index::{SEQ_PER_BLOCK, TipRow, tip_of};
use crate::rules::{ALGORITHM, Rules, cvn};

/// The blocks that network speed is worked out over. 120 blocks is 90
/// minutes at the target pace.
pub const SPEED_BLOCKS: i64 = 120;

/// The most rows any one answer holds.
pub const MOST_ROWS: i64 = 500;

/// How many of the largest balances are kept ready.
pub const RICHLIST_KEPT: usize = 1000;

// ---------------------------------------------------------------------------
// Supply
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct Supply {
    pub height: i64,
    pub time: i64,
    /// Everything the reward schedule has issued through this height.
    pub issued_units: i64,
    pub issued: String,
    /// What the vault holds. Nobody has a key to it.
    pub vault_units: i64,
    pub vault: String,
    /// What sweeps have set aside on coins. Still their owners'.
    pub set_aside_units: i64,
    pub set_aside: String,
    /// Issued less the vault.
    pub circulating_units: i64,
    pub circulating: String,
    /// Everything that will ever be issued.
    pub max_units: i64,
    pub max: String,
}

pub fn supply(rules: &Rules, tip: &TipRow) -> Supply {
    let circulating = tip.issued_units - tip.vault_units;
    Supply {
        height: tip.height,
        time: tip.time,
        issued_units: tip.issued_units,
        issued: cvn(tip.issued_units),
        vault_units: tip.vault_units,
        vault: cvn(tip.vault_units),
        set_aside_units: tip.set_aside_units,
        set_aside: cvn(tip.set_aside_units),
        circulating_units: circulating,
        circulating: cvn(circulating),
        max_units: rules.max_supply_units(),
        max: cvn(rules.max_supply_units()),
    }
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct Network {
    pub network: String,
    pub algorithm: &'static str,
    pub height: i64,
    pub block_hash: String,
    pub time: i64,
    /// The newest block's difficulty: the average number of hashes a block
    /// needs.
    pub difficulty: i64,
    /// Hashes a second, over the last `hashrate_blocks` blocks.
    pub hashrate: i64,
    pub hashrate_blocks: i64,
    pub target_block_seconds: i64,
    pub average_block_seconds: f64,
    /// The new coins the next block issues. What the vault adds is beside
    /// it and not in it.
    pub reward_units: i64,
    pub reward: String,
    /// What the vault adds to the next block for its miner.
    pub vault_payout_units: i64,
    pub next_halving_height: Option<i64>,
    pub blocks_per_day: i64,
}

pub fn network(conn: &Connection, rules: &Rules, tip: &TipRow) -> Result<Network> {
    // The first block of all is left out: it was not mined against a
    // difficulty and is dated before mining began.
    let window: Vec<(i64, i64)> = conn
        .prepare_cached(
            "SELECT difficulty, time FROM blocks WHERE height >= 1 ORDER BY height DESC LIMIT ?1",
        )?
        .query_map(params![SPEED_BLOCKS], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let difficulty = window.first().map(|newest| newest.0).unwrap_or(0);
    let blocks = window.len() as i64;
    let (mut hashrate, mut average) = (0i64, 0f64);
    if let (Some(newest), Some(oldest)) = (window.first(), window.last()) {
        let seconds = newest.1 - oldest.1;
        if blocks >= 2 && seconds > 0 {
            let work: i128 = window.iter().map(|block| block.0 as i128).sum();
            hashrate = (work / seconds as i128) as i64;
            average = (seconds as f64 / (blocks - 1) as f64 * 10.0).round() / 10.0;
        }
    }
    let next = tip.height + 1;
    Ok(Network {
        network: rules.network.clone(),
        algorithm: ALGORITHM,
        height: tip.height,
        block_hash: tip.hash.clone(),
        time: tip.time,
        difficulty,
        hashrate,
        hashrate_blocks: blocks,
        target_block_seconds: rules.block_seconds,
        average_block_seconds: average,
        reward_units: rules.reward_units_at(next),
        reward: cvn(rules.reward_units_at(next)),
        vault_payout_units: rules.vault_payout_units(tip.vault_units),
        next_halving_height: rules.next_halving_height(tip.height),
        blocks_per_day: rules.blocks_per_day(),
    })
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

/// One block in a list.
#[derive(Clone, Debug, Serialize)]
pub struct BlockLine {
    pub height: i64,
    pub hash: String,
    pub time: i64,
    pub difficulty: i64,
    /// The address its reward transaction names as the miner.
    pub miner: String,
    pub transaction_count: i64,
    /// What its reward transaction pays out, to all addresses together.
    pub paid_units: i64,
    pub paid: String,
    /// How many addresses the reward pays. A pool's block pays up to 50.
    pub paid_addresses: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct BlockList {
    pub tip_height: i64,
    pub tip_time: i64,
    pub blocks: Vec<BlockLine>,
    /// Give this as `before` to get the next older page. Null at the end.
    pub next_before: Option<i64>,
}

/// Blocks below `before`, newest first.
pub fn blocks(
    conn: &Connection,
    tip: &TipRow,
    before: Option<i64>,
    limit: i64,
) -> Result<BlockList> {
    let before = before.unwrap_or(tip.height + 1).min(tip.height + 1);
    let limit = limit.clamp(1, MOST_ROWS);
    let blocks: Vec<BlockLine> = conn
        .prepare_cached(
            "SELECT b.height, b.hash, b.time, b.difficulty, b.miner, b.tx_count, b.claimed_units, t.output_count
             FROM blocks b JOIN txs t ON t.height = b.height AND t.position = 0
             WHERE b.height < ?1 ORDER BY b.height DESC LIMIT ?2",
        )?
        .query_map(params![before, limit], |row| {
            let paid: i64 = row.get(6)?;
            Ok(BlockLine {
                height: row.get(0)?,
                hash: row.get(1)?,
                time: row.get(2)?,
                difficulty: row.get(3)?,
                miner: row.get(4)?,
                transaction_count: row.get(5)?,
                paid_units: paid,
                paid: cvn(paid),
                paid_addresses: row.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let next_before = blocks
        .last()
        .map(|oldest| oldest.height)
        .filter(|height| *height > 0);
    Ok(BlockList {
        tip_height: tip.height,
        tip_time: tip.time,
        blocks,
        next_before,
    })
}

/// One address a reward pays.
#[derive(Clone, Debug, Serialize)]
pub struct Paid {
    pub address: String,
    pub amount_units: i64,
    pub amount: String,
}

/// One transaction in a block's list.
#[derive(Clone, Debug, Serialize)]
pub struct TxLine {
    pub id: String,
    pub is_reward: bool,
    pub fee_units: i64,
    pub fee: String,
    pub paid_units: i64,
    pub paid: String,
    pub input_count: i64,
    pub output_count: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct BlockDetail {
    pub height: i64,
    pub hash: String,
    pub previous_hash: Option<String>,
    pub next_hash: Option<String>,
    pub time: i64,
    /// How many blocks stand on this one.
    pub blocks_on_top: i64,
    pub version: i64,
    pub difficulty: i64,
    pub nonce: i64,
    /// The statement written into the first block. Empty in every other.
    pub statement: String,
    pub miner: String,
    pub transaction_count: i64,
    /// New coins the schedule issues at this height.
    pub reward_units: i64,
    pub reward: String,
    /// What the vault added for the miner.
    pub vault_payout_units: i64,
    pub vault_payout: String,
    /// The fees of the block's transfers. All of them are the miner's.
    pub fees_units: i64,
    pub fees: String,
    /// What the reward transaction pays out, to all addresses together.
    pub paid_units: i64,
    pub paid: String,
    /// What the miner could have claimed and did not. It went to the vault.
    pub unclaimed_units: i64,
    pub unclaimed: String,
    /// Fifths that this block's sweep sent to the vault, their seven years
    /// being up.
    pub swept_to_vault_units: i64,
    pub swept_to_vault: String,
    /// What this block's sweep set aside on coins, for their owners.
    pub set_aside_by_sweep_units: i64,
    pub set_aside_by_sweep: String,
    /// The vault as it stood after this block.
    pub vault_units: i64,
    pub vault: String,
    /// Every address the reward pays, in the order written in the block.
    pub reward_outputs: Vec<Paid>,
    pub transactions: Vec<TxLine>,
    pub tip_height: i64,
    pub tip_time: i64,
}

pub fn block_by_hash(conn: &Connection, tip: &TipRow, hash: &str) -> Result<Option<BlockDetail>> {
    let height: Option<i64> = conn
        .prepare_cached("SELECT height FROM blocks WHERE hash = ?1")?
        .query_row(params![hash], |row| row.get(0))
        .optional()?;
    match height {
        Some(height) => block_by_height(conn, tip, height),
        None => Ok(None),
    }
}

pub fn block_by_height(
    conn: &Connection,
    tip: &TipRow,
    height: i64,
) -> Result<Option<BlockDetail>> {
    let found = conn
        .prepare_cached(
            "SELECT height, hash, prev_hash, time, version, difficulty, nonce, statement, miner, tx_count,
                    reward_units, vault_payout_units, fee_units, claimed_units, unclaimed_units,
                    swept_to_vault_units, set_aside_new_units, vault_units
             FROM blocks WHERE height = ?1",
        )?
        .query_row(params![height], |row| {
            let money = |column: usize| -> rusqlite::Result<(i64, String)> {
                let units: i64 = row.get(column)?;
                Ok((units, cvn(units)))
            };
            let (reward_units, reward) = money(10)?;
            let (vault_payout_units, vault_payout) = money(11)?;
            let (fees_units, fees) = money(12)?;
            let (paid_units, paid) = money(13)?;
            let (unclaimed_units, unclaimed) = money(14)?;
            let (swept_to_vault_units, swept_to_vault) = money(15)?;
            let (set_aside_by_sweep_units, set_aside_by_sweep) = money(16)?;
            let (vault_units, vault) = money(17)?;
            let previous: String = row.get(2)?;
            Ok(BlockDetail {
                height: row.get(0)?,
                hash: row.get(1)?,
                previous_hash: if height == 0 { None } else { Some(previous) },
                next_hash: None,
                time: row.get(3)?,
                blocks_on_top: tip.height - height,
                version: row.get(4)?,
                difficulty: row.get(5)?,
                nonce: row.get(6)?,
                statement: row.get(7)?,
                miner: row.get(8)?,
                transaction_count: row.get(9)?,
                reward_units,
                reward,
                vault_payout_units,
                vault_payout,
                fees_units,
                fees,
                paid_units,
                paid,
                unclaimed_units,
                unclaimed,
                swept_to_vault_units,
                swept_to_vault,
                set_aside_by_sweep_units,
                set_aside_by_sweep,
                vault_units,
                vault,
                reward_outputs: Vec::new(),
                transactions: Vec::new(),
                tip_height: tip.height,
                tip_time: tip.time,
            })
        })
        .optional()?;
    let Some(mut block) = found else {
        return Ok(None);
    };
    block.next_hash = conn
        .prepare_cached("SELECT hash FROM blocks WHERE height = ?1")?
        .query_row(params![height + 1], |row| row.get(0))
        .optional()?;
    block.transactions = conn
        .prepare_cached(
            "SELECT id, is_reward, fee_units, output_units, input_count, output_count
             FROM txs WHERE height = ?1 ORDER BY position",
        )?
        .query_map(params![height], |row| {
            let (fee, paid): (i64, i64) = (row.get(2)?, row.get(3)?);
            Ok(TxLine {
                id: row.get(0)?,
                is_reward: row.get(1)?,
                fee_units: fee,
                fee: cvn(fee),
                paid_units: paid,
                paid: cvn(paid),
                input_count: row.get(4)?,
                output_count: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(reward) = block.transactions.first() {
        // What each address was paid when the block was made, whatever has
        // become of the coin since.
        block.reward_outputs = conn
            .prepare_cached(
                "SELECT address, made_units FROM outputs WHERE tx_id = ?1 ORDER BY idx",
            )?
            .query_map(params![reward.id], |row| {
                let units: i64 = row.get(1)?;
                Ok(Paid {
                    address: row.get(0)?,
                    amount_units: units,
                    amount: cvn(units),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(Some(block))
}

// ---------------------------------------------------------------------------
// Transactions
// ---------------------------------------------------------------------------

/// A coin a transfer spent.
#[derive(Clone, Debug, Serialize)]
pub struct TxInput {
    pub tx_id: String,
    pub output_index: i64,
    pub address: String,
    /// What spending the coin gave: its amount and anything a sweep had set
    /// aside on it.
    pub amount_units: i64,
    pub amount: String,
    /// The part of the amount that a sweep had set aside, and that spending
    /// the coin took back.
    pub set_aside_units: i64,
    pub set_aside: String,
}

/// A coin a transaction made.
#[derive(Clone, Debug, Serialize)]
pub struct TxOutput {
    pub index: i64,
    pub address: String,
    /// The amount the coin was made with.
    pub amount_units: i64,
    pub amount: String,
    /// "unspent", "spent", or "taken_by_vault" for a coin whose last part a
    /// sweep sent to the vault.
    pub state: &'static str,
    pub spent_by: Option<String>,
    pub spent_at_height: Option<i64>,
    /// For an unspent coin: what a sweep has set aside on it. It is its
    /// owner's until the block named by `sweep_at_height`.
    pub set_aside_units: i64,
    pub set_aside: String,
    /// For an unspent coin: the block at whose end the sweep next changes
    /// it, if it has not been spent by then.
    pub sweep_at_height: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TxDetail {
    pub id: String,
    /// True for a block's reward transaction, which spends nothing.
    pub is_reward: bool,
    pub block_height: i64,
    pub block_hash: String,
    pub block_time: i64,
    /// Its place in the block. The reward is 0.
    pub position: i64,
    /// How many blocks stand on the block it is in.
    pub blocks_on_top: i64,
    /// The date written in the transaction itself.
    pub time: i64,
    /// On a transfer: the address that signed it. On a reward: the miner.
    pub signer: String,
    pub fee_units: i64,
    pub fee: String,
    pub spent_units: i64,
    pub spent: String,
    pub paid_units: i64,
    pub paid: String,
    pub inputs: Vec<TxInput>,
    pub outputs: Vec<TxOutput>,
    pub tip_height: i64,
    pub tip_time: i64,
}

pub fn transaction(
    conn: &Connection,
    rules: &Rules,
    tip: &TipRow,
    id: &str,
) -> Result<Option<TxDetail>> {
    let found = conn
        .prepare_cached(
            "SELECT t.id, t.is_reward, t.height, b.hash, b.time, t.position, t.time, t.signer,
                    t.fee_units, t.input_units, t.output_units
             FROM txs t JOIN blocks b ON b.height = t.height WHERE t.id = ?1",
        )?
        .query_row(params![id], |row| {
            let height: i64 = row.get(2)?;
            let (fee, spent, paid): (i64, i64, i64) = (row.get(8)?, row.get(9)?, row.get(10)?);
            Ok(TxDetail {
                id: row.get(0)?,
                is_reward: row.get(1)?,
                block_height: height,
                block_hash: row.get(3)?,
                block_time: row.get(4)?,
                position: row.get(5)?,
                blocks_on_top: tip.height - height,
                time: row.get(6)?,
                signer: row.get(7)?,
                fee_units: fee,
                fee: cvn(fee),
                spent_units: spent,
                spent: cvn(spent),
                paid_units: paid,
                paid: cvn(paid),
                inputs: Vec::new(),
                outputs: Vec::new(),
                tip_height: tip.height,
                tip_time: tip.time,
            })
        })
        .optional()?;
    let Some(mut detail) = found else {
        return Ok(None);
    };
    detail.inputs = conn
        .prepare_cached(
            "SELECT tx_id, idx, address, amount_units, set_aside_units FROM outputs
             WHERE spent_tx = ?1 ORDER BY spent_input",
        )?
        .query_map(params![id], |row| {
            let (amount, set_aside): (i64, i64) = (row.get(3)?, row.get(4)?);
            Ok(TxInput {
                tx_id: row.get(0)?,
                output_index: row.get(1)?,
                address: row.get(2)?,
                amount_units: amount + set_aside,
                amount: cvn(amount + set_aside),
                set_aside_units: set_aside,
                set_aside: cvn(set_aside),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    detail.outputs = conn
        .prepare_cached(
            "SELECT idx, address, made_units, set_aside_units, age, spent_tx, spent_height, gone_height
             FROM outputs WHERE tx_id = ?1 ORDER BY idx",
        )?
        .query_map(params![id], |row| {
            let made: i64 = row.get(2)?;
            let age: i64 = row.get(4)?;
            let spent_by: Option<String> = row.get(5)?;
            let gone: Option<i64> = row.get(7)?;
            let unspent = spent_by.is_none() && gone.is_none();
            let set_aside: i64 = if unspent { row.get(3)? } else { 0 };
            Ok(TxOutput {
                index: row.get(0)?,
                address: row.get(1)?,
                amount_units: made,
                amount: cvn(made),
                state: if spent_by.is_some() {
                    "spent"
                } else if gone.is_some() {
                    "taken_by_vault"
                } else {
                    "unspent"
                },
                spent_by,
                spent_at_height: row.get(6)?,
                set_aside_units: set_aside,
                set_aside: cvn(set_aside),
                sweep_at_height: if unspent { rules.sweep_at(age) } else { None },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(detail))
}

// ---------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------

/// A coin an address can spend.
#[derive(Clone, Debug, Serialize)]
pub struct CoinLine {
    pub tx_id: String,
    pub output_index: i64,
    /// The block that made the coin.
    pub height: i64,
    /// What spending the coin gives: its amount and anything set aside on
    /// it. The same figure a node gives a wallet.
    pub amount_units: i64,
    pub amount: String,
    /// The part of the amount that a sweep has set aside. It is the
    /// owner's until the block named by `sweep_at_height`; spending the
    /// coin before the end of that block takes it back.
    pub set_aside_units: i64,
    pub set_aside: String,
    /// The block at whose end the sweep next changes this coin if it has
    /// not been spent by then: what is set aside goes to the vault, and a
    /// fifth of the rest is set aside.
    pub sweep_at_height: Option<i64>,
}

/// A transaction that paid an address or spent its coins.
#[derive(Clone, Debug, Serialize)]
pub struct AddressTx {
    pub tx_id: String,
    pub height: i64,
    pub time: i64,
    pub is_reward: bool,
    pub received_units: i64,
    pub received: String,
    pub sent_units: i64,
    pub sent: String,
    /// The place of this row in the address's list. Give the last row's
    /// figure as `before` to get the next older page.
    pub seq: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct AddressDetail {
    pub address: String,
    /// False for an address the chain has never paid.
    pub seen: bool,
    /// Everything the address can spend, with what is set aside on its
    /// coins counted in.
    pub balance_units: i64,
    pub balance: String,
    /// The part of the balance that sweeps have set aside.
    pub set_aside_units: i64,
    pub set_aside: String,
    /// What sweeps have sent from this address's coins to the vault.
    pub taken_by_vault_units: i64,
    pub taken_by_vault: String,
    pub coin_count: i64,
    pub transaction_count: i64,
    /// Blocks whose reward names this address as the miner.
    pub mined_blocks: i64,
    /// The address's coins, oldest first, from `coins_offset` on.
    pub coins: Vec<CoinLine>,
    pub coins_offset: i64,
    /// Its transactions, newest first, a page at a time.
    pub transactions: Vec<AddressTx>,
    /// Give this as `before` to get the next older page. Null at the end.
    pub next_before: Option<i64>,
    pub tip_height: i64,
    pub tip_time: i64,
}

/// What to show of an address's lists.
#[derive(Clone, Copy, Debug)]
pub struct AddressPage {
    pub before: Option<i64>,
    pub limit: i64,
    pub coins_offset: i64,
    pub coins_limit: i64,
}

impl Default for AddressPage {
    fn default() -> Self {
        AddressPage {
            before: None,
            limit: 25,
            coins_offset: 0,
            coins_limit: 50,
        }
    }
}

pub fn address(
    conn: &Connection,
    rules: &Rules,
    tip: &TipRow,
    address: &str,
    page: AddressPage,
) -> Result<AddressDetail> {
    let figures: Option<(i64, i64, i64, i64, i64, i64)> = conn
        .prepare_cached(
            "SELECT balance_units, set_aside_units, to_vault_units, coin_count, tx_count, mined_blocks
             FROM addresses WHERE address = ?1",
        )?
        .query_row(params![address], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
        })
        .optional()?;
    let seen = figures.is_some();
    let (balance, set_aside, to_vault, coin_count, tx_count, mined) = figures.unwrap_or_default();

    let coins_offset = page.coins_offset.max(0);
    // Past the end of the address's coins there is nothing to read, however
    // far past was asked for.
    let coins_limit = if coins_offset >= coin_count {
        0
    } else {
        page.coins_limit.clamp(0, MOST_ROWS)
    };
    let coins: Vec<CoinLine> = conn
        .prepare_cached(
            "SELECT tx_id, idx, height, amount_units, set_aside_units, age FROM outputs
             WHERE address = ?1 AND spent_height IS NULL AND gone_height IS NULL
             ORDER BY height, tx_id, idx LIMIT ?2 OFFSET ?3",
        )?
        .query_map(params![address, coins_limit, coins_offset], |row| {
            let (amount, held, age): (i64, i64, i64) = (row.get(3)?, row.get(4)?, row.get(5)?);
            Ok(CoinLine {
                tx_id: row.get(0)?,
                output_index: row.get(1)?,
                height: row.get(2)?,
                amount_units: amount + held,
                amount: cvn(amount + held),
                set_aside_units: held,
                set_aside: cvn(held),
                sweep_at_height: rules.sweep_at(age),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let limit = page.limit.clamp(1, MOST_ROWS);
    let before = page.before.unwrap_or(i64::MAX);
    let mut transactions: Vec<AddressTx> = conn
        .prepare_cached(
            "SELECT a.tx_id, a.seq, b.time, a.received_units, a.sent_units
             FROM address_txs a JOIN blocks b ON b.height = a.seq / ?4
             WHERE a.address = ?1 AND a.seq < ?2 ORDER BY a.seq DESC LIMIT ?3",
        )?
        .query_map(params![address, before, limit + 1, SEQ_PER_BLOCK], |row| {
            let seq: i64 = row.get(1)?;
            let (received, sent): (i64, i64) = (row.get(3)?, row.get(4)?);
            Ok(AddressTx {
                tx_id: row.get(0)?,
                height: seq / SEQ_PER_BLOCK,
                time: row.get(2)?,
                is_reward: seq % SEQ_PER_BLOCK == 0,
                received_units: received,
                received: cvn(received),
                sent_units: sent,
                sent: cvn(sent),
                seq,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    // One row more than asked for was read, to learn whether there is an
    // older page.
    let more = transactions.len() as i64 > limit;
    transactions.truncate(limit as usize);
    let next_before = if more {
        transactions.last().map(|oldest| oldest.seq)
    } else {
        None
    };

    Ok(AddressDetail {
        address: address.to_string(),
        seen,
        balance_units: balance,
        balance: cvn(balance),
        set_aside_units: set_aside,
        set_aside: cvn(set_aside),
        taken_by_vault_units: to_vault,
        taken_by_vault: cvn(to_vault),
        coin_count,
        transaction_count: tx_count,
        mined_blocks: mined,
        coins,
        coins_offset,
        transactions,
        next_before,
        tip_height: tip.height,
        tip_time: tip.time,
    })
}

// ---------------------------------------------------------------------------
// Largest balances
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct RichLine {
    pub rank: i64,
    pub address: String,
    pub balance_units: i64,
    pub balance: String,
    /// The balance as a share of circulating supply, in percent.
    pub share_percent: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RichList {
    pub height: i64,
    pub time: i64,
    pub circulating_units: i64,
    pub circulating: String,
    /// How many addresses hold coins at all.
    pub addresses_with_coins: i64,
    pub addresses: Vec<RichLine>,
}

pub fn richlist(conn: &Connection, tip: &TipRow, limit: usize) -> Result<RichList> {
    let circulating = tip.issued_units - tip.vault_units;
    let mut rank = 0;
    let addresses: Vec<RichLine> = conn
        .prepare_cached(
            "SELECT address, balance_units FROM addresses WHERE balance_units > 0
             ORDER BY balance_units DESC, address LIMIT ?1",
        )?
        .query_map(params![limit as i64], |row| {
            let balance: i64 = row.get(1)?;
            rank += 1;
            Ok(RichLine {
                rank,
                address: row.get(0)?,
                balance_units: balance,
                balance: cvn(balance),
                share_percent: percent(balance, circulating),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let addresses_with_coins: i64 = conn.query_row(
        "SELECT COUNT(*) FROM addresses WHERE balance_units > 0",
        [],
        |row| row.get(0),
    )?;
    Ok(RichList {
        height: tip.height,
        time: tip.time,
        circulating_units: circulating,
        circulating: cvn(circulating),
        addresses_with_coins,
        addresses,
    })
}

/// A part as a percentage of a whole, to four decimals.
fn percent(part: i64, whole: i64) -> f64 {
    if whole <= 0 {
        return 0.0;
    }
    (part as f64 / whole as f64 * 1_000_000.0).round() / 10_000.0
}

// ---------------------------------------------------------------------------
// Who mined the blocks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct MinerLine {
    pub rank: i64,
    pub address: String,
    pub blocks: i64,
    /// Its blocks as a share of all blocks in the period, in percent.
    pub share_percent: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct MinerPeriod {
    /// The length of the period in seconds, counted back from the newest
    /// block's date.
    pub seconds: i64,
    pub since_time: i64,
    /// All blocks mined in the period.
    pub blocks: i64,
    /// How many addresses mined at least one.
    pub miner_count: i64,
    /// The addresses that mined the most, most first.
    pub miners: Vec<MinerLine>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Miners {
    pub height: i64,
    pub time: i64,
    pub day: MinerPeriod,
    pub week: MinerPeriod,
}

fn miner_period(conn: &Connection, tip: &TipRow, seconds: i64) -> Result<MinerPeriod> {
    let since = tip.time - seconds;
    let counted: Vec<(String, i64)> = conn
        .prepare_cached(
            "SELECT miner, COUNT(*) AS mined FROM blocks WHERE time > ?1 AND height >= 1
             GROUP BY miner ORDER BY mined DESC, miner",
        )?
        .query_map(params![since], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let blocks: i64 = counted.iter().map(|(_, mined)| mined).sum();
    let miner_count = counted.len() as i64;
    let miners = counted
        .into_iter()
        .take(MOST_ROWS as usize)
        .enumerate()
        .map(|(place, (address, mined))| MinerLine {
            rank: place as i64 + 1,
            address,
            blocks: mined,
            share_percent: percent(mined, blocks),
        })
        .collect();
    Ok(MinerPeriod {
        seconds,
        since_time: since,
        blocks,
        miner_count,
        miners,
    })
}

pub fn miners(conn: &Connection, tip: &TipRow) -> Result<Miners> {
    Ok(Miners {
        height: tip.height,
        time: tip.time,
        day: miner_period(conn, tip, 86_400)?,
        week: miner_period(conn, tip, 7 * 86_400)?,
    })
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// What a search came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Block(i64),
    Transaction(String),
    Address(String),
}

/// Takes a height, a block identifier, a transaction identifier or an
/// address, and says which it is.
pub fn find(conn: &Connection, text: &str) -> Result<Option<Found>> {
    let text = text.trim().trim_start_matches('#');
    if text.is_empty() || text.len() > 200 {
        return Ok(None);
    }
    let plain = text.replace(',', "");
    if plain.len() <= 18 && !plain.is_empty() && plain.bytes().all(|byte| byte.is_ascii_digit()) {
        let height: i64 = plain.parse()?;
        let held: Option<i64> = conn
            .query_row(
                "SELECT height FROM blocks WHERE height = ?1",
                params![height],
                |row| row.get(0),
            )
            .optional()?;
        return Ok(held.map(Found::Block));
    }
    let lower = text.to_ascii_lowercase();
    let by_hash: Option<i64> = conn
        .query_row(
            "SELECT height FROM blocks WHERE hash = ?1",
            params![lower],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(height) = by_hash {
        return Ok(Some(Found::Block(height)));
    }
    // A transfer's identifier is "TX_" and 64 digits. People paste it with
    // and without the first part.
    for candidate in [text.to_string(), format!("TX_{lower}")] {
        let id: Option<String> = conn
            .query_row(
                "SELECT id FROM txs WHERE id = ?1",
                params![candidate],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            return Ok(Some(Found::Transaction(id)));
        }
    }
    if looks_like_address(text) {
        return Ok(Some(Found::Address(text.to_string())));
    }
    Ok(None)
}

/// Whether text has the shape of an address: "CVN_" and 48 hex digits.
/// The check digits inside an address are not worked out here.
pub fn looks_like_address(text: &str) -> bool {
    match text.strip_prefix("CVN_") {
        Some(rest) => {
            rest.len() == 48
                && rest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------
// What is worked out once a block
// ---------------------------------------------------------------------------

/// The answers that are the same for everyone until the next block. They
/// are worked out once when a block arrives and handed out from memory.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub tip: TipRow,
    pub supply: Supply,
    pub network: Network,
    pub richlist: RichList,
    pub miners: Miners,
    pub latest: BlockList,
}

impl Snapshot {
    /// None while the index holds no blocks.
    pub fn build(conn: &Connection, rules: &Rules) -> Result<Option<Snapshot>> {
        let Some(tip) = tip_of(conn)? else {
            return Ok(None);
        };
        Ok(Some(Snapshot {
            supply: supply(rules, &tip),
            network: network(conn, rules, &tip)?,
            richlist: richlist(conn, &tip, RICHLIST_KEPT)?,
            miners: miners(conn, &tip)?,
            latest: blocks(conn, &tip, None, 15)?,
            tip,
        }))
    }
}
