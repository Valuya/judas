//! Finds the camera, keeps its live view running and shares it between screen, speaker and disk.

use std::io;
use std::iter;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use gtk::gdk;
use tapo_stream::{
    AudioExtractor, Login, Proof, Resolution, STREAM_PORT, Session, Stopper, StreamError, discovery,
};

use crate::decoder::Decoder;
use crate::recording::Recording;
use crate::sound::Speaker;

/// How long to look for a camera that may be waking up.
const SEARCH_DURATION: Duration = Duration::from_secs(30);
const SEARCH_PAUSE: Duration = Duration::from_millis(500);

pub enum Event {
    Searching,
    Connected(SocketAddr, Proof),
    RecordingSaved(PathBuf),
    RecordingFailed(String),
    /// The live view ended; without a reason when it was asked to.
    Ended(Option<Failure>),
}

pub enum Failure {
    NotFound,
    Rejected,
    Other(String),
}

pub struct Request {
    pub address: Option<SocketAddr>,
    pub login: Login,
    pub resolution: Resolution,
    pub muted: bool,
}

/// A running live view; dropping it ends it.
pub struct Player {
    shared: Arc<Shared>,
}

pub struct Outputs {
    pub events: Receiver<Event>,
    pub frames: Receiver<gdk::MemoryTexture>,
}

#[derive(Default)]
struct Shared {
    stopped: AtomicBool,
    muted: AtomicBool,
    stopper: Mutex<Option<Stopper>>,
    recording: Mutex<Option<Recording>>,
}

impl Player {
    pub fn start(request: Request) -> (Self, Outputs) {
        let (event_sender, events) = async_channel::unbounded();
        let (frame_sender, frames) = async_channel::bounded(1);
        let shared = Arc::new(Shared::default());
        shared.muted.store(request.muted, Ordering::Relaxed);
        let worker = Worker {
            shared: shared.clone(),
            events: event_sender,
            frames: frame_sender,
            login: request.login,
            resolution: request.resolution,
            address: request.address,
        };
        thread::spawn(move || worker.run());
        (Self { shared }, Outputs { events, frames })
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn start_recording(&self) -> io::Result<()> {
        *lock(&self.shared.recording) = Some(Recording::start()?);
        Ok(())
    }

    /// The recording in progress, to finish away from the interface.
    pub fn take_recording(&self) -> Option<Recording> {
        lock(&self.shared.recording).take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        if let Some(stopper) = lock(&self.shared.stopper).take() {
            stopper.stop();
        }
    }
}

struct Worker {
    shared: Arc<Shared>,
    events: Sender<Event>,
    frames: Sender<gdk::MemoryTexture>,
    login: Login,
    resolution: Resolution,
    address: Option<SocketAddr>,
}

impl Worker {
    fn run(mut self) {
        let failure = loop {
            self.send(Event::Searching);
            let session = match self.connect() {
                Ok(Some(session)) => session,
                Ok(None) => break None,
                Err(failure) => break Some(failure),
            };
            match self.play(session) {
                // The camera dropped out after showing something: look for it again.
                Ok(()) if !self.is_stopped() => {}
                Ok(()) => break None,
                Err(failure) => break Some(failure),
            }
        };
        if let Some(recording) = lock(&self.shared.recording).take() {
            self.send(match recording.finish() {
                Ok(path) => Event::RecordingSaved(path),
                Err(error) => Event::RecordingFailed(error.to_string()),
            });
        }
        self.send(Event::Ended(failure.filter(|_| !self.is_stopped())));
    }

    fn send(&self, event: Event) {
        // Nobody listens any more once the window is closed.
        let _ = self.events.try_send(event);
    }

    fn is_stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::Relaxed)
    }

    /// Tries the last known address, then the whole network, until the camera wakes up.
    fn connect(&mut self) -> Result<Option<Session>, Failure> {
        let start = Instant::now();
        while start.elapsed() < SEARCH_DURATION {
            let known = self.address.into_iter();
            // An unreachable network looks like a sleeping camera: try again.
            let found = iter::once_with(|| discovery::find_cameras().unwrap_or_default());
            for address in known.chain(found.flatten()) {
                if self.is_stopped() {
                    return Ok(None);
                }
                match Session::open(address, &self.login, self.resolution, 0) {
                    Ok(session) => {
                        *lock(&self.shared.stopper) = session.stopper().ok();
                        self.address = Some(address);
                        self.send(Event::Connected(address, session.proof()));
                        return Ok(Some(session));
                    }
                    Err(StreamError::Rejected) => return Err(Failure::Rejected),
                    // Asleep, waking up or somewhere else.
                    Err(_) => {}
                }
            }
            thread::sleep(SEARCH_PAUSE);
        }
        Err(Failure::NotFound)
    }

    /// Plays until the camera goes away. Fails when it never showed anything.
    fn play(&self, mut session: Session) -> Result<(), Failure> {
        let other = |error: &dyn std::fmt::Display| Failure::Other(error.to_string());
        let mut decoder = Decoder::start(self.frames.clone()).map_err(|error| other(&error))?;
        let mut audio = AudioExtractor::default();
        let mut speaker = None;
        let mut has_played = false;
        while !self.is_stopped() {
            let media = match session.next_media() {
                Ok(media) => media,
                Err(_) if has_played || self.is_stopped() => break,
                Err(error) => return Err(other(&error)),
            };
            decoder
                .push(&media)
                .map_err(|error| Failure::Other(format!("ffmpeg: {error}")))?;
            has_played = true;
            let samples = audio.push(&media);
            self.record(&media, &samples, audio.sample_rate());
            if self.shared.muted.load(Ordering::Relaxed) {
                speaker = None;
            } else if let Some(sample_rate) = audio.sample_rate() {
                if speaker.is_none() {
                    speaker = Speaker::start(sample_rate).ok();
                }
                if let Some(speaker) = &speaker {
                    speaker.play(&samples);
                }
            }
        }
        Ok(())
    }

    fn record(&self, media: &[u8], samples: &[i16], sample_rate: Option<u32>) {
        let mut recording = lock(&self.shared.recording);
        if let Some(active) = recording.as_mut()
            && let Err(error) = active.push(media, samples, sample_rate)
        {
            *recording = None;
            self.send(Event::RecordingFailed(error.to_string()));
        }
    }
}

/// An address typed by hand, with or without a port.
pub fn parse_address(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    text.parse()
        .or_else(|_| text.parse().map(|ip| SocketAddr::new(ip, STREAM_PORT)))
        .ok()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
