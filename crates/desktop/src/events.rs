//! What the camera notices, asked to TP-Link's cloud again and again.

use std::ops::ControlFlow;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk::{gio, glib};
use tapo_stream::cloud::{Account, Cloud, CloudError, Movement};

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

/// Milliseconds since 1970, as TP-Link dates its events.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .unwrap_or_default()
}
