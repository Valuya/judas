//! The TP-Link account, as the Tapo app uses it: sign in, then list the cameras and the token
//! that opens each of them on the local network.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, Mac};
use md5::{Digest as _, Md5};
use serde_json::{Value, json};
use sha1::Sha1;
use ureq::Agent;
use ureq::http::Response;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

const CLOUD: &str = "https://n-wap.i.tplinkcloud.com";
/// TP-Link's own authority signs its cloud servers; no system knows it.
const ROOT_CERTIFICATE: &[u8] = include_bytes!("tp-link-cloud-root.pem");
const APP_TYPE: &str = "TP-Link_Tapo_Android";
const APP_VERSION: &str = "3.23.114";
const PLATFORM: &str = "Android 15";
/// The name this computer gets in the account's list of trusted devices.
const TERMINAL_NAME: &str = "Judas";
const DEVICE_SERVICES: [&str; 2] = ["nbu.iot-app-server.app-v2", "nbu.iot-app-server.app"];
/// The Tapo app signs its requests with this constant instead of the time.
const TIMESTAMP: u64 = 9_999_999_999;
const TIMEOUT: Duration = Duration::from_secs(20);
const PAGE_SIZE: usize = 20;
const MAX_PAGES: usize = 20;

const CODE_NEEDED: i64 = -20677;
const WRONG_SERVER: i64 = -20212;
const UNKNOWN_ACCOUNT: i64 = -20600;
const WRONG_PASSWORD: i64 = -20601;
const LOCKED: i64 = -20661;
const EXPIRED: [i64; 2] = [-20651, -20675];

/// The notifications that can come from an animal; a hen may well pass for a person.
const MOVEMENTS: [(&str, MovementKind); 3] = [
    ("Motion", MovementKind::Unknown),
    ("PetDetected", MovementKind::Pet),
    ("PersonDetected", MovementKind::Person),
];
const MOVEMENTS_PER_PAGE: usize = 50;

#[derive(Debug, thiserror::Error)]
pub enum CloudError {
    #[error("TP-Link does not know this account")]
    UnknownAccount,
    #[error("wrong password")]
    WrongPassword,
    #[error("the account is locked for now, after too many attempts")]
    Locked,
    #[error("the session with TP-Link is over")]
    Expired,
    #[error("TP-Link refused the request: {message} ({code})")]
    Refused { code: i64, message: String },
    #[error("unexpected answer from TP-Link: {0}")]
    Protocol(String),
    #[error("TP-Link does not answer: {0}")]
    Unreachable(#[from] ureq::Error),
}

/// The pair the Tapo app signs its requests with.
#[derive(Clone)]
pub struct AppKeys {
    pub access_key: String,
    pub secret: String,
}

impl AppKeys {
    /// Reads `{"access_key": "…", "secret": "…"}`.
    pub fn parse(text: &str) -> Option<Self> {
        let keys: Value = serde_json::from_str(text).ok()?;
        let key = |name: &str| {
            keys[name]
                .as_str()
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            access_key: key("access_key")?,
            secret: key("secret")?,
        })
    }
}

/// Where a two-step verification code comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSource {
    TapoApp,
    Email,
    Authenticator,
    Phone,
}

impl CodeSource {
    fn from_number(number: i64) -> Option<Self> {
        Some(match number {
            1 => Self::TapoApp,
            2 => Self::Email,
            3 => Self::Authenticator,
            4 => Self::Phone,
            _ => return None,
        })
    }

    fn number(self) -> u8 {
        match self {
            Self::TapoApp => 1,
            Self::Email => 2,
            Self::Authenticator => 3,
            Self::Phone => 4,
        }
    }

    /// The request that sends the code; an authenticator needs none.
    fn request(self) -> Option<&'static str> {
        match self {
            Self::TapoApp => Some("getPushVC4TerminalMFA"),
            Self::Email => Some("getEmailVC4TerminalMFA"),
            Self::Phone => Some("getSmsVC4TerminalMFA"),
            Self::Authenticator => None,
        }
    }
}

pub enum SignIn {
    Done(Account),
    CodeNeeded(PendingSignIn),
}

/// A signed-in account.
pub struct Account {
    server: String,
    token: String,
}

impl Account {
    /// The form to put in a keyring; whoever has it can use the account until TP-Link ends the
    /// session.
    pub fn serialize(&self) -> String {
        json!({ "server": self.server, "token": self.token }).to_string()
    }

    pub fn parse(text: &str) -> Option<Self> {
        let account: Value = serde_json::from_str(text).ok()?;
        Some(Self {
            server: self::text(&account, "server")?,
            token: self::text(&account, "token")?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovementKind {
    Unknown,
    Pet,
    Person,
}

/// Something a camera of the account noticed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movement {
    /// In milliseconds since 1970.
    pub time: i64,
    pub kind: MovementKind,
    /// What the Tapo app would display.
    pub title: String,
}

/// A sign-in waiting for the code that was just sent.
pub struct PendingSignIn {
    server: String,
    email: String,
    process: String,
    pub source: CodeSource,
}

pub struct CloudCamera {
    id: String,
    pub model: String,
    /// Opens the camera on the local network, instead of the account password.
    pub local_token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub is_charging: bool,
}

pub struct Cloud {
    agent: Agent,
    keys: AppKeys,
    terminal: String,
    country: String,
    address: String,
}

impl Cloud {
    /// `terminal` identifies this computer and has to stay the same between runs: TP-Link asks
    /// for a code only once per terminal. `country` is a two-letter code; the cloud refuses to
    /// name the server of an account without one.
    pub fn new(keys: AppKeys, terminal: String, country: String) -> Self {
        let certificate = Certificate::from_pem(ROOT_CERTIFICATE)
            .into_iter()
            .collect();
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::Specific(std::sync::Arc::new(certificate)))
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into();
        Self {
            agent,
            keys,
            terminal,
            country,
            address: CLOUD.to_owned(),
        }
    }

    /// Talks to another server, to test without TP-Link.
    pub fn with_address(mut self, address: String) -> Self {
        self.address = address;
        self
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn new_terminal() -> String {
        uuid::Uuid::new_v4().simple().to_string().to_uppercase()
    }

    pub fn sign_in(&self, email: &str, password: &str) -> Result<SignIn, CloudError> {
        let status = self.account_request(
            &self.address,
            "account/getAccountStatusAndUrl",
            None,
            &json!({
                "appType": APP_TYPE,
                "cloudUserName": email,
                "regionCode": self.country,
            }),
        )?;
        let mut server = self.account_server(&status)?;
        let request = json!({
            "appType": APP_TYPE,
            "appVersion": APP_VERSION,
            "cloudUserName": email,
            "cloudPassword": password,
            "platform": PLATFORM,
            "refreshTokenNeeded": false,
            "supportBindAccount": false,
            "terminalUUID": self.terminal,
            "terminalName": TERMINAL_NAME,
            "terminalMeta": "1",
        });
        let mut answer = self.post(&server, "account/login", None, &request)?;
        if error_code(&answer) == WRONG_SERVER {
            // The account lives in another region, and the answer names its server.
            server = self.account_server(&answer["result"])?;
            answer = self.post(&server, "account/login", None, &request)?;
        }
        if error_code(&answer) != CODE_NEEDED {
            return Ok(SignIn::Done(account(server, checked(answer)?)?));
        }
        let result = &answer["result"];
        let process = text(result, "MFAProcessId")
            .ok_or_else(|| CloudError::Protocol("no verification process".to_owned()))?;
        // Email first: it works without the phone at hand.
        let offered: Vec<_> = result["supportedMFATypes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|kind| CodeSource::from_number(kind.as_i64()?))
            .collect();
        let source = [
            CodeSource::Email,
            CodeSource::TapoApp,
            CodeSource::Authenticator,
            CodeSource::Phone,
        ]
        .into_iter()
        .find(|source| offered.contains(source))
        .unwrap_or(CodeSource::Email);
        if let Some(request) = source.request() {
            self.account_request(
                &server,
                &format!("account/{request}"),
                None,
                &json!({
                    "appType": APP_TYPE,
                    "cloudUserName": email,
                    "cloudPassword": password,
                    "terminalUUID": self.terminal,
                }),
            )?;
        }
        Ok(SignIn::CodeNeeded(PendingSignIn {
            server,
            email: email.to_owned(),
            process,
            source,
        }))
    }

    pub fn confirm(&self, pending: &PendingSignIn, code: &str) -> Result<Account, CloudError> {
        let result = self.account_request(
            &pending.server,
            "account/checkMFACodeAndLogin",
            None,
            &json!({
                "appType": APP_TYPE,
                "cloudUserName": pending.email,
                "code": code,
                "MFAProcessId": pending.process,
                "MFAType": pending.source.number(),
                "supportBindAccount": false,
                // Spares the code next time.
                "terminalBindEnabled": true,
            }),
        )?;
        account(pending.server.clone(), result)
    }

    pub fn cameras(&self, account: &Account) -> Result<Vec<CloudCamera>, CloudError> {
        self.cameras_of(&self.device_server(account)?, account)
    }

    /// The battery of the first camera that has one, as the camera last reported it: asking does
    /// not wake it up.
    pub fn battery(&self, account: &Account) -> Result<Option<Battery>, CloudError> {
        let server = self.device_server(account)?;
        for camera in self.cameras_of(&server, account)? {
            let request = self
                .agent
                .get(format!("{server}/v1/things/shadows"))
                .query("thingNames", &camera.id);
            let answer = self.device_request(request, &account.token)?;
            let state = &answer["shadows"][0]["state"]["reported"];
            let percent = state["batteryRemainingPercent"].as_u64();
            if let Some(percent) = percent.and_then(|percent| u8::try_from(percent).ok()) {
                let is_charging = state["batteryCharging"] == true;
                return Ok(Some(Battery {
                    percent,
                    is_charging,
                }));
            }
        }
        Ok(None)
    }

    fn device_server(&self, account: &Account) -> Result<String, CloudError> {
        let services = self.account_request(
            &account.server,
            "common/getAppServiceUrl",
            Some(&account.token),
            &json!({ "serviceIds": DEVICE_SERVICES }),
        )?;
        self.server(
            DEVICE_SERVICES
                .into_iter()
                .find_map(|service| text(&services["serviceUrls"], service)),
        )
    }

    fn cameras_of(&self, server: &str, account: &Account) -> Result<Vec<CloudCamera>, CloudError> {
        let mut cameras = Vec::new();
        for page in 0..MAX_PAGES {
            let answer = self.devices(server, &account.token, page)?;
            let devices = answer["data"]
                .as_array()
                .ok_or_else(|| CloudError::Protocol("no device list".to_owned()))?;
            cameras.extend(devices.iter().filter_map(camera));
            if devices.len() < PAGE_SIZE {
                break;
            }
        }
        Ok(cameras)
    }

    /// What the cameras noticed after `since`, in milliseconds since 1970, oldest first. Only
    /// what the Tapo app is set to notify about is there.
    pub fn movements(&self, account: &Account, since: i64) -> Result<Vec<Movement>, CloudError> {
        let mut movements = Vec::new();
        let mut index = 0;
        for _ in 0..MAX_PAGES {
            let result = self.account_request(
                &account.server,
                "common/getAppNotificationByPage",
                Some(&account.token),
                &json!({
                    "appType": APP_TYPE,
                    "contentVersion": 3,
                    "deviceToken": "",
                    "direction": "asc",
                    "index": index,
                    "indexTime": since,
                    "limit": MOVEMENTS_PER_PAGE,
                    "locale": "en_US",
                    "mobileType": "ANDROID",
                    "msgTypes": MOVEMENTS.map(|(name, _)| name),
                    "terminalUUID": self.terminal,
                }),
            )?;
            let page = result["notifications"].as_array();
            let page = page.map(Vec::as_slice).unwrap_or_default();
            movements.extend(page.iter().filter_map(movement));
            index += page.len();
            if page.is_empty() || result["hasNextPage"] != true {
                break;
            }
        }
        movements.retain(|movement| movement.time > since);
        movements.sort_by_key(|movement| movement.time);
        Ok(movements)
    }

    fn devices(&self, server: &str, token: &str, page: usize) -> Result<Value, CloudError> {
        let request = self
            .agent
            .get(format!("{server}/v2/things"))
            .query("page", page.to_string())
            .query("pageSize", PAGE_SIZE.to_string())
            .query("includePcDevice", "false")
            .query("includeKasaShareDevices", "false")
            .query("includeMatterDevice", "false")
            .query("includeExternalVendorDeviceInfo", "false");
        self.device_request(request, token)
    }

    /// The answer of the device service, which has to succeed.
    fn device_request(
        &self,
        request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
        token: &str,
    ) -> Result<Value, CloudError> {
        let response = request
            .header("Authorization", format!("ut|{token}"))
            .header("app-cid", format!("app:{APP_TYPE}:{}", self.terminal))
            .header("x-app-name", APP_TYPE)
            .header("x-app-version", APP_VERSION)
            .header("x-term-id", &self.terminal)
            .header("x-ospf", PLATFORM)
            .header("x-net-type", "wifi")
            .header("x-locale", "en_US")
            .header("x-strict", "0")
            .call()?;
        let answer = read(response)?;
        match answer["code"].as_i64() {
            None | Some(0) => Ok(answer),
            Some(code) => Err(refusal(code, &answer)),
        }
    }

    /// The `result` of a request to the account service, which has to succeed.
    fn account_request(
        &self,
        server: &str,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> Result<Value, CloudError> {
        checked(self.post(server, path, token, body)?)
    }

    fn post(
        &self,
        server: &str,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> Result<Value, CloudError> {
        let path = format!("/api/v2/{path}");
        let body = body.to_string();
        let digest = BASE64.encode(Md5::digest(&body));
        let nonce = uuid::Uuid::new_v4().to_string();
        let signature = sign(&self.keys.secret, &digest, &nonce, &path);
        let mut request = self
            .agent
            .post(format!("{server}{path}"))
            .query("appName", APP_TYPE)
            .query("appVer", APP_VERSION)
            .query("netType", "wifi")
            .query("termID", &self.terminal)
            .query("ospf", PLATFORM)
            .query("brand", "TPLINK")
            .query("locale", "en_US")
            .query("termName", TERMINAL_NAME)
            .query("termMeta", "1")
            .header("Content-Type", "application/json;charset=UTF-8")
            .header("Content-MD5", &digest)
            .header(
                "X-Authorization",
                format!(
                    "Timestamp={TIMESTAMP}, Nonce={nonce}, AccessKey={}, Signature={signature}",
                    self.keys.access_key
                ),
            );
        if let Some(token) = token {
            request = request.query("token", token);
        }
        read(request.send(&body)?)
    }

    fn account_server(&self, answer: &Value) -> Result<String, CloudError> {
        self.server(
            ["appServerUrlV2", "appServerUrl"]
                .into_iter()
                .find_map(|name| text(answer, name)),
        )
    }

    /// A server named by TP-Link; never one that would carry the token in clear.
    fn server(&self, address: Option<String>) -> Result<String, CloudError> {
        let address = address.ok_or_else(|| CloudError::Protocol("no server".to_owned()))?;
        let is_test = !self.address.starts_with("https://");
        if address.starts_with("https://") || is_test {
            Ok(address.trim_end_matches('/').to_owned())
        } else {
            Err(CloudError::Protocol(format!("unsafe server {address}")))
        }
    }
}

fn sign(secret: &str, digest: &str, nonce: &str, path: &str) -> String {
    #[expect(clippy::expect_used, reason = "HMAC takes keys of any length")]
    let mut mac = Hmac::<Sha1>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{digest}\n{TIMESTAMP}\n{nonce}\n{path}").as_bytes());
    let signature = mac.finalize().into_bytes();
    signature.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read(mut response: Response<ureq::Body>) -> Result<Value, CloudError> {
    let status = response.status();
    let body = response.body_mut().read_to_string()?;
    serde_json::from_str(&body).map_err(|_| CloudError::Protocol(format!("HTTP {status}")))
}

/// The error of an answer, that sign-in puts inside its result.
fn error_code(answer: &Value) -> i64 {
    let number = |value: &Value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            .filter(|code| *code != 0)
    };
    number(&answer["error_code"])
        .or_else(|| number(&answer["result"]["errorCode"]))
        .unwrap_or(0)
}

fn checked(mut answer: Value) -> Result<Value, CloudError> {
    match error_code(&answer) {
        0 => Ok(answer["result"].take()),
        code => Err(refusal(code, &answer)),
    }
}

fn refusal(code: i64, answer: &Value) -> CloudError {
    match code {
        UNKNOWN_ACCOUNT => CloudError::UnknownAccount,
        WRONG_PASSWORD => CloudError::WrongPassword,
        LOCKED => CloudError::Locked,
        code if EXPIRED.contains(&code) => CloudError::Expired,
        code => CloudError::Refused {
            code,
            message: ["msg", "message"]
                .into_iter()
                .find_map(|name| text(answer, name))
                .or_else(|| text(&answer["result"], "errorMsg"))
                .unwrap_or_default(),
        },
    }
}

fn account(server: String, result: Value) -> Result<Account, CloudError> {
    let token =
        text(&result, "token").ok_or_else(|| CloudError::Protocol("no token".to_owned()))?;
    Ok(Account { server, token })
}

fn camera(device: &Value) -> Option<CloudCamera> {
    let kind = text(device, "deviceType")?;
    kind.to_uppercase().contains("CAMERA").then(|| CloudCamera {
        id: text(device, "thingName").unwrap_or_default(),
        model: ["model", "deviceModel"]
            .into_iter()
            .find_map(|name| text(device, name))
            .unwrap_or_default(),
        local_token: text(device, "localAccessToken"),
    })
}

fn movement(notification: &Value) -> Option<Movement> {
    let name = notification["msgType"].as_str()?;
    let (_, kind) = MOVEMENTS.into_iter().find(|(known, _)| *known == name)?;
    let time = &notification["time"];
    Some(Movement {
        time: time.as_i64().or_else(|| time.as_str()?.parse().ok())?,
        kind,
        title: text(notification, "title").unwrap_or_default(),
    })
}

fn text(value: &Value, name: &str) -> Option<String> {
    value[name]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}
