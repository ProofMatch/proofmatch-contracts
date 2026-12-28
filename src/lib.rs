#![no_std]
//! ProofMatch: Groth16 verifier + proof registry in one contract.
//!
//! One contract on purpose: a standalone registry with a permissionless `store`
//! lets anyone anchor a commitment that was never verified, and a verifier that
//! takes the VK as an argument lets the caller pass any VK.
//!
//! The attester is pinned at deploy. The circuit cannot see where a balance came
//! from and the proving key is public, so if any address could submit, anyone
//! could prove an invented balance. Only the pinned attester's proofs are stored.
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype,
    crypto::bls12_381::{Bls12381Fr, Bls12381G1Affine, Bls12381G2Affine},
    vec, Address, Bytes, BytesN, Env, String, Symbol, Vec, U256,
};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    MalformedVerifyingKey = 0,
    InvalidProof = 1,
    AlreadyStored = 2,
    NoteTooLong = 3,
}

#[derive(Clone)]
#[contracttype]
pub struct VerificationKey {
    pub alpha: Bls12381G1Affine,
    pub beta: Bls12381G2Affine,
    pub gamma: Bls12381G2Affine,
    pub delta: Bls12381G2Affine,
    pub ic: Vec<Bls12381G1Affine>,
}

#[derive(Clone)]
#[contracttype]
pub struct Proof {
    pub a: Bls12381G1Affine,
    pub b: Bls12381G2Affine,
    pub c: Bls12381G1Affine,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[contracttype]
pub struct Commitment {
    pub threshold: u64, // smallest unit (stroops)
    pub asset: Symbol,
    pub attester: Address, // who read the balance and checked wallet control
    pub note: String,      // who/what the holder made this for; public, may be empty
    pub stored_at: u64,    // ledger timestamp, seconds
}

#[contractevent(topics = ["store"])]
pub struct Stored {
    #[topic]
    pub id: BytesN<32>,
    pub threshold: u64,
    pub asset: Symbol,
    pub stored_at: u64,
}

#[contracttype]
enum Key {
    Vk,
    Attester,
    Commitment(BytesN<32>),
}

// Host clamps to network max_entry_ttl (~180 days on testnet).
const TTL_LEDGERS: u32 = 6_307_200;
// Bytes, not characters: 60 characters of 4-byte UTF-8, rounded up.
const MAX_NOTE_BYTES: u32 = 256;

#[contract]
pub struct ProofMatch;

#[contractimpl]
impl ProofMatch {
    pub fn __constructor(env: Env, vk: VerificationKey, attester: Address) -> Result<(), Error> {
        // proof_of_funds has 2 public signals (ok, threshold) -> 3 IC points.
        if vk.ic.len() != 3 {
            return Err(Error::MalformedVerifyingKey);
        }
        env.storage().instance().set(&Key::Vk, &vk);
        env.storage().instance().set(&Key::Attester, &attester);
        Self::bump_instance(&env);
        Ok(())
    }

    /// The only address whose proofs this contract stores.
    pub fn attester(env: Env) -> Address {
        env.storage().instance().get(&Key::Attester).unwrap()
    }

    /// Verifies `balance >= threshold` and anchors the result. Returns the proof id.
    /// Needs the pinned attester's authorization.
    pub fn verify_and_store(
        env: Env,
        proof: Proof,
        threshold: u64,
        asset: Symbol,
        note: String,
    ) -> Result<BytesN<32>, Error> {
        let attester = Self::attester(env.clone());
        attester.require_auth();
        if note.len() > MAX_NOTE_BYTES {
            return Err(Error::NoteTooLong);
        }
        if !Self::verify(&env, &proof, threshold) {
            return Err(Error::InvalidProof);
        }

        // Id derived from the proof itself: nobody can squat an id or overwrite one.
        let mut raw = Bytes::new(&env);
        raw.append(&Bytes::from(proof.a.to_bytes()));
        raw.append(&Bytes::from(proof.b.to_bytes()));
        raw.append(&Bytes::from(proof.c.to_bytes()));
        let id: BytesN<32> = env.crypto().sha256(&raw).into();

        let key = Key::Commitment(id.clone());
        let store = env.storage().persistent();
        if store.has(&key) {
            return Err(Error::AlreadyStored);
        }
        let stored_at = env.ledger().timestamp();
        store.set(
            &key,
            &Commitment {
                threshold,
                asset: asset.clone(),
                attester,
                note,
                stored_at,
            },
        );
        // threshold must be extend_to - 1, not 0, or a fresh entry never extends.
        store.extend_ttl(&key, TTL_LEDGERS - 1, TTL_LEDGERS);
        // Without this the instance (VK + code) would expire ~180 days after deploy.
        Self::bump_instance(&env);
        Stored {
            id: id.clone(),
            threshold,
            asset,
            stored_at,
        }
        .publish(&env);
        Ok(id)
    }

    pub fn get(env: Env, id: BytesN<32>) -> Option<Commitment> {
        env.storage().persistent().get(&Key::Commitment(id))
    }

    /// Permissionless TTL bump for a stored commitment.
    pub fn extend(env: Env, id: BytesN<32>) -> bool {
        let key = Key::Commitment(id);
        let store = env.storage().persistent();
        if !store.has(&key) {
            return false;
        }
        store.extend_ttl(&key, TTL_LEDGERS - 1, TTL_LEDGERS);
        Self::bump_instance(&env);
        true
    }

    fn bump_instance(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(TTL_LEDGERS - 1, TTL_LEDGERS);
    }

    fn verify(env: &Env, proof: &Proof, threshold: u64) -> bool {
        let vk: VerificationKey = env.storage().instance().get(&Key::Vk).unwrap();
        let bls = env.crypto().bls12_381();
        // Public signals are built here, not taken from the caller: [ok = 1, threshold].
        let signals = [
            Bls12381Fr::from_u256(U256::from_u32(env, 1)),
            Bls12381Fr::from_u256(U256::from_u128(env, threshold as u128)),
        ];
        let mut vk_x = vk.ic.get(0).unwrap();
        for (i, s) in signals.iter().enumerate() {
            let p = bls.g1_mul(&vk.ic.get(i as u32 + 1).unwrap(), s);
            vk_x = bls.g1_add(&vk_x, &p);
        }
        // e(-A,B) * e(alpha,beta) * e(vk_x,gamma) * e(C,delta) == 1
        let vp1 = vec![env, -proof.a.clone(), vk.alpha, vk_x, proof.c.clone()];
        let vp2 = vec![env, proof.b.clone(), vk.beta, vk.gamma, vk.delta];
        bls.pairing_check(vp1, vp2)
    }
}

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod test;
