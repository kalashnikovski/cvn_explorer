//! WHAT THE EXPLORER ASKS A NODE
//!
//! The explorer reads five of the answers a node already gives over HTTP and
//! asks for nothing new:
//!
//!   `/tip`                     height and identifier of the newest block
//!   `/blockhash?height=N`      the identifier of the block at a height
//!   `/blocks/batch?start=N`    whole blocks from a height, up to 512
//!   `/block`                   the newest block, the vault, what is set aside
//!   `/addresses`               every address that holds coins
//!
//! The first three are what it follows the chain with. The last two are
//! only used to check its own counting against the node's.
//!
//! Every request is a plain GET. The explorer never sends a transfer.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer};

/// A block as a node hands it out.
///
/// Every field here is one the node always writes. If one is missing the
/// answer is refused: a figure read as nought because its name had changed
/// would be stored and shown as if it were right.
#[derive(Clone, Debug, Deserialize)]
pub struct Block {
    pub version: i64,
    #[serde(rename = "current_height")]
    pub height: i64,
    pub timestamp: i64,
    #[serde(deserialize_with = "nothing_is_empty")]
    pub transactions: Vec<Transaction>,
    pub prev_hash: String,
    #[serde(rename = "block_hash")]
    pub hash: String,
    pub difficulty: i64,
    pub nonce: i64,
    /// The statement written into the first block. Empty in every other.
    #[serde(rename = "guard_matrix")]
    pub statement: String,
}

/// A transaction as a node hands it out. The first in a block is its reward.
#[derive(Clone, Debug, Deserialize)]
pub struct Transaction {
    #[serde(rename = "tx_id")]
    pub id: String,
    #[serde(deserialize_with = "nothing_is_empty")]
    pub inputs: Vec<Input>,
    #[serde(deserialize_with = "nothing_is_empty")]
    pub outputs: Vec<Output>,
    pub timestamp: i64,
    /// The fee, in units. The node's own name for the field.
    #[serde(rename = "free_will_offering")]
    pub fee_units: i64,
    /// On a reward: the address that mined the block. On a transfer: the
    /// address that signed it.
    pub witness: String,
}

/// A coin a transfer spends.
#[derive(Clone, Debug, Deserialize)]
pub struct Input {
    pub source_tx_id: String,
    pub output_index: i64,
    /// What the sender signed for as the coin's worth: its amount and anything
    /// set aside on it. The node leaves the field out only when it is nought,
    /// which no transfer in a block can state.
    #[serde(default)]
    pub amount_units: i64,
}

/// A coin a transaction makes.
#[derive(Clone, Debug, Deserialize)]
pub struct Output {
    pub recipient: String,
    #[serde(rename = "amount")]
    pub amount_units: i64,
}

/// The newest block of a node, without its transactions.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Tip {
    #[serde(rename = "current_height")]
    pub height: i64,
    #[serde(rename = "block_hash")]
    pub hash: String,
    pub timestamp: i64,
}

/// A node's own figures at its newest block.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NodeFigures {
    #[serde(rename = "current_height")]
    pub height: i64,
    #[serde(rename = "block_hash")]
    pub hash: String,
    pub vault_units: i64,
    /// What sweeps have set aside on coins, by the node's count.
    #[serde(rename = "held_units")]
    pub set_aside_units: i64,
}

#[derive(Deserialize)]
struct BlockHashAnswer {
    hash: String,
}

/// The node writes a list with nothing in it as `null`. That is read as an
/// empty list.
fn nothing_is_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// A node the explorer can follow. The program asks a real one over HTTP;
/// the tests use one that lives in memory and can be told to replace blocks.
pub trait Node {
    /// The node's newest block.
    fn tip(&self) -> Result<Tip>;
    /// The identifier of the node's block at a height, if it has one there.
    fn block_hash(&self, height: i64) -> Result<Option<String>>;
    /// Whole blocks from a height on, in order. Empty if there are none.
    fn blocks_from(&self, start: i64) -> Result<Vec<Block>>;
    /// The node's own vault and set-aside figures at its newest block.
    fn figures(&self) -> Result<NodeFigures>;
    /// Every address that holds coins, with its balance in CVN.
    fn balances(&self) -> Result<BTreeMap<String, f64>>;
}

/// A node reached over HTTP or HTTPS.
pub struct HttpNode {
    base: String,
    agent: ureq::Agent,
}

/// The most the explorer will read in one answer. A node stops adding
/// blocks to a batch once it reaches 4 MB, so the largest honest answer is
/// a little over that. Anything far larger is not read.
const LARGEST_ANSWER_BYTES: u64 = 64 * 1024 * 1024;

impl HttpNode {
    /// `address` is where the node answers, such as `http://127.0.0.1:18081`.
    pub fn new(address: &str) -> Result<HttpNode> {
        let base = address.trim().trim_end_matches('/').to_string();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            bail!("the node's address must start with http:// or https://");
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .user_agent("cvn_explorer")
            .build()
            .into();
        Ok(HttpNode { base, agent })
    }

    /// Asks the node for one answer. `Ok(None)` means the node said it has
    /// nothing at that address (404).
    fn ask<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<Option<T>> {
        let mut answer = self
            .agent
            .get(&format!("{}{}", self.base, path))
            .call()
            .with_context(|| format!("the node did not answer {path}"))?;
        let status = answer.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            bail!("the node answered {path} with status {status}");
        }
        let value = answer
            .body_mut()
            .with_config()
            .limit(LARGEST_ANSWER_BYTES)
            .read_json::<T>()
            .with_context(|| format!("the node's answer to {path} could not be read"))?;
        Ok(Some(value))
    }

    fn must<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.ask(path)?
            .with_context(|| format!("the node has nothing at {path}"))
    }
}

impl Node for HttpNode {
    fn tip(&self) -> Result<Tip> {
        self.must("/tip")
    }

    fn block_hash(&self, height: i64) -> Result<Option<String>> {
        let answer: Option<BlockHashAnswer> = self.ask(&format!("/blockhash?height={height}"))?;
        Ok(answer.map(|a| a.hash))
    }

    fn blocks_from(&self, start: i64) -> Result<Vec<Block>> {
        let blocks: Option<Vec<Block>> = self.must(&format!("/blocks/batch?start={start}"))?;
        Ok(blocks.unwrap_or_default())
    }

    fn figures(&self) -> Result<NodeFigures> {
        self.must("/block")
    }

    fn balances(&self) -> Result<BTreeMap<String, f64>> {
        let balances: Option<BTreeMap<String, f64>> = self.must("/addresses")?;
        Ok(balances.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_read_as_the_node_writes_it() {
        let text = r#"{"version":1,"current_height":22,"timestamp":1794615756,
            "transactions":[
              {"version":1,"tx_id":"TX_COINBASE_H22_aa","inputs":[],
               "outputs":[{"recipient":"CVN_22","amount":5000100000}],
               "signature":"NO_SIGNATURE_BLOCK_REWARD","public_key":"NO_KEY_BLOCK_REWARD",
               "timestamp":1794615756,"free_will_offering":0,"data_size_kb":0,"witness":"CVN_22"},
              {"version":1,"tx_id":"TX_eb","inputs":[{"source_tx_id":"TX_COINBASE_H1_36","output_index":0,"signature":"","amount_units":5000000000}],
               "outputs":[{"recipient":"CVN_96","amount":2000000000},{"recipient":"CVN_55","amount":2999900000}],
               "signature":"s","public_key":"k","timestamp":1794615750,"free_will_offering":100000,"data_size_kb":0,"witness":"CVN_55"}],
            "prev_hash":"00aa","block_hash":"00bb","difficulty":4096,"nonce":7,"guard_matrix":"",
            "uncle_hash":"00","uncle_miner":"NONE"}"#;
        let block: Block = serde_json::from_str(text).unwrap();
        assert_eq!(block.height, 22);
        assert_eq!(block.hash, "00bb");
        assert_eq!(block.transactions.len(), 2);
        assert_eq!(block.transactions[0].witness, "CVN_22");
        assert_eq!(block.transactions[1].fee_units, 100_000);
        assert_eq!(block.transactions[1].inputs[0].amount_units, 5_000_000_000);
        assert_eq!(block.transactions[1].outputs[1].amount_units, 2_999_900_000);
    }

    #[test]
    fn a_list_the_node_writes_as_null_is_read_as_empty() {
        let text = r#"{"version":1,"current_height":3,"timestamp":1,"transactions":[
            {"tx_id":"T","inputs":null,"outputs":null,"timestamp":1,"free_will_offering":0,"witness":"CVN_w"}],
            "prev_hash":"a","block_hash":"b","difficulty":9,"nonce":0,"guard_matrix":""}"#;
        let block: Block = serde_json::from_str(text).unwrap();
        assert!(block.transactions[0].inputs.is_empty());
        assert!(block.transactions[0].outputs.is_empty());
        let none: Option<Vec<Block>> = serde_json::from_str("null").unwrap();
        assert!(none.is_none());
    }

    #[test]
    fn a_block_with_a_field_missing_is_refused_not_read_as_nought() {
        let whole = r#"{"version":1,"current_height":3,"timestamp":1,"transactions":[],
            "prev_hash":"a","block_hash":"b","difficulty":9,"nonce":0,"guard_matrix":""}"#;
        assert!(serde_json::from_str::<Block>(whole).is_ok());
        for field in [
            "difficulty",
            "timestamp",
            "transactions",
            "block_hash",
            "prev_hash",
            "current_height",
        ] {
            let without = whole.replace(&format!("\"{field}\""), "\"renamed\"");
            assert!(
                serde_json::from_str::<Block>(&without).is_err(),
                "a block without {field} was read"
            );
        }
        let figures = r#"{"current_height":3,"block_hash":"b","vault_units":5}"#;
        assert!(
            serde_json::from_str::<NodeFigures>(figures).is_err(),
            "figures without held_units were read"
        );
    }
}
