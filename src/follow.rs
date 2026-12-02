//! ONE LOOK AT THE NODE, AND WHAT IS SAID WHEN IT GOES WRONG
//!
//! Every few seconds the program takes one look at its node (`Follower::look`):
//! it brings the index in step, works the per-block answers out again, and
//! holds the index's own figures against the node's.
//!
//! The person who runs the explorer does not watch its log all day, and a
//! visitor never sees it. So anything that means the pages may be wrong or
//! old becomes a `Problem`: one plain sentence that is shown on every page
//! and in `/api/status` for as long as it lasts, with the full cause in the
//! log. A sentence that is shown never names a machine or quotes anything
//! from a block.
//!
//! Two problems do not go away by themselves and are kept until they are
//! disproved:
//!
//!   - the index's vault or set-aside figure differs from the node's at the
//!     same block. It is compared again at every new block, and only a
//!     comparison that agrees clears it;
//!   - after replaced blocks were taken out, counting every coin again does
//!     not give the running figures. Only building the index again clears
//!     that.

use anyhow::{Error, anyhow};

use crate::index::Index;
use crate::node::{Node, NodeFigures};
use crate::rules::cvn;
use crate::sync::{Synced, sync_once};
use crate::web::App;

/// Something that means the pages may be wrong or old.
#[derive(Debug)]
pub struct Problem {
    /// One sentence for visitors. Never names a machine.
    pub shown: String,
    /// Everything that is known, for the log.
    pub cause: Error,
}

impl Problem {
    fn new(shown: &str, cause: Error) -> Problem {
        Problem {
            shown: shown.to_string(),
            cause,
        }
    }
}

pub const NODE_SILENT: &str = "Its node is not answering.";
pub const BLOCKS_NOT_TAKEN: &str =
    "It could not take in its node's newest blocks. The reason is in the explorer's log.";
pub const FIGURES_NOT_WORKED_OUT: &str =
    "It could not work out its figures at the newest block. The reason is in the explorer's log.";
pub const DOES_NOT_ADD_UP: &str = "After blocks were replaced, the explorer's running figures no longer agree with its own coins. Its index has to be deleted and built again.";

/// The part of the program that follows the node. It owns the index.
pub struct Follower {
    index: Index,
    /// The newest block at which the figures were held against the node's.
    compared_at: Option<String>,
    figures_differ: Option<String>,
    does_not_add_up: Option<String>,
    last_progress_line: i64,
    /// How long to wait before asking the node for its figures a second
    /// time, when the first reading differs.
    pub second_reading_after: std::time::Duration,
}

impl Follower {
    pub fn new(index: Index) -> Follower {
        Follower {
            index,
            compared_at: None,
            figures_differ: None,
            does_not_add_up: None,
            last_progress_line: -1,
            second_reading_after: std::time::Duration::from_millis(500),
        }
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    /// One look at the node. `now` is the time in seconds since 1970.
    pub fn look(&mut self, node: &dyn Node, app: &App, now: i64) -> Result<(), Problem> {
        let node_tip = node
            .tip()
            .map_err(|cause| Problem::new(NODE_SILENT, cause))?;
        app.set_status(|status| {
            status.node_height = Some(node_tip.height);
            status.node_answered_time = Some(now);
        });

        let mut last_line = self.last_progress_line;
        let mut progress = |index: &Index, node_height: i64| {
            let height = index
                .tip()
                .ok()
                .flatten()
                .map(|tip| tip.height)
                .unwrap_or(-1);
            if node_height > height && height - last_line >= 512 {
                println!("catching up: block {height} of {node_height}");
                last_line = height;
            }
            // A failure here is caught below, where the figures are worked
            // out again if they are not the newest block's.
            let _ = app.refresh(index.conn());
        };
        let synced = sync_once(&mut self.index, node, &mut progress)
            .map_err(|cause| Problem::new(BLOCKS_NOT_TAKEN, cause))?;
        self.last_progress_line = last_line;

        let mut replaced = false;
        match synced {
            Synced::InStep { .. } => {}
            Synced::NodeBehind { .. } => {
                // Said on every page for as long as it lasts (see `web`).
            }
            Synced::Changed {
                removed,
                added,
                height,
            } => {
                replaced = removed > 0;
                if removed > 0 {
                    println!(
                        "the node replaced {removed} of its blocks: they were taken out of the index and {added} put in; now at block {height}"
                    );
                } else if added == 1 {
                    println!("block {height}");
                } else {
                    println!("{added} blocks put in; now at block {height}");
                }
            }
        }

        let tip = self
            .index
            .tip()
            .map_err(|cause| Problem::new(FIGURES_NOT_WORKED_OUT, cause))?;
        let Some(tip) = tip else {
            return Ok(());
        };

        // The answers handed out from memory must be the newest block's. If
        // working them out failed a moment ago, it is tried again at every
        // look and said for as long as it fails.
        if app.snapshot_hash().as_deref() != Some(tip.hash.as_str()) {
            app.refresh(self.index.conn())
                .map_err(|cause| Problem::new(FIGURES_NOT_WORKED_OUT, cause))?;
        }

        // Taking blocks out is the one thing that is not checked by the sum
        // every block has to pass. So after it, every coin is counted again.
        if replaced && self.does_not_add_up.is_none() {
            let differences = self
                .index
                .recount()
                .map_err(|cause| Problem::new(FIGURES_NOT_WORKED_OUT, cause))?;
            if !differences.is_empty() {
                self.does_not_add_up = Some(differences.join("; "));
            }
        }

        // The node's own vault and set-aside figures, at the same block. They
        // are compared once a block, and at every look for as long as a
        // difference stands.
        if self.compared_at.as_deref() != Some(tip.hash.as_str()) || self.figures_differ.is_some() {
            let mut figures = node
                .figures()
                .map_err(|cause| Problem::new(NODE_SILENT, cause))?;
            let differs = |figures: &NodeFigures| {
                figures.hash == tip.hash
                    && (figures.vault_units != tip.vault_units
                        || figures.set_aside_units != tip.set_aside_units)
            };
            if differs(&figures) {
                // A node puts this answer together from three readings and
                // not at one moment, so a figure can be the block before's
                // for an instant after a block arrives. It is asked once
                // more before anything is said.
                std::thread::sleep(self.second_reading_after);
                figures = node
                    .figures()
                    .map_err(|cause| Problem::new(NODE_SILENT, cause))?;
            }
            if figures.hash == tip.hash {
                self.compared_at = Some(tip.hash.clone());
                self.figures_differ = differs(&figures).then(|| {
                    format!(
                        "At block {} the explorer counts {} CVN in the vault and {} CVN set aside, and its node counts {} and {}. The explorer's figures cannot be relied on until this is looked into.",
                        tip.height,
                        cvn(tip.vault_units),
                        cvn(tip.set_aside_units),
                        cvn(figures.vault_units),
                        cvn(figures.set_aside_units)
                    )
                });
            }
            // Otherwise the node has moved on; the next block is compared.
        }

        if let Some(differences) = &self.does_not_add_up {
            return Err(Problem::new(DOES_NOT_ADD_UP, anyhow!("{differences}")));
        }
        if let Some(sentence) = &self.figures_differ {
            return Err(Problem::new(sentence, anyhow!("{sentence}")));
        }
        Ok(())
    }
}
