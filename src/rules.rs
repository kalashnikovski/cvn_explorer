//! THE FIGURES OF THE CHAIN THAT THE EXPLORER NEEDS
//!
//! The explorer does not judge blocks. Its node has done that. But to say
//! what an address holds it must count coins the way a node does, and three
//! rules change coins without any transfer:
//!
//!   - the reward schedule: 50 CVN a block, halved every seven years;
//!   - the vault: what a miner does not claim goes into it, and every block
//!     pays a small part of it out to its miner;
//!   - the sweep: a coin unmoved for seven years has a fifth set aside on
//!     it, and a fifth nobody took back goes to the vault seven years later.
//!
//! These are the same figures as `NewGenesisEconomics` in the node
//! (`node/chain_params.go`), and the same arithmetic as `sweep.go` and
//! `vault.go`. If the node's figures change, these must change with them.
//! The explorer checks itself after every block: what the schedule has
//! issued must equal the coins people hold, plus what is set aside on them,
//! plus the vault. It stops rather than show figures that do not add up.

use serde::{Deserialize, Serialize};

/// The number of smallest units in one CVN.
pub const UNITS_PER_CVN: i64 = 100_000_000;

/// The largest amount a node accepts anywhere: 2,100,000,000 CVN, far more
/// than will ever exist.
pub const MOST_UNITS: i64 = 2_100_000_000 * UNITS_PER_CVN;

/// The name the mining algorithm is published under.
pub const ALGORITHM: &str = "RandomX (CVN settings)";

/// The figures of one network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// The network's name, as the node writes it in its first block.
    pub network: String,
    /// Target seconds per block.
    pub block_seconds: i64,
    /// Blocks in one epoch of the reward schedule (seven years).
    pub epoch_blocks: i64,
    /// Epochs that carry a reward.
    pub emission_epochs: i64,
    /// Reward of a block in the first epoch, in units.
    pub initial_reward_units: i64,
    /// A coin unmoved this many blocks is swept. Nought: no sweep.
    pub sweep_interval_blocks: i64,
    /// A sweep sets aside one part in this many (5 is a fifth).
    pub sweep_divisor: i64,
    /// Each block pays out the vault divided by this. Nought: no payout.
    pub vault_payout_blocks: i64,
    /// The smallest coin a transfer may make.
    pub min_output_units: i64,
    /// A node will not replace more of its own blocks than this.
    pub reorg_limit_blocks: i64,
}

impl Rules {
    /// The launch figures, confirmed on 13 November 2026, for a network of
    /// the given name. Every public network uses them.
    pub fn launch(network: &str) -> Rules {
        Rules {
            network: network.to_string(),
            block_seconds: 45,
            epoch_blocks: 4_905_600,
            emission_epochs: 7,
            initial_reward_units: 50 * UNITS_PER_CVN,
            sweep_interval_blocks: 4_905_600,
            sweep_divisor: 5,
            vault_payout_blocks: 9_811_200,
            min_output_units: 10_000,
            reorg_limit_blocks: 100,
        }
    }

    /// The port a node of this network answers on, on its own machine.
    pub fn default_node_address(&self) -> &'static str {
        if self.network == "devnet" {
            "http://127.0.0.1:28081"
        } else {
            "http://127.0.0.1:18081"
        }
    }

    /// The last height that carries a reward.
    pub fn emission_end_height(&self) -> i64 {
        self.epoch_blocks * self.emission_epochs
    }

    /// The new coins a block at this height issues. The first block of all
    /// (height 0) issues nothing.
    pub fn reward_units_at(&self, height: i64) -> i64 {
        if height < 1 || height > self.emission_end_height() {
            return 0;
        }
        let epoch = (height - 1) / self.epoch_blocks;
        self.initial_reward_units >> epoch
    }

    /// Everything the schedule has issued through this height.
    pub fn issued_units_through(&self, height: i64) -> i64 {
        let mut total = 0;
        for epoch in 0..self.emission_epochs {
            let before = epoch * self.epoch_blocks;
            if height <= before {
                break;
            }
            let blocks = (height - before).min(self.epoch_blocks);
            total += blocks * (self.initial_reward_units >> epoch);
        }
        total
    }

    /// Everything that will ever be issued.
    pub fn max_supply_units(&self) -> i64 {
        self.issued_units_through(self.emission_end_height())
    }

    /// The first height after `height` at which the reward is halved. None
    /// once the last halving has passed.
    pub fn next_halving_height(&self, height: i64) -> Option<i64> {
        let epoch = if height < 1 {
            0
        } else {
            (height - 1) / self.epoch_blocks
        };
        if epoch + 1 >= self.emission_epochs {
            return None;
        }
        Some((epoch + 1) * self.epoch_blocks + 1)
    }

    /// What a block pays its miner out of the vault, given the vault as it
    /// stood after the block before.
    pub fn vault_payout_units(&self, vault_before_units: i64) -> i64 {
        if self.vault_payout_blocks > 0 {
            vault_before_units / self.vault_payout_blocks
        } else {
            0
        }
    }

    /// Whether this network sweeps long-unmoved coins.
    pub fn sweeps(&self) -> bool {
        self.sweep_interval_blocks > 0 && self.sweep_divisor > 0
    }

    /// Splits a coin's amount into the part a sweep sets aside on it and the
    /// part that stays its amount. A coin so small that what stayed would be
    /// under the smallest coin allowed is set aside whole.
    pub fn sweep_amounts(&self, units: i64) -> (i64, i64) {
        if units <= 0 {
            return (0, 0);
        }
        let set_aside = units / self.sweep_divisor;
        let kept = units - set_aside;
        if set_aside == 0 || kept < self.min_output_units.max(1) {
            return (units, 0);
        }
        (set_aside, kept)
    }

    /// The block at whose end the sweep next changes a coin of this age, if
    /// it has not been spent by then.
    pub fn sweep_at(&self, age: i64) -> Option<i64> {
        if !self.sweeps() || age < 1 {
            return None;
        }
        Some(age + self.sweep_interval_blocks)
    }

    /// Blocks in a day at the target pace.
    pub fn blocks_per_day(&self) -> i64 {
        86_400 / self.block_seconds
    }
}

/// Writes an amount of units as CVN with up to eight decimals, the way the
/// node does: "50", "0.5", "12.00000001".
pub fn cvn(units: i64) -> String {
    let sign = if units < 0 { "-" } else { "" };
    let units = units.unsigned_abs();
    let per = UNITS_PER_CVN as u64;
    let (whole, fraction) = (units / per, units % per);
    if fraction == 0 {
        return format!("{sign}{whole}");
    }
    let text = format!("{sign}{whole}.{fraction:08}");
    text.trim_end_matches('0').to_string()
}

/// Writes an amount as a JSON number with all eight decimals, for trackers
/// that ask for "a number with decimals".
pub fn cvn_decimal(units: i64) -> String {
    let sign = if units < 0 { "-" } else { "" };
    let units = units.unsigned_abs();
    let per = UNITS_PER_CVN as u64;
    format!("{sign}{}.{:08}", units / per, units % per)
}

/// Writes an amount for a page, with commas between the thousands.
pub fn cvn_grouped(units: i64) -> String {
    let plain = cvn(units);
    let (whole, fraction) = match plain.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (plain.as_str(), None),
    };
    let (sign, digits) = match whole.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", whole),
    };
    format!(
        "{sign}{}{}",
        group_thousands(digits),
        fraction.map(|f| format!(".{f}")).unwrap_or_default()
    )
}

/// Puts commas between the thousands of a run of digits.
pub fn group_thousands(digits: &str) -> String {
    let mut grouped = String::new();
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reward_is_fifty_then_halves_each_epoch_and_ends() {
        let rules = Rules::launch("devnet");
        assert_eq!(rules.reward_units_at(0), 0);
        assert_eq!(rules.reward_units_at(1), 50 * UNITS_PER_CVN);
        assert_eq!(rules.reward_units_at(4_905_600), 50 * UNITS_PER_CVN);
        assert_eq!(rules.reward_units_at(4_905_601), 25 * UNITS_PER_CVN);
        assert_eq!(
            rules.reward_units_at(rules.emission_end_height()),
            78_125_000
        );
        assert_eq!(rules.reward_units_at(rules.emission_end_height() + 1), 0);
    }

    #[test]
    fn everything_ever_issued_is_486_727_500_cvn() {
        let rules = Rules::launch("devnet");
        assert_eq!(cvn(rules.max_supply_units()), "486727500");
        assert_eq!(rules.max_supply_units(), 48_672_750_000_000_000);
    }

    #[test]
    fn what_is_issued_through_a_height_is_the_rewards_added_up() {
        let mut rules = Rules::launch("devnet");
        rules.epoch_blocks = 30;
        rules.emission_epochs = 3;
        let mut sum = 0;
        for height in 0..=120 {
            sum += rules.reward_units_at(height);
            assert_eq!(
                rules.issued_units_through(height),
                sum,
                "at height {height}"
            );
        }
        assert_eq!(rules.issued_units_through(9394), rules.max_supply_units());
        let launch = Rules::launch("devnet");
        assert_eq!(launch.issued_units_through(9394), 9394 * 50 * UNITS_PER_CVN);
    }

    #[test]
    fn the_next_halving_is_the_first_block_of_the_next_epoch() {
        let rules = Rules::launch("devnet");
        assert_eq!(rules.next_halving_height(0), Some(4_905_601));
        assert_eq!(rules.next_halving_height(9394), Some(4_905_601));
        assert_eq!(rules.next_halving_height(4_905_600), Some(4_905_601));
        assert_eq!(rules.next_halving_height(4_905_601), Some(9_811_201));
        assert_eq!(rules.next_halving_height(rules.emission_end_height()), None);
    }

    #[test]
    fn a_sweep_sets_aside_a_fifth_or_all_of_a_coin_too_small_to_lose_one() {
        let rules = Rules::launch("devnet");
        assert_eq!(
            rules.sweep_amounts(5_000_000_000),
            (1_000_000_000, 4_000_000_000)
        );
        // The smallest coin allowed is 10,000 units. A coin of 12,499 can
        // lose a fifth and leave that much; one of 12,498 cannot.
        assert_eq!(rules.sweep_amounts(12_499), (2_499, 10_000));
        assert_eq!(rules.sweep_amounts(12_498), (12_498, 0));
        assert_eq!(rules.sweep_amounts(10_000), (10_000, 0));
        assert_eq!(rules.sweep_amounts(0), (0, 0));
    }

    #[test]
    fn amounts_are_written_as_the_node_writes_them() {
        assert_eq!(cvn(5_000_000_000), "50");
        assert_eq!(cvn(50_000_000), "0.5");
        assert_eq!(cvn(1_200_000_001), "12.00000001");
        assert_eq!(cvn(0), "0");
        assert_eq!(cvn_decimal(46_970_000_000_000), "469700.00000000");
        assert_eq!(cvn_grouped(46_970_000_000_000), "469,700");
        assert_eq!(cvn_grouped(123_456_789_012), "1,234.56789012");
        assert_eq!(cvn_grouped(99_900_000_000), "999");
    }
}
