//! Starts the explorer: reads its arguments, opens the index, follows the
//! node in one thread and answers requests in the others.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::Response;

use cvn_explorer::follow::{Follower, Problem};
use cvn_explorer::index::Index;
use cvn_explorer::node::{HttpNode, Node};
use cvn_explorer::rules::{Rules, cvn};
use cvn_explorer::sync::{Synced, sync_once};
use cvn_explorer::web::{App, Reply};
use tokio::sync::Semaphore;

const HELP: &str = "\
cvn_explorer: the Covenant Standard (CVN) block explorer

It reads blocks from a running CVN node, keeps its own index of them in one
file, and serves web pages and JSON from it.

  cvn_explorer [options]          follow the node and serve pages
  cvn_explorer check [options]    compare the index with the node's own
                                  figures, say what differs, and stop

Options:
  --network NAME       devnet or cvn_testnet (default cvn_testnet)
  --node ADDRESS       where the node answers
                       (default http://127.0.0.1:18081, or :28081 on devnet)
  --listen ADDRESS     where to serve pages (default 127.0.0.1:8088)
  --index FILE         the index file (default explorer_NETWORK.db)
  --poll-seconds N     how often to ask the node for news, 1 to 60 (default 5)
  --sweep-blocks N     only for a devnet started with CVN_DEVNET_SWEEP_BLOCKS
  --vault-blocks N     only for a devnet started with CVN_DEVNET_VAULT_BLOCKS
  --help               this text

The index can be deleted at any time. The explorer builds it again from the
node's blocks.
";

struct Settings {
    check: bool,
    rules: Rules,
    node: String,
    listen: String,
    index: PathBuf,
    poll: Duration,
}

fn read_settings(arguments: &[String]) -> Result<Option<Settings>> {
    let mut check = false;
    let mut network = "cvn_testnet".to_string();
    let (mut node, mut listen, mut index) = (None, "127.0.0.1:8088".to_string(), None);
    let mut poll = 5u64;
    let (mut sweep_blocks, mut vault_blocks) = (None, None);

    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let mut value = |name: &str| -> Result<String> {
            rest.next()
                .cloned()
                .with_context(|| format!("{name} needs a value after it"))
        };
        match argument.as_str() {
            "check" => check = true,
            "--help" | "-h" | "help" => return Ok(None),
            "--network" => network = value("--network")?,
            "--node" => node = Some(value("--node")?),
            "--listen" => listen = value("--listen")?,
            "--index" => index = Some(PathBuf::from(value("--index")?)),
            "--poll-seconds" => {
                poll = value("--poll-seconds")?
                    .parse()
                    .context("--poll-seconds needs a whole number")?
            }
            "--sweep-blocks" => {
                sweep_blocks = Some(
                    value("--sweep-blocks")?
                        .parse::<i64>()
                        .context("--sweep-blocks needs a whole number")?,
                )
            }
            "--vault-blocks" => {
                vault_blocks = Some(
                    value("--vault-blocks")?
                        .parse::<i64>()
                        .context("--vault-blocks needs a whole number")?,
                )
            }
            other => {
                bail!("{other} is not an option this program knows. Run it with --help to see them")
            }
        }
    }

    if network != "devnet" && network != "cvn_testnet" {
        bail!("{network} is not a network this program knows (known: devnet, cvn_testnet)");
    }
    let mut rules = Rules::launch(&network);
    if sweep_blocks.is_some() || vault_blocks.is_some() {
        if network != "devnet" {
            bail!("--sweep-blocks and --vault-blocks are only for devnet");
        }
        if sweep_blocks.is_some_and(|blocks| blocks < 1)
            || vault_blocks.is_some_and(|blocks| blocks < 1)
        {
            bail!("--sweep-blocks and --vault-blocks need a number of blocks, 1 or more");
        }
        if let Some(blocks) = sweep_blocks {
            rules.sweep_interval_blocks = blocks;
        }
        if let Some(blocks) = vault_blocks {
            rules.vault_payout_blocks = blocks;
        }
    }
    let node = node.unwrap_or_else(|| rules.default_node_address().to_string());
    let index = index.unwrap_or_else(|| PathBuf::from(format!("explorer_{network}.db")));
    Ok(Some(Settings {
        check,
        rules,
        node,
        listen,
        index,
        poll: Duration::from_secs(poll.clamp(1, 60)),
    }))
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match read_settings(&arguments) {
        Ok(None) => {
            print!("{HELP}");
            Ok(())
        }
        Ok(Some(settings)) if settings.check => check(settings),
        Ok(Some(settings)) => serve(settings),
        Err(error) => Err(error),
    };
    if let Err(error) = outcome {
        eprintln!("cvn_explorer: {error:#}");
        std::process::exit(1);
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Following the node
// ---------------------------------------------------------------------------

/// Looks at the node every few seconds, for as long as the program runs.
/// What each look does, and what is said when one goes wrong, is in
/// `follow.rs`.
fn follow(app: Arc<App>, index: Index, node: HttpNode, poll: Duration) {
    let mut follower = Follower::new(index);
    let mut last_problem = String::new();
    let mut quiet_rounds = 0u32;
    loop {
        // A fault in the program itself must not leave the pages looking
        // healthy over an index that no longer moves. It is caught, said on
        // every page like any other problem, and the next look is tried.
        let looked = catch_unwind(AssertUnwindSafe(|| follower.look(&node, &app, now())));
        let outcome = match looked {
            Ok(outcome) => outcome,
            Err(_) => Err(Problem {
                shown: "The part of the explorer that follows its node failed. The reason is in the explorer's log."
                    .to_string(),
                cause: anyhow::anyhow!("the look at the node panicked; the lines above say where"),
            }),
        };
        match outcome {
            Ok(()) => {
                if !last_problem.is_empty() {
                    println!("the explorer is following its node again");
                    last_problem.clear();
                }
                app.set_status(|status| status.problem = None);
            }
            Err(problem) => {
                let full = format!("{} ({:#})", problem.shown, problem.cause);
                quiet_rounds += 1;
                if full != last_problem || quiet_rounds >= 60 {
                    eprintln!("PROBLEM: {full}");
                    last_problem = full;
                    quiet_rounds = 0;
                }
                app.set_status(|status| status.problem = Some(problem.shown));
            }
        }
        std::thread::sleep(poll);
    }
}

// ---------------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------------

fn serve(settings: Settings) -> Result<()> {
    let node = HttpNode::new(&settings.node)?;
    let index = Index::open(&settings.index, settings.rules.clone())?;
    let app = Arc::new(App::new(settings.rules.clone(), settings.index.clone()));
    app.refresh(index.conn())?;
    println!(
        "cvn_explorer: network {}, index file {}, pages at http://{}",
        settings.rules.network,
        settings.index.display(),
        settings.listen
    );
    match index.tip()? {
        Some(tip) => println!("the index holds blocks 0 to {}", tip.height),
        None => println!("the index is empty; reading the chain from block 0"),
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(32)
        .build()
        .context("the web server could not be started")?;
    let listen = settings.listen.clone();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(&listen))
        .with_context(|| format!("{listen} could not be listened on"))?;

    let follower = app.clone();
    let poll = settings.poll;
    std::thread::Builder::new()
        .name("follow".to_string())
        .spawn(move || follow(follower, index, node, poll))
        .context("the thread that follows the node could not be started")?;

    runtime.block_on(async move {
        let serving = Serving {
            app,
            room: Arc::new(Semaphore::new(64)),
        };
        let router = Router::new().fallback(handle).with_state(serving);
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
                println!("stopping");
            })
            .await
            .context("the web server stopped")
    })
}

fn plain_reply(status: u16, text: &str) -> Reply {
    Reply {
        status,
        content_type: "text/plain; charset=utf-8",
        body: text.to_string(),
        location: None,
    }
}

/// What every request handler is given.
#[derive(Clone)]
struct Serving {
    app: Arc<App>,
    /// Room for this many requests at once. One more is told to come back.
    room: Arc<Semaphore>,
}

async fn handle(State(serving): State<Serving>, method: Method, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return respond(
            plain_reply(
                405,
                "The explorer only answers GET.
",
            ),
            false,
        );
    }
    let Ok(_place) = serving.room.try_acquire() else {
        return respond(
            plain_reply(
                503,
                "The explorer is busy. Try again in a moment.
",
            ),
            false,
        );
    };
    let path = uri.path().to_string();
    let query = uri.query().unwrap_or("").to_string();
    let answering = serving.app.clone();
    let reply = tokio::task::spawn_blocking(move || answering.answer(&path, &query, now()))
        .await
        .unwrap_or_else(|_| {
            plain_reply(
                500,
                "The explorer could not answer.
",
            )
        });
    respond(reply, method == Method::HEAD)
}

fn respond(reply: Reply, head_only: bool) -> Response {
    let is_page = reply.content_type.starts_with("text/html");
    let body = if head_only { String::new() } else { reply.body };
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() =
        StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(reply.content_type),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // A block comes every 45 seconds, so an answer may be kept for a few.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=5"),
    );
    if is_page {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'none'; style-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
            ),
        );
    } else {
        // Open to any page or program: everything here is public and
        // read-only.
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    }
    if let Some(location) = reply.location
        && let Ok(value) = HeaderValue::from_str(&location)
    {
        headers.insert(header::LOCATION, value);
    }
    response
}

// ---------------------------------------------------------------------------
// Checking the index against the node
// ---------------------------------------------------------------------------

fn check(settings: Settings) -> Result<()> {
    let node = HttpNode::new(&settings.node)?;
    let mut index = Index::open(&settings.index, settings.rules.clone())?;
    let mut differences: Vec<String> = Vec::new();

    // The node may add a block while it is being asked. So the index is
    // brought in step, the node's figures are read, and if the node has
    // moved on meanwhile it is all done again.
    let mut compared = false;
    for _ in 0..5 {
        if let Synced::NodeBehind {
            node_height,
            index_height,
        } = sync_once(&mut index, &node, &mut |_, _| {})?
        {
            bail!(
                "the node is at block {node_height}, behind the index at {index_height}. There is nothing to compare until the node has caught up"
            );
        }
        let tip = index.tip()?.context("the node has no blocks")?;
        let figures = node.figures()?;
        let balances = node.balances()?;
        let after = node.tip()?;
        if figures.hash != tip.hash || after.hash != tip.hash {
            continue;
        }
        compared = true;
        println!("Comparing at block {} ({}).", tip.height, tip.hash);

        let issued = settings.rules.issued_units_through(tip.height);
        println!(
            "Issued through this block by the schedule: {} CVN.",
            cvn(issued)
        );
        println!(
            "The index: vault {} CVN, set aside {} CVN, circulating {} CVN.",
            cvn(tip.vault_units),
            cvn(tip.set_aside_units),
            cvn(tip.issued_units - tip.vault_units)
        );
        println!(
            "The node:  vault {} CVN, set aside {} CVN.",
            cvn(figures.vault_units),
            cvn(figures.set_aside_units)
        );
        if tip.issued_units != issued {
            differences.push(format!(
                "the index says {} CVN issued, the schedule {}",
                cvn(tip.issued_units),
                cvn(issued)
            ));
        }
        if figures.vault_units != tip.vault_units {
            differences.push("the vault differs".to_string());
        }
        if figures.set_aside_units != tip.set_aside_units {
            differences.push("what is set aside differs".to_string());
        }

        // The node gives each balance in CVN as a decimal number. Turned
        // back into units that is exact for a balance under about 22
        // million CVN. Above that it can be a unit or two out, so a larger
        // balance is held to be the same if it is within four units.
        let mut ours: BTreeMap<String, i64> = BTreeMap::new();
        {
            let mut statement = index
                .conn()
                .prepare("SELECT address, balance_units FROM addresses WHERE balance_units > 0")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                ours.insert(row.get(0)?, row.get(1)?);
            }
        }
        let theirs: BTreeMap<String, i64> = balances
            .iter()
            .map(|(address, amount)| (address.clone(), (amount * 1e8).round() as i64))
            .collect();
        println!(
            "Addresses holding coins: {} in the index, {} at the node.",
            ours.len(),
            theirs.len()
        );
        let mut differing = 0;
        for (address, units) in &theirs {
            let same = match ours.get(address) {
                Some(held) if *units < (1i64 << 51) => held == units,
                Some(held) => (held - units).abs() <= 4,
                None => false,
            };
            if !same {
                differing += 1;
                if differing <= 10 {
                    differences.push(format!(
                        "address {address}: the node says {} CVN, the index {}",
                        cvn(*units),
                        ours.get(address)
                            .map(|units| cvn(*units))
                            .unwrap_or_else(|| "nothing".to_string())
                    ));
                }
            }
        }
        for address in ours.keys() {
            if !theirs.contains_key(address) {
                differing += 1;
                if differing <= 10 {
                    differences.push(format!(
                        "address {address} holds coins in the index and none at the node"
                    ));
                }
            }
        }
        if differing > 10 {
            differences.push(format!("and {} more addresses differ", differing - 10));
        }
        break;
    }
    if !compared {
        bail!("the node kept adding blocks while it was being asked; try again");
    }

    println!("Counting every coin in the index again...");
    differences.extend(index.recount()?);

    if differences.is_empty() {
        println!("Nothing differs.");
        Ok(())
    } else {
        for difference in &differences {
            println!("DIFFERS: {difference}");
        }
        bail!("{} things differ", differences.len())
    }
}
