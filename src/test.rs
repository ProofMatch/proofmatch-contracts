extern crate std;
use super::*;
use crate::fixtures as fx;
use soroban_sdk::{
    testutils::{storage::Instance as _, Address as _, Ledger as _, MockAuth, MockAuthInvoke},
    Env, IntoVal, U256,
};

fn hex<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    for i in 0..N {
        out[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}
fn g1(env: &Env, s: &str) -> Bls12381G1Affine {
    Bls12381G1Affine::from_array(env, &hex::<96>(s))
}
fn g2(env: &Env, s: &str) -> Bls12381G2Affine {
    Bls12381G2Affine::from_array(env, &hex::<192>(s))
}

fn setup() -> (Env, ProofMatchClient<'static>, Address) {
    let env = Env::default();
    env.mock_all_auths();
    env.cost_estimate().budget().reset_unlimited();
    let mut ic = Vec::new(&env);
    for p in fx::IC {
        ic.push_back(g1(&env, p));
    }
    let vk = VerificationKey {
        alpha: g1(&env, fx::ALPHA),
        beta: g2(&env, fx::BETA),
        gamma: g2(&env, fx::GAMMA),
        delta: g2(&env, fx::DELTA),
        ic,
    };
    let attester = Address::generate(&env);
    let id = env.register(ProofMatch, (vk, attester.clone()));
    (env.clone(), ProofMatchClient::new(&env, &id), attester)
}
fn proof(env: &Env) -> Proof {
    Proof {
        a: g1(env, fx::A),
        b: g2(env, fx::B),
        c: g1(env, fx::C),
    }
}
fn note(env: &Env) -> String {
    String::from_str(env, "Deal 42")
}
fn xlm(env: &Env) -> Symbol {
    Symbol::new(env, "XLM")
}

#[test]
fn valid_proof_is_stored() {
    let (env, c, who) = setup();
    let id = c.verify_and_store(&proof(&env), &fx::THRESHOLD, &xlm(&env), &note(&env));
    let got = c.get(&id).unwrap();
    assert_eq!(got.threshold, fx::THRESHOLD);
    assert_eq!(got.attester, who);
    assert_eq!(c.attester(), who);
    assert_eq!(got.note, note(&env));
    assert!(c.extend(&id));
}

#[test]
fn tampered_proof_is_rejected() {
    let (env, c, _) = setup();
    let mut p = proof(&env);
    p.c = p.a.clone(); // a valid curve point, wrong proof
    assert_eq!(
        c.try_verify_and_store(&p, &fx::THRESHOLD, &xlm(&env), &note(&env)),
        Err(Ok(Error::InvalidProof))
    );
}

#[test]
fn proof_does_not_transfer_to_another_threshold() {
    // The thing that matters: a proof for >= 1000 can't be relabelled >= 100000.
    let (env, c, _) = setup();
    assert_eq!(
        c.try_verify_and_store(
            &proof(&env),
            &(fx::THRESHOLD * 100),
            &xlm(&env),
            &note(&env)
        ),
        Err(Ok(Error::InvalidProof))
    );
}

#[test]
fn duplicate_is_rejected_and_unknown_is_none() {
    let (env, c, _) = setup();
    c.verify_and_store(&proof(&env), &fx::THRESHOLD, &xlm(&env), &note(&env));
    assert_eq!(
        c.try_verify_and_store(&proof(&env), &fx::THRESHOLD, &xlm(&env), &note(&env)),
        Err(Ok(Error::AlreadyStored))
    );
    let zero = BytesN::from_array(&env, &[0; 32]);
    assert_eq!(c.get(&zero), None);
    assert!(!c.extend(&zero));
}

#[test]
fn rerandomized_proof_is_accepted_under_a_new_id() {
    // Known Groth16 property, pinned so the design note in the README stays true:
    // (A·r⁻¹, B·r, C) satisfies the same pairing equation, so anyone holding a proof can mint
    // a byte-different valid copy. `AlreadyStored` therefore only blocks exact byte replays.
    let (env, c, _) = setup();
    let bls = env.crypto().bls12_381();
    let r = Bls12381Fr::from_u256(U256::from_u32(&env, 7));
    let p = proof(&env);
    let p2 = Proof {
        a: bls.g1_mul(&p.a, &bls.fr_inv(&r)),
        b: bls.g2_mul(&p.b, &r),
        c: p.c.clone(),
    };
    let id1 = c.verify_and_store(&p, &fx::THRESHOLD, &xlm(&env), &note(&env));
    let id2 = c.verify_and_store(&p2, &fx::THRESHOLD, &xlm(&env), &note(&env));
    assert_ne!(id1, id2);
}

#[test]
fn only_the_pinned_attester_can_store() {
    // The proving key is public, so a stranger can prove any invented balance. Auth is what stops it.
    let (env, c, attester) = setup();
    let args = (proof(&env), fx::THRESHOLD, xlm(&env), note(&env)).into_val(&env);
    let as_signer = |who: &Address| {
        env.mock_auths(&[MockAuth {
            address: who,
            invoke: &MockAuthInvoke {
                contract: &c.address,
                fn_name: "verify_and_store",
                args: Vec::clone(&args),
                sub_invokes: &[],
            },
        }]);
        c.try_verify_and_store(&proof(&env), &fx::THRESHOLD, &xlm(&env), &note(&env))
    };
    assert!(as_signer(&Address::generate(&env)).is_err());
    assert!(as_signer(&attester).is_ok());
}

#[test]
fn note_length_is_capped() {
    let (env, c, _) = setup();
    let store = |n: usize| {
        let s = String::from_str(&env, &"x".repeat(n));
        c.try_verify_and_store(&proof(&env), &fx::THRESHOLD, &xlm(&env), &s)
    };
    assert_eq!(store(257), Err(Ok(Error::NoteTooLong)));
    assert!(store(256).is_ok());
}

#[test]
fn storing_keeps_the_contract_itself_alive() {
    let (env, c, _) = setup();
    let ttl = || env.as_contract(&c.address, || env.storage().instance().get_ttl());
    let fresh = ttl();
    env.ledger().with_mut(|l| l.sequence_number += 1000);
    assert!(ttl() < fresh);
    c.verify_and_store(&proof(&env), &fx::THRESHOLD, &xlm(&env), &note(&env));
    assert_eq!(ttl(), fresh);
}
