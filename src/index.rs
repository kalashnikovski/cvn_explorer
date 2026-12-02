//! THE EXPLORER'S OWN INDEX
//!
//! A node keeps blocks by height and the coins that are unspent, and nothing
//! else. It cannot find a transfer by its identifier or list what an address
//! has received. This file keeps what is needed for that, in one SQLite file
//! beside the program:
//!
//!   blocks       one row a block, with where every unit in it came from
//!                and went to, and the totals as they stood after it
//!   txs          one row a transaction, by identifier
//!   outputs      every coin ever made: who it was made out to, whether it
//!                has been spent and by what, and what a sweep has set aside
//!                on it
//!   sweeps       every coin a block's sweep touched, as it was before
//!   address_txs  for each address, the transactions that paid it or spent
//!                its coins, in order
//!   addresses    a running balance for each address
//!
//! Blocks go in one at a time, in order, and each can be taken out again
//! exactly: when the node replaces some of its own blocks, the index takes
//! the same blocks out, newest first, and puts the new ones in. Taking a
//! block out and putting it in are done inside one database transaction, so
//! a reader never sees half a block.
//!
//! The index can always be deleted and built again from a node's blocks.
//!
//! After every block the index checks one sum, the same one a node checks:
//! what the reward schedule has issued equals the coins people hold, plus
//! what sweeps have set aside on them, plus the vault. If it does not hold,
//! the block is not stored and the index stops there.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

use crate::node::Block;
use crate::rules::{MOST_UNITS, Rules, cvn};

/// Changes when the tables change. An index made by another version is
/// refused, and has to be built again.
const SCHEMA_VERSION: &str = "1";

/// A transaction's place in its address's list: its block's height times
/// this, plus its place in the block. A block holds far fewer transactions.
pub const SEQ_PER_BLOCK: i64 = 100_000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS blocks (
    height               INTEGER PRIMARY KEY,
    hash                 TEXT NOT NULL UNIQUE,
    prev_hash            TEXT NOT NULL,
    time                 INTEGER NOT NULL,
    version              INTEGER NOT NULL,
    difficulty           INTEGER NOT NULL,
    nonce                INTEGER NOT NULL,
    statement            TEXT NOT NULL,
    miner                TEXT NOT NULL,
    tx_count             INTEGER NOT NULL,
    reward_units         INTEGER NOT NULL,
    vault_payout_units   INTEGER NOT NULL,
    fee_units            INTEGER NOT NULL,
    claimed_units        INTEGER NOT NULL,
    unclaimed_units      INTEGER NOT NULL,
    swept_to_vault_units INTEGER NOT NULL,
    set_aside_new_units  INTEGER NOT NULL,
    issued_units         INTEGER NOT NULL,
    vault_units          INTEGER NOT NULL CHECK (vault_units >= 0),
    set_aside_units      INTEGER NOT NULL CHECK (set_aside_units >= 0),
    coin_units           INTEGER NOT NULL CHECK (coin_units >= 0)
);
CREATE INDEX IF NOT EXISTS blocks_by_time ON blocks (time, miner);

CREATE TABLE IF NOT EXISTS txs (
    id           TEXT PRIMARY KEY,
    height       INTEGER NOT NULL,
    position     INTEGER NOT NULL,
    time         INTEGER NOT NULL,
    is_reward    INTEGER NOT NULL,
    signer       TEXT NOT NULL,
    fee_units    INTEGER NOT NULL,
    input_units  INTEGER NOT NULL,
    output_units INTEGER NOT NULL,
    input_count  INTEGER NOT NULL,
    output_count INTEGER NOT NULL
) WITHOUT ROWID;
CREATE UNIQUE INDEX IF NOT EXISTS txs_by_block ON txs (height, position);

CREATE TABLE IF NOT EXISTS outputs (
    tx_id           TEXT NOT NULL,
    idx             INTEGER NOT NULL,
    address         TEXT NOT NULL,
    made_units      INTEGER NOT NULL,
    height          INTEGER NOT NULL,
    amount_units    INTEGER NOT NULL CHECK (amount_units >= 0),
    set_aside_units INTEGER NOT NULL CHECK (set_aside_units >= 0),
    age             INTEGER NOT NULL,
    spent_tx        TEXT,
    spent_input     INTEGER,
    spent_height    INTEGER,
    gone_height     INTEGER,
    PRIMARY KEY (tx_id, idx)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS coins_by_address ON outputs (address, height, tx_id, idx)
    WHERE spent_height IS NULL AND gone_height IS NULL;
CREATE INDEX IF NOT EXISTS coins_by_age ON outputs (age)
    WHERE spent_height IS NULL AND gone_height IS NULL;
CREATE INDEX IF NOT EXISTS outputs_by_spender ON outputs (spent_tx, spent_input)
    WHERE spent_tx IS NOT NULL;

CREATE TABLE IF NOT EXISTS sweeps (
    height                 INTEGER NOT NULL,
    seq                    INTEGER NOT NULL,
    tx_id                  TEXT NOT NULL,
    idx                    INTEGER NOT NULL,
    before_amount_units    INTEGER NOT NULL,
    before_set_aside_units INTEGER NOT NULL,
    before_age             INTEGER NOT NULL,
    stays                  INTEGER NOT NULL,
    PRIMARY KEY (height, seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS sweeps_by_coin ON sweeps (tx_id, idx);

CREATE TABLE IF NOT EXISTS address_txs (
    address        TEXT NOT NULL,
    seq            INTEGER NOT NULL,
    tx_id          TEXT NOT NULL,
    received_units INTEGER NOT NULL,
    sent_units     INTEGER NOT NULL,
    PRIMARY KEY (address, seq)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS address_txs_by_seq ON address_txs (seq, address);

CREATE TABLE IF NOT EXISTS addresses (
    address         TEXT PRIMARY KEY,
    balance_units   INTEGER NOT NULL CHECK (balance_units >= 0),
    set_aside_units INTEGER NOT NULL CHECK (set_aside_units >= 0),
    coin_count      INTEGER NOT NULL CHECK (coin_count >= 0),
    tx_count        INTEGER NOT NULL CHECK (tx_count >= 0),
    to_vault_units  INTEGER NOT NULL CHECK (to_vault_units >= 0),
    mined_blocks    INTEGER NOT NULL CHECK (mined_blocks >= 0)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS addresses_by_balance ON addresses (balance_units DESC, address);
";

/// The newest block of the index and the totals as they stand after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TipRow {
    pub height: i64,
    pub hash: String,
    pub time: i64,
    /// Everything the schedule has issued through this block.
    pub issued_units: i64,
    pub vault_units: i64,
    /// What sweeps have set aside on coins. Still their owners'.
    pub set_aside_units: i64,
    /// The amounts of all coins, not counting what is set aside on them.
    pub coin_units: i64,
}

/// The index, open for writing. Only the part of the program that follows
/// the node holds one.
pub struct Index {
    conn: Connection,
    rules: Rules,
}

impl Index {
    /// Opens the index file, making it if it is not there.
    pub fn open(path: &Path, rules: Rules) -> Result<Index> {
        let conn = Connection::open(path)
            .with_context(|| format!("the index file {} could not be opened", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Index::prepare(conn, rules)
    }

    /// An index that lives in memory, for tests.
    pub fn in_memory(rules: Rules) -> Result<Index> {
        Index::prepare(Connection::open_in_memory()?, rules)
    }

    fn prepare(conn: Connection, rules: Rules) -> Result<Index> {
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(SCHEMA)?;
        let wanted = serde_json::to_string(&rules)?;
        let schema = read_meta(&conn, "schema")?;
        let stored = read_meta(&conn, "rules")?;
        match (schema, stored) {
            (None, None) => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema', ?1)",
                    params![SCHEMA_VERSION],
                )?;
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('rules', ?1)",
                    params![wanted],
                )?;
            }
            (Some(schema), Some(stored)) => {
                if schema != SCHEMA_VERSION {
                    bail!(
                        "this index file was made by another version of the explorer. Delete it and the explorer will build it again from the node's blocks"
                    );
                }
                if stored != wanted {
                    bail!(
                        "this index file was built for another network or with other figures (it holds {stored}). Name another index file, or delete this one and the explorer will build it again"
                    );
                }
            }
            _ => {
                bail!("this index file is damaged. Delete it and the explorer will build it again")
            }
        }
        Ok(Index { conn, rules })
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// The connection, for reading.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The newest block the index holds. None when it is empty.
    pub fn tip(&self) -> Result<Option<TipRow>> {
        tip_of(&self.conn)
    }

    /// The identifier of the index's block at a height.
    pub fn hash_at(&self, height: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT hash FROM blocks WHERE height = ?1",
                params![height],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Takes out every block above `keep_through`, newest first, then puts
    /// `blocks` in, in order. All of it happens or none of it does.
    ///
    /// To add blocks to the end, `keep_through` is the newest height held.
    /// To follow a node that replaced blocks, it is the last height the two
    /// still agree on. -1 takes everything out.
    pub fn replace(&mut self, keep_through: i64, blocks: &[Block]) -> Result<()> {
        let tx = self.conn.transaction()?;
        while let Some(tip) = tip_of(&tx)? {
            if tip.height <= keep_through {
                break;
            }
            undo_block(&tx, tip.height)?;
        }
        for block in blocks {
            apply_block(&tx, &self.rules, block)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts blocks on the end of the index.
    pub fn append(&mut self, blocks: &[Block]) -> Result<()> {
        let keep = self.tip()?.map(|tip| tip.height).unwrap_or(-1);
        self.replace(keep, blocks)
    }

    /// Counts everything again from the coins themselves and returns every
    /// place where the running figures differ. Empty means they agree.
    pub fn recount(&self) -> Result<Vec<String>> {
        recount(&self.conn)
    }
}

/// Opens an index file for reading only. The web pages use these.
pub fn open_for_reading(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .with_context(|| format!("the index file {} could not be opened", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    Ok(conn)
}

fn read_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()?)
}

/// The figures the index was built with.
pub fn rules_of(conn: &Connection) -> Result<Rules> {
    let stored = read_meta(conn, "rules")?.context("the index file holds no figures")?;
    Ok(serde_json::from_str(&stored)?)
}

/// The newest block held, with the totals after it.
pub fn tip_of(conn: &Connection) -> Result<Option<TipRow>> {
    Ok(conn
        .prepare_cached(
            "SELECT height, hash, time, issued_units, vault_units, set_aside_units, coin_units
             FROM blocks ORDER BY height DESC LIMIT 1",
        )?
        .query_row([], |row| {
            Ok(TipRow {
                height: row.get(0)?,
                hash: row.get(1)?,
                time: row.get(2)?,
                issued_units: row.get(3)?,
                vault_units: row.get(4)?,
                set_aside_units: row.get(5)?,
                coin_units: row.get(6)?,
            })
        })
        .optional()?)
}

/// What one block changes for one address. Added up over the block and
/// written once at its end. Taking a block out makes the same entries with
/// the signs turned round.
#[derive(Default)]
struct Change {
    balance: i64,
    set_aside: i64,
    coins: i64,
    txs: i64,
    to_vault: i64,
    mined: i64,
}

type Changes = BTreeMap<String, Change>;

fn write_changes(tx: &Transaction, changes: &Changes) -> Result<()> {
    // An address already known has the change added to its row. A plain
    // "insert, or add on conflict" would not do: the change alone can be
    // below nought, and the table refuses such a row before it looks for
    // the one already there.
    let mut add = tx.prepare_cached(
        "UPDATE addresses SET
             balance_units   = balance_units   + ?2,
             set_aside_units = set_aside_units + ?3,
             coin_count      = coin_count      + ?4,
             tx_count        = tx_count        + ?5,
             to_vault_units  = to_vault_units  + ?6,
             mined_blocks    = mined_blocks    + ?7
         WHERE address = ?1",
    )?;
    let mut first = tx.prepare_cached(
        "INSERT INTO addresses (address, balance_units, set_aside_units, coin_count, tx_count, to_vault_units, mined_blocks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut forget = tx.prepare_cached(
        "DELETE FROM addresses
         WHERE address = ?1 AND coin_count = 0 AND tx_count = 0 AND mined_blocks = 0 AND to_vault_units = 0",
    )?;
    for (address, change) in changes {
        let figures = params![
            address,
            change.balance,
            change.set_aside,
            change.coins,
            change.txs,
            change.to_vault,
            change.mined
        ];
        let known = add.execute(figures).with_context(|| {
            format!("the running figures of address {address} would go below nought")
        })?;
        if known == 0 {
            first.execute(figures).with_context(|| {
                format!("the running figures of address {address} would start below nought")
            })?;
        }
        forget.execute(params![address])?;
    }
    Ok(())
}

/// A change that is meant for one coin must have changed one row. Anything
/// else means the index does not hold what the step before it read.
fn exactly_one(changed: usize, what: &str) -> Result<()> {
    if changed != 1 {
        bail!(
            "{what} was found in {changed} rows of the index and not in one: the index is damaged"
        );
    }
    Ok(())
}

struct Coin {
    address: String,
    amount: i64,
    set_aside: i64,
}

/// Puts one block on the end of the index.
fn apply_block(tx: &Transaction, rules: &Rules, block: &Block) -> Result<()> {
    let before = tip_of(tx)?;
    let height = block.height;
    match &before {
        None if height != 0 => {
            bail!("the index is empty and was handed block #{height}; it must start from block 0")
        }
        Some(tip) if height != tip.height + 1 => {
            bail!(
                "block #{height} does not follow the index's newest block, #{}",
                tip.height
            )
        }
        Some(tip) if block.prev_hash != tip.hash => {
            bail!(
                "block #{height} is not built on the index's block #{}",
                tip.height
            )
        }
        _ => {}
    }
    if block.transactions.is_empty() {
        bail!("block #{height} has no reward transaction");
    }
    if block.transactions.len() as i64 >= SEQ_PER_BLOCK {
        bail!("block #{height} has more transactions than the index has places for in one block");
    }
    let (issued_before, vault_before, mut set_aside_total, mut coin_units) = match &before {
        Some(tip) => (
            tip.issued_units,
            tip.vault_units,
            tip.set_aside_units,
            tip.coin_units,
        ),
        None => (0, 0, 0, 0),
    };

    let mut changes = Changes::new();
    // (address, place of the transaction in the block) -> (received, sent)
    let mut address_txs: BTreeMap<(String, i64), (i64, i64)> = BTreeMap::new();
    let mut fee_total = 0i64;
    let mut claimed = 0i64;

    for (position, transaction) in block.transactions.iter().enumerate() {
        let position = position as i64;
        let is_reward = position == 0;
        if is_reward && !transaction.inputs.is_empty() {
            bail!("the reward transaction of block #{height} spends coins");
        }

        let mut input_units = 0i64;
        for (place, input) in transaction.inputs.iter().enumerate() {
            let coin = tx
                .prepare_cached(
                    "SELECT address, amount_units, set_aside_units FROM outputs
                     WHERE tx_id = ?1 AND idx = ?2 AND spent_height IS NULL AND gone_height IS NULL",
                )?
                .query_row(params![input.source_tx_id, input.output_index], |row| {
                    Ok(Coin { address: row.get(0)?, amount: row.get(1)?, set_aside: row.get(2)? })
                })
                .optional()?;
            let Some(coin) = coin else {
                bail!(
                    "transfer {} in block #{height} spends coin {}_{}, which the index does not hold as unspent",
                    transaction.id,
                    input.source_tx_id,
                    input.output_index
                );
            };
            // Spending a coin spends its amount and whatever a sweep has set
            // aside on it, together. A transfer states that figure for each
            // coin, and a node takes no transfer that states another.
            let worth = coin.amount + coin.set_aside;
            if input.amount_units != worth {
                bail!(
                    "transfer {} in block #{height} states {} CVN for a coin the index holds at {} CVN",
                    transaction.id,
                    cvn(input.amount_units),
                    cvn(worth)
                );
            }
            tx.prepare_cached(
                "UPDATE outputs SET spent_tx = ?1, spent_input = ?2, spent_height = ?3 WHERE tx_id = ?4 AND idx = ?5",
            )?
            .execute(params![transaction.id, place as i64, height, input.source_tx_id, input.output_index])
.map_err(anyhow::Error::from)
.and_then(|changed| exactly_one(changed, "a coin being spent"))?;
            input_units += worth;
            coin_units -= coin.amount;
            set_aside_total -= coin.set_aside;
            let change = changes.entry(coin.address.clone()).or_default();
            change.balance -= worth;
            change.set_aside -= coin.set_aside;
            change.coins -= 1;
            address_txs.entry((coin.address, position)).or_default().1 += worth;
        }

        let mut output_units = 0i64;
        for (idx, output) in transaction.outputs.iter().enumerate() {
            let address = output.recipient.trim();
            let amount = output.amount_units;
            if !(0..=MOST_UNITS).contains(&amount) {
                bail!(
                    "transaction {} in block #{height} pays an amount no coin can have",
                    transaction.id
                );
            }
            output_units += amount;
            // The first block of all pays nobody: its one output is made out
            // to "NOBODY" for nought, and is not a coin.
            if height == 0 {
                continue;
            }
            tx.prepare_cached(
                "INSERT INTO outputs (tx_id, idx, address, made_units, height, amount_units, set_aside_units, age)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?4, 0, ?5)",
            )?
            .execute(params![transaction.id, idx as i64, address, amount, height])
            .with_context(|| format!("coin {}_{idx} in block #{height} could not be stored", transaction.id))?;
            coin_units += amount;
            let change = changes.entry(address.to_string()).or_default();
            change.balance += amount;
            change.coins += 1;
            address_txs
                .entry((address.to_string(), position))
                .or_default()
                .0 += amount;
        }

        let fee = if is_reward {
            0
        } else {
            input_units - output_units
        };
        if is_reward {
            claimed = output_units;
        } else {
            if fee < 0 {
                bail!(
                    "transfer {} in block #{height} pays out more than it spends",
                    transaction.id
                );
            }
            if fee != transaction.fee_units {
                bail!(
                    "transfer {} in block #{height} states a fee of {} CVN but leaves {} CVN",
                    transaction.id,
                    cvn(transaction.fee_units),
                    cvn(fee)
                );
            }
        }
        fee_total += fee;

        tx.prepare_cached(
            "INSERT INTO txs (id, height, position, time, is_reward, signer, fee_units, input_units, output_units,
                              input_count, output_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?
        .execute(params![
            transaction.id,
            height,
            position,
            transaction.timestamp,
            is_reward,
            transaction.witness.trim(),
            fee,
            input_units,
            output_units,
            transaction.inputs.len() as i64,
            // The first block's one output pays nobody and is not a coin.
            if height == 0 { 0 } else { transaction.outputs.len() as i64 }
        ])
        .with_context(|| format!("transaction {} in block #{height} could not be stored", transaction.id))?;
    }

    // Where the block's units come from and go to, in the node's order: the
    // vault's payout is worked out from the vault as it stood after the
    // block before and taken out; then what this block's sweep found
    // unclaimed, and whatever the miner did not take, are put in.
    let reward = rules.reward_units_at(height);
    let vault_payout = if height >= 1 {
        rules.vault_payout_units(vault_before)
    } else {
        0
    };
    let allowance = reward + vault_payout + fee_total;
    let unclaimed = if height >= 1 { allowance - claimed } else { 0 };
    if unclaimed < 0 {
        bail!(
            "block #{height} pays its miner {} CVN, more than the {} CVN it may",
            cvn(claimed),
            cvn(allowance)
        );
    }
    let swept = apply_sweep(tx, rules, height, &mut changes)?;
    coin_units += swept.coin_units_change;
    set_aside_total += swept.set_aside_new - swept.to_vault;

    let vault_after = vault_before - vault_payout + swept.to_vault + unclaimed;
    let issued_after = issued_before + reward;
    if issued_after != coin_units + set_aside_total + vault_after {
        bail!(
            "after block #{height} the figures do not add up: {} CVN issued, but {} CVN in coins, {} CVN set aside and {} CVN in the vault",
            cvn(issued_after),
            cvn(coin_units),
            cvn(set_aside_total),
            cvn(vault_after)
        );
    }

    let miner = block.transactions[0].witness.trim();
    if height >= 1 {
        changes.entry(miner.to_string()).or_default().mined += 1;
    }
    tx.prepare_cached(
        "INSERT INTO blocks (height, hash, prev_hash, time, version, difficulty, nonce, statement, miner, tx_count,
                             reward_units, vault_payout_units, fee_units, claimed_units, unclaimed_units,
                             swept_to_vault_units, set_aside_new_units, issued_units, vault_units, set_aside_units, coin_units)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
    )?
    .execute(params![
        height,
        block.hash,
        block.prev_hash,
        block.timestamp,
        block.version,
        block.difficulty,
        block.nonce,
        block.statement,
        miner,
        block.transactions.len() as i64,
        reward,
        vault_payout,
        fee_total,
        claimed,
        unclaimed,
        swept.to_vault,
        swept.set_aside_new,
        issued_after,
        vault_after,
        set_aside_total,
        coin_units
    ])
    .with_context(|| format!("block #{height} could not be stored"))?;

    let mut insert = tx.prepare_cached(
        "INSERT INTO address_txs (address, seq, tx_id, received_units, sent_units) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for ((address, position), (received, sent)) in &address_txs {
        let id = &block.transactions[*position as usize].id;
        insert.execute(params![
            address,
            height * SEQ_PER_BLOCK + position,
            id,
            received,
            sent
        ])?;
        changes.entry(address.clone()).or_default().txs += 1;
    }
    write_changes(tx, &changes)
}

/// What a block's sweep did, in total.
#[derive(Default)]
struct Swept {
    /// Fifths set aside one interval ago and not taken back: the vault's now.
    to_vault: i64,
    /// What this sweep set aside on coins, for their owners.
    set_aside_new: i64,
    /// The change in the total of coin amounts (never above nought).
    coin_units_change: i64,
}

/// Sweeps every coin that reaches the sweep age at this block, as the node
/// does at the end of the block (`applySweep` in the node's `sweep.go`).
///
/// A coin is due when its age is exactly one interval back: it was made by
/// that block, or last swept by it. What was set aside on it then goes to
/// the vault. A fifth of its amount is set aside now, or all of it if it is
/// too small to lose a fifth. A coin that was set aside whole one interval
/// ago, and that nobody came for, is gone.
fn apply_sweep(
    tx: &Transaction,
    rules: &Rules,
    height: i64,
    changes: &mut Changes,
) -> Result<Swept> {
    let mut swept = Swept::default();
    let born_at = height - rules.sweep_interval_blocks;
    if !rules.sweeps() || born_at < 1 {
        return Ok(swept);
    }
    let due: Vec<(String, i64, String, i64, i64)> = tx
        .prepare_cached(
            "SELECT tx_id, idx, address, amount_units, set_aside_units FROM outputs
             WHERE age = ?1 AND spent_height IS NULL AND gone_height IS NULL
             ORDER BY tx_id, idx",
        )?
        .query_map(params![born_at], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;

    for (seq, (tx_id, idx, address, amount, set_aside_before)) in due.into_iter().enumerate() {
        let expired = set_aside_before;
        let (set_aside_now, kept) = rules.sweep_amounts(amount);
        if expired == 0 && set_aside_now == 0 {
            bail!("coin {tx_id}_{idx} is held as worth nothing, which cannot be");
        }
        let stays = kept > 0 || set_aside_now > 0;
        tx.prepare_cached(
            "INSERT INTO sweeps (height, seq, tx_id, idx, before_amount_units, before_set_aside_units, before_age, stays)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .execute(params![height, seq as i64, tx_id, idx, amount, set_aside_before, born_at, stays])?;
        if stays {
            tx.prepare_cached(
                "UPDATE outputs SET amount_units = ?1, set_aside_units = ?2, age = ?3 WHERE tx_id = ?4 AND idx = ?5",
            )?
            .execute(params![kept, set_aside_now, height, tx_id, idx])
.map_err(anyhow::Error::from)
.and_then(|changed| exactly_one(changed, "a coin being swept"))?;
        } else {
            tx.prepare_cached(
                "UPDATE outputs SET amount_units = 0, set_aside_units = 0, gone_height = ?1 WHERE tx_id = ?2 AND idx = ?3",
            )?
            .execute(params![height, tx_id, idx])
.map_err(anyhow::Error::from)
.and_then(|changed| exactly_one(changed, "a coin taken by a sweep"))?;
        }
        swept.to_vault += expired;
        swept.set_aside_new += set_aside_now;
        swept.coin_units_change += kept - amount;
        let change = changes.entry(address).or_default();
        change.balance -= expired;
        change.set_aside += set_aside_now - expired;
        change.to_vault += expired;
        if !stays {
            change.coins -= 1;
        }
    }
    Ok(swept)
}

/// A coin that a block's sweep touched: how it stood before the sweep, from
/// the sweep's record, and what is set aside on it now.
struct SweptCoin {
    tx_id: String,
    idx: i64,
    amount: i64,
    set_aside: i64,
    age: i64,
    stays: bool,
    address: String,
    set_aside_now: i64,
}

/// Takes the newest block out of the index, leaving it exactly as it was
/// before that block went in. `height` must be the newest height held.
fn undo_block(tx: &Transaction, height: i64) -> Result<()> {
    let mut changes = Changes::new();

    // The sweep came last when the block went in, so it is put back first.
    let swept: Vec<SweptCoin> = tx
        .prepare_cached(
            "SELECT s.tx_id, s.idx, s.before_amount_units, s.before_set_aside_units, s.before_age, s.stays,
                    o.address, o.set_aside_units
             FROM sweeps s JOIN outputs o ON o.tx_id = s.tx_id AND o.idx = s.idx
             WHERE s.height = ?1 ORDER BY s.seq DESC",
        )?
        .query_map(params![height], |row| {
            Ok(SweptCoin {
                tx_id: row.get(0)?,
                idx: row.get(1)?,
                amount: row.get(2)?,
                set_aside: row.get(3)?,
                age: row.get(4)?,
                stays: row.get(5)?,
                address: row.get(6)?,
                set_aside_now: row.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let recorded: i64 = tx.query_row(
        "SELECT COUNT(*) FROM sweeps WHERE height = ?1",
        params![height],
        |row| row.get(0),
    )?;
    if recorded != swept.len() as i64 {
        bail!(
            "the record of the sweep of block #{height} names a coin the index no longer holds: the index is damaged"
        );
    }
    for coin in swept {
        tx.prepare_cached(
            "UPDATE outputs SET amount_units = ?1, set_aside_units = ?2, age = ?3, gone_height = NULL
             WHERE tx_id = ?4 AND idx = ?5",
        )?
        .execute(params![coin.amount, coin.set_aside, coin.age, coin.tx_id, coin.idx])
.map_err(anyhow::Error::from)
.and_then(|changed| exactly_one(changed, "a coin a sweep is put back on"))?;
        // What had been set aside on the coin before went to the vault at
        // this sweep. It is the owner's again.
        let change = changes.entry(coin.address).or_default();
        change.balance += coin.set_aside;
        change.set_aside += coin.set_aside - coin.set_aside_now;
        change.to_vault -= coin.set_aside;
        if !coin.stays {
            change.coins += 1;
        }
    }
    tx.execute("DELETE FROM sweeps WHERE height = ?1", params![height])?;

    // Then the transactions, last first: the coins each made are taken
    // away, and the coins each spent are given back as they were.
    let transactions: Vec<String> = tx
        .prepare_cached("SELECT id FROM txs WHERE height = ?1 ORDER BY position DESC")?
        .query_map(params![height], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in &transactions {
        // (owner, amount, set aside, whether it is still an unspent coin)
        let made: Vec<(String, i64, i64, bool)> = tx
            .prepare_cached(
                "SELECT address, amount_units, set_aside_units, spent_height IS NULL AND gone_height IS NULL
                 FROM outputs WHERE tx_id = ?1",
            )?
            .query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (address, amount, set_aside, unspent) in made {
            if !unspent {
                bail!(
                    "a coin of transaction {id} in block #{height} is spent by something still in the index: the index is damaged"
                );
            }
            let change = changes.entry(address).or_default();
            change.balance -= amount + set_aside;
            change.set_aside -= set_aside;
            change.coins -= 1;
        }
        tx.prepare_cached("DELETE FROM outputs WHERE tx_id = ?1")?
            .execute(params![id])?;

        let spent: Vec<(String, i64, i64)> = tx
            .prepare_cached(
                "SELECT address, amount_units, set_aside_units FROM outputs WHERE spent_tx = ?1",
            )?
            .query_map(params![id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (address, amount, set_aside) in spent {
            let change = changes.entry(address).or_default();
            change.balance += amount + set_aside;
            change.set_aside += set_aside;
            change.coins += 1;
        }
        tx.prepare_cached(
            "UPDATE outputs SET spent_tx = NULL, spent_input = NULL, spent_height = NULL WHERE spent_tx = ?1",
        )?
        .execute(params![id])?;
    }

    let (first, last) = (
        height * SEQ_PER_BLOCK,
        height * SEQ_PER_BLOCK + SEQ_PER_BLOCK - 1,
    );
    let listed: Vec<(String, i64)> = tx
        .prepare_cached("SELECT address, COUNT(*) FROM address_txs WHERE seq BETWEEN ?1 AND ?2 GROUP BY address")?
        .query_map(params![first, last], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (address, count) in listed {
        changes.entry(address).or_default().txs -= count;
    }
    tx.execute(
        "DELETE FROM address_txs WHERE seq BETWEEN ?1 AND ?2",
        params![first, last],
    )?;
    tx.execute("DELETE FROM txs WHERE height = ?1", params![height])?;

    let miner: String = tx
        .query_row(
            "SELECT miner FROM blocks WHERE height = ?1",
            params![height],
            |row| row.get(0),
        )
        .with_context(|| format!("block #{height} is not in the index"))?;
    if height >= 1 {
        changes.entry(miner).or_default().mined -= 1;
    }
    tx.execute("DELETE FROM blocks WHERE height = ?1", params![height])?;
    write_changes(tx, &changes)
}

/// Counts everything again from the coins themselves and returns every
/// place where the running figures differ.
pub fn recount(conn: &Connection) -> Result<Vec<String>> {
    let mut differences = Vec::new();

    // address -> (balance, set aside, coins, transactions, mined)
    let mut counted: BTreeMap<String, (i64, i64, i64, i64, i64)> = BTreeMap::new();
    let (mut coin_units, mut set_aside_units) = (0i64, 0i64);
    let mut coins = conn.prepare(
        "SELECT address, amount_units, set_aside_units FROM outputs WHERE spent_height IS NULL AND gone_height IS NULL",
    )?;
    let mut rows = coins.query([])?;
    while let Some(row) = rows.next()? {
        let (address, amount, set_aside): (String, i64, i64) =
            (row.get(0)?, row.get(1)?, row.get(2)?);
        coin_units += amount;
        set_aside_units += set_aside;
        let entry = counted.entry(address).or_default();
        entry.0 += amount + set_aside;
        entry.1 += set_aside;
        entry.2 += 1;
    }
    let mut listed = conn.prepare("SELECT address, COUNT(*) FROM address_txs GROUP BY address")?;
    let mut rows = listed.query([])?;
    while let Some(row) = rows.next()? {
        counted.entry(row.get(0)?).or_default().3 = row.get(1)?;
    }
    let mut mined =
        conn.prepare("SELECT miner, COUNT(*) FROM blocks WHERE height >= 1 GROUP BY miner")?;
    let mut rows = mined.query([])?;
    while let Some(row) = rows.next()? {
        counted.entry(row.get(0)?).or_default().4 = row.get(1)?;
    }

    let mut running: BTreeMap<String, (i64, i64, i64, i64, i64)> = BTreeMap::new();
    let mut kept =
        conn.prepare("SELECT address, balance_units, set_aside_units, coin_count, tx_count, mined_blocks FROM addresses")?;
    let mut rows = kept.query([])?;
    while let Some(row) = rows.next()? {
        running.insert(
            row.get(0)?,
            (
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ),
        );
    }
    // An address whose coins all went to the vault keeps a row, for the
    // record of what was taken, with nothing else in it.
    running.retain(|_, figures| *figures != (0, 0, 0, 0, 0));
    counted.retain(|_, figures| *figures != (0, 0, 0, 0, 0));
    if counted != running {
        for (address, figures) in &counted {
            if running.get(address) != Some(figures) {
                differences.push(format!(
                    "address {address}: counted {figures:?} (balance, set aside, coins, transactions, mined) but the running figures are {:?}",
                    running.get(address)
                ));
            }
        }
        for address in running.keys() {
            if !counted.contains_key(address) {
                differences.push(format!(
                    "address {address} has running figures and nothing behind them"
                ));
            }
        }
    }

    match tip_of(conn)? {
        Some(tip) => {
            if tip.coin_units != coin_units {
                differences.push(format!(
                    "coins add up to {coin_units} units but the newest block says {}",
                    tip.coin_units
                ));
            }
            if tip.set_aside_units != set_aside_units {
                differences.push(format!(
                    "what is set aside adds up to {set_aside_units} units but the newest block says {}",
                    tip.set_aside_units
                ));
            }
            if tip.issued_units != coin_units + set_aside_units + tip.vault_units {
                differences.push("what has been issued is not the coins, what is set aside and the vault together".to_string());
            }
        }
        None => {
            if coin_units != 0 || !counted.is_empty() {
                differences.push("the index holds coins and no blocks".to_string());
            }
        }
    }
    Ok(differences)
}
