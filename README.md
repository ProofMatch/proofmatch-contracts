# proofmatch-contracts

Soroban contract: a Groth16 (BLS12-381) verifier and a proof registry in one contract.

Part of the ProofMatch trio: [proofmatch-circuits](https://github.com/silky50882748y/proofmatch-circuits) → [proofmatch-contracts](https://github.com/silky50882748y/proofmatch-contracts) → [proofmatch-app](https://github.com/silky50882748y/proofmatch-app).

## What it does

- `__constructor(vk)`: the verifying key is fixed at deploy (from `proofmatch-circuits` → `npm run export`).
- `verify_and_store(attester, proof, threshold, asset) -> id`: requires the attester's auth. It builds the public signals `[1, threshold]` itself, runs the pairing check, and only on success stores `{threshold, asset, attester, stored_at}` under `id = sha256(proof)`, bumped to the network's maximum lifetime (TTL).
- `get(id)`, plus a permissionless `extend(id)` to renew an entry's TTL.
- Events: `("verify","fail")` and `("store", id) -> (threshold, asset, attester, stored_at)`.

It is one contract rather than a separate verifier and registry on purpose. A standalone registry would let anyone anchor a commitment that was never verified, and a verifier that takes the key as an argument would accept a forged key.

## Build, test, deploy

```
cargo test              # 4 tests against a real proof in src/fixtures.rs
stellar contract build  # stellar-cli 27.x (soroban-sdk pinned to 27)
stellar contract deploy --wasm target/wasm32v1-none/release/proofmatch.wasm \
  --source <funded-testnet-key> --network testnet -- --vk-file-path vk_arg.json
```

## Testnet

`CBZYYGO2HUJJZSMQSXJLQ7N7S5NIQ34K7RSW3NXIG44KJWNLTX6JMUUB`

## Limits

The contract proves a balance ≥ threshold was fed in by the `attester`. It cannot see where that balance came from.
