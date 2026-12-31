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

`CCMZATUG7WYEAIPYDRL4LH7CSQ34ZVA2MPSZA74TFIYNXSN3IZ6XXS4I` (native test XLM)

One real run: [the client's one yes](https://stellar.expert/explorer/testnet/tx/8804afaa5c2e49539ac8dbbd55a011c1da1830b820469f15901f4f186331b48e), [step 1 handed over and step 2 funded, signed by the worker only](https://stellar.expert/explorer/testnet/tx/523c17f8986e0dd89dd3b985aac508b7cc356bb7d7a2cbdcd05a9ed7ce1b5746), [step 1 approved](https://stellar.expert/explorer/testnet/tx/eb6eea93ddc209a7c75eeb9e1a6f20146b1ab2df2111a746745865146b41ab7b), [silence paid a step and bought nothing more](https://stellar.expert/explorer/testnet/tx/eba05cbde6e37fb30bdd3d9fcb46ddd2bd69d75693ad3fccd51da815347ed99b), [an unsettled objection split in half](https://stellar.expert/explorer/testnet/tx/a00b957ebfebedaf1361b985538517037cf2c4e190ea6201954dc946f9f4adfd).

Earlier versions (balance proofs, then single locked payments) are in this repository's history.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems through [SECURITY.md](SECURITY.md). MIT licence.
