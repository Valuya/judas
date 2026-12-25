//! The live views that Java holds by a number.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use tapo_stream::{
    AccountSecret, AudioExtractor, Login, Resolution, STREAM_PORT, Session, Stopper, StreamError,
    VideoCodec, VideoExtractor, discovery,
};

use crate::{failure, new_handle};

/// One byte that tells what it is, eight for a number, then the data. The number is the time of a
/// picture in microseconds, or the sample rate of a sound (16 bits, one channel, little endian).
type Packet = Vec<u8>;

const H264: u8 = 0;
const H265: u8 = 1;
const SOUND: u8 = 2;

struct Live {
    stopper: Stopper,
    stream: Mutex<Stream>,
}

struct Stream {
    session: Session,
    video: VideoExtractor,
    audio: AudioExtractor,
    ready: VecDeque<Packet>,
}

static LIVES: LazyLock<Mutex<HashMap<i64, Arc<Live>>>> = LazyLock::new(Mutex::default);

pub fn open(address: &str, secret: &str, high_definition: bool) -> Result<Value, Value> {
    let secret = AccountSecret::parse(secret).ok_or_else(|| failure("rejected", &"no password"))?;
    let resolution = if high_definition {
        Resolution::High
    } else {
        Resolution::Low
    };
    let (address, session) = connect(address, &Login::Account(secret), resolution)?;
    let stopper = session
        .stopper()
        .map_err(|error| failure("camera", &error))?;
    let handle = new_handle();
    let live = Live {
        stopper,
        stream: Mutex::new(Stream {
            session,
            video: VideoExtractor::default(),
            audio: AudioExtractor::default(),
            ready: VecDeque::new(),
        }),
    };
    lock(&LIVES).insert(handle, Arc::new(live));
    Ok(json!({ "handle": handle, "address": address.to_string() }))
}

/// Tries the known address, then the whole network.
fn connect(
    address: &str,
    login: &Login,
    resolution: Resolution,
) -> Result<(SocketAddr, Session), Value> {
    let known = address
        .parse()
        .or_else(|_| address.parse().map(|ip| SocketAddr::new(ip, STREAM_PORT)))
        .ok();
    let found = std::iter::once_with(|| discovery::find_cameras().unwrap_or_default());
    for address in known.into_iter().chain(found.flatten()) {
        match Session::open(address, login, resolution, 0) {
            Ok(session) => return Ok((address, session)),
            Err(error @ StreamError::Rejected) => return Err(failure("rejected", &error)),
            // Asleep, waking up or somewhere else.
            Err(_) => {}
        }
    }
    Err(failure("not_found", &"the camera did not answer"))
}

pub fn next(handle: i64) -> Option<Packet> {
    let live = lock(&LIVES).get(&handle).cloned()?;
    let mut stream = lock(&live.stream);
    loop {
        if let Some(packet) = stream.ready.pop_front() {
            return Some(packet);
        }
        let media = stream.session.next_media().ok()?;
        for frame in stream.video.push(&media) {
            let kind = match frame.codec {
                VideoCodec::H264 => H264,
                VideoCodec::H265 => H265,
            };
            let time = frame.time.unwrap_or_default() * 100 / 9;
            stream.ready.push_back(packet(kind, time, &frame.data));
        }
        let samples = stream.audio.push(&media);
        if let Some(sample_rate) = stream.audio.sample_rate()
            && !samples.is_empty()
        {
            let sound: Vec<_> = samples.iter().flat_map(|one| one.to_le_bytes()).collect();
            stream
                .ready
                .push_back(packet(SOUND, sample_rate.into(), &sound));
        }
    }
}

pub fn close(handle: i64) {
    if let Some(live) = lock(&LIVES).remove(&handle) {
        live.stopper.stop();
    }
}

fn packet(kind: u8, number: u64, data: &[u8]) -> Packet {
    let mut packet = Vec::with_capacity(9 + data.len());
    packet.push(kind);
    packet.extend(number.to_be_bytes());
    packet.extend_from_slice(data);
    packet
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
