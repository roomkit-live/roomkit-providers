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
    for rate in [24_000, 48_000] {
        let engine = WebRtcAecProvider::new(Some(40));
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
    let raw = frame(vec![800; 17], 24_000);
    engine.set_active(false);
    engine.set_stream_active("A", true);
    assert_ne!(engine.process(raw.clone(), "A"), raw);
    assert_eq!(engine.process(raw.clone(), "B"), raw);
    engine.set_active(true);
    assert_ne!(engine.process(raw.clone(), "B"), raw);
}
