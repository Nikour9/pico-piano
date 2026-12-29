//! Plays a score through the real synth engine and writes a WAV, so a sound can be judged on the
//! PC exactly as the instrument would produce it.
//!
//! Usage: cargo run -p render -- <organ | theremin | prisoner | bank.bin> <score.txt> <out.wav> [volume]
//!
//! Score lines: `<seconds> on <note>`, `<seconds> off <note>`, `<seconds> pedal <0|1>`,
//! `<seconds> end`.
use std::{env, error::Error, fs, process::ExitCode};

use pico_piano_core::{
    sample_bank::SampleBank,
    space::Space,
    synth::{BLOCK_FRAMES, FROM_KEYS, SAMPLE_RATE, Sound, Synth, SynthEvent},
};

struct Line {
    time: f64,
    /// None: the end.
    event: Option<SynthEvent>,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [sound, score, out] => report(render(sound, score, out, 100)),
        [sound, score, out, volume] => match volume.parse() {
            Ok(volume @ 0..=100) => report(render(sound, score, out, volume)),
            _ => usage(),
        },
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: render <organ|theremin|prisoner|bank.bin> <score.txt> <out.wav> [volume, 0 to 100]");
    ExitCode::from(2)
}

fn report(result: Result<(), Box<dyn Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn read_score(text: &str) -> Vec<Line> {
    let mut score: Vec<Line> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let time = fields.next()?.parse().ok()?;
            let what = fields.next()?;
            let value: u8 = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let event = match what {
                "on" => SynthEvent::NoteOn { note: value, source: FROM_KEYS },
                "off" => SynthEvent::NoteOff { note: value, source: FROM_KEYS },
                "end" => return Some(Line { time, event: None }),
                _ => SynthEvent::Pedal(value != 0),
            };
            Some(Line { time, event: Some(event) })
        })
        .collect();
    score.sort_by(|a, b| a.time.total_cmp(&b.time));
    score
}

fn open_bank(path: &str) -> Result<SampleBank, Box<dyn Error>> {
    let bytes = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let words: Vec<u32> = bytes.as_chunks().0.iter().map(|&word| u32::from_le_bytes(word)).collect();
    // The synth keeps pointing at the recordings, so they stay for good.
    Ok(SampleBank::open(words.leak()).ok_or(format!("not a sample bank: {path}"))?)
}

fn render(sound: &str, score: &str, out: &str, volume: u8) -> Result<(), Box<dyn Error>> {
    let score_text = fs::read_to_string(score).map_err(|e| format!("{score}: {e}"))?;
    let mut space = Space::new();
    let mut synth = Synth::new(&mut space);
    match sound {
        "organ" => {}
        "theremin" => synth.handle(SynthEvent::SelectSound(Sound::Theremin)),
        "prisoner" => synth.handle(SynthEvent::SelectSound(Sound::Prisoner)),
        path => {
            synth.set_piano(open_bank(path)?);
            synth.handle(SynthEvent::SelectSound(Sound::Piano));
        }
    }
    synth.handle(SynthEvent::Volume(volume));

    let score = read_score(&score_text);
    if score.is_empty() {
        return Err("empty score".into());
    }
    let mut block = [0i16; BLOCK_FRAMES];
    for _ in 0..200 {
        synth.render(&mut block); // let the volume settle
    }
    let mut audio: Vec<i16> = Vec::new();
    let mut lines = score.iter().peekable();
    let mut playing = true;
    while playing {
        let now = audio.len() as f64 / f64::from(SAMPLE_RATE);
        while let Some(line) = lines.next_if(|line| line.time <= now) {
            match line.event {
                Some(event) => synth.handle(event),
                None => playing = false,
            }
        }
        playing &= lines.peek().is_some();
        synth.render(&mut block);
        audio.extend(block);
    }

    fs::write(out, wav(&audio))?;
    let peak = audio.iter().map(|s| i32::from(*s).abs()).max().unwrap_or(0);
    let limited = if peak >= Synth::CEILING { " (limited)" } else { "" };
    println!("{out}: {:.1} s, peak {peak}{limited}", audio.len() as f64 / f64::from(SAMPLE_RATE));
    Ok(())
}

fn wav(audio: &[i16]) -> Vec<u8> {
    let bytes = audio.len() as u32 * 2;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    for word in [16, 1 | 1 << 16, SAMPLE_RATE, SAMPLE_RATE * 2, 2 | 16 << 16] {
        wav.extend(word.to_le_bytes()); // one channel, 16 bits
    }
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    wav.extend(audio.iter().flat_map(|sample| sample.to_le_bytes()));
    wav
}
