#![no_std]
//! ProofMatch: work one paid step at a time.
//!
//! A job is a number of equal steps. The client says yes once: the first step's money moves in here, and the
//! contract may draw the later ones, one by one, up to the agreed total. From then on:
//!   - the worker hands over a step; the next one is funded at that moment, so good work never has to wait
//!   - the client approves the step, or says nothing until the deadline, and the worker is paid
//!   - silence pays for finished work, but never buys more: after it, nothing is drawn until the client returns
//!   - the client can object to a step; if the two don't settle it by the deadline, it is split in half
//!   - the client can stop any time; the worker then has one period to hand over the step already funded
//!
//! At most two steps are ever in here per job. Every state has a way out that needs only one of the two sides.
//! There is no admin, no fee, no upgrade and no judge: nobody else can move the money, including us.
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token::TokenClient,
    xdr::ToXdr, Address, BytesN, Env, String,
};

// From 101 up: the token contract's own errors (such as 10, not enough balance) must stay distinguishable.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    BadTerms = 101,
    AlreadyStarted = 102,
    NotStarted = 103,
    Finished = 104,
    NotFunded = 105,
    InReview = 106,
    NotInReview = 107,
    TooLate = 108,
    TooEarly = 109,
    AlreadyStopped = 110,
    AlreadyGoing = 111,
}

/// Everything both sides agree to. Its hash is the storage key, so changing any part of a link
/// points at a job that does not exist: altered terms can never look funded.
#[derive(Clone, Debug, Eq, PartialEq)]
#[contracttype]
pub struct Terms {
    pub amount: i128,    // per step, smallest unit
    pub note: String,    // public
    pub period: u64, // seconds: to answer a hand-over, to settle an objection, to wrap up after a stop
    pub salt: BytesN<8>, // lets the same job be agreed twice
    pub steps: u32,
    pub worker: Address,
}

/// What is happening with the oldest step still in here.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[contracttype]
#[repr(u32)]
pub enum Stage {
    Working = 1,
    Review = 2,
    Disputed = 3,
}

/// Whether later steps fund themselves.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[contracttype]
#[repr(u32)]
pub enum Flow {
    Going = 1,
    Paused = 2,  // the client went quiet, or a step could not be drawn
    Stopped = 3, // by the client, who may resume
    Over = 4,    // by the worker, for good
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[contracttype]
pub struct Job {
    pub by: u64, // when `settle` may act; 0 if nothing is due
    pub client: Address,
    pub done: u32, // steps settled, whichever way
    pub earned: i128,
    pub flow: Flow,
    pub funded: u32, // steps ever funded; funded - done are in here now, never more than 2
    pub owed_client: i128, // payouts that could not be delivered, see `claim`
    pub owed_worker: i128,
    pub stage: Stage,
}

#[contractevent(topics = ["job"])]
pub struct Changed {
    #[topic]
    pub id: BytesN<32>,
    pub job: Job,
}

#[contracttype]
enum Key {
    Token,
    Job(BytesN<32>),
}

const MIN_PERIOD: u64 = 60;
const MAX_PERIOD: u64 = 30 * 86_400;
const MAX_STEPS: u32 = 50;
// Bytes, not characters: 60 characters of 4-byte UTF-8, rounded up.
const MAX_NOTE_BYTES: u32 = 256;
const WEEK_OF_LEDGERS: u32 = 7 * 17_280;

#[contract]
pub struct ProofMatch;

#[contractimpl]
impl ProofMatch {
    /// One token for good: a job can never turn out to be funded in a worthless lookalike.
    pub fn __constructor(env: Env, token: Address) {
        env.storage().instance().set(&Key::Token, &token);
        Self::keep_alive(&env);
    }

    pub fn token(env: Env) -> Address {
        env.storage().instance().get(&Key::Token).unwrap()
    }

    /// The job for exactly these terms, or None if nobody has started it.
    pub fn get(env: Env, terms: Terms) -> Option<Job> {
        env.storage().persistent().get(&Self::key(&env, &terms).1)
    }

    /// The client's one yes: funds the first step and lets this contract draw the rest, up to the total.
    pub fn start(env: Env, client: Address, terms: Terms) -> Result<Job, Error> {
        client.require_auth();
        let here = env.current_contract_address();
        let total = terms.amount.checked_mul(terms.steps as i128);
        if terms.amount <= 0
            || total.is_none()
            || !(1..=MAX_STEPS).contains(&terms.steps)
            || !(MIN_PERIOD..=MAX_PERIOD).contains(&terms.period)
            || terms.note.len() > MAX_NOTE_BYTES
            || terms.worker == client
            || terms.worker == here
        {
            return Err(Error::BadTerms);
        }
        if env.storage().persistent().has(&Self::key(&env, &terms).1) {
            return Err(Error::AlreadyStarted);
        }
        let job = Job {
            by: 0,
            client: client.clone(),
            done: 0,
            earned: 0,
            flow: Flow::Going,
            funded: 1,
            owed_client: 0,
            owed_worker: 0,
            stage: Stage::Working,
        };
        Self::save(&env, &terms, &job);
        let token = Self::client(&env);
        token.transfer(&client, &here, &terms.amount);
        // On top of what the client already allows for its other jobs here.
        let rest = Self::rest(&terms, &job);
        if rest > 0 {
            Self::allow(
                &env,
                &client,
                token.allowance(&client, &here).saturating_add(rest),
            );
        }
        Ok(job)
    }

    /// The worker hands over the current step, which starts the client's clock and funds the next step.
    pub fn deliver(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::open(&env, &terms)?;
        terms.worker.require_auth();
        let now = env.ledger().timestamp();
        // The step before was never answered: it is paid now, and the silence counts.
        if job.stage == Stage::Review && now >= job.by {
            Self::silence(&env, &terms, &mut job);
        }
        if job.stage != Stage::Working {
            return Err(Error::InReview);
        }
        if job.funded == job.done {
            return Err(Error::NotFunded);
        }
        if job.flow == Flow::Stopped && now >= job.by {
            return Err(Error::TooLate);
        }
        job.stage = Stage::Review;
        job.by = now + terms.period;
        if job.flow == Flow::Going {
            Self::draw(&env, &terms, &mut job);
        }
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// The client is happy with the step handed over, or ends its own objection: the worker is paid now.
    pub fn approve(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::open(&env, &terms)?;
        job.client.require_auth();
        if job.stage == Stage::Working {
            return Err(Error::NotInReview);
        }
        Self::pay(&env, &terms, &mut job, terms.amount, 0);
        if job.flow == Flow::Paused {
            Self::go(&env, &terms, &mut job); // back from silence
        } else if job.flow == Flow::Going && job.funded == job.done {
            Self::draw(&env, &terms, &mut job);
        }
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// The client is not happy with the step. Nothing more is funded, and if the two don't settle it, it is split.
    pub fn object(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::open(&env, &terms)?;
        job.client.require_auth();
        let now = env.ledger().timestamp();
        if job.stage != Stage::Review {
            return Err(Error::NotInReview);
        }
        if now >= job.by {
            return Err(Error::TooLate);
        }
        job.stage = Stage::Disputed;
        job.by = now + terms.period;
        Self::halt(&env, &terms, &mut job);
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// The client wants no more steps. The worker has one period to hand over the step already funded.
    pub fn stop(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::open(&env, &terms)?;
        job.client.require_auth();
        if job.flow == Flow::Stopped {
            return Err(Error::AlreadyStopped);
        }
        Self::halt(&env, &terms, &mut job);
        if job.stage == Stage::Working && job.funded > job.done {
            job.by = env.ledger().timestamp() + terms.period;
        }
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// The client wants to carry on after a stop or a pause.
    pub fn resume(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::load(&env, &terms)?;
        job.client.require_auth();
        if job.flow == Flow::Over || job.done == terms.steps {
            return Err(Error::Finished);
        }
        if job.flow == Flow::Going {
            return Err(Error::AlreadyGoing);
        }
        if job.stage == Stage::Disputed {
            return Err(Error::InReview);
        }
        if job.stage == Stage::Working {
            job.by = 0;
        }
        Self::go(&env, &terms, &mut job);
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// The worker sends back everything still in here and leaves the job.
    pub fn give_back(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::open(&env, &terms)?;
        terms.worker.require_auth();
        let held = (job.funded - job.done) as i128 * terms.amount;
        job.done = job.funded;
        job.stage = Stage::Working;
        job.by = 0;
        job.flow = Flow::Over;
        Self::send(&env, &terms, &mut job, 0, held);
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// Does what the passed deadline calls for. Anyone may call it; the money can only go where the rules say.
    pub fn settle(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::open(&env, &terms)?;
        if job.by == 0 || env.ledger().timestamp() < job.by {
            return Err(Error::TooEarly);
        }
        match job.stage {
            Stage::Review => Self::silence(&env, &terms, &mut job),
            Stage::Disputed => {
                let half = terms.amount / 2;
                Self::pay(&env, &terms, &mut job, terms.amount - half, half);
            }
            // Stopped, and the worker never handed over the step that was already funded.
            Stage::Working => Self::pay(&env, &terms, &mut job, 0, terms.amount),
        }
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    /// Tries again to deliver payouts that failed, for example because a wallet was closed or could not hold the token.
    pub fn claim(env: Env, terms: Terms) -> Result<Job, Error> {
        let mut job = Self::load(&env, &terms)?;
        let (worker, client) = (job.owed_worker, job.owed_client);
        if worker == 0 && client == 0 {
            return Err(Error::Finished);
        }
        job.owed_worker = 0;
        job.owed_client = 0;
        Self::send(&env, &terms, &mut job, worker, client);
        Self::save(&env, &terms, &job);
        Ok(job)
    }

    fn key(env: &Env, terms: &Terms) -> (BytesN<32>, Key) {
        let id: BytesN<32> = env.crypto().sha256(&terms.clone().to_xdr(env)).into();
        (id.clone(), Key::Job(id))
    }

    fn client(env: &Env) -> TokenClient<'_> {
        TokenClient::new(env, &Self::token(env.clone()))
    }

    fn load(env: &Env, terms: &Terms) -> Result<Job, Error> {
        let key = Self::key(env, terms).1;
        env.storage()
            .persistent()
            .get(&key)
            .ok_or(Error::NotStarted)
    }

    /// A job that can still move: money in here, or steps to come.
    fn open(env: &Env, terms: &Terms) -> Result<Job, Error> {
        let job = Self::load(env, terms)?;
        let no_more = job.done == terms.steps || matches!(job.flow, Flow::Stopped | Flow::Over);
        if job.funded == job.done && no_more {
            return Err(Error::Finished);
        }
        Ok(job)
    }

    /// What the steps not yet funded add up to.
    fn rest(terms: &Terms, job: &Job) -> i128 {
        (terms.steps - job.funded) as i128 * terms.amount
    }

    /// Needs the client's signature on the call. The end date is rounded so that it is the same when the
    /// transaction is prepared and when it runs a minute later; the signature covers it.
    fn allow(env: &Env, client: &Address, amount: i128) {
        let last = env.ledger().sequence() + env.storage().max_ttl();
        let until = last - last % WEEK_OF_LEDGERS;
        Self::client(env).approve(client, &env.current_contract_address(), &amount, &until);
    }

    /// Funds the next step from the client's wallet. If that fails the job pauses: the light goes out, nothing breaks.
    fn draw(env: &Env, terms: &Terms, job: &mut Job) {
        if job.funded == terms.steps {
            return;
        }
        let here = env.current_contract_address();
        let moved = Self::client(env).try_transfer_from(&here, &job.client, &here, &terms.amount);
        if matches!(moved, Ok(Ok(()))) {
            job.funded += 1;
        } else {
            job.flow = Flow::Paused;
        }
    }

    /// With the client's signature: later steps may fund themselves again, starting now if nothing is in here.
    fn go(env: &Env, terms: &Terms, job: &mut Job) {
        job.flow = Flow::Going;
        let rest = Self::rest(terms, job);
        if rest > 0
            && Self::client(env).allowance(&job.client, &env.current_contract_address()) < rest
        {
            Self::allow(env, &job.client, rest);
        }
        if job.funded == job.done {
            Self::draw(env, terms, job);
        }
    }

    /// With the client's signature: no more steps, and give up the right to draw them.
    fn halt(env: &Env, terms: &Terms, job: &mut Job) {
        if job.flow == Flow::Stopped {
            return;
        }
        job.flow = Flow::Stopped;
        let (rest, here) = (Self::rest(terms, job), env.current_contract_address());
        let allowed = Self::client(env).allowance(&job.client, &here);
        if rest > 0 && allowed > 0 {
            Self::allow(env, &job.client, (allowed - rest).max(0));
        }
    }

    /// The client did not answer in time: the step is paid, and no new one is drawn until the client returns.
    fn silence(env: &Env, terms: &Terms, job: &mut Job) {
        Self::pay(env, terms, job, terms.amount, 0);
        if job.flow == Flow::Going {
            job.flow = Flow::Paused;
        }
    }

    /// Ends the oldest step in here.
    fn pay(env: &Env, terms: &Terms, job: &mut Job, worker: i128, client: i128) {
        job.done += 1;
        job.stage = Stage::Working;
        // After a stop the worker still gets a full period for the step already funded.
        job.by = if job.flow == Flow::Stopped && job.funded > job.done {
            env.ledger().timestamp() + terms.period
        } else {
            0
        };
        Self::send(env, terms, job, worker, client);
    }

    /// A payout that can't be delivered is kept for its owner, so neither side can block the other by closing a wallet.
    fn send(env: &Env, terms: &Terms, job: &mut Job, worker: i128, client: i128) {
        let (token, here) = (Self::client(env), env.current_contract_address());
        let fails = |to: &Address, amount: i128| {
            amount > 0 && !matches!(token.try_transfer(&here, to, &amount), Ok(Ok(())))
        };
        if fails(&terms.worker, worker) {
            job.owed_worker += worker;
        } else {
            job.earned += worker;
        }
        if fails(&job.client, client) {
            job.owed_client += client;
        }
    }

    fn save(env: &Env, terms: &Terms, job: &Job) {
        let (id, key) = Self::key(env, terms);
        let store = env.storage().persistent();
        store.set(&key, job);
        // The network maximum (about 180 days). An entry that still lapses is archived, not lost: the next call restores it.
        let ttl = env.storage().max_ttl();
        store.extend_ttl(&key, ttl, ttl);
        Self::keep_alive(env);
        Changed {
            id,
            job: job.clone(),
        }
        .publish(env);
    }

    fn keep_alive(env: &Env) {
        let ttl = env.storage().max_ttl();
        env.storage().instance().extend_ttl(ttl, ttl);
    }
}

#[cfg(test)]
mod test;
