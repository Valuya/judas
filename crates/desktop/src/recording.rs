//! Saves the live view as MP4, without re-encoding the picture.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use gtk::glib;
use tapo_stream::starts_with_key_frame;

use crate::decoder::ffmpeg;
use crate::sound;

pub struct Recording {
    destination: PathBuf,
    media_path: PathBuf,
    sound_path: PathBuf,
    media: File,
    sound: File,
    started: bool,
    sample_rate: Option<u32>,
}

impl Recording {
    pub fn start() -> io::Result<Self> {
        let destination = new_file(glib::UserDirectory::Videos, "mp4")?;
        let media_path = destination.with_extension("ts.part");
        let sound_path = destination.with_extension("sound.part");
        Ok(Self {
            media: File::create(&media_path)?,
            sound: File::create(&sound_path)?,
            destination,
            media_path,
            sound_path,
            started: false,
            sample_rate: None,
        })
    }

    pub fn push(
        &mut self,
        media: &[u8],
        samples: &[i16],
        sample_rate: Option<u32>,
    ) -> io::Result<()> {
        // Picture and sound start together, on the first picture that stands on its own.
        self.started = self.started || starts_with_key_frame(media);
        if self.started {
            self.media.write_all(media)?;
            self.sound.write_all(&sound::to_bytes(samples))?;
            self.sample_rate = sample_rate;
        }
        Ok(())
    }

    /// Writes the MP4. The raw files stay when it fails.
    pub fn finish(self) -> io::Result<PathBuf> {
        let mut command = ffmpeg();
        command.args(["-loglevel", "error", "-y", "-f", "mpegts", "-i"]);
        command.arg(&self.media_path);
        let sample_rate = self.sample_rate.filter(|_| has_content(&self.sound_path));
        if let Some(sample_rate) = sample_rate {
            command.args([
                "-f",
                "s16le",
                "-ar",
                &sample_rate.to_string(),
                "-ac",
                "1",
                "-i",
            ]);
            command.arg(&self.sound_path);
            command.args(["-map", "1:a:0", "-c:a", "aac"]);
        }
        command.args(["-map", "0:v:0", "-c:v", "copy", "-movflags", "+faststart"]);
        let result = command.arg(&self.destination).output()?;
        if !result.status.success() {
            let reason = String::from_utf8_lossy(&result.stderr);
            return Err(io::Error::other(reason.trim().to_owned()));
        }
        fs::remove_file(&self.media_path)?;
        fs::remove_file(&self.sound_path)?;
        Ok(self.destination)
    }
}

fn has_content(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.len() > 0)
}

/// A dated file in the application's folder of `directory`.
pub fn new_file(directory: glib::UserDirectory, extension: &str) -> io::Result<PathBuf> {
    let folder = glib::user_special_dir(directory)
        .unwrap_or_else(glib::home_dir)
        .join("Poulailler");
    fs::create_dir_all(&folder)?;
    let date = glib::DateTime::now_local()
        .and_then(|now| now.format("%Y-%m-%d %H-%M-%S"))
        .map_err(io::Error::other)?;
    Ok(folder.join(format!("Poulailler {date}.{extension}")))
}
