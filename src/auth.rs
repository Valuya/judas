//! Digest authentication and the media keys derived from it.

use std::time::{SystemTime, UNIX_EPOCH};

use md5::{Digest as _, Md5};
use sha2::Sha256;

/// What opens the cameras of a TP-Link account, in the hashed forms they accept: the account
/// password and the access tokens of the cameras; never the password or a token itself.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountSecret {
    sha256: String,
    md5: String,
    tokens: Vec<String>,
}

impl AccountSecret {
    pub fn from_password(password: &str) -> Self {
        Self {
            sha256: hex_upper(&Sha256::digest(password.as_bytes())),
            md5: hex_upper(&Md5::digest(password.as_bytes())),
            tokens: Vec::new(),
        }
    }

    /// Adds the access tokens TP-Link's cloud gave for the cameras of the account.
    pub fn with_tokens<'a>(mut self, tokens: impl IntoIterator<Item = &'a str>) -> Self {
        let hashes = tokens
            .into_iter()
            .map(|token| hex_upper(&Sha256::digest(token.as_bytes())));
        self.tokens.extend(hashes);
        self
    }

    pub fn has_tokens(&self) -> bool {
        !self.tokens.is_empty()
    }

    /// The form to put in a keyring; read back with [`AccountSecret::parse`].
    pub fn serialize(&self) -> String {
        [&self.sha256, &self.md5]
            .into_iter()
            .chain(&self.tokens)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(":")
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let (sha256, md5) = (parts.next()?, parts.next()?);
        let tokens: Vec<_> = parts.map(str::to_owned).collect();
        let is_hex = |value: &str, length: usize| {
            value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        };
        let are_hashes =
            is_hex(sha256, 64) && is_hex(md5, 32) && tokens.iter().all(|token| is_hex(token, 64));
        are_hashes.then(|| Self {
            sha256: sha256.to_owned(),
            md5: md5.to_owned(),
            tokens,
        })
    }
}

/// What a camera accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    Password,
    /// The access token of the camera, which needs no third-party compatibility.
    Token,
}

/// How to sign in to the camera.
#[derive(Clone)]
pub enum Login {
    Account(AccountSecret),
    /// A username and password sent as they are.
    Raw {
        username: String,
        password: String,
    },
}

#[derive(Clone)]
pub(crate) struct Credentials {
    pub username: String,
    pub password: String,
    pub proof: Proof,
}

impl Login {
    /// The credentials to try, in order, for a camera that sent `challenge`.
    pub(crate) fn candidates(&self, challenge: &str) -> Vec<Credentials> {
        let admin = |password: &str, proof| Credentials {
            username: "admin".to_owned(),
            password: password.to_owned(),
            proof,
        };
        match self {
            // Some firmware announces SHA-256 and only accepts MD5.
            Self::Account(secret) if challenge.contains(r#"encrypt_type="3""#) => {
                // Tokens first, like the Tapo app.
                let tokens = secret.tokens.iter().map(|token| admin(token, Proof::Token));
                tokens
                    .chain([&secret.sha256, &secret.md5].map(|hash| admin(hash, Proof::Password)))
                    .collect()
            }
            Self::Account(secret) => vec![admin(&secret.md5, Proof::Password)],
            Self::Raw { username, password } => vec![Credentials {
                username: username.clone(),
                password: password.clone(),
                proof: Proof::Password,
            }],
        }
    }
}

/// The `Authorization` header answering a Digest `challenge`.
pub(crate) fn authorization(
    challenge: &str,
    credentials: &Credentials,
    method: &str,
    uri: &str,
    client_nonce: &str,
) -> String {
    let field = |name: &str| quoted(challenge, name).unwrap_or_default();
    let (realm, nonce) = (field("realm"), field("nonce"));
    let qop = quoted(challenge, "qop").unwrap_or("auth");
    let count = "00000001";
    let username = &credentials.username;
    let identity = md5_hex(&format!("{username}:{realm}:{}", credentials.password));
    let request = md5_hex(&format!("{method}:{uri}"));
    let response = md5_hex(&format!(
        "{identity}:{nonce}:{count}:{client_nonce}:{qop}:{request}"
    ));
    let mut header = format!(
        "Digest username=\"{username}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", \
         qop={qop}, nc={count}, cnonce=\"{client_nonce}\", response=\"{response}\""
    );
    if let Some(opaque) = quoted(challenge, "opaque") {
        header.push_str(&format!(", opaque=\"{opaque}\", algorithm=MD5"));
    }
    header
}

pub(crate) struct MediaKeys {
    pub key: [u8; 16],
    pub iv: [u8; 16],
}

impl MediaKeys {
    /// Keys for the `Key-Exchange` header the camera sent after a successful sign-in.
    pub fn new(exchange: &str, credentials: &Credentials) -> Self {
        let nonce = quoted(exchange, "nonce").unwrap_or_default();
        let (username, password) = if exchange.contains(r#"username="none""#) {
            // Old firmware without a password: CVE-2022-37255.
            ("none", "TPL075526460603")
        } else {
            (credentials.username.as_str(), credentials.password.as_str())
        };
        Self {
            key: Md5::digest(format!("{nonce}:{password}")).into(),
            iv: Md5::digest(format!("{username}:{nonce}")).into(),
        }
    }
}

/// A value unique to this call; Digest only needs it not to repeat.
pub(crate) fn client_nonce() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    md5_hex(&format!("{now}:{}", std::process::id()))
}

/// The value of `name="value"` in a header.
fn quoted<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=\"");
    // `nonce` must not match inside `cnonce`.
    let start = header.match_indices(&prefix).find_map(|(index, _)| {
        let boundary = header[..index]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_alphanumeric() && character != '_');
        boundary.then_some(index + prefix.len())
    })?;
    header[start..].split('"').next()
}

/// Digest hashes are lowercase, unlike the password hashes.
fn md5_hex(text: &str) -> String {
    hex_upper(&Md5::digest(text.as_bytes())).to_lowercase()
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_the_rfc_2617_example() {
        let challenge = r#"Digest realm="testrealm@host.com", qop="auth", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#;
        let credentials = Credentials {
            username: "Mufasa".to_owned(),
            password: "Circle Of Life".to_owned(),
            proof: Proof::Password,
        };
        let header = authorization(
            challenge,
            &credentials,
            "GET",
            "/dir/index.html",
            "0a4f113b",
        );
        assert!(
            header.contains(r#"response="6629fae49393a05397450978507c4ef1""#),
            "{header}"
        );
    }

    #[test]
    fn tries_sha256_then_md5_when_the_camera_announces_type_3() {
        let login = Login::Account(AccountSecret::from_password("password"));
        let candidates = login.candidates(r#"Digest encrypt_type="3""#);
        let passwords: Vec<_> = candidates.iter().map(|c| c.password.as_str()).collect();
        assert_eq!(
            passwords,
            [
                "5E884898DA28047151D0E56F8DC6292773603D0D6AABBDD62A11EF721D1542D8",
                "5F4DCC3B5AA765D61D8327DEB882CF99"
            ]
        );
        assert!(candidates.iter().all(|c| c.username == "admin"));
    }

    #[test]
    fn a_secret_survives_the_keyring() {
        let secret = AccountSecret::from_password("poule");
        assert!(AccountSecret::parse(&secret.serialize()) == Some(secret.clone()));
        let secret = secret.with_tokens(["jeton"]);
        assert!(AccountSecret::parse(&secret.serialize()) == Some(secret));
        assert!(AccountSecret::parse("poule").is_none());
    }
}
