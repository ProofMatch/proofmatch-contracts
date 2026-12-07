extern crate std;
use super::*;
use crate::fixtures as fx;
use soroban_sdk::{testutils::Address as _, Env};

fn hex<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    for i in 0..N {
        out[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}
fn g1(env: &Env, s: &str) -> G1Affine {
    G1Affine::from_array(env, &hex::<96>(s))
}
fn g2(env: &Env, s: &str) -> G2Affine {
    G2Affine::from_array(env, &hex::<192>(s))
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
    let id = env.register(ProofMatch, (vk,));
    let attester = Address::generate(&env);
    (env.clone(), ProofMatchClient::new(&env, &id), attester)
}
fn proof(env: &Env) -> Proof {
    Proof {
        a: g1(env, fx::A),
        b: g2(env, fx::B),
        c: g1(env, fx::C),
    }
}
fn xlm(env: &Env) -> Symbol {
    Symbol::new(env, "XLM")
}

#[test]
fn valid_proof_is_stored() {
    let (env, c, who) = setup();
    let id = c.verify_and_store(&who, &proof(&env), &fx::THRESHOLD, &xlm(&env));
    let got = c.get(&id).unwrap();
    assert_eq!(got.threshold, fx::THRESHOLD);
    assert_eq!(got.attester, who);
    assert!(c.extend(&id));
}

#[test]
fn tampered_proof_is_rejected() {
    let (env, c, who) = setup();
    let mut p = proof(&env);
    p.c = p.a.clone(); // a valid curve point, wrong proof
    assert_eq!(
        c.try_verify_and_store(&who, &p, &fx::THRESHOLD, &xlm(&env)),
        Err(Ok(Error::InvalidProof))
    );
}

#[test]
fn proof_does_not_transfer_to_another_threshold() {
    // The thing that matters: a proof for >= 1000 can't be relabelled >= 100000.
    let (env, c, who) = setup();
    assert_eq!(
        c.try_verify_and_store(&who, &proof(&env), &(fx::THRESHOLD * 100), &xlm(&env)),
        Err(Ok(Error::InvalidProof))
    );
}

#[test]
fn duplicate_is_rejected_and_unknown_is_none() {
    let (env, c, who) = setup();
    c.verify_and_store(&who, &proof(&env), &fx::THRESHOLD, &xlm(&env));
    assert_eq!(
        c.try_verify_and_store(&who, &proof(&env), &fx::THRESHOLD, &xlm(&env)),
        Err(Ok(Error::AlreadyStored))
    );
    let zero = BytesN::from_array(&env, &[0; 32]);
    assert_eq!(c.get(&zero), None);
    assert!(!c.extend(&zero));
}
