//! THE PAGES, FOR PEOPLE
//!
//! Plain pages with no scripts and nothing fetched from anywhere else. Each
//! lays out one of the answers in `answers.rs`, the same figures the JSON
//! gives.
//!
//! Everything that came from a block is passed through `esc` before it
//! goes into a page.

use crate::answers::{
    AddressDetail, BlockDetail, BlockList, MinerPeriod, Miners, RichList, Snapshot, TxDetail,
};
use crate::rules::{Rules, cvn_grouped, group_thousands};

pub const STYLE: &str = r#":root {
  --paper: #f7f5f0; --card: #ffffff; --ink: #1d1b16; --soft: #5f5a4e;
  --line: #ddd8cb; --accent: #7a4b12; --bad: #9b2c1f;
  --mono: ui-monospace, "Cascadia Mono", Consolas, Menlo, monospace;
}
@media (prefers-color-scheme: dark) {
  :root { --paper: #15140f; --card: #1e1c16; --ink: #ece8dd; --soft: #a8a190;
          --line: #36322a; --accent: #e0a85a; --bad: #f08a7b; }
}
* { box-sizing: border-box; }
html { -webkit-text-size-adjust: 100%; }
body { margin: 0; background: var(--paper); color: var(--ink);
       font: 16px/1.55 Georgia, "Iowan Old Style", "Times New Roman", serif; }
a { color: var(--accent); }
header, main, footer { max-width: 1080px; margin: 0 auto; padding: 0 18px; }
header { padding-top: 18px; display: flex; flex-wrap: wrap; gap: 10px 22px; align-items: baseline; }
header .name { font-size: 20px; font-weight: bold; color: var(--ink); text-decoration: none; }
header nav { display: flex; flex-wrap: wrap; gap: 6px 16px; }
form.search { display: flex; gap: 8px; margin: 16px 0 6px; }
form.search input { flex: 1; min-width: 0; padding: 9px 11px; font: 15px var(--mono);
       color: var(--ink); background: var(--card); border: 1px solid var(--line); border-radius: 6px; }
form.search button { padding: 9px 16px; font: inherit; color: var(--paper); background: var(--accent);
       border: 0; border-radius: 6px; cursor: pointer; }
h1 { font-size: 26px; margin: 22px 0 8px; }
h2 { font-size: 19px; margin: 28px 0 8px; }
p.note { color: var(--soft); margin: 6px 0; }
p.warn { color: var(--bad); margin: 10px 0; }
.card { background: var(--card); border: 1px solid var(--line); border-radius: 8px; overflow-x: auto; }
table { border-collapse: collapse; width: 100%; }
th, td { text-align: left; padding: 7px 12px; border-bottom: 1px solid var(--line); vertical-align: top; }
tr:last-child td, tr:last-child th { border-bottom: 0; }
th { font-size: 13px; color: var(--soft); font-weight: normal; white-space: nowrap; }
td.n, th.n { text-align: right; white-space: nowrap; font-variant-numeric: tabular-nums; }
table.facts th { width: 230px; font-size: 15px; }
.mono { font-family: var(--mono); font-size: 13.5px; }
.wrap { overflow-wrap: anywhere; }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(230px, 1fr)); gap: 10px; }
.grid div { background: var(--card); border: 1px solid var(--line); border-radius: 8px; padding: 10px 14px; }
.grid span { display: block; font-size: 13px; color: var(--soft); }
.grid b { font-size: 18px; font-weight: normal; font-variant-numeric: tabular-nums; }
.pager { margin: 12px 0; }
footer { color: var(--soft); font-size: 13.5px; padding-top: 26px; padding-bottom: 30px; }
"#;

/// Makes text safe to put into a page.
pub fn esc(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            other => safe.push(other),
        }
    }
    safe
}

/// Makes text safe to put into the path of a link.
pub fn url_part(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'.' {
            safe.push(byte as char);
        } else {
            safe.push_str(&format!("%{byte:02X}"));
        }
    }
    safe
}

/// Writes a date as "2026-12-02 09:44:37 UTC".
pub fn date(unix: i64) -> String {
    let (days, seconds) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Days since 1 January 1970 to a year, month and day.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        seconds / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
}

fn number(value: i64) -> String {
    if value < 0 {
        format!("-{}", group_thousands(&value.unsigned_abs().to_string()))
    } else {
        group_thousands(&value.to_string())
    }
}

fn amount(units: i64) -> String {
    format!("{} CVN", cvn_grouped(units))
}

/// Writes hashes a second in the largest unit that keeps it readable.
pub fn speed(hashes_per_second: i64) -> String {
    let value = hashes_per_second as f64;
    if value >= 1e9 {
        format!("{:.2} GH/s", value / 1e9)
    } else if value >= 1e6 {
        format!("{:.2} MH/s", value / 1e6)
    } else if value >= 1e3 {
        format!("{:.2} kH/s", value / 1e3)
    } else {
        format!("{hashes_per_second} H/s")
    }
}

/// A long identifier cut to its two ends, for a table.
fn short(text: &str) -> String {
    if text.len() <= 26 || !text.is_ascii() {
        return esc(text);
    }
    format!("{}…{}", esc(&text[..14]), esc(&text[text.len() - 8..]))
}

fn block_link(height: i64) -> String {
    format!("<a href=\"/block/{height}\">{}</a>", number(height))
}

fn tx_link(id: &str, shorten: bool) -> String {
    let shown = if shorten { short(id) } else { esc(id) };
    format!(
        "<a class=\"mono wrap\" href=\"/tx/{}\" title=\"{}\">{shown}</a>",
        url_part(id),
        esc(id)
    )
}

fn address_link(address: &str, shorten: bool) -> String {
    let shown = if shorten {
        short(address)
    } else {
        esc(address)
    };
    format!(
        "<a class=\"mono wrap\" href=\"/address/{}\" title=\"{}\">{shown}</a>",
        url_part(address),
        esc(address)
    )
}

/// A table. A heading that starts with ">" is a column of figures, set to
/// the right. Cells are already safe to put into a page.
fn table(headings: &[&str], rows: &[Vec<String>]) -> String {
    let mut html = String::from("<div class=\"card\"><table><tr>");
    let figures: Vec<bool> = headings
        .iter()
        .map(|heading| heading.starts_with('>'))
        .collect();
    for heading in headings {
        let (class, text) = match heading.strip_prefix('>') {
            Some(text) => (" class=\"n\"", text),
            None => ("", *heading),
        };
        html.push_str(&format!("<th{class}>{}</th>", esc(text)));
    }
    html.push_str("</tr>");
    for row in rows {
        html.push_str("<tr>");
        for (place, cell) in row.iter().enumerate() {
            let class = if figures.get(place).copied().unwrap_or(false) {
                " class=\"n\""
            } else {
                ""
            };
            html.push_str(&format!("<td{class}>{cell}</td>"));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table></div>");
    html
}

/// A table of names and values, for the facts of one thing.
fn facts(rows: &[(&str, String)]) -> String {
    let mut html = String::from("<div class=\"card\"><table class=\"facts\">");
    for (name, value) in rows {
        html.push_str(&format!("<tr><th>{}</th><td>{value}</td></tr>", esc(name)));
    }
    html.push_str("</table></div>");
    html
}

/// A sentence for networks whose coins are worth nothing.
fn network_note(rules: &Rules) -> &'static str {
    match rules.network.as_str() {
        "devnet" => {
            "This is the development network. It may be wiped at any time and its coins have no value."
        }
        "cvn_testnet" => {
            "This is the CVN Testnet, the public test network. Its coins have no value."
        }
        _ => "",
    }
}

/// What every page is given: the network, and a sentence to put at the top
/// of the page when what it shows may be old or wrong.
pub struct Frame<'a> {
    pub rules: &'a Rules,
    pub trouble: Option<String>,
}

/// Wraps a page's own part in the heading, the search box and the foot.
pub fn layout(frame: &Frame, title: &str, body: &str, as_of: Option<(i64, i64)>) -> String {
    let rules = frame.rules;
    let warning = match &frame.trouble {
        Some(trouble) => format!("<p class=\"warn\">{}</p>", esc(trouble)),
        None => String::new(),
    };
    let foot = match as_of {
        Some((height, time)) => {
            format!("Worked out at block {} of {}.", number(height), date(time))
        }
        None => String::new(),
    };
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title} | Covenant Standard explorer</title>\
         <link rel=\"stylesheet\" href=\"/style.css\"></head><body>\
         <header><a class=\"name\" href=\"/\">Covenant Standard explorer</a>\
         <nav><a href=\"/blocks\">Blocks</a><a href=\"/richlist\">Largest balances</a>\
         <a href=\"/miners\">Who mined the blocks</a><a href=\"/api\">For programs</a></nav></header>\
         <main><form class=\"search\" action=\"/search\" method=\"get\">\
         <input name=\"q\" aria-label=\"Search\" placeholder=\"A block height, a block or transaction identifier, or an address\">\
         <button type=\"submit\">Search</button></form>\
         {warning}{body}</main>\
         <footer>Network: {network}. {foot} {note}</footer></body></html>\n",
        title = esc(title),
        network = esc(&rules.network),
        note = network_note(rules),
    )
}

/// A page that says something in a sentence or two.
pub fn message(frame: &Frame, title: &str, text: &str) -> String {
    layout(
        frame,
        title,
        &format!("<h1>{}</h1><p>{}</p>", esc(title), esc(text)),
        None,
    )
}

fn blocks_table(list: &BlockList) -> String {
    let rows: Vec<Vec<String>> = list
        .blocks
        .iter()
        .map(|block| {
            vec![
                block_link(block.height),
                date(block.time),
                address_link(&block.miner, true),
                number(block.paid_addresses),
                number(block.transaction_count - 1),
                number(block.difficulty),
                amount(block.paid_units),
            ]
        })
        .collect();
    table(
        &[
            ">Height",
            "Date",
            "Mined by",
            ">Addresses paid",
            ">Transfers",
            ">Difficulty",
            ">Paid out",
        ],
        &rows,
    )
}

pub fn home(frame: &Frame, snapshot: &Snapshot) -> String {
    let rules = frame.rules;
    let supply = &snapshot.supply;
    let network = &snapshot.network;
    let mut body = String::new();
    body.push_str(&format!("<h1>The {} chain</h1>", esc(&rules.network)));
    let note = network_note(rules);
    if !note.is_empty() {
        body.push_str(&format!("<p class=\"note\">{note}</p>"));
    }
    let cells = [
        ("Newest block", block_link(snapshot.tip.height)),
        ("Its date", date(snapshot.tip.time)),
        ("Difficulty", number(network.difficulty)),
        ("Network speed, last 120 blocks", speed(network.hashrate)),
        (
            "Average seconds a block",
            format!(
                "{:.1} (target {})",
                network.average_block_seconds, network.target_block_seconds
            ),
        ),
        ("New coins a block", amount(network.reward_units)),
        ("Issued so far", amount(supply.issued_units)),
        ("In the vault", amount(supply.vault_units)),
        (
            "Circulating (issued less the vault)",
            amount(supply.circulating_units),
        ),
        (
            "Set aside by sweeps, still their owners'",
            amount(supply.set_aside_units),
        ),
        ("Will ever be issued", amount(supply.max_units)),
        (
            "Addresses holding coins",
            number(snapshot.richlist.addresses_with_coins),
        ),
    ];
    body.push_str("<div class=\"grid\">");
    for (name, value) in cells {
        body.push_str(&format!(
            "<div><span>{}</span><b>{value}</b></div>",
            esc(name)
        ));
    }
    body.push_str("</div><h2>Newest blocks</h2>");
    body.push_str(&blocks_table(&snapshot.latest));
    body.push_str("<p class=\"pager\"><a href=\"/blocks\">All blocks</a></p>");
    layout(
        frame,
        "Newest blocks",
        &body,
        Some((snapshot.tip.height, snapshot.tip.time)),
    )
}

pub fn blocks(frame: &Frame, list: &BlockList) -> String {
    let mut body = String::from("<h1>Blocks</h1><p class=\"note\">Newest first.</p>");
    body.push_str(&blocks_table(list));
    if let Some(before) = list.next_before {
        body.push_str(&format!(
            "<p class=\"pager\"><a href=\"/blocks?before={before}\">Older blocks</a></p>"
        ));
    }
    layout(
        frame,
        "Blocks",
        &body,
        Some((list.tip_height, list.tip_time)),
    )
}

pub fn block(frame: &Frame, block: &BlockDetail) -> String {
    let mut body = format!("<h1>Block {}</h1>", number(block.height));
    let mut rows: Vec<(&str, String)> = vec![
        (
            "Identifier",
            format!("<span class=\"mono wrap\">{}</span>", esc(&block.hash)),
        ),
        ("Date", date(block.time)),
        ("Blocks on top of it", number(block.blocks_on_top)),
    ];
    if let Some(previous) = &block.previous_hash {
        rows.push((
            "Block before",
            format!(
                "<a class=\"mono wrap\" href=\"/block/{}\">{}</a>",
                block.height - 1,
                esc(previous)
            ),
        ));
    }
    if let Some(next) = &block.next_hash {
        rows.push((
            "Block after",
            format!(
                "<a class=\"mono wrap\" href=\"/block/{}\">{}</a>",
                block.height + 1,
                esc(next)
            ),
        ));
    }
    if !block.statement.is_empty() {
        rows.push(("Statement written into it", esc(&block.statement)));
    }
    if block.height >= 1 {
        rows.push(("Mined by", address_link(&block.miner, false)));
        rows.push(("Difficulty", number(block.difficulty)));
        rows.push(("Nonce", number(block.nonce)));
        rows.push(("New coins", amount(block.reward_units)));
        rows.push(("Added by the vault", amount(block.vault_payout_units)));
        rows.push(("Fees of its transfers", amount(block.fees_units)));
        rows.push(("Paid out by its reward", amount(block.paid_units)));
        rows.push((
            "Left unclaimed, to the vault",
            amount(block.unclaimed_units),
        ));
        if block.swept_to_vault_units > 0 || block.set_aside_by_sweep_units > 0 {
            rows.push((
                "Sent to the vault by its sweep",
                amount(block.swept_to_vault_units),
            ));
            rows.push((
                "Set aside on coins by its sweep",
                amount(block.set_aside_by_sweep_units),
            ));
        }
        rows.push(("The vault after it", amount(block.vault_units)));
    }
    body.push_str(&facts(&rows));

    if block.height >= 1 {
        body.push_str(&format!(
            "<h2>Who its reward pays</h2><p class=\"note\">{} {}. A pool's block pays its miners here, up to 50 of them.</p>",
            number(block.reward_outputs.len() as i64),
            if block.reward_outputs.len() == 1 { "address" } else { "addresses" }
        ));
        let rows: Vec<Vec<String>> = block
            .reward_outputs
            .iter()
            .enumerate()
            .map(|(place, paid)| {
                vec![
                    number(place as i64),
                    address_link(&paid.address, false),
                    amount(paid.amount_units),
                ]
            })
            .collect();
        body.push_str(&table(&[">Output", "Address", ">Amount"], &rows));
    }

    body.push_str("<h2>Its transactions</h2>");
    let rows: Vec<Vec<String>> = block
        .transactions
        .iter()
        .map(|line| {
            vec![
                tx_link(&line.id, true),
                if line.is_reward {
                    "Reward".to_string()
                } else {
                    "Transfer".to_string()
                },
                number(line.input_count),
                number(line.output_count),
                amount(line.paid_units),
                amount(line.fee_units),
            ]
        })
        .collect();
    body.push_str(&table(
        &[
            "Identifier",
            "Kind",
            ">Coins spent",
            ">Coins made",
            ">Paid",
            ">Fee",
        ],
        &rows,
    ));
    layout(
        frame,
        &format!("Block {}", block.height),
        &body,
        Some((block.tip_height, block.tip_time)),
    )
}

pub fn transaction(frame: &Frame, detail: &TxDetail) -> String {
    let kind = if detail.is_reward {
        "Reward"
    } else {
        "Transfer"
    };
    let mut body = format!("<h1>{kind}</h1>");
    let mut rows: Vec<(&str, String)> = vec![
        (
            "Identifier",
            format!("<span class=\"mono wrap\">{}</span>", esc(&detail.id)),
        ),
        ("In block", block_link(detail.block_height)),
        ("Date of that block", date(detail.block_time)),
        ("Blocks on top of it", number(detail.blocks_on_top)),
    ];
    if detail.is_reward {
        if detail.block_height >= 1 {
            rows.push(("Mined by", address_link(&detail.signer, false)));
        }
    } else {
        rows.push(("Signed by", address_link(&detail.signer, false)));
        rows.push(("Date written in it", date(detail.time)));
        rows.push(("Spent", amount(detail.spent_units)));
    }
    rows.push(("Paid", amount(detail.paid_units)));
    if !detail.is_reward {
        rows.push(("Fee", amount(detail.fee_units)));
    }
    body.push_str(&facts(&rows));

    if !detail.is_reward {
        body.push_str("<h2>Coins it spent</h2>");
        let rows: Vec<Vec<String>> = detail
            .inputs
            .iter()
            .map(|input| {
                vec![
                    format!("{} : {}", tx_link(&input.tx_id, true), input.output_index),
                    address_link(&input.address, true),
                    if input.set_aside_units > 0 {
                        amount(input.set_aside_units)
                    } else {
                        String::new()
                    },
                    amount(input.amount_units),
                ]
            })
            .collect();
        body.push_str(&table(
            &[
                "Coin",
                "Owner",
                ">Of which taken back from a sweep",
                ">Amount",
            ],
            &rows,
        ));
    }

    body.push_str(if detail.is_reward {
        "<h2>Who it pays</h2>"
    } else {
        "<h2>Coins it made</h2>"
    });
    let rows: Vec<Vec<String>> = detail
        .outputs
        .iter()
        .map(|output| {
            let state = match (output.state, &output.spent_by, output.spent_at_height) {
                ("spent", Some(by), Some(height)) => {
                    format!(
                        "Spent in block {} by {}",
                        block_link(height),
                        tx_link(by, true)
                    )
                }
                ("taken_by_vault", _, _) => "Went to the vault, unclaimed".to_string(),
                _ if output.set_aside_units > 0 => format!(
                    "Unspent. A sweep has set aside {} of it{}",
                    amount(output.set_aside_units),
                    match output.sweep_at_height {
                        Some(height) =>
                            format!(", which goes to the vault after block {}", number(height)),
                        None => String::new(),
                    }
                ),
                _ => "Unspent".to_string(),
            };
            vec![
                number(output.index),
                address_link(&output.address, true),
                state,
                amount(output.amount_units),
            ]
        })
        .collect();
    body.push_str(&table(
        &[">Output", "Address", "What became of it", ">Amount"],
        &rows,
    ));
    layout(
        frame,
        kind,
        &body,
        Some((detail.tip_height, detail.tip_time)),
    )
}

pub fn address(frame: &Frame, detail: &AddressDetail) -> String {
    let mut body = String::from("<h1>Address</h1>");
    let mut rows: Vec<(&str, String)> = vec![
        (
            "Address",
            format!("<span class=\"mono wrap\">{}</span>", esc(&detail.address)),
        ),
        ("Balance", amount(detail.balance_units)),
    ];
    if detail.set_aside_units > 0 {
        rows.push((
            "Of which set aside by a sweep",
            amount(detail.set_aside_units),
        ));
    }
    if detail.taken_by_vault_units > 0 {
        rows.push((
            "Sent to the vault by sweeps so far",
            amount(detail.taken_by_vault_units),
        ));
    }
    rows.push(("Coins", number(detail.coin_count)));
    rows.push(("Transactions", number(detail.transaction_count)));
    rows.push(("Blocks mined", number(detail.mined_blocks)));
    body.push_str(&facts(&rows));
    if !detail.seen {
        body.push_str("<p class=\"note\">The chain has never paid this address.</p>");
    }
    if detail.set_aside_units > 0 {
        body.push_str(
            "<p class=\"note\">A coin left unmoved for seven years has a fifth set aside on it. It is still its owner's: \
             spending the coin, even to the same address, takes it back. A fifth nobody takes back goes to the vault \
             seven years after it was set aside.</p>",
        );
    }

    let link = format!("/address/{}", url_part(&detail.address));
    if detail.coin_count > 0 {
        let first = detail.coins_offset + 1;
        let last = detail.coins_offset + detail.coins.len() as i64;
        body.push_str(&format!(
            "<h2 id=\"coins\">Its coins</h2><p class=\"note\">Oldest first. Showing {} to {} of {}.</p>",
            number(first),
            number(last),
            number(detail.coin_count)
        ));
        let rows: Vec<Vec<String>> = detail
            .coins
            .iter()
            .map(|coin| {
                vec![
                    format!("{} : {}", tx_link(&coin.tx_id, true), coin.output_index),
                    block_link(coin.height),
                    if coin.set_aside_units > 0 {
                        amount(coin.set_aside_units)
                    } else {
                        String::new()
                    },
                    match coin.sweep_at_height {
                        Some(height) => number(height),
                        None => String::new(),
                    },
                    amount(coin.amount_units),
                ]
            })
            .collect();
        body.push_str(&table(
            &[
                "Coin",
                ">Made in block",
                ">Of which set aside",
                ">Next swept after block",
                ">Amount",
            ],
            &rows,
        ));
        if last < detail.coin_count {
            body.push_str(&format!(
                "<p class=\"pager\"><a href=\"{link}?coins_offset={last}#coins\">More coins</a></p>"
            ));
        }
    }

    if detail.transaction_count > 0 {
        body.push_str(
            "<h2 id=\"transactions\">Its transactions</h2><p class=\"note\">Newest first.</p>",
        );
        let rows: Vec<Vec<String>> = detail
            .transactions
            .iter()
            .map(|line| {
                vec![
                    tx_link(&line.tx_id, true),
                    block_link(line.height),
                    date(line.time),
                    if line.is_reward {
                        "Reward".to_string()
                    } else {
                        "Transfer".to_string()
                    },
                    if line.received_units > 0 {
                        amount(line.received_units)
                    } else {
                        String::new()
                    },
                    if line.sent_units > 0 {
                        amount(line.sent_units)
                    } else {
                        String::new()
                    },
                ]
            })
            .collect();
        body.push_str(&table(
            &[
                "Identifier",
                ">Block",
                "Date",
                "Kind",
                ">Received",
                ">Spent",
            ],
            &rows,
        ));
        if let Some(before) = detail.next_before {
            body.push_str(&format!(
                "<p class=\"pager\"><a href=\"{link}?before={before}#transactions\">Older transactions</a></p>"
            ));
        }
    }
    layout(
        frame,
        "Address",
        &body,
        Some((detail.tip_height, detail.tip_time)),
    )
}

pub fn richlist(frame: &Frame, list: &RichList, shown: usize) -> String {
    let mut body = format!(
        "<h1>Largest balances</h1><p class=\"note\">{} addresses hold coins. Each share is of the circulating supply, {}.</p>",
        number(list.addresses_with_coins),
        amount(list.circulating_units)
    );
    let rows: Vec<Vec<String>> = list
        .addresses
        .iter()
        .take(shown)
        .map(|line| {
            vec![
                number(line.rank),
                address_link(&line.address, false),
                amount(line.balance_units),
                format!("{:.4}%", line.share_percent),
            ]
        })
        .collect();
    body.push_str(&table(&[">Place", "Address", ">Balance", ">Share"], &rows));
    if shown < list.addresses.len() {
        body.push_str(&format!(
            "<p class=\"pager\"><a href=\"/richlist?limit={}\">Show {}</a></p>",
            list.addresses.len(),
            number(list.addresses.len() as i64)
        ));
    }
    layout(
        frame,
        "Largest balances",
        &body,
        Some((list.height, list.time)),
    )
}

fn miner_period(title: &str, period: &MinerPeriod) -> String {
    let mut html = format!(
        "<h2>{}</h2><p class=\"note\">{} blocks since {}, mined by {} {}.</p>",
        esc(title),
        number(period.blocks),
        date(period.since_time),
        number(period.miner_count),
        if period.miner_count == 1 {
            "address"
        } else {
            "addresses"
        }
    );
    let rows: Vec<Vec<String>> = period
        .miners
        .iter()
        .map(|line| {
            vec![
                number(line.rank),
                address_link(&line.address, false),
                number(line.blocks),
                format!("{:.2}%", line.share_percent),
            ]
        })
        .collect();
    html.push_str(&table(&[">Place", "Address", ">Blocks", ">Share"], &rows));
    html
}

pub fn miners(frame: &Frame, miners: &Miners) -> String {
    let mut body = String::from(
        "<h1>Who mined the blocks</h1><p class=\"note\">A block is counted for the address its reward names as the miner. \
         A pool's blocks are counted for the pool's address; each block's page shows every address the pool paid. \
         The day and the week are counted back from the newest block's date.</p>",
    );
    body.push_str(&miner_period("The last day", &miners.day));
    body.push_str(&miner_period("The last week", &miners.week));
    layout(
        frame,
        "Who mined the blocks",
        &body,
        Some((miners.height, miners.time)),
    )
}

pub fn for_programs(frame: &Frame) -> String {
    let rows: Vec<Vec<String>> = [
        (
            "/api/supply",
            "Issued, vault, set aside, circulating and maximum supply.",
        ),
        (
            "/api/supply/circulating",
            "Circulating supply as one number with decimals, and nothing else.",
        ),
        ("/api/supply/total", "Issued supply as one number."),
        ("/api/supply/max", "Maximum supply as one number."),
        (
            "/api/network",
            "Height, difficulty, network speed, block time, reward and next halving.",
        ),
        (
            "/api/blocks?before=H&limit=N",
            "Blocks below height H, newest first.",
        ),
        (
            "/api/block/HEIGHT",
            "One block by height, with every address its reward pays.",
        ),
        ("/api/block/IDENTIFIER", "One block by identifier."),
        (
            "/api/tx/IDENTIFIER",
            "One transaction: its block, the blocks on top of it, what it spent and paid.",
        ),
        (
            "/api/address/ADDRESS?before=S&limit=N",
            "Balance, what is set aside, coins, and transactions a page at a time.",
        ),
        (
            "/api/richlist?limit=100",
            "The largest balances, each with its share of circulating supply.",
        ),
        (
            "/api/miners",
            "The addresses that mined the most blocks in the last day and week.",
        ),
        (
            "/api/search?q=TEXT",
            "Says whether a text is a block, a transaction or an address.",
        ),
        (
            "/api/status",
            "Whether the explorer is in step with its node.",
        ),
    ]
    .iter()
    .map(|(path, what)| {
        let link = path.split('?').next().unwrap_or(path);
        let cell =
            if link.contains("HEIGHT") || link.contains("IDENTIFIER") || link.contains("ADDRESS") {
                format!("<span class=\"mono\">{}</span>", esc(path))
            } else {
                format!("<a class=\"mono\" href=\"{}\">{}</a>", esc(link), esc(path))
            };
        vec![cell, esc(what)]
    })
    .collect();
    let body = format!(
        "<h1>For programs</h1><p>Every answer is JSON, open to anyone, with no key. Every amount is given twice: \
         as a whole number of units (one CVN is 100,000,000 units), which is exact, and as text in CVN. \
         Every answer says the height and date of the newest block it was worked out at. \
         Circulating supply is what has been issued less the vault.</p>{}",
        table(&["Address", "Gives"], &rows)
    );
    layout(frame, "For programs", &body, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_in_full() {
        assert_eq!(date(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(date(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(date(1_796_203_477), "2026-12-02 09:24:37 UTC");
        assert_eq!(date(1_798_761_599), "2026-12-31 23:59:59 UTC");
    }

    #[test]
    fn text_from_a_block_cannot_become_part_of_a_page() {
        assert_eq!(
            esc("<script>alert('x')</script>"),
            "&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"
        );
        assert_eq!(esc("a\"b&c"), "a&quot;b&amp;c");
        assert_eq!(url_part("CVN_ab12"), "CVN_ab12");
        assert_eq!(url_part("a/b?c\"d"), "a%2Fb%3Fc%22d");
    }

    #[test]
    fn speeds_are_written_in_a_readable_unit() {
        assert_eq!(speed(950), "950 H/s");
        assert_eq!(speed(18_130), "18.13 kH/s");
        assert_eq!(speed(2_500_000), "2.50 MH/s");
    }
}
