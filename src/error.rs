use std::io;

#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error("the camera does not answer: {0}")]
    Unreachable(#[source] io::Error),
    #[error("the camera refused the password")]
    Rejected,
    #[error("the camera refused the stream (code {0})")]
    Refused(i64),
    #[error("unexpected answer from the camera: {0}")]
    Protocol(String),
    #[error("the media could not be decrypted")]
    Decryption,
    #[error("the connection to the camera was lost: {0}")]
    Lost(#[from] io::Error),
}
