//! The functions of `be.valuya.judas.tv.Native`. They all block; their answers are JSON objects,
//! with an `error` when something went wrong.

mod live;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, PoisonError};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jlong, jstring};
use serde_json::{Value, json};
use tapo_stream::AccountSecret;
use tapo_stream::cloud::{
    Account, AppKeys, Cloud, CloudError, CodeSource, MovementKind, PendingSignIn, SignIn,
};

/// The sign-in that waits for its code, with the password it began with.
static PENDING: Mutex<Option<(PendingSignIn, String)>> = Mutex::new(None);

/// A number that Java can keep.
fn new_handle() -> i64 {
    static LAST: AtomicI64 = AtomicI64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

fn failure(name: &str, message: &dyn std::fmt::Display) -> Value {
    json!({ "error": name, "message": message.to_string() })
}

fn cloud_failure(error: &CloudError) -> Value {
    let name = match error {
        CloudError::UnknownAccount => "unknown_account",
        CloudError::WrongPassword => "wrong_password",
        CloudError::Locked => "locked",
        CloudError::Expired => "expired",
        _ => "cloud",
    };
    failure(name, error)
}

/// `identity` holds what every request needs: `keys`, `terminal` and `country`.
fn cloud(identity: &Value) -> Result<Cloud, Value> {
    let text = |name: &str| identity[name].as_str().unwrap_or_default().to_owned();
    let keys = AppKeys::parse(&identity["keys"].to_string())
        .ok_or_else(|| failure("no_keys", &"the signing keys are missing"))?;
    Ok(Cloud::new(keys, text("terminal"), text("country")))
}

fn session(text: &str) -> Result<Account, Value> {
    Account::parse(text).ok_or_else(|| failure("expired", &"no session"))
}

fn finish(cloud: &Cloud, account: &Account, password: &str) -> Result<Value, Value> {
    let cameras = cloud
        .cameras(account)
        .map_err(|error| cloud_failure(&error))?;
    let tokens = cameras
        .iter()
        .filter_map(|camera| camera.local_token.as_deref());
    let secret = AccountSecret::from_password(password).with_tokens(tokens);
    Ok(json!({ "session": account.serialize(), "secret": secret.serialize() }))
}

fn sign_in(identity: &Value, email: &str, password: String) -> Result<Value, Value> {
    let cloud = cloud(identity)?;
    let answer = cloud
        .sign_in(email, &password)
        .map_err(|error| cloud_failure(&error))?;
    match answer {
        SignIn::Done(account) => finish(&cloud, &account, &password),
        SignIn::CodeNeeded(pending) => {
            let source = match pending.source {
                CodeSource::TapoApp => "tapo",
                CodeSource::Email => "email",
                CodeSource::Authenticator => "authenticator",
                CodeSource::Phone => "phone",
            };
            *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = Some((pending, password));
            Ok(json!({ "code": source }))
        }
    }
}

fn confirm(identity: &Value, code: &str) -> Result<Value, Value> {
    let cloud = cloud(identity)?;
    let mut waiting = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    let (pending, password) = waiting
        .as_ref()
        .ok_or_else(|| failure("cloud", &"no sign-in is waiting for a code"))?;
    let account = cloud
        .confirm(pending, code)
        .map_err(|error| cloud_failure(&error))?;
    let answer = finish(&cloud, &account, password)?;
    *waiting = None;
    Ok(answer)
}

fn movements(identity: &Value, account: &str, since: i64) -> Result<Value, Value> {
    let movements = cloud(identity)?
        .movements(&session(account)?, since)
        .map_err(|error| cloud_failure(&error))?;
    let movements: Vec<_> = movements
        .iter()
        .map(|movement| {
            let kind = match movement.kind {
                MovementKind::Unknown => "movement",
                MovementKind::Pet => "animal",
                MovementKind::Person => "person",
            };
            json!({ "time": movement.time, "kind": kind })
        })
        .collect();
    Ok(json!({ "movements": movements }))
}

fn battery(identity: &Value, account: &str) -> Result<Value, Value> {
    let battery = cloud(identity)?
        .battery(&session(account)?)
        .map_err(|error| cloud_failure(&error))?;
    Ok(battery.map_or_else(
        || json!({}),
        |battery| json!({ "percent": battery.percent, "charging": battery.is_charging }),
    ))
}

fn read(env: &mut JNIEnv, text: &JString) -> String {
    // Fails only for a null, that Kotlin's types rule out.
    env.get_string(text).map(Into::into).unwrap_or_default()
}

fn read_json(env: &mut JNIEnv, text: &JString) -> Value {
    serde_json::from_str(&read(env, text)).unwrap_or_default()
}

fn answer(env: &JNIEnv, answer: Result<Value, Value>) -> jstring {
    let answer = answer.unwrap_or_else(|error| error).to_string();
    // Out of memory leaves an exception for Java, and a null that it never reads.
    env.new_string(answer)
        .map_or(std::ptr::null_mut(), |text| text.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_newTerminal(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    answer(&env, Ok(json!({ "terminal": Cloud::new_terminal() })))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_signIn(
    mut env: JNIEnv,
    _: JClass,
    identity: JString,
    email: JString,
    password: JString,
) -> jstring {
    let identity = read_json(&mut env, &identity);
    let (email, password) = (read(&mut env, &email), read(&mut env, &password));
    answer(&env, sign_in(&identity, &email, password))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_confirm(
    mut env: JNIEnv,
    _: JClass,
    identity: JString,
    code: JString,
) -> jstring {
    let identity = read_json(&mut env, &identity);
    let code = read(&mut env, &code);
    answer(&env, confirm(&identity, &code))
}

/// The secret of an account whose password is known, without any cloud.
#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_secret(
    mut env: JNIEnv,
    _: JClass,
    password: JString,
) -> jstring {
    let secret = AccountSecret::from_password(&read(&mut env, &password)).serialize();
    answer(&env, Ok(json!({ "secret": secret })))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_movements(
    mut env: JNIEnv,
    _: JClass,
    identity: JString,
    account: JString,
    since: jlong,
) -> jstring {
    let identity = read_json(&mut env, &identity);
    let account = read(&mut env, &account);
    answer(&env, movements(&identity, &account, since))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_battery(
    mut env: JNIEnv,
    _: JClass,
    identity: JString,
    account: JString,
) -> jstring {
    let identity = read_json(&mut env, &identity);
    let account = read(&mut env, &account);
    answer(&env, battery(&identity, &account))
}

/// Opens the camera: a `handle` for the functions below, and the `address` it was found at.
#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_open(
    mut env: JNIEnv,
    _: JClass,
    address: JString,
    secret: JString,
    high_definition: jboolean,
) -> jstring {
    let (address, secret) = (read(&mut env, &address), read(&mut env, &secret));
    answer(&env, live::open(&address, &secret, high_definition != 0))
}

/// The next picture or piece of sound, or null when the camera is gone. See [`live::Packet`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_next(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jbyteArray {
    live::next(handle)
        .and_then(|packet| env.byte_array_from_slice(&packet).ok())
        .map_or(std::ptr::null_mut(), JByteArray::into_raw)
}

/// Closes the camera, even while another thread waits in `next`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_be_valuya_judas_tv_Native_close(_: JNIEnv, _: JClass, handle: jlong) {
    live::close(handle);
}
