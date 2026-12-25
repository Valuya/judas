//! What the camera notices, asked to TP-Link's cloud again and again and written in the journal.

use std::ops::ControlFlow;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk::{gio, glib};
use tapo_stream::cloud::{Account, Cloud, CloudError, Movement};

use crate::headless;
use crate::journal::{self, Journal};

const INTERVAL: Duration = Duration::from_secs(30);
/// TP-Link refuses to look further back than 30 days, in milliseconds.
const MEMORY: i64 = 29 * 24 * 3600 * 1000;

struct Watch {
    cloud: Cloud,
    account: Account,
    start: i64,
    last: i64,
}

impl Watch {
    /// Catches up on what happened since the last movement of the journal.
    fn new(cloud: Cloud, account: Account) -> Self {
        let start = now();
        let oldest = start - MEMORY;
        let last = Journal::open().and_then(|journal| journal.last_movement());
        let last = last.ok().flatten().unwrap_or(oldest).max(oldest);
        Self {
            cloud,
            account,
            start,
            last,
        }
    }

    /// Writes what is new in the journal, and returns what happened since the start.
    fn ask(&mut self) -> Result<Vec<Movement>, CloudError> {
        let mut movements = self.cloud.movements(&self.account, self.last)?;
        if let Some(newest) = movements.last() {
            self.last = newest.time;
        }
        let kept = Journal::open().and_then(|mut journal| journal.add_movements(&movements));
        if let Err(error) = kept {
            eprintln!("journal: {error}");
        }
        movements.retain(|movement| movement.time > self.start);
        Ok(movements)
    }
}

/// Calls `react` with each new movement, or with the error of a request, until it breaks.
pub async fn follow(
    cloud: Cloud,
    account: Account,
    react: impl Fn(Result<Movement, CloudError>) -> ControlFlow<()>,
) {
    let Ok(mut watch) = gio::spawn_blocking(move || Watch::new(cloud, account)).await else {
        return;
    };
    loop {
        let request = gio::spawn_blocking(move || {
            let answer = watch.ask();
            (watch, answer)
        });
        let Ok((same_watch, answer)) = request.await else {
            return;
        };
        watch = same_watch;
        let news: Vec<_> = match answer {
            Ok(movements) => movements.into_iter().map(Ok).collect(),
            Err(error) => vec![Err(error)],
        };
        for item in news {
            if react(item).is_break() {
                return;
            }
        }
        glib::timeout_future(INTERVAL).await;
    }
}

/// Prints each new movement on a line, without a window and without opening the camera.
pub fn print() -> journal::Result<()> {
    let (cloud, account) = headless::cloud()?;
    let mut watch = Watch::new(cloud, account);
    println!("ready");
    loop {
        match watch.ask() {
            Ok(movements) => {
                for movement in movements {
                    println!("{} {:?} {}", movement.time, movement.kind, movement.title);
                }
            }
            Err(error @ CloudError::Expired) => return Err(error.into()),
            // The network may come back.
            Err(error) => eprintln!("events: {error}"),
        }
        thread::sleep(INTERVAL);
    }
}

/// Milliseconds since 1970, as TP-Link dates its events.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or_default()
}
