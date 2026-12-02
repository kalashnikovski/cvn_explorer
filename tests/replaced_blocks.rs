//! A node may replace up to 100 of its own newest blocks with a competing
//! branch. The explorer must follow: the replaced blocks come out of the
//! index and the new ones go in, and nothing of the replaced blocks is left
//! behind. Each test here ends by holding the index against one that never
//! saw the replaced blocks at all.

mod common;

use common::*;
use cvn_explorer::answers::{self, Found};
use cvn_explorer::index::Index;
use cvn_explorer::node::Block;
use cvn_explorer::rules::Rules;
use cvn_explorer::sync::{Synced, sync_once};

fn rules() -> Rules {
    Rules::launch("devnet")
}

fn follow(index: &mut Index, node: &MemoryNode) -> anyhow::Result<Synced> {
    sync_once(index, node, &mut |_, _| {})
}

/// An index that read this chain from its first block and saw nothing else.
fn fresh_index_of(chain: &[Block], rules: &Rules) -> Index {
    let mut index = Index::in_memory(rules.clone()).unwrap();
    index.append(chain).unwrap();
    index
}

/// Eight blocks mined by Anna, then a block in which Anna pays Ben 20 CVN
/// with a fee, then a block in which Ben pays Cara 5 CVN.
fn chain_with_two_transfers() -> Vec<Block> {
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 8);
    let to_ben = transfer(
        "TX_anna_pays_ben",
        ANNA,
        &[(&reward_id("a", 1), 0, FIFTY)],
        &[(BEN, 2_000_000_000), (ANNA, 2_999_000_000)],
    );
    // The fee of 0.01 CVN is the miner's, on top of the 50.
    let ninth = block_on(
        chain.last().unwrap(),
        "a",
        ANNA,
        &[(ANNA, FIFTY + 1_000_000)],
        vec![to_ben],
    );
    chain.push(ninth);
    let to_cara = transfer(
        "TX_ben_pays_cara",
        BEN,
        &[("TX_anna_pays_ben", 0, 2_000_000_000)],
        &[(CARA, 500_000_000), (BEN, 1_500_000_000)],
    );
    let tenth = block_on(
        chain.last().unwrap(),
        "a",
        ANNA,
        &[(ANNA, FIFTY)],
        vec![to_cara],
    );
    chain.push(tenth);
    chain
}

#[test]
fn a_replaced_block_is_taken_out_and_the_new_one_put_in() {
    let rules = rules();
    let chain = chain_with_two_transfers();
    let node = MemoryNode::new(chain.clone());
    let mut index = Index::in_memory(rules.clone()).unwrap();
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 0,
            added: 11,
            height: 10
        }
    );
    assert_eq!(balance_of(&index, BEN), 1_500_000_000);
    assert_eq!(balance_of(&index, CARA), 500_000_000);

    // The node replaces its newest block with another at the same height,
    // mined by Dan, that does not hold Ben's transfer.
    let mut replaced = chain[..10].to_vec();
    let other_tenth = block_on(&chain[9], "d", DAN, &[(DAN, FIFTY)], vec![]);
    replaced.push(other_tenth.clone());
    node.set_chain(replaced.clone());

    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 1,
            added: 1,
            height: 10
        }
    );
    assert_eq!(index.hash_at(10).unwrap(), Some(other_tenth.hash.clone()));

    // Ben's transfer to Cara is in no block now: Ben has his 20 CVN back in
    // one coin, Cara has nothing, and the transfer cannot be found.
    assert_eq!(balance_of(&index, BEN), 2_000_000_000);
    assert_eq!(balance_of(&index, CARA), 0);
    assert_eq!(
        answers::find(index.conn(), "TX_ben_pays_cara").unwrap(),
        None
    );
    assert_eq!(answers::find(index.conn(), &chain[10].hash).unwrap(), None);
    assert_eq!(
        answers::find(index.conn(), &other_tenth.hash).unwrap(),
        Some(Found::Block(10))
    );
    let tip = index.tip().unwrap().unwrap();
    let cara = answers::address(index.conn(), &rules, &tip, CARA, Default::default()).unwrap();
    assert!(
        !cara.seen,
        "an address only a replaced block paid is not known any more"
    );
    let ben = answers::address(index.conn(), &rules, &tip, BEN, Default::default()).unwrap();
    assert_eq!((ben.coin_count, ben.transaction_count), (1, 1));

    // Anna's transfer to Ben, one block down, was not replaced.
    let kept = answers::transaction(index.conn(), &rules, &tip, "TX_anna_pays_ben")
        .unwrap()
        .unwrap();
    assert_eq!((kept.block_height, kept.blocks_on_top), (9, 1));
    assert_eq!(kept.outputs[0].state, "unspent");

    // Supply is 50 CVN a block, whichever blocks they are.
    assert_eq!(answers::supply(&rules, &tip).circulating_units, 10 * FIFTY);
    assert_eq!(index.recount().unwrap(), Vec::<String>::new());
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&replaced, &rules))
    );
}

#[test]
fn several_replaced_blocks_and_a_longer_branch_are_followed_in_one_step() {
    let rules = rules();
    let chain = chain_with_two_transfers();
    let node = MemoryNode::new(chain.clone());
    let mut index = Index::in_memory(rules.clone()).unwrap();
    follow(&mut index, &node).unwrap();

    // The node drops its last three blocks, both transfers with them, for a
    // branch of five mined by Dan.
    let mut replaced = chain[..8].to_vec();
    grow(&mut replaced, "d", DAN, 5);
    node.set_chain(replaced.clone());

    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 3,
            added: 5,
            height: 12
        }
    );
    assert_eq!(balance_of(&index, BEN), 0);
    assert_eq!(balance_of(&index, CARA), 0);
    assert_eq!(balance_of(&index, DAN), 5 * FIFTY);
    assert_eq!(balance_of(&index, ANNA), 7 * FIFTY);
    assert_eq!(
        answers::find(index.conn(), "TX_anna_pays_ben").unwrap(),
        None
    );
    let tip = index.tip().unwrap().unwrap();
    assert_eq!(answers::supply(&rules, &tip).circulating_units, 12 * FIFTY);
    let miners = answers::miners(index.conn(), &tip).unwrap();
    assert_eq!(miners.day.blocks, 12);
    assert_eq!(
        (
            miners.day.miners[0].address.as_str(),
            miners.day.miners[0].blocks
        ),
        (ANNA, 7)
    );
    assert_eq!(
        (
            miners.day.miners[1].address.as_str(),
            miners.day.miners[1].blocks
        ),
        (DAN, 5)
    );
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&replaced, &rules))
    );

    // In step now: another look changes nothing and asks the node once.
    let before = node.questions.get();
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::InStep { height: 12 }
    );
    assert_eq!(node.questions.get() - before, 1);
}

#[test]
fn a_shorter_branch_is_followed_too() {
    // A node chooses by work, not by length, so the branch it moves to can
    // have fewer blocks.
    let rules = rules();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 20);
    let node = MemoryNode::new(chain.clone());
    let mut index = Index::in_memory(rules.clone()).unwrap();
    follow(&mut index, &node).unwrap();

    let mut replaced = chain[..15].to_vec();
    grow(&mut replaced, "d", DAN, 2);
    node.set_chain(replaced.clone());
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 6,
            added: 2,
            height: 16
        }
    );
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&replaced, &rules))
    );
}

#[test]
fn a_hundred_replaced_blocks_are_followed_and_so_are_more() {
    let rules = rules();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 300);
    let mut node = MemoryNode::new(chain.clone());
    node.batch = 64; // several batches for one replacement
    let mut index = Index::in_memory(rules.clone()).unwrap();
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 0,
            added: 301,
            height: 300
        }
    );

    // Exactly the 100 a node may replace.
    let mut replaced = chain[..201].to_vec();
    grow(&mut replaced, "d", DAN, 101);
    node.set_chain(replaced.clone());
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 100,
            added: 101,
            height: 301
        }
    );
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&replaced, &rules))
    );

    // More than a node replaces by itself: the node was re-synced by hand,
    // or the explorer pointed at another node. The index still follows.
    let mut far = chain[..101].to_vec();
    grow(&mut far, "e", BEN, 250);
    node.set_chain(far.clone());
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 201,
            added: 250,
            height: 350
        }
    );
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&far, &rules))
    );
}

#[test]
fn a_replacement_that_lands_between_two_questions_does_no_harm() {
    // The explorer asks for the newest block, then for blocks. If the node
    // changes branch in between, the blocks it hands out do not fit the
    // index. Nothing must be stored, and the next look must put it right.
    let rules = rules();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain.clone());
    let mut index = Index::in_memory(rules.clone()).unwrap();
    follow(&mut index, &node).unwrap();

    // The node gets one more block; the explorer sees that; and before it
    // fetches, the node moves to a branch that parts three blocks down.
    let mut longer = chain.clone();
    grow(&mut longer, "a", ANNA, 1);
    node.set_chain(longer);
    let mut other = chain[..8].to_vec();
    grow(&mut other, "d", DAN, 6);
    *node.switch_when_asked_for_blocks.borrow_mut() = Some(other.clone());

    let before = everything_in(&index);
    let failed = follow(&mut index, &node).unwrap_err();
    assert!(format!("{failed:#}").contains("not built on"), "{failed:#}");
    assert_eq!(
        everything_in(&index),
        before,
        "nothing of the ill-fitting blocks was stored"
    );

    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 3,
            added: 6,
            height: 13
        }
    );
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&other, &rules))
    );
}

#[test]
fn a_node_that_is_only_behind_changes_nothing() {
    let rules = rules();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain.clone());
    let mut index = Index::in_memory(rules.clone()).unwrap();
    follow(&mut index, &node).unwrap();
    let before = everything_in(&index);

    // The explorer is pointed at a node that has not caught up yet. Its
    // blocks are the index's own first seven. Nothing is taken out.
    node.set_chain(chain[..7].to_vec());
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::NodeBehind {
            node_height: 6,
            index_height: 10
        }
    );
    assert_eq!(everything_in(&index), before);
}

#[test]
fn a_node_on_another_network_is_not_followed() {
    let rules = rules();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 10);
    let node = MemoryNode::new(chain);
    let mut index = Index::in_memory(rules).unwrap();
    follow(&mut index, &node).unwrap();
    let before = everything_in(&index);

    // A network that was started again: another first block.
    let mut restarted = first_block();
    restarted.hash = format!("{:0>64}", "9e1");
    restarted.timestamp += 1000;
    let mut other = vec![restarted];
    grow(&mut other, "z", DAN, 30);
    node.set_chain(other);

    let refused = follow(&mut index, &node).unwrap_err();
    assert!(
        format!("{refused:#}").contains("delete the index file"),
        "{refused:#}"
    );
    assert_eq!(
        everything_in(&index),
        before,
        "the index is left as it was, for a person to decide"
    );
}

#[test]
fn replaced_blocks_that_swept_coins_and_paid_from_the_vault_are_undone_exactly() {
    // The Go node's chain has sweeps, coins set aside, fifths gone to the
    // vault and vault payouts in its last forty blocks. The node replaces
    // those forty with forty-five that pay nobody, so every reward goes to
    // the vault.
    let go = go_chain();
    let all = go.all_blocks();
    let node = MemoryNode::new(all.clone());
    let mut index = Index::in_memory(go.rules.clone()).unwrap();
    follow(&mut index, &node).unwrap();
    assert_eq!(height_of(&index), 100);

    let mut replaced = all[..61].to_vec();
    for _ in 0..45 {
        let block = block_on(replaced.last().unwrap(), "d", DAN, &[], vec![]);
        replaced.push(block);
    }
    node.set_chain(replaced.clone());
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 40,
            added: 45,
            height: 105
        }
    );
    assert_eq!(index.recount().unwrap(), Vec::<String>::new());
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&replaced, &go.rules))
    );

    // And back to the node's first chain, as if the first branch won after
    // all: the index is what it was at the start.
    node.set_chain(all.clone());
    assert_eq!(
        follow(&mut index, &node).unwrap(),
        Synced::Changed {
            removed: 45,
            added: 40,
            height: 100
        }
    );
    assert_eq!(everything_in(&index), everything_in(&go.index()));
}

#[test]
fn where_two_long_chains_part_is_found_in_a_few_questions() {
    // A node re-synced onto a branch that parted long ago. Walking down a
    // block at a time would ask the node thousands of questions.
    let rules = rules();
    let mut chain = vec![first_block()];
    grow(&mut chain, "a", ANNA, 3000);
    let node = MemoryNode::new(chain.clone());
    let mut index = Index::in_memory(rules.clone()).unwrap();
    follow(&mut index, &node).unwrap();

    for parted_after in [2999usize, 2998, 2990, 2900, 1500, 700, 1, 0] {
        let gone = 3000 - parted_after as i64;
        let mut other = chain[..=parted_after].to_vec();
        grow(
            &mut other,
            &format!("b{parted_after}x"),
            DAN,
            gone as usize + 1,
        );
        node.set_chain(other.clone());
        let before = node.questions.get();
        let synced = follow(&mut index, &node).unwrap();
        let asked = node.questions.get() - before;
        assert_eq!(
            synced,
            Synced::Changed {
                removed: gone,
                added: gone + 1,
                height: 3001
            }
        );
        // One question for the newest block, up to about 25 for the
        // search, and one for each batch of 512 blocks fetched.
        assert!(
            asked <= 35,
            "{asked} questions to find a parting {gone} blocks down"
        );
        assert_eq!(
            index.hash_at(parted_after as i64 + 1).unwrap(),
            Some(other[parted_after + 1].hash.clone())
        );
        assert_eq!(
            index.hash_at(parted_after as i64).unwrap(),
            Some(chain[parted_after].hash.clone())
        );

        // Back to the first chain for the next case.
        node.set_chain(chain.clone());
        follow(&mut index, &node).unwrap();
    }
    assert_eq!(
        everything_in(&index),
        everything_in(&fresh_index_of(&chain, &rules))
    );
}
