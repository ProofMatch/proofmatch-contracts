extern crate std;
use super::*;
use soroban_sdk::{
    testutils::{
        storage::{Instance as _, Persistent as _},
        Address as _, Events as _, Ledger as _, MockAuth, MockAuthInvoke,
    },
    token::StellarAssetClient,
    Env, Event as _, IntoVal,
};

const AMOUNT: i128 = 500_0000000;
const WEEK: u64 = 7 * 86_400;

struct World {
    env: Env,
    c: ProofMatchClient<'static>,
    token: TokenClient<'static>,
    client: Address,
    worker: Address,
}

fn world() -> World {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_800_000_000);
    let sac = env.register_stellar_asset_contract_v2(Address::generate(&env));
    let (client, worker) = (Address::generate(&env), Address::generate(&env));
    StellarAssetClient::new(&env, &sac.address()).mint(&client, &(2 * AMOUNT));
    let id = env.register(ProofMatch, (sac.address(),));
    World {
        c: ProofMatchClient::new(&env, &id),
        token: TokenClient::new(&env, &sac.address()),
        env,
        client,
        worker,
    }
}

impl World {
    fn terms(&self) -> Terms {
        Terms {
            amount: AMOUNT,
            note: String::from_str(&self.env, "Logo design"),
            period: WEEK,
            salt: BytesN::from_array(&self.env, &[7; 8]),
            worker: self.worker.clone(),
        }
    }
    fn locked(&self) -> Terms {
        let t = self.terms();
        self.c.lock(&self.client, &t);
        t
    }
    fn wait(&self, s: u64) {
        let now = self.env.ledger().timestamp();
        self.env.ledger().set_timestamp(now + s);
    }
    /// (client, contract, worker)
    fn money(&self) -> (i128, i128, i128) {
        let b = |a: &Address| self.token.balance(a);
        (b(&self.client), b(&self.c.address), b(&self.worker))
    }
    /// From here on only `who` signs, and only for `f(terms)`.
    fn only(&self, who: &Address, f: &'static str, terms: &Terms) {
        self.env.mock_auths(&[MockAuth {
            address: who,
            invoke: &MockAuthInvoke {
                contract: &self.c.address,
                fn_name: f,
                args: (terms.clone(),).into_val(&self.env),
                sub_invokes: &[],
            },
        }]);
    }
}

#[test]
fn lock_moves_the_money_and_starts_the_clock() {
    let w = world();
    assert_eq!(w.c.get(&w.terms()), None);
    let t = w.locked();
    assert_eq!(w.money(), (AMOUNT, AMOUNT, 0));
    let d = w.c.get(&t).unwrap();
    assert_eq!((d.client, d.status), (w.client.clone(), Status::Locked));
    assert_eq!(d.due, 1_800_000_000 + WEEK);
}

#[test]
fn the_client_cannot_take_the_money_back() {
    let w = world();
    let t = w.locked();
    for after in [0, WEEK] {
        w.wait(after);
        w.only(&w.client, "give_back", &t);
        assert!(w.c.try_give_back(&t).is_err());
        assert_eq!(w.money(), (AMOUNT, AMOUNT, 0));
    }
}

#[test]
fn a_stranger_can_do_nothing_early() {
    let w = world();
    let t = w.locked();
    let eve = Address::generate(&w.env);
    w.only(&eve, "release", &t);
    assert!(w.c.try_release(&t).is_err());
    w.only(&eve, "object", &t);
    assert!(w.c.try_object(&t).is_err());
    w.only(&eve, "give_back", &t);
    assert!(w.c.try_give_back(&t).is_err());
    assert_eq!(w.c.try_collect(&t), Err(Ok(Error::TooEarly)));
    assert_eq!(w.c.get(&t).unwrap().status, Status::Locked);
}

#[test]
fn the_worker_cannot_pay_themselves_early() {
    let w = world();
    let t = w.locked();
    w.only(&w.worker, "release", &t);
    assert!(w.c.try_release(&t).is_err());
    assert_eq!(w.c.try_collect(&t), Err(Ok(Error::TooEarly)));
    assert_eq!(w.money(), (AMOUNT, AMOUNT, 0));
}

#[test]
fn nobody_can_lock_someone_elses_money() {
    let w = world();
    let t = w.terms();
    let eve = Address::generate(&w.env);
    w.only(&eve, "lock", &t);
    assert!(w.c.try_lock(&w.client, &t).is_err());
    assert_eq!(w.money(), (2 * AMOUNT, 0, 0));
}

#[test]
fn release_pays_the_worker_once() {
    let w = world();
    let t = w.locked();
    w.only(&w.client, "release", &t);
    assert_eq!(w.c.release(&t).status, Status::Paid);
    assert_eq!(w.money(), (AMOUNT, 0, AMOUNT));
    // Money from another deal sits in the same contract; a finished deal must not reach it.
    w.env.mock_all_auths();
    let mut other = w.terms();
    other.salt = BytesN::from_array(&w.env, &[8; 8]);
    w.c.lock(&w.client, &other);
    w.wait(WEEK);
    assert_eq!(w.c.try_release(&t), Err(Ok(Error::Finished)));
    assert_eq!(w.c.try_collect(&t), Err(Ok(Error::Finished)));
    assert_eq!(w.c.try_give_back(&t), Err(Ok(Error::Finished)));
    assert_eq!(w.c.try_object(&t), Err(Ok(Error::Finished)));
    assert_eq!(w.money(), (0, AMOUNT, AMOUNT));
}

#[test]
fn silence_pays_the_worker_at_the_deadline() {
    let w = world();
    let t = w.locked();
    w.wait(WEEK - 1);
    assert_eq!(w.c.try_collect(&t), Err(Ok(Error::TooEarly)));
    w.wait(1);
    assert_eq!(w.c.try_object(&t), Err(Ok(Error::TooLateToObject)));
    w.env.mock_auths(&[]); // nobody signs
    assert_eq!(w.c.collect(&t).status, Status::Paid);
    assert_eq!(w.money(), (AMOUNT, 0, AMOUNT));
}

#[test]
fn an_objection_freezes_until_the_client_pays() {
    let w = world();
    let t = w.locked();
    w.wait(WEEK - 1);
    w.only(&w.client, "object", &t);
    assert_eq!(w.c.object(&t).status, Status::Objected);
    w.env.mock_all_auths();
    assert_eq!(w.c.try_object(&t), Err(Ok(Error::AlreadyObjected)));
    w.wait(10 * WEEK);
    assert_eq!(w.c.try_collect(&t), Err(Ok(Error::AlreadyObjected)));
    w.only(&w.client, "give_back", &t);
    assert!(w.c.try_give_back(&t).is_err());
    assert_eq!(w.money(), (AMOUNT, AMOUNT, 0));
    w.only(&w.client, "release", &t);
    w.c.release(&t);
    assert_eq!(w.money(), (AMOUNT, 0, AMOUNT));
}

#[test]
fn the_worker_can_give_the_money_back() {
    for objected in [false, true] {
        let w = world();
        let t = w.locked();
        if objected {
            w.c.object(&t);
        }
        w.only(&w.worker, "give_back", &t);
        assert_eq!(w.c.give_back(&t).status, Status::Returned);
        assert_eq!(w.money(), (2 * AMOUNT, 0, 0));
    }
}

#[test]
fn any_change_to_the_terms_is_a_different_deal() {
    let w = world();
    let t = w.locked();
    let eve = Address::generate(&w.env);
    let changed = [
        Terms {
            amount: AMOUNT + 1,
            ..t.clone()
        },
        Terms {
            note: String::from_str(&w.env, "Logo design."),
            ..t.clone()
        },
        Terms {
            period: WEEK + 1,
            ..t.clone()
        },
        Terms {
            salt: BytesN::from_array(&w.env, &[9; 8]),
            ..t.clone()
        },
        Terms {
            worker: eve,
            ..t.clone()
        },
    ];
    for x in changed {
        assert_eq!(w.c.get(&x), None);
        assert_eq!(w.c.try_give_back(&x), Err(Ok(Error::NotLocked)));
    }
}

#[test]
fn the_same_terms_lock_only_once_even_after_payment() {
    let w = world();
    let t = w.locked();
    assert_eq!(w.c.try_lock(&w.client, &t), Err(Ok(Error::AlreadyLocked)));
    w.c.release(&t);
    assert_eq!(w.c.try_lock(&w.client, &t), Err(Ok(Error::AlreadyLocked)));
}

#[test]
fn bad_terms_are_refused_and_move_nothing() {
    let w = world();
    let t = w.terms();
    let long = String::from_str(&w.env, &"x".repeat(257));
    let bad = [
        Terms {
            amount: 0,
            ..t.clone()
        },
        Terms {
            amount: -1,
            ..t.clone()
        },
        Terms {
            period: 59,
            ..t.clone()
        },
        Terms {
            period: MAX_PERIOD + 1,
            ..t.clone()
        },
        Terms {
            period: u64::MAX,
            ..t.clone()
        },
        Terms {
            note: long,
            ..t.clone()
        },
        Terms {
            worker: w.client.clone(),
            ..t.clone()
        },
        Terms {
            worker: w.c.address.clone(),
            ..t.clone()
        },
    ];
    for x in bad {
        assert_eq!(w.c.try_lock(&w.client, &x), Err(Ok(Error::BadTerms)));
    }
    assert_eq!(w.money(), (2 * AMOUNT, 0, 0));
}

#[test]
fn locking_more_than_you_have_leaves_no_deal_behind() {
    let w = world();
    let t = Terms {
        amount: 3 * AMOUNT,
        ..w.terms()
    };
    assert!(w.c.try_lock(&w.client, &t).is_err());
    assert_eq!(w.c.get(&t), None);
}

#[test]
fn deals_and_the_contract_outlive_the_longest_period() {
    let w = world();
    let t = w.locked();
    w.env.as_contract(&w.c.address, || {
        let key = ProofMatch::key(&w.env, &t).1;
        let longest = (MAX_PERIOD / 5) as u32; // ledgers
        assert!(w.env.storage().persistent().get_ttl(&key) > longest);
        assert!(w.env.storage().instance().get_ttl() > longest);
    });
}

#[test]
fn every_change_is_announced_with_its_new_status() {
    let w = world();
    let announced = |t: &Terms, status| {
        let id: BytesN<32> = w.env.crypto().sha256(&t.clone().to_xdr(&w.env)).into();
        let event = Changed { id, status }.to_xdr(&w.env, &w.c.address);
        assert_eq!(
            w.env.events().all().filter_by_contract(&w.c.address),
            std::vec![event]
        );
    };
    let t = w.terms();
    w.c.lock(&w.client, &t);
    announced(&t, Status::Locked);
    w.c.object(&t);
    announced(&t, Status::Objected);
    w.c.release(&t);
    announced(&t, Status::Paid);
    let mut other = w.terms();
    other.salt = BytesN::from_array(&w.env, &[8; 8]);
    w.c.lock(&w.client, &other);
    w.c.give_back(&other);
    announced(&other, Status::Returned);
}

#[test]
fn using_the_contract_keeps_it_alive() {
    let w = world();
    let ttl = || {
        w.env
            .as_contract(&w.c.address, || w.env.storage().instance().get_ttl())
    };
    let fresh = ttl();
    w.env.ledger().with_mut(|l| l.sequence_number += 1000);
    assert_eq!(ttl(), fresh - 1000);
    w.locked();
    assert_eq!(ttl(), fresh);
}
