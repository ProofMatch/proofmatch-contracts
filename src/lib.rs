#![no_std]
//! ProofMatch: money locked for one worker, for one job.
//!
//! The worker writes the terms and shares them. A client locks the money. From then on:
//!   - the client can pay the worker early, or object before the deadline; it can never take the money back
//!   - only the worker can send the money back
//!   - after the deadline, if the client did not object, anyone can trigger the payment to the worker
//!   - after an objection the money stays locked until the client pays or the worker sends it back
//!
//! There is no admin, no fee, no upgrade and no arbiter: nobody else can move the money, including us.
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
    AlreadyLocked = 102,
    NotLocked = 103,
    Finished = 104,
    AlreadyObjected = 105,
    TooLateToObject = 106,
    TooEarly = 107,
}

/// Everything both sides agree to. Its hash is the storage key, so changing any part of a link
/// points at a deal that does not exist: altered terms can never look locked.
#[derive(Clone, Debug, Eq, PartialEq)]
#[contracttype]
pub struct Terms {
    pub amount: i128,    // smallest unit
    pub note: String,    // public
    pub period: u64,     // seconds from locking to automatic payment
    pub salt: BytesN<8>, // lets the same job be agreed twice
    pub worker: Address,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[contracttype]
#[repr(u32)]
pub enum Status {
    Locked = 1,
    Objected = 2,
    Paid = 3,
    Returned = 4,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[contracttype]
pub struct Deal {
    pub client: Address,
    pub due: u64,
    pub status: Status,
}

#[contractevent(topics = ["deal"])]
pub struct Changed {
    #[topic]
    pub id: BytesN<32>,
    pub status: Status,
}

#[contracttype]
enum Key {
    Token,
    Deal(BytesN<32>),
}

const MIN_PERIOD: u64 = 60;
const MAX_PERIOD: u64 = 30 * 86_400;
// Bytes, not characters: 60 characters of 4-byte UTF-8, rounded up.
const MAX_NOTE_BYTES: u32 = 256;

#[contract]
pub struct ProofMatch;

#[contractimpl]
impl ProofMatch {
    /// One token for good: a deal can never turn out to be locked in a worthless lookalike.
    pub fn __constructor(env: Env, token: Address) {
        env.storage().instance().set(&Key::Token, &token);
        Self::keep_alive(&env);
    }

    pub fn token(env: Env) -> Address {
        env.storage().instance().get(&Key::Token).unwrap()
    }

    /// The deal for exactly these terms, or None if nobody has locked the money.
    pub fn get(env: Env, terms: Terms) -> Option<Deal> {
        env.storage().persistent().get(&Self::key(&env, &terms).1)
    }

    /// Moves the money from the client into this contract.
    pub fn lock(env: Env, client: Address, terms: Terms) -> Result<Deal, Error> {
        client.require_auth();
        let here = env.current_contract_address();
        if terms.amount <= 0
            || !(MIN_PERIOD..=MAX_PERIOD).contains(&terms.period)
            || terms.note.len() > MAX_NOTE_BYTES
            || terms.worker == client
            || terms.worker == here
        {
            return Err(Error::BadTerms);
        }
        let (id, key) = Self::key(&env, &terms);
        if env.storage().persistent().has(&key) {
            return Err(Error::AlreadyLocked);
        }
        let deal = Deal {
            client: client.clone(),
            due: env.ledger().timestamp() + terms.period,
            status: Status::Locked,
        };
        Self::save(&env, id, &key, &deal);
        TokenClient::new(&env, &Self::token(env.clone())).transfer(&client, &here, &terms.amount);
        Ok(deal)
    }

    /// The client pays now. Also how a client ends its own objection.
    pub fn release(env: Env, terms: Terms) -> Result<Deal, Error> {
        let (id, key, deal) = Self::open(&env, &terms)?;
        deal.client.require_auth();
        let to = terms.worker.clone();
        Ok(Self::finish(&env, id, key, deal, &terms, Status::Paid, to))
    }

    /// The client stops the automatic payment. The money stays locked.
    pub fn object(env: Env, terms: Terms) -> Result<Deal, Error> {
        let (id, key, mut deal) = Self::open(&env, &terms)?;
        deal.client.require_auth();
        if deal.status == Status::Objected {
            return Err(Error::AlreadyObjected);
        }
        if env.ledger().timestamp() >= deal.due {
            return Err(Error::TooLateToObject);
        }
        deal.status = Status::Objected;
        Self::save(&env, id, &key, &deal);
        Ok(deal)
    }

    /// The deadline passed without an objection: pays the worker. Anyone may call it.
    pub fn collect(env: Env, terms: Terms) -> Result<Deal, Error> {
        let (id, key, deal) = Self::open(&env, &terms)?;
        if deal.status == Status::Objected {
            return Err(Error::AlreadyObjected);
        }
        if env.ledger().timestamp() < deal.due {
            return Err(Error::TooEarly);
        }
        let to = terms.worker.clone();
        Ok(Self::finish(&env, id, key, deal, &terms, Status::Paid, to))
    }

    /// Sends the money back to the client. Only the worker can.
    pub fn give_back(env: Env, terms: Terms) -> Result<Deal, Error> {
        let (id, key, deal) = Self::open(&env, &terms)?;
        terms.worker.require_auth();
        let to = deal.client.clone();
        Ok(Self::finish(
            &env,
            id,
            key,
            deal,
            &terms,
            Status::Returned,
            to,
        ))
    }

    fn key(env: &Env, terms: &Terms) -> (BytesN<32>, Key) {
        let id: BytesN<32> = env.crypto().sha256(&terms.clone().to_xdr(env)).into();
        (id.clone(), Key::Deal(id))
    }

    /// A deal whose money is still in the contract.
    fn open(env: &Env, terms: &Terms) -> Result<(BytesN<32>, Key, Deal), Error> {
        let (id, key) = Self::key(env, terms);
        let deal: Option<Deal> = env.storage().persistent().get(&key);
        match deal {
            None => Err(Error::NotLocked),
            Some(d) if d.status == Status::Paid || d.status == Status::Returned => {
                Err(Error::Finished)
            }
            Some(d) => Ok((id, key, d)),
        }
    }

    /// Saves the final status before the money moves, so no call can pay a deal twice.
    fn finish(
        env: &Env,
        id: BytesN<32>,
        key: Key,
        mut deal: Deal,
        terms: &Terms,
        status: Status,
        to: Address,
    ) -> Deal {
        deal.status = status;
        Self::save(env, id, &key, &deal);
        TokenClient::new(env, &Self::token(env.clone())).transfer(
            &env.current_contract_address(),
            &to,
            &terms.amount,
        );
        deal
    }

    fn save(env: &Env, id: BytesN<32>, key: &Key, deal: &Deal) {
        let store = env.storage().persistent();
        store.set(key, deal);
        // The network maximum (about 180 days). An entry that still lapses is archived, not lost: the next call restores it.
        let ttl = env.storage().max_ttl();
        store.extend_ttl(key, ttl, ttl);
        Self::keep_alive(env);
        Changed {
            id,
            status: deal.status,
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
