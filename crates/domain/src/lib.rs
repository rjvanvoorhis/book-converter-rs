//! Pure domain model for the book-to-audio pipeline: no I/O, no async, no
//! framework types.

pub mod analysis;
pub mod attribution;
pub mod book;
pub mod casting;
pub mod duration;
pub mod engine;
pub mod finalized_audio;
pub mod generation;
pub mod ids;
pub mod job;
pub mod lexicon;
pub mod m4b;
pub mod markup;
pub mod pronunciation;
pub mod publication;
pub mod regeneration;
pub mod review;
pub mod segmentation;
pub mod series;
pub mod speaker;
pub mod text;
pub mod transcript;
pub mod utterances;
