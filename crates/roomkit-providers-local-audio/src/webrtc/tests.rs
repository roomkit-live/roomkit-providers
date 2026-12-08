#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "The bounded synthetic PCM signal and sample indices fit the selected numeric formats."
)]
use super::*;
use bytes::Bytes;
use std::{collections::VecDeque, f64::consts::TAU};

fn frame(pcm: Vec<i16>, rate: u32) -> AudioFrame {
    AudioFrame {
        data: pcm.into_iter().flat_map(i16::to_le_bytes).collect(),
        sample_rate: rate,
        channels: 1,
        sample_width: 2,
        timestamp_ms: Some(3.0),
        metadata: roomkit::model::Metadata::new(),
    }
}
fn samples(data: &Bytes) -> impl Iterator<Item = i16> {
    data.as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
}

#[test]
fn suppresses_delayed_echo_and_preserves_simultaneous_near_end_voice() {
    // Known 40 ms acoustic path. First adapt on the far-end noise alone,
    // then project the output onto an independent 217 Hz near-end voice.
    for (rate, engine) in [
        (24_000, WebRtcAecProvider::new(Some(40))),
        (48_000, WebRtcAecProvider::new(Some(40))),
        (16_000, WebRtcAecProvider::for_speech_recognition(Some(40))),
    ] {
        engine.set_active(true);
        let n = rate as usize / 100;
        let mut history = VecDeque::from(vec![0i16; n * 4]);
        let mut rng = 2329u32;
        let (mut mic_energy, mut clean_energy) = (0.0, 0.0);
        let (mut sine, mut cosine) = (0.0, 0.0);
        for block in 0..600 {
            let mut far = Vec::with_capacity(n);
            let mut mic = Vec::with_capacity(n);
            for i in 0..n {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let s = (rng >> 16) as i16 / 5;
                far.push(s);
                history.push_back(s);
                let echo = history.pop_front().unwrap() / 3;
                let phase = TAU * 217.0 * (block * n + i) as f64 / f64::from(rate);
                let near = if block >= 400 {
                    (2800.0 * phase.sin()) as i16
                } else {
                    0
                };
                mic.push(echo + near);
                if (300..400).contains(&block) {
                    mic_energy += f64::from(echo).powi(2);
                }
            }
            engine.feed_reference(&frame(far, rate), "room");
            let out = engine.process(frame(mic, rate), "room");
            assert_eq!(out.timestamp_ms, Some(3.0));
            for (i, y) in samples(&out.data).enumerate() {
                if (300..400).contains(&block) {
                    clean_energy += f64::from(y).powi(2);
                }
                if block >= 500 {
                    let phase = TAU * 217.0 * (block * n + i) as f64 / f64::from(rate);
                    sine += f64::from(y) * phase.sin();
                    cosine += f64::from(y) * phase.cos();
                }
            }
        }
        let attenuation = 10.0 * (mic_energy / clean_energy).log10();
        let gain = 2.0 * sine.hypot(cosine) / (f64::from(rate) * 2800.);
        assert!(
            attenuation > 15.0,
            "{rate} Hz echo attenuation {attenuation} dB"
        );
        assert!(gain > 0.5, "{rate} Hz near voice gain {gain}");
    }
}

#[test]
fn irregular_blocks_bypass_and_reopening_keep_the_capture_format() {
    let engine = WebRtcAecProvider::default();
    let plain = frame(vec![100; 17], 16_000);
    assert_eq!(engine.process(plain.clone(), "A"), plain);
    engine.set_stream_active("A", true);
    for rate in [16_000, 44_100, 48_000] {
        for len in [7, 211, 48, 1024, 13] {
            let raw = frame(vec![120; len], rate);
            engine.feed_reference(&raw, "A");
            let out = engine.process(raw.clone(), "A");
            assert_eq!(out.data.len(), raw.data.len());
            assert_eq!(out.sample_rate, rate);
            assert_eq!(
                out.metadata.get("echo_cancelled"),
                Some(&serde_json::Value::Bool(true))
            );
            engine.set_stream_active("B", false);
            assert_eq!(engine.process(raw.clone(), "B"), raw);
        }
    }
    engine.reset("A");
    engine.close();
    let raw = frame(vec![15000; 17], 24_000);
    engine.set_active(true);
    assert_eq!(engine.process(raw.clone(), "A"), raw);
}

#[test]
fn stream_activation_overrides_the_default_until_the_next_global_change() {
    let engine = WebRtcAecProvider::default();
    assert!(engine.supports_stream_activity());
    let raw = frame(vec![800; 17], 24_000);
    engine.set_active(false);
    engine.set_stream_active("A", true);
    assert_ne!(engine.process(raw.clone(), "A"), raw);
    assert_eq!(engine.process(raw.clone(), "B"), raw);
    engine.set_active(true);
    assert_ne!(engine.process(raw.clone(), "B"), raw);
}

#[test]
fn the_recognizer_keeps_the_first_consonant_during_a_spoken_reply() {
    let gain = consonant_gain(40, 1.0);
    assert!(
        gain > 0.35,
        "gain of the caller's initial high frequencies: {gain}"
    );
}

#[test]
fn a_quiet_caller_can_interrupt_a_strong_speaker_return() {
    let gain = consonant_gain(1, 0.3);
    assert!(gain > 0.35, "gain of the quiet caller's consonant: {gain}");
}

fn consonant_gain(echo_divisor: i16, caller_level: f64) -> f64 {
    // A 40 ms echo follows a voiced reply. The caller starts with a
    // 2.6 kHz component over a stronger 173 Hz fundamental half a second in.
    let rate = 16_000;
    let engine = WebRtcAecProvider::for_speech_recognition(Some(40));
    engine.set_active(true);
    let mut delay = VecDeque::from(vec![0i16; 640]);
    let mut noise = 2329u32;
    let (mut sine, mut cosine, mut measured) = (0.0, 0.0, 0);
    for block in 0..125 {
        let mut far = Vec::new();
        let mut mic = Vec::new();
        for i in 0..160 {
            let t = TAU * f64::from(block * 160 + i) / f64::from(rate);
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let voiced =
                0.12 * (128.0 * t).sin() + 0.10 * (267.0 * t).sin() + 0.06 * (758.0 * t).sin();
            let hiss = f64::from((noise >> 16) as i16) / 400_000.0;
            let render = if block >= 50 && block % 32 < 23 {
                (32_768.0 * (voiced + hiss)) as i16
            } else {
                0
            };
            far.push(render);
            delay.push_back(render);
            let near = if block >= 100 {
                caller_level * 32_768.0 * (0.25 * (173.0 * t).sin() + 0.018 * (2603.0 * t).sin())
            } else {
                0.0
            };
            mic.push(delay.pop_front().unwrap() / echo_divisor + near as i16);
        }
        engine.feed_reference(&frame(far, rate), "room");
        let out = engine.process(frame(mic, rate), "room");
        if block >= 102 {
            for (i, sample) in samples(&out.data).enumerate() {
                let t = TAU * 2603.0 * (f64::from(block * 160) + i as f64) / f64::from(rate);
                sine += f64::from(sample) * t.sin();
                cosine += f64::from(sample) * t.cos();
                measured += 1;
            }
        }
    }
    2.0 * sine.hypot(cosine) / (caller_level * 32768.0 * 0.018 * f64::from(measured))
}

#[test]
fn a_cold_recognizer_limits_loud_blocks_from_a_delayed_speaker_copy() {
    let rate = 16_000;
    let engine = WebRtcAecProvider::for_speech_recognition(Some(80));
    engine.set_active(true);
    let mut delay = VecDeque::from(vec![0i16; 1283]);
    let mut rng = 2329u32;
    // Count 10 ms blocks above the default RoomKit energy VAD threshold.
    let mut loud_blocks = 0;
    let mut previous = 0;
    for block in 0..180 {
        let mut far = Vec::new();
        let mut mic = Vec::new();
        for i in 0..160 {
            let t = TAU * f64::from(block * 160 + i) / f64::from(rate);
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let sample = if (50..140).contains(&block) && block % 32 < 23 {
                (32_768.0 * (0.2 * (151.0 * t).sin() + 0.12 * (673.0 * t).sin())
                    + f64::from((rng >> 16) as i16) / 8.0) as i16
            } else {
                0
            };
            far.push(sample);
            delay.push_back(sample);
            let delayed = delay.pop_front().unwrap();
            // Model a fractional sample of delay between independent device clocks.
            mic.push(((2 * i32::from(delayed) + i32::from(previous)) / 3) as i16);
            previous = delayed;
        }
        engine.feed_reference(&frame(far, rate), "room");
        let clean = engine.process(frame(mic, rate), "room");
        let rms = (samples(&clean.data)
            .map(|s| f64::from(s).powi(2))
            .sum::<f64>()
            / 160.0)
            .sqrt();
        if rms >= 300.0 {
            loud_blocks += 1;
        }
    }
    assert!(
        loud_blocks <= 10,
        "{loud_blocks} echo blocks crossed the VAD threshold"
    );
}
