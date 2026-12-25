//! The parts of MPEG-TS that players do not handle: Tapo carries its sound as G.711 under
//! private stream types.

const PACKET_SIZE: usize = 188;
const SYNC_BYTE: u8 = 0x47;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    ALaw,
    MuLaw,
}

impl Codec {
    fn from_stream_type(stream_type: u8) -> Option<Self> {
        match stream_type {
            0x90 => Some(Self::ALaw),
            0x91 => Some(Self::MuLaw),
            _ => None,
        }
    }

    fn sample_rate(self) -> u32 {
        match self {
            Self::ALaw => 8_000,
            Self::MuLaw => 16_000,
        }
    }

    fn decode(self, byte: u8) -> i16 {
        match self {
            Self::ALaw => decode_a_law(byte),
            Self::MuLaw => decode_mu_law(byte),
        }
    }
}

/// Cuts a transport stream into packets, whatever the size of the pieces it comes in.
#[derive(Default)]
struct Cutter {
    pending: Vec<u8>,
}

impl Cutter {
    fn push(&mut self, media: &[u8], mut read: impl FnMut(&Packet)) {
        self.pending.extend_from_slice(media);
        let pending = std::mem::take(&mut self.pending);
        let mut rest = pending.as_slice();
        while rest.len() >= PACKET_SIZE {
            if rest[0] == SYNC_BYTE {
                if let Some(packet) = Packet::parse(&rest[..PACKET_SIZE]) {
                    read(&packet);
                }
                rest = &rest[PACKET_SIZE..];
            } else {
                rest = &rest[1..];
            }
        }
        self.pending = rest.to_vec();
    }
}

/// Pulls the sound out of a transport stream, as 16-bit mono samples.
#[derive(Default)]
pub struct AudioExtractor {
    cutter: Cutter,
    program_map_pid: Option<u16>,
    audio: Option<(u16, Codec)>,
}

impl AudioExtractor {
    /// Known once the stream has announced its sound.
    pub fn sample_rate(&self) -> Option<u32> {
        self.audio.map(|(_, codec)| codec.sample_rate())
    }

    pub fn push(&mut self, media: &[u8]) -> Vec<i16> {
        let (map, audio) = (&mut self.program_map_pid, &mut self.audio);
        let mut samples = Vec::new();
        self.cutter.push(media, |packet| {
            if packet.pid == 0 {
                *map = program_map_pid(packet).or(*map);
            } else if Some(packet.pid) == *map {
                *audio = find_stream(packet, Codec::from_stream_type).or(*audio);
            } else if let Some((pid, codec)) = *audio
                && pid == packet.pid
            {
                let sound = packet.elementary_data().unwrap_or_default();
                samples.extend(sound.iter().map(|byte| codec.decode(*byte)));
            }
        });
        samples
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    H265,
}

impl VideoCodec {
    fn from_stream_type(stream_type: u8) -> Option<Self> {
        match stream_type {
            0x1B => Some(Self::H264),
            0x24 => Some(Self::H265),
            _ => None,
        }
    }
}

/// One compressed picture, as a decoder expects it.
#[derive(Debug, PartialEq, Eq)]
pub struct VideoFrame {
    pub codec: VideoCodec,
    /// When to show it, in ticks of 90 kHz.
    pub time: Option<u64>,
    pub data: Vec<u8>,
}

/// Pulls the picture out of a transport stream, for decoders that do not read the stream itself.
#[derive(Default)]
pub struct VideoExtractor {
    cutter: Cutter,
    program_map_pid: Option<u16>,
    video: Option<(u16, VideoCodec)>,
    /// The picture being received: only the start of the next one tells it is complete.
    current: Option<VideoFrame>,
}

impl VideoExtractor {
    pub fn push(&mut self, media: &[u8]) -> Vec<VideoFrame> {
        let (map, video) = (&mut self.program_map_pid, &mut self.video);
        let current = &mut self.current;
        let mut frames = Vec::new();
        self.cutter.push(media, |packet| {
            if packet.pid == 0 {
                *map = program_map_pid(packet).or(*map);
            } else if Some(packet.pid) == *map {
                *video = find_stream(packet, VideoCodec::from_stream_type).or(*video);
            } else if let Some((pid, codec)) = *video
                && pid == packet.pid
                && let Some(data) = packet.elementary_data()
            {
                let time = packet.presentation_time();
                // A picture too big for one unit goes on in units without a time of their own.
                if packet.starts_unit && (time.is_some() || current.is_none()) {
                    frames.extend(current.replace(VideoFrame {
                        codec,
                        time,
                        data: Vec::new(),
                    }));
                }
                if let Some(frame) = current {
                    frame.data.extend_from_slice(data);
                }
            }
        });
        frames
    }
}

struct Packet<'a> {
    pid: u16,
    starts_unit: bool,
    payload: &'a [u8],
}

impl<'a> Packet<'a> {
    fn parse(packet: &'a [u8]) -> Option<Self> {
        let has_payload = packet[3] & 0x10 != 0;
        let has_adaptation = packet[3] & 0x20 != 0;
        let start = if has_adaptation {
            5 + usize::from(packet[4])
        } else {
            4
        };
        let payload = packet.get(start..).filter(|_| has_payload)?;
        Some(Self {
            pid: u16::from_be_bytes([packet[1] & 0x1F, packet[2]]),
            starts_unit: packet[1] & 0x40 != 0,
            payload,
        })
    }

    /// A table section, without its checksum.
    fn section(&self) -> Option<&'a [u8]> {
        if !self.starts_unit {
            return None;
        }
        let section = self
            .payload
            .get(1 + usize::from(*self.payload.first()?)..)?;
        let length = usize::from(u16::from_be_bytes([
            section.get(1)? & 0x0F,
            *section.get(2)?,
        ]));
        section.get(..(3 + length).checked_sub(4)?)
    }

    fn elementary_data(&self) -> Option<&'a [u8]> {
        if !self.starts_unit {
            return Some(self.payload);
        }
        self.payload
            .strip_prefix(&[0, 0, 1])
            .and_then(|header| header.get(6 + usize::from(*header.get(5)?)..))
    }

    /// In ticks of 90 kHz.
    fn presentation_time(&self) -> Option<u64> {
        let header = self.payload.strip_prefix(&[0, 0, 1])?;
        let has_time = self.starts_unit && header.get(4)? & 0x80 != 0;
        let bytes = header.get(6..11).filter(|_| has_time)?;
        let part = |byte: u8, bits: u32| u64::from(byte >> 1) & ((1 << bits) - 1);
        Some(
            part(bytes[0], 3) << 30
                | u64::from(bytes[1]) << 22
                | part(bytes[2], 7) << 15
                | u64::from(bytes[3]) << 7
                | part(bytes[4], 7),
        )
    }
}

fn program_map_pid(packet: &Packet) -> Option<u16> {
    packet
        .section()?
        .get(8..)?
        .as_chunks::<4>()
        .0
        .iter()
        .find(|program| program[..2] != [0, 0])
        .map(|program| u16::from_be_bytes([program[2] & 0x1F, program[3]]))
}

/// The first stream of the program that `codec` knows.
fn find_stream<T>(packet: &Packet, codec: impl Fn(u8) -> Option<T>) -> Option<(u16, T)> {
    let section = packet.section()?;
    let information = usize::from(u16::from_be_bytes([
        section.get(10)? & 0x0F,
        *section.get(11)?,
    ]));
    let mut streams = section.get(12 + information..)?;
    while let [stream_type, pid_high, pid_low, length_high, length_low, ..] = *streams {
        if let Some(codec) = codec(stream_type) {
            return Some((u16::from_be_bytes([pid_high & 0x1F, pid_low]), codec));
        }
        let length = usize::from(u16::from_be_bytes([length_high & 0x0F, length_low]));
        streams = streams.get(5 + length..)?;
    }
    None
}

/// Whether a recording can start with this piece of media: it holds the parameter sets that
/// come right before a key frame (H.264 SPS, or H.265 VPS).
pub fn starts_with_key_frame(media: &[u8]) -> bool {
    media
        .windows(4)
        .any(|bytes| bytes[..3] == [0, 0, 1] && matches!(bytes[3], 0x67 | 0x27 | 0x40))
}

fn decode_a_law(byte: u8) -> i16 {
    let value = byte ^ 0x55;
    let segment = (value >> 4) & 0x07;
    let step = (i16::from(value & 0x0F) << 4) + 8;
    let magnitude = match segment {
        0 => step,
        _ => (step + 0x100) << (segment - 1),
    };
    if value & 0x80 != 0 {
        magnitude
    } else {
        -magnitude
    }
}

fn decode_mu_law(byte: u8) -> i16 {
    let value = !byte;
    let magnitude = (((i16::from(value & 0x0F) << 3) + 0x84) << ((value >> 4) & 0x07)) - 0x84;
    if value & 0x80 != 0 {
        -magnitude
    } else {
        magnitude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM_MAP_PID: u16 = 0x42;
    const AUDIO_PID: u16 = 0x45;

    /// One packet, padded with an adaptation field as real streams are.
    fn packet(pid: u16, starts_unit: bool, payload: &[u8]) -> Vec<u8> {
        let [high, low] = pid.to_be_bytes();
        let padding = PACKET_SIZE - 5 - payload.len();
        let mut packet = vec![SYNC_BYTE, high | u8::from(starts_unit) << 6, low, 0x30];
        packet.push(padding as u8);
        packet.extend(vec![0; padding]);
        packet.extend_from_slice(payload);
        packet
    }

    fn table(body: &[u8]) -> Vec<u8> {
        let mut section = vec![0, 0, 0xB0, (body.len() + 4) as u8];
        section.extend_from_slice(body);
        section.extend([0; 4]);
        section
    }

    fn stream(stream_type: u8, sound: &[u8]) -> Vec<u8> {
        let programs = [0, 1, 0xC1, 0, 0, 0, 1, 0xE0, PROGRAM_MAP_PID as u8];
        let streams = [
            0,
            1,
            0xC1,
            0,
            0,
            0xE0,
            0x44,
            0xF0,
            0, // header, no program information
            0x1B,
            0xE0,
            0x44,
            0xF0,
            0, // H.264
            stream_type,
            0xE0,
            AUDIO_PID as u8,
            0xF0,
            0,
        ];
        let mut unit = vec![0, 0, 1, 0xC0, 0, 0, 0x80, 0x80, 5, 0, 0, 0, 0, 0];
        unit.extend_from_slice(sound);
        [
            packet(0, true, &table(&programs)),
            packet(PROGRAM_MAP_PID, true, &table(&streams)),
            packet(0x44, true, &[0, 0, 1, 0xE0, 1, 2, 3]),
            packet(AUDIO_PID, true, &unit),
            packet(AUDIO_PID, false, sound),
        ]
        .concat()
    }

    #[test]
    fn finds_the_sound_whatever_the_cut() {
        // Reference values from ITU-T G.711.
        let expected = [8, -8, 32_256, -32_256];
        let media = stream(0x90, &[0xD5, 0x55, 0xAA, 0x2A]);
        for cut in [1, 100, PACKET_SIZE, 500, media.len()] {
            let mut extractor = AudioExtractor::default();
            let samples: Vec<_> = media
                .chunks(cut)
                .flat_map(|part| extractor.push(part))
                .collect();
            assert_eq!(
                samples,
                [expected, expected].concat(),
                "cut every {cut} bytes"
            );
            assert_eq!(extractor.sample_rate(), Some(8_000));
        }
    }

    #[test]
    fn decodes_mu_law_at_16_khz() {
        let mut extractor = AudioExtractor::default();
        let samples = extractor.push(&stream(0x91, &[0xFF, 0x00, 0x80]));
        assert_eq!(samples[..3], [0, -32_124, 32_124]);
        assert_eq!(extractor.sample_rate(), Some(16_000));
    }

    #[test]
    fn puts_pictures_back_together() {
        let start = |time: u8, data: &[u8]| {
            let header = [
                0,
                0,
                1,
                0xE0,
                0,
                0,
                0x80,
                0x80,
                5,
                0x21,
                0,
                1,
                0,
                time << 1 | 1,
            ];
            packet(0x44, true, &[&header, data].concat())
        };
        let media = [
            stream(0x90, &[]),
            start(3, &[1, 2]),
            packet(0x44, false, &[3]),
            packet(0x44, true, &[0, 0, 1, 0xE0, 0, 0, 0x80, 0, 0, 4]),
            start(9, &[5]),
            start(12, &[6]),
        ]
        .concat();
        for cut in [1, 100, media.len()] {
            let mut extractor = VideoExtractor::default();
            let frames: Vec<_> = media
                .chunks(cut)
                .flat_map(|part| extractor.push(part))
                .filter(|frame| frame.time.is_some())
                .map(|frame| (frame.codec, frame.time, frame.data))
                .collect();
            let expected = [
                (VideoCodec::H264, Some(3), vec![1, 2, 3, 4]),
                (VideoCodec::H264, Some(9), vec![5]),
            ];
            assert_eq!(frames, expected, "cut every {cut} bytes");
        }
    }

    #[test]
    fn survives_garbage() {
        let mut extractor = AudioExtractor::default();
        let garbage: Vec<u8> = (0..20_000u32)
            .map(|i| ((i * 7919) >> 3) as u8 | 0x47)
            .collect();
        assert!(extractor.push(&garbage).is_empty());
    }
}
