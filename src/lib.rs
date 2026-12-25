//! Live stream of a Tapo camera over the local network (TCP 8800).
//!
//! The camera answers `POST /stream` with an HTTP Digest challenge, then keeps the socket open
//! as a two-way multipart channel whose media parts are MPEG-TS, usually AES-128-CBC encrypted.

mod auth;
pub mod cloud;
pub mod discovery;
mod error;
mod session;
mod transport_stream;

pub use auth::{AccountSecret, Login, Proof};
pub use error::StreamError;
pub use session::{Resolution, STREAM_PORT, Session, Stopper};
pub use transport_stream::{
    AudioExtractor, VideoCodec, VideoExtractor, VideoFrame, starts_with_key_frame,
};
