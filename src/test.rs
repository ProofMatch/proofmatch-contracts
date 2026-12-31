extern crate std;
use super::*;
use soroban_sdk::{
    testutils::{
        storage::{Instance as _, Persistent as _},
        Address as _, AuthorizedFunction, EnvTestConfig, Events as _, IssuerFlags, Ledger as _,
        MockAuth, MockAuthInvoke,
    },
    token::StellarAssetClient,
    Env, Event as _, IntoVal, Symbol,
};

const STEP: i128 = 100_0000000;
const STEPS: u32 = 5;
const DAY: u64 = 86_400;
const PERIOD: u64 = 3 * DAY;
const RICH: i128 = 20 * STEP;

struct World {
    env: Env,
    c: ProofMatchClient<'static>,
    token: TokenClient<'static>,
    admin: StellarAssetClient<'static>,
    client: Address,
    worker: Address,
}

fn world() -> World {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    env.mock_all_auths();
    env.ledger().with_mut(|l| {
        l.timestamp = 1_800_000_000;
        l.sequence_number = 1_000_000;
        l.max_entry_ttl = 3_110_400;
        l.min_persistent_entry_ttl = 3_000_000;
    });
    let sac = env.register_stellar_asset_contract_v2(Address::generate(&env));
    sac.issuer().set_flag(IssuerFlags::RevocableFlag);
    let (client, worker) = (Address::generate(&env), Address::generate(&env));
    let admin = StellarAssetClient::new(&env, &sac.address());
    admin.mint(&client, &RICH);
    let id = env.register(ProofMatch, (sac.address(),));
    World {
        c: ProofMatchClient::new(&env, &id),
        token: TokenClient::new(&env, &sac.address()),
        admin,
        env,
        client,
        worker,
    }
}

impl World {
    fn terms(&self) -> Terms {
        Terms {
            amount: STEP,
            note: String::from_str(&self.env, "Website"),
            period: PERIOD,
            salt: BytesN::from_array(&self.env, &[7; 8]),
            steps: STEPS,
            worker: self.worker.clone(),
        }
    }
    fn started(&self) -> Terms {
        let t = self.terms();
        self.c.start(&self.client, &t);
        t
    }
    fn wait(&self, s: u64) {
        let now = self.env.ledger().timestamp();
        self.env.ledger().set_timestamp(now + s);
    }
    /// (client, contract, worker), in steps
    fn money(&self) -> (i128, i128, i128) {
        let b = |a: &Address| self.token.balance(a) / (STEP / 2);
        (b(&self.client), b(&self.c.address), b(&self.worker))
    }
    fn allowed(&self) -> i128 {
        self.token.allowance(&self.client, &self.c.address) / STEP
    }
    /// From here on only `who` signs, and only for `f(terms)`.
    fn only(&self, who: &Address, f: &'static str, terms: &Terms) {
        let args = match f {
            "approve" | "object" => {
                (terms.clone(), self.c.get(terms).unwrap().done + 1).into_val(&self.env)
            }
            _ => (terms.clone(),).into_val(&self.env),
        };
        self.env.mock_auths(&[MockAuth {
            address: who,
            invoke: &MockAuthInvoke {
                contract: &self.c.address,
                fn_name: f,
                args,
                sub_invokes: &[],
            },
        }]);
    }
    /// Approves or objects to the step now in review.
    fn approve(&self, t: &Terms) -> Job {
        self.c.approve(t, &(self.c.get(t).unwrap().done + 1))
    }
    fn object(&self, t: &Terms) -> Job {
        self.c.object(t, &(self.c.get(t).unwrap().done + 1))
    }
    fn all(&self) {
        self.env.mock_all_auths();
    }
}

// money() counts half steps, so that a split shows.
const ALL: i128 = 40;

#[test]
fn one_yes_carries_a_happy_job_to_the_end() {
    let w = world();
    assert_eq!(w.c.get(&w.terms()), None);
    let t = w.started();
    assert_eq!((w.money(), w.allowed()), ((ALL - 2, 2, 0), 4));
    for n in 1..=STEPS {
        // The worker alone signs, and the next step is already funded.
        w.only(&w.worker, "deliver", &t);
        let j = w.c.deliver(&t);
        assert_eq!((j.stage, j.flow), (Stage::Review, Flow::Going));
        assert_eq!(j.funded, (n + 1).min(STEPS));
        w.only(&w.client, "approve", &t);
        let j = w.approve(&t);
        assert_eq!((j.done, j.stage, j.by), (n, Stage::Working, 0));
    }
    assert_eq!((w.money(), w.allowed()), ((ALL - 10, 0, 10), 0));
    assert_eq!(w.c.get(&t).unwrap().earned, 5 * STEP);
    w.all();
    for r in [
        w.c.try_deliver(&t),
        w.c.try_approve(&t, &(w.c.get(&t).unwrap().done + 1)),
        w.c.try_object(&t, &(w.c.get(&t).unwrap().done + 1)),
        w.c.try_stop(&t),
        w.c.try_resume(&t),
        w.c.try_give_back(&t),
        w.c.try_settle(&t),
        w.c.try_claim(&t),
    ] {
        assert_eq!(r, Err(Ok(Error::Finished)));
    }
}

#[test]
fn starting_signs_for_the_first_step_and_a_capped_allowance_only() {
    let w = world();
    let t = w.started();
    let auths = w.env.auths();
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].0, w.client);
    let subs = &auths[0].1.sub_invocations;
    let calls: std::vec::Vec<_> = subs
        .iter()
        .map(|s| match &s.function {
            AuthorizedFunction::Contract((_, f, args)) => (f.clone(), args.clone()),
            _ => panic!(),
        })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, Symbol::new(&w.env, "transfer"));
    assert_eq!(calls[1].0, Symbol::new(&w.env, "approve"));
    let cap: i128 = calls[1].1.get(2).unwrap().into_val(&w.env);
    assert_eq!(cap, 4 * STEP);
    assert_eq!(w.c.get(&t).unwrap().funded, 1);
}

#[test]
fn what_the_client_signs_does_not_change_while_the_wallet_is_open() {
    let until = |w: &World| {
        w.started();
        match &w.env.auths()[0].1.sub_invocations[1].function {
            AuthorizedFunction::Contract((_, _, a)) => {
                let ledger: u32 = a.get(3).unwrap().into_val(&w.env);
                ledger
            }
            _ => panic!(),
        }
    };
    let (a, b) = (world(), world());
    b.env.ledger().with_mut(|l| l.sequence_number += 60);
    assert_eq!(until(&a), until(&b));
}

#[test]
fn silence_pays_for_finished_work_but_never_buys_more() {
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    assert_eq!(w.c.try_settle(&t), Err(Ok(Error::TooEarly)));
    assert_eq!(w.c.try_deliver(&t), Err(Ok(Error::InReview)));
    w.wait(PERIOD);
    // Handing over the next step also settles the last one.
    let j = w.c.deliver(&t);
    assert_eq!((j.done, j.funded, j.flow), (1, 2, Flow::Paused));
    w.wait(PERIOD);
    w.env.mock_auths(&[]); // anyone may settle
    w.c.settle(&t);
    w.all();
    assert_eq!(w.c.try_deliver(&t), Err(Ok(Error::NotFunded)));
    w.wait(100 * DAY);
    assert_eq!(w.c.try_settle(&t), Err(Ok(Error::TooEarly)));
    // The most a client who vanished can lose is two steps.
    assert_eq!(w.money(), (ALL - 4, 0, 4));
    w.only(&w.client, "resume", &t);
    let j = w.c.resume(&t);
    assert_eq!((j.funded, j.flow), (3, Flow::Going));
}

#[test]
fn approving_after_a_silence_pays_and_draws_nothing() {
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    w.wait(PERIOD);
    w.c.deliver(&t);
    let before = w.token.balance(&w.client);
    let j = w.approve(&t);
    assert_eq!((j.done, j.funded, j.flow), (2, 2, Flow::Paused));
    assert_eq!(w.token.balance(&w.client), before);
    assert_eq!(w.c.resume(&t).funded, 3);
}

#[test]
fn a_signature_for_one_step_never_lands_on_the_next() {
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    w.wait(PERIOD);
    w.c.deliver(&t); // silence paid step 1; step 2 is in review now
    assert_eq!(w.c.try_approve(&t, &1), Err(Ok(Error::NotInReview)));
    assert_eq!(w.c.try_object(&t, &1), Err(Ok(Error::NotInReview)));
    assert_eq!(w.c.try_approve(&t, &3), Err(Ok(Error::NotInReview)));
    assert_eq!(w.c.approve(&t, &2).done, 2);
}

#[test]
fn stopping_and_objecting_sign_for_nothing_but_themselves() {
    // So no other job of the same client can get in the way.
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    w.only(&w.client, "object", &t);
    w.object(&t);
    w.all();
    let u = Terms {
        salt: BytesN::from_array(&w.env, &[8; 8]),
        ..w.terms()
    };
    w.c.start(&w.client, &u);
    w.only(&w.client, "stop", &u);
    w.c.stop(&u);
}

#[test]
fn resuming_during_a_review_funds_the_step_after_it() {
    let w = world();
    let t = w.started();
    w.c.stop(&t);
    w.c.deliver(&t);
    let j = w.c.resume(&t);
    assert_eq!((j.funded, j.stage, j.flow), (2, Stage::Review, Flow::Going));
}

#[test]
fn an_objection_stops_the_job_and_splits_the_step_if_nobody_gives_way() {
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    w.wait(PERIOD - 1);
    let j = w.object(&t);
    assert_eq!((j.stage, j.flow), (Stage::Disputed, Flow::Stopped));
    assert_eq!(
        w.c.try_object(&t, &(w.c.get(&t).unwrap().done + 1)),
        Err(Ok(Error::NotInReview))
    );
    assert_eq!(w.c.try_deliver(&t), Err(Ok(Error::InReview)));
    assert_eq!(w.c.try_resume(&t), Err(Ok(Error::InReview)));
    w.wait(PERIOD - 1);
    assert_eq!(w.c.try_settle(&t), Err(Ok(Error::TooEarly)));
    w.wait(1);
    w.env.mock_auths(&[]);
    let j = w.c.settle(&t);
    assert_eq!((j.done, j.stage, j.earned), (1, Stage::Working, STEP / 2));
    assert_eq!(w.money(), (ALL - 3, 2, 1));
    // The step already funded gets its own full period, then goes back.
    assert_eq!(w.c.try_settle(&t), Err(Ok(Error::TooEarly)));
    w.wait(PERIOD);
    w.c.settle(&t);
    assert_eq!(w.money(), (ALL - 1, 0, 1));
    assert_eq!(w.c.try_settle(&t), Err(Ok(Error::Finished)));
}

#[test]
fn it_is_too_late_to_object_once_the_deadline_passed() {
    let w = world();
    let t = w.started();
    assert_eq!(
        w.c.try_object(&t, &(w.c.get(&t).unwrap().done + 1)),
        Err(Ok(Error::NotInReview))
    );
    assert_eq!(
        w.c.try_approve(&t, &(w.c.get(&t).unwrap().done + 1)),
        Err(Ok(Error::NotInReview))
    );
    w.c.deliver(&t);
    w.wait(PERIOD);
    assert_eq!(
        w.c.try_object(&t, &(w.c.get(&t).unwrap().done + 1)),
        Err(Ok(Error::TooLate))
    );
}

#[test]
fn a_settled_objection_can_be_paid_and_the_job_resumed() {
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    w.object(&t);
    let j = w.approve(&t);
    assert_eq!((j.done, j.flow), (1, Flow::Stopped)); // paying is not a yes to more
    assert!(j.by > 0);
    let j = w.c.resume(&t);
    assert_eq!((j.funded, j.flow, j.by), (2, Flow::Going, 0));
    assert_eq!(w.c.try_resume(&t), Err(Ok(Error::AlreadyGoing)));
}

#[test]
fn after_a_stop_the_worker_can_hand_over_until_the_deadline() {
    let w = world();
    let t = w.started();
    w.c.stop(&t);
    assert_eq!(w.c.try_stop(&t), Err(Ok(Error::AlreadyStopped)));
    w.wait(PERIOD - 1);
    let j = w.c.deliver(&t);
    assert_eq!((j.funded, j.stage), (1, Stage::Review));
    w.wait(PERIOD);
    w.c.settle(&t);
    assert_eq!(w.money(), (ALL - 2, 0, 2));

    let w = world();
    let t = w.started();
    w.c.stop(&t);
    w.wait(PERIOD);
    assert_eq!(w.c.try_deliver(&t), Err(Ok(Error::TooLate)));
    w.c.settle(&t);
    assert_eq!(w.money(), (ALL, 0, 0));
}

#[test]
fn stopping_during_a_review_does_not_touch_the_step_handed_over() {
    let w = world();
    let t = w.started();
    let by = w.c.deliver(&t).by;
    let j = w.c.stop(&t);
    assert_eq!((j.stage, j.by), (Stage::Review, by));
    let j = w.approve(&t);
    assert_eq!((j.done, j.funded, j.flow), (1, 2, Flow::Stopped));
    assert_eq!(j.by, w.env.ledger().timestamp() + PERIOD);
}

#[test]
fn a_client_who_cannot_pay_pauses_the_job_and_breaks_nothing() {
    let w = world();
    let t = w.started();
    w.token
        .transfer(&w.client, &Address::generate(&w.env), &(19 * STEP));
    let j = w.c.deliver(&t);
    assert_eq!(
        (j.funded, j.stage, j.flow),
        (1, Stage::Review, Flow::Paused)
    );
    let j = w.approve(&t);
    assert_eq!((j.done, j.funded, j.flow), (1, 1, Flow::Paused));
    assert_eq!(w.c.try_deliver(&t), Err(Ok(Error::NotFunded)));
    assert!(w.c.try_resume(&t).is_err()); // and says so, instead of quietly staying paused
    assert_eq!(w.c.get(&t).unwrap(), j);
    w.admin.mint(&w.client, &(10 * STEP));
    let j = w.c.resume(&t);
    assert_eq!((j.funded, j.flow), (2, Flow::Going));
}

#[test]
fn taking_the_permission_away_elsewhere_only_pauses() {
    let w = world();
    let t = w.started();
    w.token.approve(&w.client, &w.c.address, &0, &1_000_001);
    assert_eq!(w.c.deliver(&t).flow, Flow::Paused);
    w.approve(&t);
    let j = w.c.resume(&t); // the signature renews it
    assert_eq!((j.funded, j.flow, w.allowed()), (2, Flow::Going, 3));
}

#[test]
fn two_jobs_of_one_client_do_not_eat_each_others_permission() {
    let w = world();
    let a = w.started();
    let b = Terms {
        salt: BytesN::from_array(&w.env, &[8; 8]),
        ..w.terms()
    };
    w.c.start(&w.client, &b);
    assert_eq!(w.allowed(), 8);
    for _ in 0..3 {
        w.c.stop(&a);
        w.c.resume(&a);
    }
    w.c.stop(&a);
    for _ in 0..STEPS {
        assert_eq!(w.c.deliver(&b).flow, Flow::Going);
        w.approve(&b);
    }
    assert_eq!(w.c.get(&b).unwrap().earned, 5 * STEP);
}

#[test]
fn the_worker_can_give_everything_back_and_leave() {
    for objected in [false, true] {
        let w = world();
        let t = w.started();
        w.c.deliver(&t);
        if objected {
            w.object(&t);
        }
        w.only(&w.worker, "give_back", &t);
        assert_eq!(w.c.give_back(&t).flow, Flow::Over);
        assert_eq!(w.money(), (ALL, 0, 0));
        w.all();
        assert_eq!(w.c.try_resume(&t), Err(Ok(Error::Finished)));
    }
}

#[test]
fn each_side_can_only_press_its_own_buttons() {
    let w = world();
    let t = w.started();
    let eve = Address::generate(&w.env);
    for who in [&w.client, &eve] {
        w.only(who, "deliver", &t);
        assert!(w.c.try_deliver(&t).is_err());
        w.only(who, "give_back", &t);
        assert!(w.c.try_give_back(&t).is_err());
    }
    w.all();
    w.c.deliver(&t);
    for who in [&w.worker, &eve] {
        w.only(who, "approve", &t);
        assert!(w
            .c
            .try_approve(&t, &(w.c.get(&t).unwrap().done + 1))
            .is_err());
        w.only(who, "object", &t);
        assert!(w
            .c
            .try_object(&t, &(w.c.get(&t).unwrap().done + 1))
            .is_err());
        w.only(who, "stop", &t);
        assert!(w.c.try_stop(&t).is_err());
    }
    w.all();
    w.c.stop(&t);
    for who in [&w.worker, &eve] {
        w.only(who, "resume", &t);
        assert!(w.c.try_resume(&t).is_err());
    }
    let other = Terms {
        salt: BytesN::from_array(&w.env, &[9; 8]),
        ..t.clone()
    };
    w.only(&eve, "start", &other);
    assert!(w.c.try_start(&w.client, &other).is_err());
    assert_eq!(w.money(), (ALL - 4, 4, 0));
}

#[test]
fn a_wallet_that_cannot_be_paid_does_not_block_the_other_side() {
    let w = world();
    let t = w.started();
    w.c.deliver(&t);
    w.object(&t);
    w.wait(PERIOD);
    // Stands in for a closed account or a missing trustline.
    let set = |on: bool| w.admin.set_authorized(&w.client, &on);
    set(false);
    let j = w.c.settle(&t);
    assert_eq!((j.earned, j.owed_client), (STEP / 2, STEP / 2));
    // Still blocked: it stays owed, and is not lost.
    assert_eq!(w.c.claim(&t).owed_client, STEP / 2);
    set(true);
    w.env.mock_auths(&[]);
    let j = w.c.claim(&t);
    assert_eq!(j.owed_client, 0);
    assert_eq!(w.money(), (ALL - 3, 2, 1));
    assert_eq!(w.c.try_claim(&t), Err(Ok(Error::Finished)));
}

#[test]
fn an_odd_amount_splits_without_losing_a_unit() {
    let w = world();
    let t = Terms {
        amount: 7,
        steps: 1,
        ..w.terms()
    };
    w.c.start(&w.client, &t);
    w.c.deliver(&t);
    w.object(&t);
    w.wait(PERIOD);
    w.c.settle(&t);
    assert_eq!(w.token.balance(&w.worker), 4);
    assert_eq!(w.token.balance(&w.client), RICH - 4);
}

#[test]
fn any_change_to_the_terms_is_a_different_job() {
    let w = world();
    let t = w.started();
    let changed = [
        Terms {
            amount: STEP + 1,
            ..t.clone()
        },
        Terms {
            note: String::from_str(&w.env, "Website."),
            ..t.clone()
        },
        Terms {
            period: PERIOD + 1,
            ..t.clone()
        },
        Terms {
            salt: BytesN::from_array(&w.env, &[9; 8]),
            ..t.clone()
        },
        Terms {
            steps: STEPS + 1,
            ..t.clone()
        },
        Terms {
            worker: Address::generate(&w.env),
            ..t.clone()
        },
    ];
    for x in changed {
        assert_eq!(w.c.get(&x), None);
        assert_eq!(w.c.try_give_back(&x), Err(Ok(Error::NotStarted)));
    }
    assert_eq!(w.c.try_start(&w.client, &t), Err(Ok(Error::AlreadyStarted)));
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
            amount: i128::MAX,
            ..t.clone()
        },
        Terms {
            steps: 0,
            ..t.clone()
        },
        Terms {
            steps: MAX_STEPS + 1,
            ..t.clone()
        },
        Terms {
            period: 59,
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
        assert_eq!(w.c.try_start(&w.client, &x), Err(Ok(Error::BadTerms)));
    }
    let dear = Terms {
        amount: RICH + 1,
        ..t
    };
    assert!(w.c.try_start(&w.client, &dear).is_err());
    assert_eq!(w.c.get(&dear), None);
    assert_eq!((w.money(), w.allowed()), ((ALL, 0, 0), 0));
}

#[test]
fn jobs_and_the_contract_outlive_the_longest_wait() {
    let w = world();
    let t = w.started();
    w.env.as_contract(&w.c.address, || {
        let key = ProofMatch::key(&w.env, &t).1;
        let longest = (2 * MAX_PERIOD / 5) as u32; // ledgers
        assert!(w.env.storage().persistent().get_ttl(&key) > longest);
        assert!(w.env.storage().instance().get_ttl() > longest);
    });
}

#[test]
fn every_change_is_announced() {
    let w = world();
    let t = w.started();
    let id: BytesN<32> = w.env.crypto().sha256(&t.clone().to_xdr(&w.env)).into();
    let job = w.c.deliver(&t);
    let event = Changed { id, job }.to_xdr(&w.env, &w.c.address);
    assert_eq!(
        w.env.events().all().filter_by_contract(&w.c.address),
        std::vec![event]
    );
}

/// Random presses by both sides, thousands of times, against the promises the pages make.
fn promises_hold(mut seed: u64) {
    let mut roll = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..32 {
        let w = world();
        let t = w.started();
        let mut quiet_funded = None;
        for _ in 0..40 {
            let before = w.c.get(&t).unwrap();
            match roll(9) {
                0 | 1 => drop(w.c.try_deliver(&t)),
                2 | 3 => drop(w.c.try_approve(&t, &(w.c.get(&t).unwrap().done + 1))),
                4 => drop(w.c.try_object(&t, &(w.c.get(&t).unwrap().done + 1))),
                5 => drop(w.c.try_stop(&t)),
                6 => drop(w.c.try_resume(&t)),
                7 => drop(w.c.try_settle(&t)),
                _ => w.wait(roll(2 * PERIOD)),
            }
            let j = w.c.get(&t).unwrap();
            let held = j.funded - j.done;
            // The page tells the worker the next step is funded exactly when it is.
            if j.flow == Flow::Going && j.done < t.steps {
                let due = if j.stage == Stage::Review { 2 } else { 1 };
                assert!(held == due || j.funded == t.steps);
            }
            assert!(held <= 2 && j.funded <= t.steps && j.done >= before.done);
            // The contract holds exactly the funded steps, and no money appears or disappears.
            assert_eq!(w.token.balance(&w.c.address), held as i128 * STEP);
            assert_eq!(w.token.balance(&w.worker), j.earned);
            assert_eq!(
                w.token.balance(&w.client) + w.token.balance(&w.c.address) + j.earned,
                RICH
            );
            // While paused or stopped, nothing new is ever drawn.
            if before.flow != Flow::Going && j.flow != Flow::Going {
                assert_eq!(quiet_funded.unwrap_or(j.funded), j.funded);
                quiet_funded = Some(j.funded);
            } else {
                quiet_funded = None;
            }
        }
        // The client alone can always bring it to an end.
        let _ = w.c.try_stop(&t);
        for _ in 0..4 {
            w.wait(PERIOD);
            let _ = w.c.try_settle(&t);
        }
        assert_eq!(w.token.balance(&w.c.address), 0);
    }
}

#[test]
fn whatever_the_two_do_the_promises_hold_1() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 1);
}

#[test]
fn whatever_the_two_do_the_promises_hold_2() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 2);
}

#[test]
fn whatever_the_two_do_the_promises_hold_3() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 3);
}

#[test]
fn whatever_the_two_do_the_promises_hold_4() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 4);
}

#[test]
fn whatever_the_two_do_the_promises_hold_5() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 5);
}

#[test]
fn whatever_the_two_do_the_promises_hold_6() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 6);
}

#[test]
fn whatever_the_two_do_the_promises_hold_7() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 7);
}

#[test]
fn whatever_the_two_do_the_promises_hold_8() {
    promises_hold(0x9E37_79B9_7F4A_7C15 ^ 8);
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
    w.started();
    assert_eq!(ttl(), fresh);
}
