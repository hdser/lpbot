//! Execution: planner, custody, signer client, submitter and journal.
//!
//! Custody is a Safe with the Zodiac Roles module. The executor reaches it
//! through the `Custody` trait, so a different custody could be added later
//! without touching strategy code.
//!
//! Built so far: the calls (`calls`, over `abi`); the planner, which turns
//! what the engine did (`lpbot_core::StepRecord`) into them; the journal,
//! which records every step before it is taken and says what to do with an
//! action a crash left open; and the submitter, which owns the nonce and
//! replaces a stuck transaction; and reconciliation, which reads the
//! position back from the chain and adopts it only if it is what the plan
//! made; the trader, which carries the engine's actions out; the Safe
//! monitor; and the watchdog, which takes every position out once the
//! trader's heartbeat stops. See
//! `docs/DESIGN.md`, "Execution" and "Smart contracts", and `docs/PLAN.md`.

pub mod abi;
pub mod calls;
pub mod custody;
pub mod journal;
pub mod monitor;
pub mod planner;
pub mod reconcile;
pub mod submit;
pub mod trader;
pub mod watchdog;

/// Where the funds are held and how position changes reach the chain.
pub trait Custody: Send + Sync {
    /// Human-readable name, for logs and result tables.
    fn name(&self) -> &str;
}
