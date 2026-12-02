//! What the tests share: the chain the Go node wrote, a node that lives in
//! memory and can be told to replace its blocks, and a way to make blocks.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use anyhow::Result;
use cvn_explorer::index::Index;
use cvn_explorer::node::{Block, Input, Node, NodeFigures, Output, Tip, Transaction};
use cvn_explorer::rules::Rules;
use rusqlite::types::ValueRef;
use serde::Deserialize;

// ---------------------------------------------------------------------------
// The chain the Go node wrote
// ---------------------------------------------------------------------------

/// A coin as the Go node held it after a block.
#[derive(Debug, Deserialize)]
pub struct GoCoin {
    pub key: String,
    pub amount_units: i64,
    pub recipient: String,
    pub age: i64,
    pub held_units: i64,
}

/// What the Go node held after a block.
#[derive(Debug, Deserialize)]
pub struct After {
    pub height: i64,
    pub tip_hash: String,
    pub vault_units: i64,
    pub set_aside_units: i64,
    pub balances: BTreeMap<String, i64>,
    pub coin_count: i64,
    pub coins_written: Vec<GoCoin>,
    pub coins_removed: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct GoBlock {
    pub note: String,
    pub block: Block,
    pub after: After,
}

#[derive(Debug, Deserialize)]
struct GoChainFile {
    economics: serde_json::Value,
    genesis: Block,
    after_genesis: After,
    blocks: Vec<GoBlock>,
}

/// One hundred blocks on a small economy, written by the Go node, with what
/// the node held after each. On this economy the reward halves every 30
/// blocks and ends after 90, a coin is swept after 25 blocks, and the vault
/// pays out a fiftieth of itself a block, so that everything which takes
/// years on the launch figures happens within the hundred blocks.
pub struct GoChain {
    pub rules: Rules,
    pub genesis: Block,
    pub after_genesis: After,
    pub blocks: Vec<GoBlock>,
}

impl GoChain {
    /// Every block from the first of all, in order.
    pub fn all_blocks(&self) -> Vec<Block> {
        let mut blocks = vec![self.genesis.clone()];
        blocks.extend(self.blocks.iter().map(|entry| entry.block.clone()));
        blocks
    }

    /// What the node held after the block at a height.
    pub fn after(&self, height: i64) -> &After {
        if height == 0 {
            &self.after_genesis
        } else {
            &self.blocks[height as usize - 1].after
        }
    }

    /// An index holding the whole chain.
    pub fn index(&self) -> Index {
        let mut index = Index::in_memory(self.rules.clone()).unwrap();
        index.append(&self.all_blocks()).unwrap();
        index
    }
}

pub fn go_chain() -> GoChain {
    let file: GoChainFile = serde_json::from_str(include_str!("../data/small_chain.json")).unwrap();
    let mut economics = file.economics;
    economics["network"] = "devnet".into();
    GoChain {
        rules: serde_json::from_value(economics).unwrap(),
        genesis: file.genesis,
        after_genesis: file.after_genesis,
        blocks: file.blocks,
    }
}

// ---------------------------------------------------------------------------
// Blocks made for a test
// ---------------------------------------------------------------------------

pub const ANNA: &str = "CVN_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const BEN: &str = "CVN_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub const CARA: &str = "CVN_cccccccccccccccccccccccccccccccccccccccccccccccc";
pub const DAN: &str = "CVN_dddddddddddddddddddddddddddddddddddddddddddddddd";

pub const FIFTY: i64 = 5_000_000_000;

pub fn first_block() -> Block {
    Block {
        version: 1,
        height: 0,
        timestamp: 1_800_000_000,
        transactions: vec![Transaction {
            id: "TX_GENESIS".to_string(),
            inputs: vec![],
            outputs: vec![Output {
                recipient: "NOBODY".to_string(),
                amount_units: 0,
            }],
            timestamp: 1_800_000_000,
            fee_units: 0,
            witness: "NOBODY".to_string(),
        }],
        prev_hash: "0".repeat(64),
        hash: format!("{:0>64}", "9e0"),
        difficulty: 2,
        nonce: 0,
        statement: "CVN genesis | network devnet | made for a test".to_string(),
    }
}

/// The identifier of the reward of a block made by `block_on`.
pub fn reward_id(branch: &str, height: i64) -> String {
    format!("TX_COINBASE_H{height}_{branch}")
}

/// A block on top of `parent`, mined by `miner`, whose reward pays `pays`.
/// `branch` goes into its identifier, so that two blocks made for the same
/// height on different branches are different blocks.
pub fn block_on(
    parent: &Block,
    branch: &str,
    miner: &str,
    pays: &[(&str, i64)],
    transfers: Vec<Transaction>,
) -> Block {
    let height = parent.height + 1;
    let timestamp = parent.timestamp + 45;
    let mut transactions = vec![Transaction {
        id: reward_id(branch, height),
        inputs: vec![],
        outputs: pays
            .iter()
            .map(|(address, units)| Output {
                recipient: address.to_string(),
                amount_units: *units,
            })
            .collect(),
        timestamp,
        fee_units: 0,
        witness: miner.to_string(),
    }];
    transactions.extend(transfers);
    Block {
        version: 1,
        height,
        timestamp,
        transactions,
        prev_hash: parent.hash.clone(),
        hash: format!("{:0>64}", format!("{branch}{height:x}")),
        difficulty: 1000 + height,
        nonce: height,
        statement: String::new(),
    }
}

/// A transfer that spends whole coins (transaction, output, worth) and
/// makes new ones (address, amount). What is left over is its fee.
pub fn transfer(
    id: &str,
    signer: &str,
    spends: &[(&str, i64, i64)],
    pays: &[(&str, i64)],
) -> Transaction {
    let spent: i64 = spends.iter().map(|spend| spend.2).sum();
    let paid: i64 = pays.iter().map(|pay| pay.1).sum();
    Transaction {
        id: id.to_string(),
        inputs: spends
            .iter()
            .map(|(source, index, units)| Input {
                source_tx_id: source.to_string(),
                output_index: *index,
                amount_units: *units,
            })
            .collect(),
        outputs: pays
            .iter()
            .map(|(address, units)| Output {
                recipient: address.to_string(),
                amount_units: *units,
            })
            .collect(),
        timestamp: 1_800_000_001,
        fee_units: spent - paid,
        witness: signer.to_string(),
    }
}

/// `count` more blocks on the end of a chain, each paying its whole reward
/// to `miner`.
pub fn grow(chain: &mut Vec<Block>, branch: &str, miner: &str, count: usize) {
    for _ in 0..count {
        let block = block_on(
            chain.last().unwrap(),
            branch,
            miner,
            &[(miner, FIFTY)],
            vec![],
        );
        chain.push(block);
    }
}

// ---------------------------------------------------------------------------
// A node that lives in memory
// ---------------------------------------------------------------------------

/// A node whose chain a test can replace at any moment.
pub struct MemoryNode {
    pub chain: RefCell<Vec<Block>>,
    /// The most blocks it hands out in one batch.
    pub batch: usize,
    /// If set, the node switches to this chain the next time it is asked
    /// for blocks, before it answers: a replacement that lands between two
    /// of the explorer's questions.
    pub switch_when_asked_for_blocks: RefCell<Option<Vec<Block>>>,
    pub questions: Cell<usize>,
    /// The vault and set-aside figures the node gives as its own. A test
    /// sets these to what a node would count, or to something else.
    pub own_figures: Cell<(i64, i64)>,
    /// A node that does not answer at all.
    pub silent: Cell<bool>,
}

impl MemoryNode {
    pub fn new(chain: Vec<Block>) -> MemoryNode {
        MemoryNode {
            chain: RefCell::new(chain),
            batch: 512,
            switch_when_asked_for_blocks: RefCell::new(None),
            questions: Cell::new(0),
            own_figures: Cell::new((0, 0)),
            silent: Cell::new(false),
        }
    }

    pub fn set_chain(&self, chain: Vec<Block>) {
        *self.chain.borrow_mut() = chain;
    }

    fn asked(&self) {
        self.questions.set(self.questions.get() + 1);
    }
}

impl Node for MemoryNode {
    fn tip(&self) -> Result<Tip> {
        self.asked();
        if self.silent.get() {
            anyhow::bail!("connection refused by 203.0.113.7:28081");
        }
        let chain = self.chain.borrow();
        let newest = chain.last().expect("a node always has its first block");
        Ok(Tip {
            height: newest.height,
            hash: newest.hash.clone(),
            timestamp: newest.timestamp,
        })
    }

    fn block_hash(&self, height: i64) -> Result<Option<String>> {
        self.asked();
        Ok(self
            .chain
            .borrow()
            .get(height as usize)
            .map(|block| block.hash.clone()))
    }

    fn blocks_from(&self, start: i64) -> Result<Vec<Block>> {
        self.asked();
        if let Some(other) = self.switch_when_asked_for_blocks.borrow_mut().take() {
            *self.chain.borrow_mut() = other;
        }
        Ok(self
            .chain
            .borrow()
            .iter()
            .skip(start as usize)
            .take(self.batch)
            .cloned()
            .collect())
    }

    fn figures(&self) -> Result<NodeFigures> {
        let tip = self.tip()?;
        let (vault_units, set_aside_units) = self.own_figures.get();
        Ok(NodeFigures {
            height: tip.height,
            hash: tip.hash,
            vault_units,
            set_aside_units,
        })
    }

    fn balances(&self) -> Result<BTreeMap<String, f64>> {
        Ok(BTreeMap::new())
    }
}

// ---------------------------------------------------------------------------
// Looking into an index
// ---------------------------------------------------------------------------

/// Every row of every table of an index, as text. Two indexes that hold the
/// same chain give the same text, whatever road each took to get there.
pub fn everything_in(index: &Index) -> Vec<String> {
    let mut lines = Vec::new();
    for (table, order) in [
        ("blocks", "height"),
        ("txs", "id"),
        ("outputs", "tx_id, idx"),
        ("sweeps", "height, seq"),
        ("address_txs", "address, seq"),
        ("addresses", "address"),
    ] {
        let mut statement = index
            .conn()
            .prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))
            .unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let mut line = format!("{table}:");
            for column in 0..columns {
                let cell = match row.get_ref(column).unwrap() {
                    ValueRef::Null => "-".to_string(),
                    ValueRef::Integer(value) => value.to_string(),
                    ValueRef::Real(value) => value.to_string(),
                    ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
                    ValueRef::Blob(_) => "(bytes)".to_string(),
                };
                line.push_str(&format!(" {cell}"));
            }
            lines.push(line);
        }
    }
    lines
}

/// The balance the index holds for an address. Nought if it knows none.
pub fn balance_of(index: &Index, address: &str) -> i64 {
    index
        .conn()
        .query_row(
            "SELECT balance_units FROM addresses WHERE address = ?1",
            [address],
            |row| row.get(0),
        )
        .unwrap_or(0)
}

pub fn height_of(index: &Index) -> i64 {
    index.tip().unwrap().map(|tip| tip.height).unwrap_or(-1)
}
