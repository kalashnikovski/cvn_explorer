//! The person who runs the explorer relies on what it tells him. These
//! tests are about the moments when what it shows may be wrong or old: each
//! must become a sentence that is shown for as long as it lasts, and none
//! may clear itself while the cause is still there.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use cvn_explorer::follow::{BLOCKS_NOT_TAKEN, DOES_NOT_ADD_UP, Follower, NODE_SILENT, Problem};
use cvn_explorer::index::Index;
use cvn_explorer::rules::Rules;
use cvn_explorer::web::{App, Site, route};
use serde_json::Value;

const NOW: i64 = 1_800_000_000;

fn start(rules: &Rules) -> (Follower, App) {
    let mut follower = Follower::new(Index::in_memory(rules.clone()).unwrap());
    follower.second_reading_after = Duration::ZERO;
    (
        follower,
        App::new(rules.clone(), PathBuf::from("not-used-in-these-tests")),
    )
}

/// What a visitor is told, as `/api/status` would say it. Like the
/// program's own loop, it records the outcome of the look first.
fn told(follower: &Follower, app: &App, outcome: &Result<(), Problem>, now: i64) -> Value {
    app.set_status(|status| {
        status.problem = outcome.as_ref().err().map(|problem| problem.shown.clone())
    });
    let site = Site {
        rules: &app.rules,
        snapshot: app.snapshot(),
        status: app.status(),
        now,
    };
    serde_json::from_str(&route(&site, follower.index().conn(), "/api/status", "").body).unwrap()
}

#[test]
fn a_look_brings_the_index_and_the_figures_in_step() {
    let rules = Rules::launch("devnet");
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain.clone());
    let (mut follower, app) = start(&rules);

    let outcome = follower.look(&node, &app, NOW);
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(height_of(follower.index()), 10);
    assert_eq!(app.snapshot_hash(), Some(chain[10].hash.clone()));
    assert_eq!(app.snapshot().unwrap().supply.circulating_units, 10 * FIFTY);
    let status = told(&follower, &app, &outcome, NOW + 3);
    assert_eq!(
        (status["in_step"].as_bool(), status["node_height"].as_i64()),
        (Some(true), Some(10))
    );

    // A new block: the figures handed out from memory move with it.
    grow(&mut chain, "a", ANNA, 1);
    node.set_chain(chain.clone());
    assert!(follower.look(&node, &app, NOW + 45).is_ok());
    assert_eq!(app.snapshot_hash(), Some(chain[11].hash.clone()));
    assert_eq!(app.snapshot().unwrap().supply.circulating_units, 11 * FIFTY);
}

#[test]
fn a_difference_from_the_nodes_own_figures_is_said_until_a_comparison_agrees() {
    let rules = Rules::launch("devnet");
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain.clone());
    let (mut follower, app) = start(&rules);

    // The node says it has 7 units in its vault. The explorer counts none.
    node.own_figures.set((7, 0));
    let outcome = follower.look(&node, &app, NOW);
    let problem = outcome.as_ref().unwrap_err();
    assert!(
        problem.shown.contains("cannot be relied on"),
        "{}",
        problem.shown
    );
    assert!(problem.shown.contains("At block 10"));
    assert_eq!(told(&follower, &app, &outcome, NOW)["in_step"], false);

    // Nothing has changed five seconds later, and ten: it is still said.
    // (It used to be said for one look and then forgotten.)
    for later in [5, 10, 15] {
        let outcome = follower.look(&node, &app, NOW + later);
        assert!(
            outcome.is_err(),
            "the difference was forgotten after {later} seconds"
        );
        let status = told(&follower, &app, &outcome, NOW + later);
        assert_eq!(status["in_step"], false);
        assert!(
            status["problem"]
                .as_str()
                .unwrap()
                .contains("cannot be relied on")
        );
    }

    // A new block does not clear it either, while the node still differs.
    grow(&mut chain, "a", ANNA, 1);
    node.set_chain(chain.clone());
    let outcome = follower.look(&node, &app, NOW + 45);
    assert!(outcome.as_ref().unwrap_err().shown.contains("At block 11"));
    // The blocks themselves are still followed meanwhile.
    assert_eq!(height_of(follower.index()), 11);

    // Only a comparison that agrees clears it.
    node.own_figures.set((0, 0));
    let outcome = follower.look(&node, &app, NOW + 50);
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(told(&follower, &app, &outcome, NOW + 50)["in_step"], true);
}

#[test]
fn the_nodes_figures_are_compared_once_a_block_and_not_at_every_look() {
    let rules = Rules::launch("devnet");
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 3);
    let node = MemoryNode::new(chain);
    let (mut follower, app) = start(&rules);
    follower.look(&node, &app, NOW).unwrap();
    // In step and already compared at this block: one question for the
    // look, one for bringing the index in step, and no more.
    let before = node.questions.get();
    follower.look(&node, &app, NOW + 5).unwrap();
    assert_eq!(node.questions.get() - before, 2);
}

#[test]
fn a_node_that_stops_answering_is_said_without_naming_any_machine() {
    let rules = Rules::launch("devnet");
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 5);
    let node = MemoryNode::new(chain);
    let (mut follower, app) = start(&rules);
    follower.look(&node, &app, NOW).unwrap();

    node.silent.set(true);
    let outcome = follower.look(&node, &app, NOW + 5);
    let problem = outcome.as_ref().unwrap_err();
    assert_eq!(problem.shown, NODE_SILENT);
    // The log gets the whole cause. A page gets the sentence and no more.
    assert!(format!("{:#}", problem.cause).contains("203.0.113.7"));
    let status = told(&follower, &app, &outcome, NOW + 5);
    assert_eq!(status["in_step"], false);
    assert!(!status.to_string().contains("203.0.113.7"));

    // If the part that follows the node stopped altogether, nothing would
    // record a problem. The silence itself is noticed.
    app.set_status(|status| status.problem = None);
    let site = Site {
        rules: &rules,
        snapshot: app.snapshot(),
        status: app.status(),
        now: NOW + 600,
    };
    let status: Value =
        serde_json::from_str(&route(&site, follower.index().conn(), "/api/status", "").body)
            .unwrap();
    assert_eq!(status["in_step"], false);
    assert!(
        status["problem"]
            .as_str()
            .unwrap()
            .contains("has not heard from its node for 10 minutes")
    );

    node.silent.set(false);
    let outcome = follower.look(&node, &app, NOW + 700);
    assert!(outcome.is_ok());
    assert_eq!(told(&follower, &app, &outcome, NOW + 701)["in_step"], true);
}

#[test]
fn a_node_that_is_behind_the_explorer_is_not_called_in_step() {
    let rules = Rules::launch("devnet");
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain.clone());
    let (mut follower, app) = start(&rules);
    follower.look(&node, &app, NOW).unwrap();

    node.set_chain(chain[..7].to_vec());
    let outcome = follower.look(&node, &app, NOW + 5);
    assert!(
        outcome.is_ok(),
        "nothing is wrong with the index: {outcome:?}"
    );
    assert_eq!(height_of(follower.index()), 10);
    let status = told(&follower, &app, &outcome, NOW + 5);
    assert_eq!(status["in_step"], false);
    assert!(
        status["problem"]
            .as_str()
            .unwrap()
            .contains("is at block 6, behind the 10 blocks")
    );
}

#[test]
fn a_node_on_another_network_is_not_read_from_at_all() {
    // The explorer was started for the CVN Testnet and pointed at a devnet
    // node. Not one block may be stored or shown.
    let rules = Rules::launch("cvn_testnet");
    let mut chain = vec![first_block()]; // says "network devnet"
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain);
    let (mut follower, app) = start(&rules);

    let outcome = follower.look(&node, &app, NOW);
    let problem = outcome.as_ref().unwrap_err();
    assert_eq!(problem.shown, BLOCKS_NOT_TAKEN);
    assert!(format!("{:#}", problem.cause).contains("does not say it is the cvn_testnet network"));
    assert_eq!(height_of(follower.index()), -1);
    assert_eq!(everything_in(follower.index()), Vec::<String>::new());
    assert!(app.snapshot().is_none());
    assert_eq!(told(&follower, &app, &outcome, NOW)["in_step"], false);
}

#[test]
fn after_replaced_blocks_every_coin_is_counted_again_and_a_wrong_count_is_never_forgotten() {
    let rules = Rules::launch("devnet");
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain.clone());
    let (mut follower, app) = start(&rules);
    follower.look(&node, &app, NOW).unwrap();

    // An honest replacement passes the recount.
    let mut replaced = chain[..9].to_vec();
    grow(&mut replaced, "d", DAN, 3);
    node.set_chain(replaced.clone());
    let outcome = follower.look(&node, &app, NOW + 45);
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(height_of(follower.index()), 11);

    // Now a running figure goes wrong behind the explorer's back, as a
    // fault in taking blocks out would leave it. Nothing notices while
    // blocks are only added: the sum each block must pass does not read it.
    follower
        .index()
        .conn()
        .execute(
            "UPDATE addresses SET balance_units = balance_units + 1 WHERE address = ?1",
            [ANNA],
        )
        .unwrap();
    grow(&mut replaced, "d", DAN, 1);
    node.set_chain(replaced.clone());
    assert!(follower.look(&node, &app, NOW + 90).is_ok());

    // The next replacement counts every coin again and finds it.
    let mut again = replaced[..12].to_vec();
    grow(&mut again, "e", BEN, 2);
    node.set_chain(again.clone());
    let outcome = follower.look(&node, &app, NOW + 135);
    let problem = outcome.as_ref().unwrap_err();
    assert_eq!(problem.shown, DOES_NOT_ADD_UP);
    assert!(format!("{:#}", problem.cause).contains(ANNA));

    // It stays said through later looks and later blocks, until the index
    // is built again.
    grow(&mut again, "e", BEN, 1);
    node.set_chain(again);
    for later in [140, 180] {
        let outcome = follower.look(&node, &app, NOW + later);
        assert_eq!(outcome.as_ref().unwrap_err().shown, DOES_NOT_ADD_UP);
        assert_eq!(
            told(&follower, &app, &outcome, NOW + later)["in_step"],
            false
        );
    }
}
