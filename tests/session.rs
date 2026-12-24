//! The whole exchange against a camera that speaks the real protocol.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;

use aes::Aes128;
use cipher::block_padding::Pkcs7;
use cipher::{BlockEncryptMut, KeyIvInit};
use md5::{Digest, Md5};
use sha2::Sha256;
use tapo_stream::{AccountSecret, Login, Proof, Resolution, Session, StreamError};

const PASSWORD: &str = "cocotte";
const DIGEST_NONCE: &str = "aabbccdd11223344";
const MEDIA_NONCE: &str = "0011223344556677";
const REFUSAL: &str = r#"{"type":"response","seq":1,"params":{"error_code":-52405}}"#;
const ACCEPTANCE: &str =
    r#"{"type":"response","seq":1,"params":{"error_code":0,"session_id":"7"}}"#;

fn md5(text: &str) -> String {
    format!("{:x}", Md5::digest(text))
}

fn read_head(reader: &mut impl BufRead) -> String {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut head).unwrap(), 0, "client left");
    }
    head
}

fn field<'a>(head: &'a str, name: &str) -> &'a str {
    let start = head.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
    head[start..].split('"').next().unwrap()
}

struct Part {
    kind: &'static str,
    encrypted: Option<bool>,
    body: Vec<u8>,
}

fn json(body: &str) -> Part {
    Part {
        kind: "application/json",
        encrypted: Some(false),
        body: body.into(),
    }
}

fn media(encrypted: Option<bool>, body: &[u8]) -> Part {
    Part {
        kind: "video/mp2t",
        encrypted,
        body: body.into(),
    }
}

/// Starts a camera whose account password has the hash `accepted`.
fn camera(accepted: String, parts: Vec<Part>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            if serve(stream.unwrap(), &accepted, &parts) {
                break;
            }
        }
    });
    address
}

fn serve(mut stream: TcpStream, accepted: &str, parts: &[Part]) -> bool {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    read_head(&mut reader);
    write!(
        stream,
        "HTTP/1.0 401 Unauthorized\r\nContent-Length: 0\r\nWWW-Authenticate: Digest \
         realm=\"TP-Link IP-Camera\",algorithm=\"MD5\",encrypt_type=\"3\",qop=\"auth\",\
         nonce=\"{DIGEST_NONCE}\",opaque=\"64\"\r\n\r\n"
    )
    .unwrap();
    let head = read_head(&mut reader);
    let identity = md5(&format!("admin:TP-Link IP-Camera:{accepted}"));
    let request = md5("POST:/stream");
    let nonce = field(&head, "cnonce");
    let expected = md5(&format!(
        "{identity}:{DIGEST_NONCE}:00000001:{nonce}:auth:{request}"
    ));
    if field(&head, "response") != expected {
        write!(
            stream,
            "HTTP/1.0 401 Unauthorized\r\nContent-Length: 0\r\n\r\n"
        )
        .unwrap();
        return false;
    }
    write!(
        stream,
        "HTTP/1.0 200 OK\r\nKey-Exchange: cipher=\"AES_128_CBC\" username=\"admin\" \
         padding=\"PKCS7_16\" algorithm=\"MD5\" nonce=\"{MEDIA_NONCE}\"\r\n\r\n"
    )
    .unwrap();
    let head = read_head(&mut reader);
    let length = head
        .split("Content-Length: ")
        .nth(1)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["params"]["preview"]["resolutions"][0], "HD");

    let key: [u8; 16] = Md5::digest(format!("{MEDIA_NONCE}:{accepted}")).into();
    let iv: [u8; 16] = Md5::digest(format!("admin:{MEDIA_NONCE}")).into();
    for part in parts {
        let body = if part.encrypted == Some(false) {
            part.body.clone()
        } else {
            cbc::Encryptor::<Aes128>::new(&key.into(), &iv.into())
                .encrypt_padded_vec_mut::<Pkcs7>(&part.body)
        };
        let flag = part
            .encrypted
            .map(|encrypted| format!("X-If-Encrypt: {}\r\n", u8::from(encrypted)))
            .unwrap_or_default();
        write!(
            stream,
            "----device-stream-boundary--\r\nContent-Type: {}\r\n{flag}Content-Length: {}\r\n\r\n",
            part.kind,
            body.len()
        )
        .unwrap();
        stream.write_all(&body).unwrap();
        stream.write_all(b"\r\n").unwrap();
    }
    true
}

fn sha256_hash() -> String {
    format!("{:X}", Sha256::digest(PASSWORD))
}

fn open(address: SocketAddr, password: &str) -> Result<Session, StreamError> {
    let login = Login::Account(AccountSecret::from_password(password));
    Session::open(address, &login, Resolution::High, 0)
}

#[test]
fn reads_encrypted_and_plain_media() {
    // A body may hold line breaks and even a boundary.
    let tricky = b"\r\n----device-stream-boundary--\r\n".repeat(20);
    let camera = camera(
        sha256_hash(),
        vec![
            json(ACCEPTANCE),
            media(Some(true), &tricky),
            media(None, &[0x47; 188]),
            media(Some(false), &[0x48; 188]),
        ],
    );
    let mut session = open(camera, PASSWORD).unwrap();
    assert_eq!(session.next_media().unwrap(), tricky);
    assert_eq!(session.next_media().unwrap(), [0x47; 188]);
    assert_eq!(session.next_media().unwrap(), [0x48; 188]);
    assert!(matches!(session.next_media(), Err(StreamError::Lost(_))));
}

#[test]
fn falls_back_to_the_md5_hash() {
    let accepted = format!("{:X}", Md5::digest(PASSWORD));
    let camera = camera(
        accepted,
        vec![json(ACCEPTANCE), media(Some(true), b"poule")],
    );
    assert_eq!(
        open(camera, PASSWORD).unwrap().next_media().unwrap(),
        b"poule"
    );
}

#[test]
fn signs_in_with_the_token_and_falls_back_to_the_password() {
    let secret = AccountSecret::from_password(PASSWORD).with_tokens(["jeton"]);
    for (accepted, proof) in [("jeton", Proof::Token), (PASSWORD, Proof::Password)] {
        let accepted = format!("{:X}", Sha256::digest(accepted));
        let camera = camera(accepted, vec![media(Some(true), b"poule")]);
        let login = Login::Account(secret.clone());
        let mut session = Session::open(camera, &login, Resolution::High, 0).unwrap();
        assert_eq!(session.proof(), proof);
        assert_eq!(session.next_media().unwrap(), b"poule");
    }
}

#[test]
fn tells_a_wrong_password_from_a_refused_stream() {
    let address = camera(sha256_hash(), vec![]);
    assert!(matches!(
        open(address, "renard"),
        Err(StreamError::Rejected)
    ));

    let address = camera(sha256_hash(), vec![json(REFUSAL)]);
    let mut session = open(address, PASSWORD).unwrap();
    assert!(matches!(
        session.next_media(),
        Err(StreamError::Refused(-52405))
    ));
}
