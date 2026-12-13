# The Covenant Standard block explorer

A program of its own that lets anyone look up a block, a transaction or an address on a Covenant Standard (CVN) network, in a browser or from another program.

It reads blocks from a running CVN node over the node's ordinary HTTP answers, keeps its own index of them in one file, and serves web pages and JSON from that index. It asks nothing new of the node, never sends a transfer, and holds no key.

It is written in Rust. It shares no code with the node.

Covenant Standard is at https://covenantstandard.online, and the node's source is at https://github.com/kalashnikovski/cvn_rust. (The node was first written in Go, at https://github.com/kalashnikovski/cvn_node; the Rust program has run the development network since it was started afresh in December 2026.) The project has two accounts and no others: [@CVNStandard](https://x.com/CVNStandard) on X and a [Discord server](https://discord.gg/7YZwyjnAvF).

## 1. What you need

- **A CVN node to read from.** For a public explorer this should be a node of your own on the same machine, not a seed: a seed should do one job. For a first look, a seed's web address works.
- **A recent Rust** (it was built with 1.100.1; versions before 1.88 will not build it) and a C compiler, to build it. SQLite, which holds the index, is built into the program; nothing else has to be installed.
- **Disk for the index.** The development network's 9,481 blocks took 14 MB. At that rate a year of blocks is about 1 GB.

## 2. Build it

```
cargo build --release
```

The program is then `target/release/cvn_explorer` (`cvn_explorer.exe` on Windows). It is one file and can be copied anywhere.

## 3. Run it

For a first look at the development network, reading from the seed in Singapore:

```
./target/release/cvn_explorer --network devnet --node https://singapore.covenantstandard.online --listen 127.0.0.1:8090
```

Then open `http://127.0.0.1:8090/` in a browser. The first start reads the whole chain from block 0, which took under 20 seconds for 9,480 blocks. After that it asks the node for news every 5 seconds.

On a server, beside a node of its own:

```
./cvn_explorer --network cvn_testnet
```

With nothing else said, it reads from `http://127.0.0.1:18081` (the node's sync port; `28081` on devnet), keeps its index in `explorer_cvn_testnet.db` in the folder it is started in, and serves pages at `127.0.0.1:8088`.

| Option | What it sets | If left out |
|---|---|---|
| `--network NAME` | `devnet` or `cvn_testnet` | `cvn_testnet` |
| `--node ADDRESS` | where the node answers | the node on this machine |
| `--listen ADDRESS` | where pages are served | `127.0.0.1:8088` |
| `--index FILE` | the index file | `explorer_NETWORK.db` |
| `--poll-seconds N` | how often the node is asked for news, 1 to 60 | 5 |
| `--sweep-blocks N`, `--vault-blocks N` | only for a devnet whose nodes were started with `CVN_DEVNET_SWEEP_BLOCKS` or `CVN_DEVNET_VAULT_BLOCKS`; give the same figures | the launch figures |

The explorer serves plain HTTP on the machine it runs on. To put it on the internet, a web server that does HTTPS goes in front of it. The scripts below set both up.

### On a Linux server

Three scripts in `deploy/` set the explorer up on an Ubuntu server (24.04 or newer), the way the node's own scripts set up a seed. Each is run as root, says what it is doing, and can be run again safely.

The explorer should have a node of its own on the same server. Set that up first with `deploy/install_seed.sh` from the [node's repository](https://github.com/kalashnikovski/cvn_rust/tree/main/deploy), whose own page says what each word is and what has not been tried. It fetches a release's package, checks its sum and runs the node as the service `cvn-seed-NETWORK-rust`:

```
curl -fLO https://raw.githubusercontent.com/kalashnikovski/cvn_rust/main/deploy/install_seed.sh
bash install_seed.sh cvn_testnet TAG
bash install_seed.sh devnet TAG BITCOIN_HEIGHT HOST,HOST,...
```

(One of the last two: `TAG` is the release, such as `v5.0.0-rc17`; the development network has no seeds of its own and is given the Bitcoin height it starts from and its machines' addresses.) The node need not be one of the network's listed seeds, and should not be.

```
git clone https://github.com/kalashnikovski/cvn_explorer
cd cvn_explorer
bash deploy/install_explorer.sh cvn_testnet
bash deploy/install_https.sh explorer.example.org cvn_testnet
```

1. **`install_explorer.sh NETWORK`** installs Rust, builds the explorer from the source, and runs it as a service that starts with the server and restarts if it stops. It runs as a user of its own, `cvn-explorer`, which can write only in the index's folder, `/var/lib/cvn_explorer/NETWORK`, and cannot change the program. It answers on the server itself only: port 8088 for the CVN Testnet, 8089 for devnet. The script waits until the explorer is in step with its node and says so. A second argument names a node somewhere else, for a trial: `bash deploy/install_explorer.sh devnet https://singapore.covenantstandard.online`.
2. **`install_https.sh NAME NETWORK`** puts the explorer on the internet under a name, with a certificate that renews by itself (Caddy and Let's Encrypt). The name must already point at the server. If the name is behind Cloudflare, switch its cloud to grey until the script has finished.
3. **`update_explorer.sh`** fetches the newest source, rebuilds and restarts. If the build fails, the running explorer is left alone. To build a network's index again, as after devnet is started afresh, name the network: `bash /opt/cvn_explorer/deploy/update_explorer.sh devnet`.

After the first script, on the server:

| To | Run |
|---|---|
| see whether it is in step with its node | `curl http://127.0.0.1:8088/api/status` |
| read its log | `journalctl -u cvn-explorer-cvn_testnet -f` (a line starting `PROBLEM:` is one to read) |
| compare every balance with the node's | stop the service, then `sudo -u cvn-explorer /opt/cvn_explorer/cvn_explorer check --network cvn_testnet --index /var/lib/cvn_explorer/cvn_testnet/explorer_cvn_testnet.db`, then start it |
| stop or start it | `systemctl stop cvn-explorer-cvn_testnet`, `systemctl start cvn-explorer-cvn_testnet` |

A server with 2 GB of memory is enough to build it. The build takes a few minutes the first time.

`install_explorer.sh` and `update_explorer.sh` are run on a fresh Ubuntu machine by GitHub whenever they change (`.github/workflows/server.yml`), reading the development network from a seed, and the run checks that the explorer comes up in step with figures that add up. `install_https.sh` cannot be run there, because it needs a real name.

## 4. What it serves

For people:

| Address | Shows |
|---|---|
| `/` | the newest blocks, supply, difficulty, network speed, and a search box |
| `/blocks` | every block, newest first |
| `/block/HEIGHT` or `/block/IDENTIFIER` | one block: date, difficulty, who mined it, every address its reward pays, its transactions |
| `/tx/IDENTIFIER` | one transaction: its block, how many blocks are on top of it, the coins it spent and made, and what became of each |
| `/address/ADDRESS` | balance, what a sweep has set aside, its coins, its transactions a page at a time |
| `/richlist` | the largest balances, each with its share of circulating supply |
| `/miners` | the addresses that mined the most blocks in the last day and the last week |
| `/search?q=` | takes a height, a block identifier, a transaction identifier or an address |

For programs, the same things as JSON. The list is also at `/api` on a running explorer.

| Address | Gives |
|---|---|
| `/api/supply` | `issued`, `vault`, `set_aside`, `circulating` and `max`, with the height and date they were worked out at |
| `/api/supply/circulating`, `/api/supply/total`, `/api/supply/max` | one number with decimals and nothing else |
| `/api/network` | height, difficulty, `hashrate`, block time, `reward`, `vault_payout_units`, next halving |
| `/api/blocks?before=H&limit=N` | blocks below height H, newest first |
| `/api/block/HEIGHT`, `/api/block/IDENTIFIER` | one block, with `reward_outputs`: every address the reward pays |
| `/api/tx/IDENTIFIER` | one transaction, with `blocks_on_top` |
| `/api/address/ADDRESS?before=S&limit=N` | balance, `set_aside`, coins, and transactions a page at a time |
| `/api/richlist?limit=100` | the largest balances, each with `share_percent` |
| `/api/miners` | who mined the most blocks, last day and last week |
| `/api/search?q=TEXT` | says whether a text is a block, a transaction or an address |
| `/api/status` | whether the explorer is in step with its node |

Things that hold for every JSON answer:

- **Every amount is given twice.** `balance_units` is a whole number of units and is exact; one CVN is 100,000,000 units. `balance` is the same amount as text in CVN.
- **Every answer says the block it was worked out at:** `height` and `time` in the supply and network answers, `tip_height` and `tip_time` in the others. Dates are seconds since 1 January 1970.
- **A list comes a page at a time.** An answer that has an older page gives `next_before`; ask again with `before=` that figure. At the end it is `null`.
- **Something not held is answered with 404** and `{"error": "..."}`. An address of the right shape that the chain has never paid is answered with a balance of nought and `"seen": false`, because an exchange asks about addresses before anything arrives at them.
- Open to anyone, no key, read-only. Any web page may read `/api/` (`Access-Control-Allow-Origin: *`).

Three figures follow choices made by the maintainer on 2 December 2026:

- **Circulating supply is what has been issued less the vault.** Nobody holds a key to the vault. What sweeps have set aside on coins is still their owners' and counts as circulating; it is given separately as `set_aside`.
- **Network speed** (`hashrate`, in hashes a second) is the difficulties of the last 120 blocks added up, divided by the seconds between the first and last of them. `hashrate_blocks` says how many blocks it was worked out over, which is fewer in a chain's first 90 minutes.
- **`reward` is new coins only:** what the next block issues. What the vault adds to that block for its miner is given beside it as `vault_payout_units`.

## 5. How it follows the node

A node may replace some of its own newest blocks with a competing branch, up to 100 of them. The explorer follows. Before it fetches new blocks it makes sure the node still has the index's newest block. If not, it walks down, asking the node which block it has at each height, until the two agree; then it takes every block above that out of the index and puts the node's in, in one step. Nothing of a replaced block is left: its transfers are no longer found, the coins it spent are unspent again, and the balances are what they were.

A transaction's page and JSON say how many blocks stand on top of it (`blocks_on_top`). A node never gives up a block with 100 on top of it.

It also follows a deeper change, which a node does not make by itself (the node was re-synced by hand, or the explorer was pointed at another node), and says so in its log. The one thing it will not follow is a node whose first block differs from the index's: that is another network, or a network that was started again. It says so and waits. To follow it, stop the explorer, delete the index file and start it again.

The index can be deleted at any time. The explorer builds it again from the node's blocks.

## 6. How it counts, and how it checks itself

A node hands out blocks and today's balances, but not the history of an address or of the vault. So the explorer counts coins itself from the blocks: rewards, fees, what a miner leaves unclaimed, the vault's payout to each block, and the sweep of coins unmoved for seven years. The figures and the arithmetic are in `src/rules.rs` and `src/index.rs`, and are the same as the node's. **If the node's rules for rewards, the vault or the sweep ever change, they must be changed here too.**

It does not trust its own counting blindly:

- **After every block** it checks the sum a node checks: what the schedule has issued equals the coins people hold, plus what is set aside on them, plus the vault. A block that would break the sum is not stored, and the explorer stops there and says why.
- **After every block** it sets its vault and set-aside figures against the node's own (the node's `/block` answer). If they differ on two readings, every page says at its top that the figures cannot be relied on, and goes on saying it until a comparison agrees.
- **After blocks were replaced** it counts every coin in the index again from scratch. Taking blocks out is the one step the sum above does not cover. If the count does not agree with the running figures, every page says so until the index is deleted and built again.
- **On demand,** `cvn_explorer check` (with the same options) compares every balance with the node's own list (`/addresses`), the vault and what is set aside with the node's, and counts every coin in the index again from scratch. It prints what differs and ends with "Nothing differs." if nothing does.

The explorer does not check proof of work or signatures. Its node has done that, and the explorer shows what its node holds.

**When what it shows may be old or wrong, it says so** in one sentence at the top of every page, and in `/api/status` (`in_step` is then `false` and `problem` holds the sentence). That covers: a difference from the node's figures; a node that is not answering, or has not been heard from for three minutes; a node whose blocks could not be taken in; a node that is behind the explorer; and an explorer still catching up. The sentence never names a machine; the full reason is in the explorer's log, on lines that start with `PROBLEM:`. The JSON answers other than `/api/status` do not carry the sentence. Each says the block it was worked out at, and a program that needs to know more should ask `/api/status`.

A devnet started with shortened sweep or vault periods says nothing of it in its answers. An explorer started without the same `--sweep-blocks` and `--vault-blocks` will stop at the first block where the figures part, and say that it could not take in its node's blocks.

## 7. Before it goes public

- Run it beside a node of its own, on a name of its own under the project's domain, over HTTPS. The scripts in `deploy/` do the server's side of that (section 3).
- If the name is behind Cloudflare, add a rule that lets CoinGecko's requests through to `/api/supply`. CoinGecko names two headers: `User-Agent: Coingecko +https://coingecko.com/` and `X-Requested-With: com.coingecko`.
- The explorer has no limit of its own on how often one caller may ask. Every answer is cheap (a millisecond or two, measured on one machine), and the web server or Cloudflare in front of it should set the limit. It answers 64 requests at once and tells any beyond that to come back in a moment. It sets no time limit on a slow connection; the web server in front must.
- Once an address has been given to a tracker, it must not change. A tracker keeps asking the same address for years.

## 8. Tests

```
cargo test
```

GitHub runs them on Linux at every push (`.github/workflows/tests.yml`). The tests need no network and no node. The main ones:

- `tests/go_chain.rs` puts a chain of 100 blocks written by the Go node into the index and, after every block, holds the vault, what is set aside, every balance and every coin against what the Go node itself held. The chain is on a small economy where a coin is swept after 25 blocks, so sweeps, fifths going to the vault, vault payouts and the end of new coins all happen within it. The same file then takes the blocks out one by one and checks each step backwards.
- `tests/replaced_blocks.rs` has a node in memory replace one block, several, exactly 100, and more; move to a shorter branch; change branch between two of the explorer's questions; and replace blocks that swept coins. After each, the index is compared, row for row, with one that never saw the replaced blocks.
- `tests/served.rs` asks for every page and every JSON answer as a browser or tracker would.
- `tests/follow.rs` is about the moments when what is shown may be wrong or old: a difference from the node's figures, a silent node, a node that is behind, a node on another network, and a wrong count after replaced blocks. Each must be said for as long as it lasts.

`tests/data/small_chain.json` is the Go node's chain. It was copied from the answer key made for the Rust port of the node, without the signing keys it was made with.

## 9. What is not done

- Transfers that are waiting and not yet in a block are not shown. The node has no public answer that lists them. So an address's list of coins includes a coin that a waiting transfer is about to spend, where a node's own list for wallets leaves it out.
- An address's check digits are not worked out. Any text of the right shape (`CVN_` and 48 hex digits) is treated as an address that has not been paid yet.
- Only `devnet` and `cvn_testnet` are known. A new network needs its name added in `src/main.rs`.
- There are no charts.
- **With the Rust node, the scripts in `deploy/` have not run.** The explorer itself was tried against a Rust node on the development network on 13 December 2026, on a Windows machine: it read 2,693 blocks, kept in step, and `check` found nothing that differed. That chain held no transfer, so nothing with a fee, a sweep or the vault was seen there. The install on a server has only run reading from a node somewhere else, and the Rust node's own `install_seed.sh` had not been run on a server when this was written.
