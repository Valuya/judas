//! What the camera notices, asked to TP-Link's cloud again and again.

use std::ops::ControlFlow;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk::glib::ExitCode;
use gtk::{gio, glib};
use tapo_stream::cloud::{Account, Cloud, CloudError, Movement};

use crate::{country, secret, settings};

const INTERVAL: Duration = Duration::from_secs(30);

/// Calls `react` with each new movement, or with the error of a request, until it breaks.
pub async fn follow(
    mut cloud: Cloud,
    mut account: Account,
    react: impl Fn(Result<Movement, CloudError>) -> ControlFlow<()>,
) {
    let mut last = now();
    loop {
        let request = gio::spawn_blocking(move || {
            let answer = cloud.movements(&account, last);
            (cloud, account, answer)
        });
        let Ok((same_cloud, same_account, answer)) = request.await else {
            return;
        };
        (cloud, account) = (same_cloud, same_account);
        let news: Vec<_> = match answer {
            Ok(movements) => movements.into_iter().map(Ok).collect(),
            Err(error) => vec![Err(error)],
        };
        for item in news {
            if let Ok(movement) = &item {
                last = last.max(movement.time);
            }
            if react(item).is_break() {
                return;
            }
        }
        glib::timeout_future(INTERVAL).await;
    }
}

/// Prints each new movement on a line, without a window and without opening the camera.
pub fn print() -> ExitCode {
    let Some(keys) = settings::app_keys() else {
        eprintln!("events: {} is missing", settings::app_keys_path().display());
        return ExitCode::FAILURE;
    };
    let account = match secret::load_session() {
        Ok(Some(account)) => account,
        Ok(None) => {
            eprintln!("events: sign in once with an email address in the window of Judas");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("events: {error}");
            return ExitCode::FAILURE;
        }
    };
    let terminal = settings::Settings::load()
        .terminal
        .unwrap_or_else(Cloud::new_terminal);
    let cloud = Cloud::new(keys, terminal, country::current());
    let mut last = now();
    println!("ready");
    loop {
        match cloud.movements(&account, last) {
            Ok(movements) => {
                for movement in movements {
                    last = last.max(movement.time);
                    println!("{} {:?} {}", movement.time, movement.kind, movement.title);
                }
            }
            Err(error @ CloudError::Expired) => {
                eprintln!("events: {error}");
                return ExitCode::FAILURE;
            }
            // The network may come back.
            Err(error) => eprintln!("events: {error}"),
        }
        thread::sleep(INTERVAL);
    }
}

/// Milliseconds since 1970, as TP-Link dates its events.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or_default()
}
