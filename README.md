# proofmatch-contracts

Soroban contract: a Groth16 (BLS12-381) verifier and a proof registry in one contract.

## Who it's for

Developers who need an on-chain check that a Groth16 proof of "balance ≥ X" was verified, and auditors reviewing Soroban ZK verifiers.

Status: demo on Stellar testnet. Not audited; see the trust assumptions below.

Part of the ProofMatch trio: [proofmatch-circuits](https://github.com/ProofMatch/proofmatch-circuits) → [proofmatch-contracts](https://github.com/ProofMatch/proofmatch-contracts) → [proofmatch-app](https://github.com/ProofMatch/proofmatch-app).

## What it does

- `__constructor(vk, attester)`: the verifying key (from `proofmatch-circuits` → `npm run export`) and the one address that may submit proofs are fixed at deploy. `attester()` reads it back.
- `verify_and_store(proof, threshold, asset, note) -> id`: requires the pinned attester's auth. It builds the public signals `[1, threshold]` itself, runs the pairing check, and only on success stores `{threshold, asset, attester, note, stored_at}` under `id = sha256(proof)`, bumped to the network's maximum lifetime (TTL).
- `get(id)`, plus a permissionless `extend(id)` to renew an entry's TTL.
- `note` is public text, up to 256 bytes, saying who the proof is for.
- Storing or extending an entry also renews the contract's own TTL.
- Event: `("store", id) -> {threshold, asset, stored_at}`. A rejected proof emits nothing, because the transaction reverts.

It is one contract rather than a separate verifier and registry on purpose. A standalone registry would let anyone anchor a commitment that was never verified, and a verifier that takes the key as an argument would accept a forged key.

## Build, test, deploy

```
cargo test              # 8 tests against a real proof in src/fixtures.rs
stellar contract build  # stellar-cli 27.x (soroban-sdk pinned to 27)
stellar contract deploy --wasm target/wasm32v1-none/release/proofmatch.wasm \
  --source <funded-testnet-key> --network testnet -- \
  --vk-file-path vk_arg.json --attester <attester G... address>
```

## Testnet

`CC6LD7LXLHSIAXEBFBLDGGIYBSDYHST4I5QRRDSVDUYNB2P5GNBBTYMH` (attester `GBJNIJ35LRKQKNKWT5EX6H5PAKPE2YB7SXISSKWW77IQ7IVS3MQRRYSQ`)

Earlier version, kept so old share links open: `CBZYYGO2HUJJZSMQSXJLQ7N7S5NIQ34K7RSW3NXIG44KJWNLTX6JMUUB`. It accepts any attester, so check the `attester` field when reading it.

## Limits

- The contract proves that a balance ≥ threshold was fed in by the `attester`. It cannot see where that balance came from.
- **Groth16 proofs are malleable.** Anyone holding a proof can re-randomize it (`A·r⁻¹, B·r, C`) into different bytes that still verify. So `id = sha256(proof)` and `AlreadyStored` only block exact byte replays, not re-submission of the same statement. `rerandomized_proof_is_accepted_under_a_new_id` pins this behaviour, and the fix is tracked in an issue. The impact is limited: only the pinned attester can store, and it is already a trusted party.

## Stellar features used

- **Soroban** smart contract, `soroban-sdk` 27, built for `wasm32v1-none`.
- **CAP-0059 BLS12-381 host functions:** `g1_mul`, `g1_add` and `pairing_check` run the Groth16 verification on-chain.
- **Persistent storage and TTL:** entries are extended to the network's maximum lifetime, with a permissionless `extend`.
- **Contract events** for indexers, and `require_auth` on the attester.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to claim an issue and which checks to run. Report security problems through [SECURITY.md](SECURITY.md). MIT licence.
