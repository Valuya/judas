//! One live view: sign in, ask for the preview, then read decrypted MPEG-TS.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::Duration;

use aes::Aes128;
use cipher::block_padding::Pkcs7;
use cipher::{BlockDecryptMut, KeyIvInit};

use crate::auth::{self, Credentials, Login, MediaKeys, Proof};
use crate::error::StreamError;

pub const STREAM_PORT: u16 = 8800;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Silence after which the camera is considered gone.
const READ_TIMEOUT: Duration = Duration::from_secs(12);
const DEVICE_BOUNDARY: &str = "--device-stream-boundary--";
const MAX_PART_SIZE: usize = 32 << 20;
const MAX_LINE_SIZE: u64 = 64 << 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    High,
    Low,
}

impl Resolution {
    fn name(self) -> &'static str {
        match self {
            Self::High => "HD",
            Self::Low => "VGA",
        }
    }
}

pub struct Session {
    reader: BufReader<TcpStream>,
    keys: MediaKeys,
    proof: Proof,
}

/// Ends a [`Session`] that another thread is reading.
pub struct Stopper(TcpStream);

impl Stopper {
    pub fn stop(&self) {
        // Fails only when the camera already closed the connection.
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

struct Response {
    status: u16,
    headers: Headers,
}

#[derive(Default)]
struct Headers(Vec<(String, String)>);

impl Headers {
    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn content_length(&self) -> Result<usize, StreamError> {
        let Some(value) = self.get("Content-Length") else {
            return Ok(0);
        };
        value
            .parse()
            .ok()
            .filter(|length| *length <= MAX_PART_SIZE)
            .ok_or_else(|| StreamError::Protocol(format!("Content-Length: {value}")))
    }
}

impl Session {
    pub fn open(
        address: SocketAddr,
        login: &Login,
        resolution: Resolution,
        channel: u8,
    ) -> Result<Self, StreamError> {
        let mut attempt = 0;
        loop {
            // A refused sign-in needs a fresh connection, and with it a fresh challenge.
            let mut connection = Connection::open(address)?;
            let challenge = connection.challenge()?;
            let candidates = login.candidates(&challenge);
            let credentials = candidates.get(attempt).ok_or(StreamError::Rejected)?;
            if let Some(keys) = connection.sign_in(&challenge, credentials)? {
                connection.request_preview(resolution, channel)?;
                return Ok(Self {
                    reader: connection.reader,
                    keys,
                    proof: credentials.proof,
                });
            }
            attempt += 1;
            if attempt == candidates.len() {
                return Err(StreamError::Rejected);
            }
        }
    }

    /// What the camera accepted.
    pub fn proof(&self) -> Proof {
        self.proof
    }

    pub fn stopper(&self) -> io::Result<Stopper> {
        self.reader.get_ref().try_clone().map(Stopper)
    }

    /// The next piece of MPEG-TS.
    pub fn next_media(&mut self) -> Result<Vec<u8>, StreamError> {
        loop {
            let (headers, body) = self.next_part()?;
            match headers.get("Content-Type") {
                Some("video/mp2t") if !body.is_empty() => return Ok(body),
                Some("application/json") => check_answer(&body)?,
                _ => {}
            }
        }
    }

    fn next_part(&mut self) -> Result<(Headers, Vec<u8>), StreamError> {
        while !read_line(&mut self.reader)?.contains(DEVICE_BOUNDARY) {}
        let headers = read_headers(&mut self.reader)?;
        let mut body = vec![0; headers.content_length()?];
        self.reader.read_exact(&mut body)?;
        // Older firmware encrypts its media without saying so.
        let is_media = headers.get("Content-Type") == Some("video/mp2t");
        let encrypted = headers
            .get("X-If-Encrypt")
            .map_or(is_media, |value| value.trim() == "1");
        if encrypted && !body.is_empty() {
            let length = cbc::Decryptor::<Aes128>::new(&self.keys.key.into(), &self.keys.iv.into())
                .decrypt_padded_mut::<Pkcs7>(&mut body)
                .map_err(|_| StreamError::Decryption)?
                .len();
            body.truncate(length);
        }
        Ok((headers, body))
    }
}

struct Connection {
    reader: BufReader<TcpStream>,
    host: SocketAddr,
}

impl Connection {
    fn open(host: SocketAddr) -> Result<Self, StreamError> {
        let stream =
            TcpStream::connect_timeout(&host, CONNECT_TIMEOUT).map_err(StreamError::Unreachable)?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.set_write_timeout(Some(READ_TIMEOUT))?;
        stream.set_nodelay(true)?;
        Ok(Self {
            reader: BufReader::new(stream),
            host,
        })
    }

    fn post(&mut self, authorization: Option<&str>) -> Result<Response, StreamError> {
        let authorization = authorization
            .map(|value| format!("Authorization: {value}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST /stream HTTP/1.1\r\nHost: {}\r\n\
             Content-Type: multipart/mixed; boundary=--client-stream-boundary--\r\n\
             {authorization}\r\n",
            self.host
        );
        self.reader.get_mut().write_all(request.as_bytes())?;
        let status_line = read_line(&mut self.reader)?;
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .ok_or_else(|| StreamError::Protocol(status_line.trim().to_owned()))?;
        let headers = read_headers(&mut self.reader)?;
        Ok(Response { status, headers })
    }

    fn challenge(&mut self) -> Result<String, StreamError> {
        let response = self.post(None)?;
        let challenge = response
            .headers
            .get("WWW-Authenticate")
            .filter(|value| response.status == 401 && value.starts_with("Digest"))
            .map(str::to_owned)
            .ok_or_else(|| StreamError::Protocol(format!("HTTP {}", response.status)))?;
        let length = response.headers.content_length()? as u64;
        io::copy(&mut self.reader.by_ref().take(length), &mut io::sink())?;
        Ok(challenge)
    }

    /// The media keys, or `None` when the camera refuses these credentials.
    fn sign_in(
        &mut self,
        challenge: &str,
        credentials: &Credentials,
    ) -> Result<Option<MediaKeys>, StreamError> {
        let authorization = auth::authorization(
            challenge,
            credentials,
            "POST",
            "/stream",
            &auth::client_nonce(),
        );
        let response = self.post(Some(&authorization))?;
        match response.status {
            200 => {
                let exchange = response.headers.get("Key-Exchange").unwrap_or_default();
                Ok(Some(MediaKeys::new(exchange, credentials)))
            }
            401 => Ok(None),
            status => Err(StreamError::Protocol(format!("HTTP {status}"))),
        }
    }

    fn request_preview(&mut self, resolution: Resolution, channel: u8) -> Result<(), StreamError> {
        let body = serde_json::json!({
            "type": "request",
            "seq": 1,
            "params": {
                "method": "get",
                "preview": {
                    "audio": ["default"],
                    "channels": [channel],
                    "resolutions": [resolution.name()],
                },
            },
        })
        .to_string();
        let part = format!(
            "----client-stream-boundary--\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}\r\n",
            body.len()
        );
        self.reader.get_mut().write_all(part.as_bytes())?;
        Ok(())
    }
}

/// Whether a camera's stream service answers at `address`.
pub(crate) fn is_camera(address: SocketAddr, timeout: Duration) -> bool {
    let Ok(stream) = TcpStream::connect_timeout(&address, timeout) else {
        return false;
    };
    // The service itself can take a moment to answer when the camera is waking up.
    if stream.set_read_timeout(Some(CONNECT_TIMEOUT)).is_err() {
        return false;
    }
    let mut connection = Connection {
        reader: BufReader::new(stream),
        host: address,
    };
    connection
        .challenge()
        .is_ok_and(|challenge| challenge.contains("TP-Link"))
}

fn check_answer(body: &[u8]) -> Result<(), StreamError> {
    let code = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|answer| answer["params"]["error_code"].as_i64())
        .unwrap_or(0);
    if code == 0 {
        Ok(())
    } else {
        Err(StreamError::Refused(code))
    }
}

fn read_line(reader: &mut impl BufRead) -> Result<String, StreamError> {
    let mut line = Vec::new();
    reader.take(MAX_LINE_SIZE).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

fn read_headers(reader: &mut impl BufRead) -> Result<Headers, StreamError> {
    let mut headers = Headers::default();
    loop {
        let line = read_line(reader)?;
        let line = line.trim_end();
        if line.is_empty() {
            return Ok(headers);
        }
        if let Some((name, value)) = line.split_once(':') {
            headers
                .0
                .push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
}
