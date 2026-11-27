//! Port traits: what use cases need from the outside world, expressed in
//! `domain` types. Each trait is defined only when a use case needs it —
//! methods are added incrementally, not speculated up front.
//!
//! Default to a plain `async fn` on the trait, taken generically by the use
//! case that needs it (zero-cost, trivially faked). Reach for `#[async_trait]`
//! only on a port that must be `dyn`-dispatched at runtime — currently just
//! `TtsEngine`, selected per request via `EngineRegistry`.

pub mod engine;
pub mod extraction;
pub mod jobs;
pub mod library;
pub mod media;
pub mod persistence;
pub mod system;
