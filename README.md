# proofmatch-contracts

A Soroban contract that locks money for one worker, for one job. The client can't take it back, and there is no owner who could.

Status: demo on Stellar testnet with test XLM. Not audited. The site that uses it is [proofmatch-app](https://github.com/ProofMatch/proofmatch-app).

## Rules

| Call | Who must sign | When | Result |
|---|---|---|---|
| `lock(client, terms)` | client | once per set of terms | money moves into the contract, the clock starts |
| `release(terms)` | client | any time | worker paid |
| `object(terms)` | client | before the deadline | frozen: no automatic payment |
| `collect(terms)` | nobody | after the deadline, if there was no objection | worker paid |
| `give_back(terms)` | worker | any time | client gets it back |
| `get(terms)`, `token()` | nobody | any time | reads |

`terms` is `{amount, note, period, salt, worker}`. The deal is stored under `sha256(terms)`, so different terms are a different deal. `period` is 60 seconds to 30 days. The token is fixed at deploy.

No admin, no fee, no upgrade, no arbiter. **After an objection the money can stay locked for good** if neither side gives way.

Errors from 101 up are this contract's (see `Error` in `src/lib.rs`). Lower numbers come from the token: 10 means not enough balance.

## Build, test, deploy

```
cargo test
cargo build --release --target wasm32v1-none
stellar contract deploy --wasm target/wasm32v1-none/release/proofmatch.wasm --source <funded-testnet-key> --network testnet \
  -- --token $(stellar contract id asset --asset native --network testnet)
```

## Testnet

`CBRTFKNLHKJN6EBDC353IHZ3SBL3UBRD6UV3D4APRD34BKLOGTBYU3BL` (native test XLM)

A refused attempt to take locked money back: [`26ee6e7b…`](https://stellar.expert/explorer/testnet/tx/26ee6e7b80329fb1a41bfb96890762bf86222b9dec4941fa736dff9a6d6cbf48)

The earlier balance-proof contract (`CC6LD7LX…BTYMH`) is in this repository's history.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems through [SECURITY.md](SECURITY.md). MIT licence.
