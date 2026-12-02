//! WHAT IS SERVED, AND AT WHICH ADDRESS
//!
//! Every request is a read. `route` takes the path and the question after
//! it and gives back a whole reply, so the tests can ask it exactly what a
//! browser or a tracker would, with no network in between.
//!
//!   /                        the newest blocks and the main figures
//!   /blocks                  all blocks, newest first
//!   /block/HEIGHT-or-ID      one block
//!   /tx/ID                   one transaction
//!   /address/ADDRESS         one address
//!   /richlist                the largest balances
//!   /miners                  who mined the most blocks, last day and week
//!   /search?q=               takes a height, an identifier or an address
//!   /api                     the list of JSON addresses, for people
//!   /api/...                 the same things as JSON
//!
//! Nothing here says anything about the machine that answers or the node
//! it reads from.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;

use crate::answers::{self, AddressPage, Found, RICHLIST_KEPT, Snapshot};
use crate::index::{open_for_reading, tip_of};
use crate::pages::{self, Frame};
use crate::rules::{Rules, cvn_decimal};

/// One reply, whole.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    /// Where to send the browser instead, for a search that found something.
    pub location: Option<String>,
}

const JSON: &str = "application/json; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";

impl Reply {
    fn html(status: u16, body: String) -> Reply {
        Reply {
            status,
            content_type: HTML,
            body,
            location: None,
        }
    }

    fn json<T: Serialize>(value: &T) -> Reply {
        match serde_json::to_string_pretty(value) {
            Ok(mut body) => {
                body.push('\n');
                Reply {
                    status: 200,
                    content_type: JSON,
                    body,
                    location: None,
                }
            }
            Err(_) => Reply::json_error(500, "the explorer could not write its answer"),
        }
    }

    fn json_error(status: u16, message: &str) -> Reply {
        let body = format!("{}\n", json!({ "error": message }));
        Reply {
            status,
            content_type: JSON,
            body,
            location: None,
        }
    }

    fn redirect(location: String) -> Reply {
        Reply {
            status: 303,
            content_type: HTML,
            body: String::new(),
            location: Some(location),
        }
    }
}

/// How the explorer stands with its node.
#[derive(Clone, Debug, Default)]
pub struct SyncStatus {
    /// The node's newest height when it was last asked.
    pub node_height: Option<i64>,
    /// When the node last answered, in seconds since 1970.
    pub node_answered_time: Option<i64>,
    /// Why the explorer cannot follow its node, when it cannot.
    pub problem: Option<String>,
}

/// What a request is answered from.
pub struct Site<'a> {
    pub rules: &'a Rules,
    /// The answers worked out at the newest block. None before the first.
    pub snapshot: Option<Arc<Snapshot>>,
    pub status: SyncStatus,
    /// The time, in seconds since 1970.
    pub now: i64,
}

/// Reads one value of the question part of an address, such as `limit` in
/// `?before=100&limit=20`.
pub fn query_value(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut place = 0;
    while place < bytes.len() {
        match bytes[place] {
            b'+' => decoded.push(b' '),
            b'%' if place + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[place + 1..place + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        decoded.push(byte);
                        place += 2;
                    }
                    None => decoded.push(b'%'),
                }
            }
            other => decoded.push(other),
        }
        place += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn query_number(query: &str, name: &str) -> Option<i64> {
    let value = query_value(query, name)?;
    if value.is_empty() || value.len() > 18 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Whether text is made only of letters, digits and underscores, as every
/// identifier and address is.
fn plain(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 200
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.len() <= 18 && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Answers one request.
pub fn route(site: &Site, conn: &Connection, path: &str, query: &str) -> Reply {
    let for_programs = path.starts_with("/api/");
    match try_route(site, conn, path, query) {
        Ok(reply) => reply,
        Err(error) => {
            eprintln!("a request for {path} could not be answered: {error:#}");
            if for_programs {
                Reply::json_error(500, "the explorer could not answer")
            } else {
                Reply::html(
                    500,
                    pages::message(
                        &Frame {
                            rules: site.rules,
                            trouble: None,
                        },
                        "Something went wrong",
                        "The explorer could not answer. Try again in a moment.",
                    ),
                )
            }
        }
    }
}

fn try_route(site: &Site, conn: &Connection, path: &str, query: &str) -> Result<Reply> {
    let rules = site.rules;
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();

    if parts == ["style.css"] {
        return Ok(Reply {
            status: 200,
            content_type: "text/css; charset=utf-8",
            body: pages::STYLE.to_string(),
            location: None,
        });
    }
    let tip = tip_of(conn)?;
    let index_height = tip.as_ref().map(|tip| tip.height);
    if parts == ["api", "status"] {
        return Ok(status(site, tip.as_ref()));
    }
    // Every page says so at its top when what it shows may be old or wrong.
    let frame = Frame {
        rules,
        trouble: trouble(site, index_height),
    };
    if parts == ["api"] {
        return Ok(Reply::html(200, pages::for_programs(&frame)));
    }
    let for_programs = parts.first() == Some(&"api");

    // Everything else needs at least one block.
    let (Some(snapshot), Some(tip)) = (&site.snapshot, tip) else {
        let waiting = "The explorer holds no blocks yet. It is reading them from its node.";
        return Ok(if for_programs {
            Reply::json_error(503, waiting)
        } else {
            Reply::html(503, pages::message(&frame, "No blocks yet", waiting))
        });
    };

    if for_programs {
        let found = match &parts[1..] {
            ["supply"] => Some(Reply::json(&snapshot.supply)),
            ["supply", figure] => {
                let units = match *figure {
                    "circulating" => Some(snapshot.supply.circulating_units),
                    "total" => Some(snapshot.supply.issued_units),
                    "max" => Some(snapshot.supply.max_units),
                    _ => None,
                };
                units.map(|units| Reply {
                    status: 200,
                    content_type: JSON,
                    body: cvn_decimal(units),
                    location: None,
                })
            }
            ["network"] => Some(Reply::json(&snapshot.network)),
            ["miners"] => Some(Reply::json(&snapshot.miners)),
            ["richlist"] => {
                let limit = query_number(query, "limit")
                    .unwrap_or(100)
                    .clamp(1, RICHLIST_KEPT as i64) as usize;
                let mut list = snapshot.richlist.clone();
                list.addresses.truncate(limit);
                Some(Reply::json(&list))
            }
            ["blocks"] => {
                let limit = query_number(query, "limit").unwrap_or(20);
                Some(Reply::json(&answers::blocks(
                    conn,
                    &tip,
                    query_number(query, "before"),
                    limit,
                )?))
            }
            ["block", which] if plain(which) => {
                find_block(conn, &tip, which)?.map(|block| Reply::json(&block))
            }
            ["tx", id] if plain(id) => {
                answers::transaction(conn, rules, &tip, id)?.map(|detail| Reply::json(&detail))
            }
            ["address", address] if plain(address) => {
                let detail = answers::address(conn, rules, &tip, address, address_page(query))?;
                if detail.seen || answers::looks_like_address(address) {
                    Some(Reply::json(&detail))
                } else {
                    None
                }
            }
            ["search"] => {
                let text = query_value(query, "q").unwrap_or_default();
                let found = answers::find(conn, &text)?;
                Some(Reply::json(&match found {
                    Some(Found::Block(height)) => {
                        json!({ "kind": "block", "height": height, "path": format!("/api/block/{height}") })
                    }
                    Some(Found::Transaction(id)) => {
                        json!({ "kind": "transaction", "id": id, "path": format!("/api/tx/{id}") })
                    }
                    Some(Found::Address(address)) => {
                        json!({ "kind": "address", "address": address, "path": format!("/api/address/{address}") })
                    }
                    None => json!({ "kind": null }),
                }))
            }
            _ => None,
        };
        return Ok(
            found.unwrap_or_else(|| Reply::json_error(404, "nothing is held under that address"))
        );
    }

    let found = match &parts[..] {
        [""] => Some(pages::home(&frame, snapshot)),
        ["blocks"] => Some(pages::blocks(
            &frame,
            &answers::blocks(conn, &tip, query_number(query, "before"), 50)?,
        )),
        ["block", which] if plain(which) => {
            find_block(conn, &tip, which)?.map(|block| pages::block(&frame, &block))
        }
        ["tx", id] if plain(id) => answers::transaction(conn, rules, &tip, id)?
            .map(|detail| pages::transaction(&frame, &detail)),
        ["address", address] if plain(address) => {
            let detail = answers::address(conn, rules, &tip, address, address_page(query))?;
            if detail.seen || answers::looks_like_address(address) {
                Some(pages::address(&frame, &detail))
            } else {
                None
            }
        }
        ["richlist"] => {
            let shown = query_number(query, "limit")
                .unwrap_or(100)
                .clamp(1, RICHLIST_KEPT as i64) as usize;
            Some(pages::richlist(&frame, &snapshot.richlist, shown))
        }
        ["miners"] => Some(pages::miners(&frame, &snapshot.miners)),
        ["search"] => {
            let text = query_value(query, "q").unwrap_or_default();
            return Ok(match answers::find(conn, &text)? {
                Some(Found::Block(height)) => Reply::redirect(format!("/block/{height}")),
                Some(Found::Transaction(id)) => {
                    Reply::redirect(format!("/tx/{}", pages::url_part(&id)))
                }
                Some(Found::Address(address)) => {
                    Reply::redirect(format!("/address/{}", pages::url_part(&address)))
                }
                None => Reply::html(
                    404,
                    pages::message(
                        &frame,
                        "Nothing found",
                        "That is not a block height, a block identifier, a transaction identifier or an address that this explorer holds.",
                    ),
                ),
            });
        }
        _ => None,
    };
    Ok(match found {
        Some(page) => Reply::html(200, page),
        None => Reply::html(
            404,
            pages::message(
                &frame,
                "Not found",
                "The explorer holds nothing at this address.",
            ),
        ),
    })
}

fn find_block(
    conn: &Connection,
    tip: &crate::index::TipRow,
    which: &str,
) -> Result<Option<answers::BlockDetail>> {
    if all_digits(which) {
        answers::block_by_height(conn, tip, which.parse()?)
    } else {
        answers::block_by_hash(conn, tip, &which.to_ascii_lowercase())
    }
}

fn address_page(query: &str) -> AddressPage {
    let standard = AddressPage::default();
    AddressPage {
        before: query_number(query, "before"),
        limit: query_number(query, "limit").unwrap_or(standard.limit),
        coins_offset: query_number(query, "coins_offset").unwrap_or(0),
        coins_limit: query_number(query, "coins_limit").unwrap_or(standard.coins_limit),
    }
}

/// How long the node may go unasked before what is shown is called old.
/// The node is asked every few seconds, so three minutes of silence means
/// the part of the program that follows it has stopped or is stuck.
pub const NODE_UNASKED_SECONDS: i64 = 180;

/// The sentence for the top of every page when what is shown may be old or
/// wrong. None when the explorer is in step with its node.
pub fn trouble(site: &Site, index_height: Option<i64>) -> Option<String> {
    let status = &site.status;
    if let Some(problem) = &status.problem {
        return Some(format!(
            "What this explorer shows may be old or wrong. {problem}"
        ));
    }
    let (Some(node_height), Some(answered)) = (status.node_height, status.node_answered_time)
    else {
        return Some(
            "The explorer has not heard from its node yet, so what is shown may be old."
                .to_string(),
        );
    };
    let silent = site.now - answered;
    if silent > NODE_UNASKED_SECONDS {
        return Some(format!(
            "The explorer has not heard from its node for {} minutes, so what is shown may be old.",
            silent / 60
        ));
    }
    let index_height = index_height?;
    if node_height > index_height + 3 {
        return Some(format!(
            "The explorer is catching up with its node: it holds {index_height} of {node_height} blocks."
        ));
    }
    if node_height < index_height {
        return Some(format!(
            "The node this explorer reads from is at block {node_height}, behind the {index_height} blocks the explorer already holds. What is shown is what the explorer holds."
        ));
    }
    None
}

fn status(site: &Site, tip: Option<&crate::index::TipRow>) -> Reply {
    let index_height = tip.map(|tip| tip.height);
    let trouble = trouble(site, index_height);
    Reply::json(&json!({
        "network": site.rules.network,
        "index_height": index_height,
        "index_time": tip.map(|tip| tip.time),
        "node_height": site.status.node_height,
        "node_answered_time": site.status.node_answered_time,
        "in_step": trouble.is_none() && index_height.is_some(),
        "problem": trouble,
    }))
}

/// Everything the running program shares between the part that follows the
/// node and the part that answers requests.
pub struct App {
    pub rules: Rules,
    index_path: PathBuf,
    snapshot: RwLock<Option<Arc<Snapshot>>>,
    status: Mutex<SyncStatus>,
    /// Connections to the index kept open for reading.
    readers: Mutex<Vec<Connection>>,
}

impl App {
    pub fn new(rules: Rules, index_path: PathBuf) -> App {
        App {
            rules,
            index_path,
            snapshot: RwLock::new(None),
            status: Mutex::new(SyncStatus::default()),
            readers: Mutex::new(Vec::new()),
        }
    }

    /// Works the per-block answers out again, after the index has changed.
    pub fn refresh(&self, conn: &Connection) -> Result<()> {
        let snapshot = Snapshot::build(conn, &self.rules)?.map(Arc::new);
        *self
            .snapshot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot;
        Ok(())
    }

    pub fn set_status(&self, change: impl FnOnce(&mut SyncStatus)) {
        change(
            &mut self
                .status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
    }

    /// Answers one request from the index file.
    /// How the explorer stands with its node, as last recorded.
    pub fn status(&self) -> SyncStatus {
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The answers kept in memory.
    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The identifier of the block the answers kept in memory were worked
    /// out at.
    pub fn snapshot_hash(&self) -> Option<String> {
        let snapshot = self
            .snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshot.as_ref().map(|snapshot| snapshot.tip.hash.clone())
    }

    pub fn answer(&self, path: &str, query: &str, now: i64) -> Reply {
        let kept = self
            .readers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop();
        let conn = match kept
            .map(Ok)
            .unwrap_or_else(|| open_for_reading(&self.index_path))
        {
            Ok(conn) => conn,
            Err(error) => {
                eprintln!("the index could not be opened for a request: {error:#}");
                return Reply::json_error(500, "the explorer could not answer");
            }
        };
        let site = Site {
            rules: &self.rules,
            snapshot: self
                .snapshot
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            status: self
                .status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            now,
        };
        // One read transaction for the whole request, so that a block
        // arriving in the middle cannot show through.
        let reply = match conn.unchecked_transaction() {
            Ok(reading) => {
                let reply = route(&site, &reading, path, query);
                drop(reading);
                reply
            }
            Err(error) => {
                eprintln!("the index could not be read for a request: {error:#}");
                Reply::json_error(500, "the explorer could not answer")
            }
        };
        let mut readers = self
            .readers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if readers.len() < 16 {
            readers.push(conn);
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_part_of_an_address_is_read() {
        assert_eq!(
            query_value("before=100&limit=20", "limit").as_deref(),
            Some("20")
        );
        assert_eq!(
            query_value("q=CVN_ab%20cd+ef", "q").as_deref(),
            Some("CVN_ab cd ef")
        );
        assert_eq!(query_value("q=100%", "q").as_deref(), Some("100%"));
        assert_eq!(query_value("q=%zz", "q").as_deref(), Some("%zz"));
        assert_eq!(query_value("a=1", "b"), None);
        assert_eq!(query_number("limit=20", "limit"), Some(20));
        assert_eq!(query_number("limit=-5", "limit"), None);
        assert_eq!(query_number("limit=abc", "limit"), None);
    }
}
