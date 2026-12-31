# proofmatch-contracts

A Soroban contract for working one paid step at a time. The client says yes once; each step is funded before work on it starts, and nobody ever risks the whole job. There is no judge and no owner.

Status: demo on Stellar testnet with test XLM. Not audited. The site that uses it is [proofmatch-app](https://github.com/ProofMatch/proofmatch-app).

## Rules

| Call | Who must sign | When | Result |
|---|---|---|---|
| `start(client, terms)` | client | once per set of terms | step 1 moves in; the contract may draw the rest, one step at a time, up to the total |
| `deliver(terms)` | worker | a funded step is not yet handed over | the client's clock starts, and the next step is drawn |
| `approve(terms, step)` | client | a step is handed over or objected to | worker paid; nothing is drawn |
| `object(terms, step)` | client | before the deadline | nothing new is funded; a new deadline to agree starts |
| `stop(terms)` | client | any time | nothing new is funded; one period to hand over the step already here |
| `resume(terms)` | client | after a pause or a stop | carries on |
| `give_back(terms)` | worker | any time | everything held goes back, job over |
| `settle(terms)` | nobody | after a deadline | silence: worker paid and job paused. Objection: split in half. Stopped and never handed over: back to the client |
| `claim(terms)` | nobody | a payout could not be delivered | tries it again |
| `get(terms)`, `token()` | nobody | any time | reads |

`terms` is `{amount, note, period, salt, steps, worker}`, with `amount` per step. `step` counts from 1, so a signature for one step can't land on another. The job is stored under `sha256(terms)`, so different terms are a different job. `period` is 60 seconds to 30 days, `steps` 1 to 50. The token is fixed at deploy: any Stellar token works.

What the tests hold it to, including thousands of random presses by both sides:

- the contract holds exactly the funded steps, never more than two per job
- while a job is paused or stopped, nothing is drawn from the client
- the client alone can always bring a job to an end, with nothing left in the contract
- no admin, fee or upgrade; money goes only to the worker or back to the client

Errors from 101 up are this contract's (see `Error` in `src/lib.rs`). Lower numbers come from the token: 10 means not enough balance.

## Build, test, deploy

```
cargo test
cargo build --release --target wasm32v1-none
stellar contract deploy --wasm target/wasm32v1-none/release/proofmatch.wasm --source <funded-testnet-key> --network testnet \
  -- --token $(stellar contract id asset --asset native --network testnet)
```

## Testnet

`@@CONTRACT@@` (native test XLM)

Earlier versions (balance proofs, then single locked payments) are in this repository's history.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems through [SECURITY.md](SECURITY.md). MIT licence.
