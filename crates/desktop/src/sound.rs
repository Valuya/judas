//! Plays the camera's sound through PipeWire.

use std::io::{self, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;

/// Pieces of sound that can wait; more would only add delay.
const QUEUE_LENGTH: usize = 8;

pub struct Speaker {
    process: Child,
    queue: SyncSender<Vec<u8>>,
}

impl Speaker {
    pub fn start(sample_rate: u32) -> io::Result<Self> {
        let mut process = Command::new("pw-cat")
            .args(["--playback", "--raw", "--format", "s16", "--channels", "1"])
            .args([
                "--rate",
                &sample_rate.to_string(),
                "--latency",
                "100ms",
                "-",
            ])
            .stdin(Stdio::piped())
            .spawn()?;
        let mut input = process.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (queue, sounds) = sync_channel::<Vec<u8>>(QUEUE_LENGTH);
        thread::spawn(move || {
            for sound in sounds {
                if input.write_all(&sound).is_err() {
                    break;
                }
            }
        });
        Ok(Self { process, queue })
    }

    pub fn play(&self, samples: &[i16]) {
        // A full queue means the speaker is late: skipping catches up.
        let _ = self.queue.try_send(to_bytes(samples));
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        // Both fail only when the process has already ended.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

pub fn to_bytes(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect()
}
