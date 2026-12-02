//! FOLLOWING A NODE
//!
//! Every few seconds the explorer asks its node for its newest block. If
//! the node has blocks the index lacks, they are fetched in batches and put
//! in.
//!
//! A node may replace some of its own newest blocks with a competing branch
//! that has more work behind it, up to 100 of them. When that happens the
//! index holds blocks that are no longer part of the node's chain. So before
//! fetching, the explorer makes sure the node still has the index's newest
//! block. If it does not, the explorer walks down, one height at a time,
//! asking the node for the identifier of its block there, until it finds a
//! height where the two agree. Everything above that is taken out of the
//! index and the node's blocks are put in, in one step.
//!
//! The explorer follows its node however deep the change. A node will not
//! replace more than 100 of its own blocks, so a deeper change means the
//! node was re-synced by hand or the explorer was pointed at another node,
//! and it is said in the log. The one thing it will not do by itself is
//! follow a node whose first block differs from the index's: that is
//! another network, or a network that was started again, and the index has
//! to be deleted by a person.

use anyhow::{Context, Result, bail};

use crate::index::Index;
use crate::node::{Block, Node};

/// What one look at the node came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Synced {
    /// The index already held the node's newest block.
    InStep { height: i64 },
    /// The node is behind the index on the same chain. Nothing was changed.
    NodeBehind { node_height: i64, index_height: i64 },
    /// Blocks were put in, and perhaps some taken out first.
    Changed {
        removed: i64,
        added: i64,
        height: i64,
    },
}

/// How many blocks go in before the index is saved and a line is logged,
/// while catching up.
const BLOCKS_PER_STEP: usize = 512;

/// Brings the index in step with the node. It returns once the index holds
/// the node's newest block, or with the first thing that went wrong.
///
/// Blocks go in a batch at a time, and a batch goes in whole or not at all.
/// So after a failure the index stands where it stood before the batch that
/// failed: if that was the batch that also took replaced blocks out, they
/// are still in, and the index is exactly as it was.
///
/// `progress` is handed the index after each batch has gone in, with the
/// node's newest height.
pub fn sync_once(
    index: &mut Index,
    node: &dyn Node,
    progress: &mut dyn FnMut(&Index, i64),
) -> Result<Synced> {
    let node_tip = node
        .tip()
        .context("the node did not say what its newest block is")?;
    let ours = index.tip()?;

    // The last height at which the index and the node hold the same block.
    let mut agreed = -1;
    if let Some(ours) = &ours {
        if ours.height == node_tip.height && ours.hash == node_tip.hash {
            return Ok(Synced::InStep {
                height: ours.height,
            });
        }
        agreed = last_agreed_height(index, node, ours.height.min(node_tip.height))?;
        if agreed < 0 {
            bail!(
                "the node's first block is not the index's first block. The node is on another network, or its network was started again. To follow it, stop the explorer, delete the index file and start it again"
            );
        }
        if agreed == node_tip.height && ours.height > node_tip.height {
            // Every block the node has is in the index, and the index has
            // more. The node is catching up; its blocks have not changed.
            return Ok(Synced::NodeBehind {
                node_height: node_tip.height,
                index_height: ours.height,
            });
        }
    }

    let removed = ours.as_ref().map(|ours| ours.height - agreed).unwrap_or(0);
    if removed > index.rules().reorg_limit_blocks {
        eprintln!(
            "NOTE: the node's chain differs from the index in its last {removed} blocks. A node does not replace more than {} of its own blocks, so this node was re-synced or the explorer was pointed at another one. The index follows it.",
            index.rules().reorg_limit_blocks
        );
    }

    let mut added = 0i64;
    let mut keep_through = agreed;
    loop {
        let batch = node.blocks_from(keep_through + 1).with_context(|| {
            format!(
                "the node did not hand out blocks from #{}",
                keep_through + 1
            )
        })?;
        if batch.is_empty() {
            break;
        }
        check_batch(&batch, keep_through + 1)?;
        if keep_through < 0 {
            check_network(&batch[0], &index.rules().network)?;
        }
        for step in batch.chunks(BLOCKS_PER_STEP) {
            // The first step also takes out the blocks the node replaced.
            index.replace(keep_through, step)?;
            keep_through += step.len() as i64;
            added += step.len() as i64;
            progress(index, node_tip.height);
        }
        if keep_through >= node_tip.height {
            break;
        }
    }

    let height = index.tip()?.map(|tip| tip.height).unwrap_or(-1);
    if added == 0 && removed == 0 {
        // The node named a newer block and then handed none out. It will be
        // asked again at the next look.
        return Ok(Synced::InStep { height });
    }
    if added == 0 {
        bail!(
            "the node replaced blocks above #{agreed} and handed out none in their place; the index is left as it was"
        );
    }
    Ok(Synced::Changed {
        removed,
        added,
        height,
    })
}

/// The first block of a network says which network it is. A node on
/// another network is not read from at all: nothing of it is stored.
fn check_network(first: &Block, network: &str) -> Result<()> {
    if first.height == 0 && !first.statement.contains(&format!("| network {network} |")) {
        bail!(
            "the node's first block does not say it is the {network} network. Start the explorer with the --network its node is on"
        );
    }
    Ok(())
}

/// Whether the node and the index hold the same block at a height.
fn agree_at(index: &Index, node: &dyn Node, height: i64) -> Result<bool> {
    let ours = index.hash_at(height)?;
    let theirs = node
        .block_hash(height)
        .with_context(|| format!("the node did not say which block it has at #{height}"))?;
    Ok(ours.is_some() && ours == theirs)
}

/// The highest height, at or below `from`, at which the node's block and
/// the index's block are the same one. -1 if they differ even at the first
/// block.
///
/// Two chains that hold the same block at a height hold the same blocks
/// everywhere below it. So the search steps down by 1, 2, 4, 8 and so on
/// until it finds a height where they agree, and then halves the gap
/// between that height and the lowest one known to differ. A replacement of
/// one or two blocks, the usual case, costs two or three questions; one of
/// a hundred costs about fifteen; and a node re-synced onto a branch that
/// parted a million blocks ago costs about forty, not a million.
fn last_agreed_height(index: &Index, node: &dyn Node, from: i64) -> Result<i64> {
    if from < 0 {
        return Ok(-1);
    }
    if agree_at(index, node, from)? {
        return Ok(from);
    }
    // `differ` is the lowest height known to differ; `agree` will be a
    // height known to agree, or -1 if none is.
    let mut differ = from;
    let mut agree = -1;
    let mut step = 1;
    while differ > 0 {
        let height = (differ - step).max(0);
        if agree_at(index, node, height)? {
            agree = height;
            break;
        }
        differ = height;
        step *= 2;
    }
    while differ - agree > 1 {
        let middle = agree + (differ - agree) / 2;
        if agree_at(index, node, middle)? {
            agree = middle;
        } else {
            differ = middle;
        }
    }
    Ok(agree)
}

/// A batch must be the blocks asked for: in order, from the height asked,
/// each built on the one before.
fn check_batch(batch: &[Block], start: i64) -> Result<()> {
    for (place, block) in batch.iter().enumerate() {
        if block.height != start + place as i64 {
            bail!(
                "the node was asked for blocks from #{start} and handed out #{} in place {place}",
                block.height
            );
        }
        if place > 0 && block.prev_hash != batch[place - 1].hash {
            bail!(
                "the node handed out block #{} that is not built on the one before it",
                block.height
            );
        }
    }
    Ok(())
}
