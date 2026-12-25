//! What Judas does from a terminal, without a window.

use std::fs;
use std::io::Write;
use std::iter;
use std::path::Path;
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use gtk::glib;
use tapo_stream::cloud::{Account, Battery, Cloud};
use tapo_stream::{AudioExtractor, Login, Resolution, Session, StreamError, discovery};

use crate::decoder::ffmpeg;
use crate::journal::{self, Entry, Journal, Kind};
use crate::settings::{self, Settings};
use crate::{country, events, secret, sound};

type Failure = journal::Error;

/// How long to look for a camera that may be waking up, then to wait for its picture.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long to listen.
const SOUND_DURATION: Duration = Duration::from_secs(5);

/// The connection to TP-Link's cloud that the window left in the keyring.
pub fn cloud() -> Result<(Cloud, Account), Failure> {
    let keys = settings::app_keys()
        .ok_or_else(|| format!("{} is missing", settings::app_keys_path().display()))?;
    let account = secret::load_session()?
        .ok_or("sign in once with an email address in the window of Judas")?;
    let terminal = Settings::load()
        .terminal
        .unwrap_or_else(Cloud::new_terminal);
    Ok((Cloud::new(keys, terminal, country::current()), account))
}

/// Opens the camera for a few seconds and keeps a picture and the sound in the journal. Prints the
/// entry's number and the files.
pub fn look() -> Result<(), Failure> {
    let secret = secret::load()?.ok_or("sign in once in the window of Judas")?;
    let folder = journal::media_folder();
    fs::create_dir_all(&folder)?;
    let time = events::now();
    let name = glib::DateTime::from_unix_local(time / 1000)?.format("%Y-%m-%d %H-%M-%S")?;
    let picture = folder.join(format!("{name}.jpg"));
    let sound = folder.join(format!("{name}.wav"));
    let has_sound = record(open(&Login::Account(secret))?, &picture, &sound)?;
    let entry = Entry {
        picture: Some(picture),
        sound: has_sound.then_some(sound),
        // The look counts even without the cloud.
        battery: read_battery().ok().map(|battery| battery.percent),
        ..Entry::new(time, Kind::Look)
    };
    let id = Journal::open()?.add(&entry)?;
    println!("{id}");
    for file in [&entry.picture, &entry.sound].into_iter().flatten() {
        println!("{}", file.display());
    }
    Ok(())
}

/// Writes a note in the journal, or says what the entry `id` shows.
pub fn note(text: &str, id: Option<&str>) -> Result<(), Failure> {
    let journal = Journal::open()?;
    if let Some(id) = id {
        return journal.describe(id.parse()?, text);
    }
    let entry = Entry {
        text: text.to_owned(),
        ..Entry::new(events::now(), Kind::Note)
    };
    journal.add(&entry).map(drop)
}

/// Prints what is left in the battery, without waking the camera up.
pub fn battery() -> Result<(), Failure> {
    let battery = read_battery()?;
    let state = if battery.is_charging { " charging" } else { "" };
    println!("{}%{state}", battery.percent);
    Ok(())
}

fn read_battery() -> Result<Battery, Failure> {
    let (cloud, account) = cloud()?;
    Ok(cloud
        .battery(&account)?
        .ok_or("this camera has no battery")?)
}

fn open(login: &Login) -> Result<Session, Failure> {
    let settings = Settings::load();
    let resolution = if settings.high_definition {
        Resolution::High
    } else {
        Resolution::Low
    };
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        let found = iter::once_with(|| discovery::find_cameras().unwrap_or_default());
        for address in settings.address.into_iter().chain(found.flatten()) {
            match Session::open(address, login, resolution, 0) {
                Ok(session) => return Ok(session),
                Err(error @ StreamError::Rejected) => return Err(error.into()),
                // Asleep, waking up or somewhere else.
                Err(_) => {}
            }
        }
        thread::sleep(Duration::from_millis(500));
    }
    Err("the camera did not answer".into())
}

/// Saves the first picture and a few seconds of sound; tells whether there was any sound.
fn record(mut session: Session, picture: &Path, sound: &Path) -> Result<bool, Failure> {
    let mut process = ffmpeg()
        .args(["-loglevel", "error", "-y"])
        .args(["-probesize", "500000", "-analyzeduration", "500000"])
        .args(["-f", "mpegts", "-i", "pipe:0", "-map", "0:v:0"])
        .args(["-frames:v", "1", "-update", "1", "-q:v", "3"])
        .arg(picture)
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = process.stdin.take();
    let mut audio = AudioExtractor::default();
    let mut samples = Vec::new();
    let start = Instant::now();
    let mut first_media = None;
    let mut received = Ok(());
    while start.elapsed() < PATIENCE {
        let has_picture = process.try_wait()?.is_some();
        let has_listened =
            first_media.is_some_and(|first: Instant| first.elapsed() >= SOUND_DURATION);
        if has_picture && has_listened {
            break;
        }
        match session.next_media() {
            Ok(media) => {
                first_media.get_or_insert_with(Instant::now);
                samples.extend(audio.push(&media));
                // ffmpeg closes its side as soon as it has its picture.
                if let Some(pipe) = &mut input
                    && pipe.write_all(&media).is_err()
                {
                    input = None;
                }
            }
            Err(error) => {
                received = Err(error);
                break;
            }
        }
    }
    // The camera goes back to sleep before anything else.
    drop(session);
    drop(input);
    if !process.wait()?.success() || !picture.exists() {
        received?;
        return Err("no picture came".into());
    }
    let Some(sample_rate) = audio.sample_rate().filter(|_| !samples.is_empty()) else {
        return Ok(false);
    };
    fs::write(sound, sound::wav(&samples, sample_rate)?)?;
    Ok(true)
}
