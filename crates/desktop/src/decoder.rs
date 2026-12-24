//! Turns the camera's MPEG-TS into textures, through an `ffmpeg` process.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;

use async_channel::Sender;
use gtk::{gdk, glib};

const SYSTEM_FFMPEG: &str = "/usr/bin/ffmpeg";

/// The system's ffmpeg before any other: static builds found in a personal `bin` folder can
/// crash on MPEG-TS (seen with 7.0.2).
pub fn ffmpeg() -> Command {
    if Path::new(SYSTEM_FFMPEG).exists() {
        Command::new(SYSTEM_FFMPEG)
    } else {
        Command::new("ffmpeg")
    }
}

pub struct Decoder {
    process: Child,
    input: ChildStdin,
}

impl Decoder {
    /// Starts decoding; `frames` only ever holds the latest picture.
    pub fn start(frames: Sender<gdk::MemoryTexture>) -> io::Result<Self> {
        let mut process = ffmpeg()
            .args([
                "-loglevel",
                "error",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
            ])
            .args(["-probesize", "500000", "-analyzeduration", "500000"])
            .args(["-f", "mpegts", "-i", "pipe:0", "-map", "0:v:0"])
            .args([
                "-fps_mode",
                "passthrough",
                "-f",
                "image2pipe",
                "-c:v",
                "ppm",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = process.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let output = process.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        thread::spawn(move || {
            let mut output = BufReader::new(output);
            // Ends with the process, or with the window.
            while let Ok(frame) = read_frame(&mut output) {
                if frames.force_send(frame).is_err() {
                    break;
                }
            }
        });
        Ok(Self { process, input })
    }

    pub fn push(&mut self, media: &[u8]) -> io::Result<()> {
        self.input.write_all(media)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // Both fail only when the process has already ended.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn read_frame(output: &mut BufReader<ChildStdout>) -> io::Result<gdk::MemoryTexture> {
    let (width, height) = read_header(output)?;
    let stride = width * 3;
    let mut pixels = vec![0; stride * height];
    output.read_exact(&mut pixels)?;
    let size = |value: usize| i32::try_from(value).map_err(io::Error::other);
    Ok(gdk::MemoryTexture::new(
        size(width)?,
        size(height)?,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(pixels),
        stride,
    ))
}

/// The size announced by a PPM picture: `P6`, `width height`, `255`, one per line.
fn read_header(input: &mut impl BufRead) -> io::Result<(usize, usize)> {
    let mut line = || {
        let mut line = String::new();
        input.read_line(&mut line).map(|_| line)
    };
    let (magic, size, depth) = (line()?, line()?, line()?);
    let size = size
        .split_once(' ')
        .and_then(|(width, height)| Some((width.parse().ok()?, height.trim().parse().ok()?)));
    size.filter(|_| magic == "P6\n" && depth == "255\n")
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_picture_size() {
        assert_eq!(
            read_header(&mut "P6\n2560 1440\n255\n".as_bytes()).ok(),
            Some((2560, 1440))
        );
        assert!(read_header(&mut "".as_bytes()).is_err());
    }
}
