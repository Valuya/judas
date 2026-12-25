//! The account sign-in against a server that answers like TP-Link's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use serde_json::{Value, json};
use tapo_stream::cloud::{Account, AppKeys, Cloud, CloudError, CodeSource, MovementKind, SignIn};

/// Starts a server where `answer` gets the request line, the headers and the body.
fn cloud(answer: impl Fn(&str, &str, &Value, &str) -> Value + Send + 'static) -> Cloud {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let own_address = address.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            serve(stream.unwrap(), &own_address, &answer);
        }
    });
    let keys = AppKeys::parse(r#"{"access_key": "key", "secret": "secret"}"#).unwrap();
    Cloud::new(keys, "TERMINAL".to_owned(), "BE".to_owned()).with_address(address)
}

fn serve(
    mut stream: TcpStream,
    address: &str,
    answer: &impl Fn(&str, &str, &Value, &str) -> Value,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap() == 0 {
        return;
    }
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") && head != "\r\n" {
        reader.read_line(&mut head).unwrap();
    }
    let length = head
        .lines()
        .find_map(|line| {
            line.to_lowercase()
                .strip_prefix("content-length: ")?
                .parse()
                .ok()
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = serde_json::from_slice(&body).unwrap_or_default();
    let answer = answer(&line, &head, &body, address).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{answer}",
        answer.len()
    )
    .unwrap();
}

fn success(result: Value) -> Value {
    json!({ "error_code": 0, "result": result })
}

/// The answers of an account with two devices, one of them a camera.
fn signed_in(line: &str, head: &str, body: &Value, address: &str) -> Value {
    if line.contains("getAccountStatusAndUrl") {
        assert_eq!(body["regionCode"], "BE");
        success(json!({ "appServerUrl": "http://nowhere", "appServerUrlV2": address }))
    } else if line.contains("getAppServiceUrl") {
        assert!(line.contains("token=laissez-passer"), "{line}");
        success(json!({ "serviceUrls": { "nbu.iot-app-server.app-v2": address } }))
    } else {
        assert!(line.starts_with("GET /v2/things?"), "{line}");
        assert!(head.contains("ut|laissez-passer"), "{head}");
        json!({ "total": 2, "data": [
            { "deviceType": "SMART.TAPOPLUG", "localAccessToken": "prise" },
            { "deviceType": "SMART.IPCAMERA", "model": "TC82", "localAccessToken": "jeton" },
        ]})
    }
}

#[test]
fn finds_the_tokens_of_the_cameras() {
    let cloud = cloud(|line, head, body, address| {
        if !line.contains("account/login") {
            return signed_in(line, head, body, address);
        }
        assert_eq!(body["cloudPassword"], "cocotte");
        assert_eq!(body["terminalUUID"], "TERMINAL");
        success(json!({ "token": "laissez-passer" }))
    });
    let SignIn::Done(account) = cloud.sign_in("poule@example.com", "cocotte").unwrap() else {
        panic!("no code expected");
    };
    let cameras = cloud.cameras(&account).unwrap();
    assert_eq!(cameras.len(), 1);
    assert_eq!(cameras[0].model, "TC82");
    assert_eq!(cameras[0].local_token.as_deref(), Some("jeton"));
}

#[test]
fn asks_for_a_code_when_the_account_needs_one() {
    let cloud = cloud(|line, head, body, address| {
        if line.contains("account/login") {
            // Sign-in puts its error inside the result, as text.
            success(json!({
                "errorCode": "-20677", "MFAProcessId": "42", "supportedMFATypes": [1, 2],
            }))
        } else if line.contains("getEmailVC4TerminalMFA") {
            success(Value::Null)
        } else if line.contains("checkMFACodeAndLogin") {
            assert_eq!(body["MFAProcessId"], "42");
            assert_eq!(body["MFAType"], 2);
            assert_eq!(body["code"], "123456");
            success(json!({ "token": "laissez-passer" }))
        } else {
            signed_in(line, head, body, address)
        }
    });
    let SignIn::CodeNeeded(pending) = cloud.sign_in("poule@example.com", "cocotte").unwrap() else {
        panic!("a code was expected");
    };
    assert_eq!(pending.source, CodeSource::Email);
    let account = cloud.confirm(&pending, "123456").unwrap();
    assert_eq!(cloud.cameras(&account).unwrap().len(), 1);
}

#[test]
fn follows_an_account_to_its_region() {
    let home = cloud(|line, _, _, _| {
        assert!(line.contains("account/login"), "{line}");
        success(json!({ "token": "laissez-passer" }))
    });
    let home_address = home.address().to_owned();
    let elsewhere = cloud(move |line, head, body, address| {
        if line.contains("account/login") {
            success(json!({ "errorCode": "-20212", "appServerUrlV2": home_address }))
        } else {
            signed_in(line, head, body, address)
        }
    });
    let answer = elsewhere.sign_in("poule@example.com", "cocotte").unwrap();
    assert!(matches!(answer, SignIn::Done(_)));
}

#[test]
fn tells_a_wrong_password_from_an_unknown_account() {
    let wrong_password = cloud(|line, head, body, address| {
        if line.contains("account/login") {
            success(json!({ "errorCode": "-20601" }))
        } else {
            signed_in(line, head, body, address)
        }
    });
    let error = wrong_password.sign_in("poule@example.com", "renard").err();
    assert!(
        matches!(error, Some(CloudError::WrongPassword)),
        "{error:?}"
    );

    let unknown = cloud(|_, _, _, _| json!({ "error_code": -20600, "msg": "?" }));
    let error = unknown.sign_in("poule@example.com", "renard").err();
    assert!(
        matches!(error, Some(CloudError::UnknownAccount)),
        "{error:?}"
    );
}

fn known_account(cloud: &Cloud) -> Account {
    let text = json!({ "server": cloud.address(), "token": "laissez-passer" }).to_string();
    let account = Account::parse(&text).unwrap();
    // What the keyring gives back is the same account.
    Account::parse(&account.serialize()).unwrap()
}

#[test]
fn lists_the_new_movements_of_every_page() {
    let cloud = cloud(|line, _, body, _| {
        assert!(line.contains("getAppNotificationByPage"), "{line}");
        assert!(line.contains("token=laissez-passer"), "{line}");
        assert_eq!(body["indexTime"], 1000);
        if body["index"] == 0 {
            success(json!({ "total": 4, "hasNextPage": true, "notifications": [
                { "msgType": "PetDetected", "time": "3000", "title": "Poulailler" },
                { "msgType": "Motion", "time": "1000", "title": "already known" },
                { "msgType": "marketPromotion", "time": 2500, "title": "-20 %" },
            ]}))
        } else {
            assert_eq!(body["index"], 3);
            success(json!({ "total": 4, "hasNextPage": false, "notifications": [
                { "msgType": "Motion", "time": "2000", "title": "Poulailler" },
            ]}))
        }
    });
    let movements = cloud.movements(&known_account(&cloud), 1000).unwrap();
    let seen: Vec<_> = movements.iter().map(|it| (it.time, it.kind)).collect();
    assert_eq!(
        seen,
        [(2000, MovementKind::Unknown), (3000, MovementKind::Pet)]
    );
    assert_eq!(movements[0].title, "Poulailler");
}

#[test]
fn accepts_a_quiet_day_and_notices_the_end_of_the_session() {
    let quiet = cloud(|_, _, _, _| success(json!({ "total": 0 })));
    let movements = quiet.movements(&known_account(&quiet), 0).unwrap();
    assert!(movements.is_empty());

    let over = cloud(|_, _, _, _| json!({ "error_code": -20651, "msg": "Token expired" }));
    let error = over.movements(&known_account(&over), 0).err();
    assert!(matches!(error, Some(CloudError::Expired)), "{error:?}");
}

/// Reaches TP-Link: `JUDAS_APP_KEYS=<file> cargo test --test cloud -- --ignored`.
#[test]
#[ignore = "needs the network and the keys of the Tapo app"]
fn tp_link_answers_a_signed_request() {
    let keys = std::fs::read_to_string(std::env::var("JUDAS_APP_KEYS").unwrap()).unwrap();
    let keys = AppKeys::parse(&keys).unwrap();
    let cloud = Cloud::new(keys, Cloud::new_terminal(), "BE".to_owned());
    let error = cloud.sign_in("nobody@example.com", "cocotte").err();
    // TP-Link does not say that the account is the unknown part.
    assert!(
        matches!(error, Some(CloudError::WrongPassword)),
        "{error:?}"
    );
}

#[test]
fn reads_the_battery_of_the_camera() {
    let cloud = cloud(|line, head, body, address| {
        if line.contains("getAppServiceUrl") {
            return signed_in(line, head, body, address);
        }
        assert!(head.contains("ut|laissez-passer"), "{head}");
        if line.starts_with("GET /v2/things?") {
            return json!({ "data": [
                { "deviceType": "SMART.TAPOPLUG", "thingName": "prise" },
                { "deviceType": "SMART.IPCAMERA", "model": "TC82", "thingName": "poulailler" },
            ]});
        }
        assert!(
            line.starts_with("GET /v1/things/shadows?thingNames=poulailler "),
            "{line}"
        );
        json!({ "shadows": [{ "state": { "reported": {
            "batteryRemainingPercent": 19, "batteryCharging": false,
        }}}]})
    });
    let account = json!({ "server": cloud.address(), "token": "laissez-passer" });
    let account = Account::parse(&account.to_string()).unwrap();
    let battery = cloud.battery(&account).unwrap().unwrap();
    assert_eq!((battery.percent, battery.is_charging), (19, false));
}
