//! Domains shipped with the framework.
//!
//! These exist to validate the engine and to serve as worked examples. A real
//! checker's domain lives in `qed-checkers`; what belongs here is machinery
//! more than one checker will reuse.

pub mod constants;
pub mod heap;
pub mod interval_set;
pub mod intervals;
pub mod scalar;
pub mod zone;
