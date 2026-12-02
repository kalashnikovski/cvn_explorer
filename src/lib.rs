//! The Covenant Standard (CVN) block explorer.
//!
//! A program of its own. It reads blocks from a running CVN node over the
//! node's ordinary HTTP answers, keeps its own index of them in one file,
//! and serves web pages and JSON from that index. It asks nothing new of
//! the node and the node knows nothing of it.
//!
//!   `rules`    the figures of the chain the explorer has to know
//!   `node`     what it asks a node, and the shape of the answers
//!   `index`    its own index: blocks in, blocks out again
//!   `sync`     following a node, through replaced blocks too
//!   `follow`   one look at the node, and what is said when it goes wrong
//!   `answers`  what it answers, as figures
//!   `pages`    the same answers laid out for people
//!   `web`      which address serves what

pub mod answers;
pub mod follow;
pub mod index;
pub mod node;
pub mod pages;
pub mod rules;
pub mod sync;
pub mod web;
