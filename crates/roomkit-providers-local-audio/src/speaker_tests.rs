//! Python reference cases from `tests/test_voice_local.py::TestRealtimePrebuffer`.
use super::*;
const RATE: u32 = 24_000;
const BLOCK: usize = 480;
fn default_speaker() -> Speaker {
    Speaker::new(RATE, Duration::from_millis(120))
}
fn append(s: &mut Speaker, n: usize) {
    assert_eq!(s.append(&123_i16.to_le_bytes().repeat(n), 0), 0);
}
fn render(s: &mut Speaker) -> ([i16; BLOCK], Played) {
    let mut out = [-1; BLOCK];
    let info = s.render(&mut out);
    (out, info)
}
#[test]
fn priming_holds_silence_below_prebuffer() {
    let mut s = default_speaker();
    append(&mut s, 3 * BLOCK);
    assert_eq!(render(&mut s).0, [0; BLOCK]);
    assert_eq!(s.samples.len(), 3 * BLOCK);
}
#[test]
fn priming_releases_at_prebuffer_threshold() {
    let mut s = default_speaker();
    append(&mut s, 6 * BLOCK);
    assert_eq!(render(&mut s).0, [123; BLOCK]);
    assert_eq!(s.samples.len(), 5 * BLOCK);
}
#[test]
fn short_response_drains_on_end_of_response() {
    let mut s = default_speaker();
    append(&mut s, 400);
    assert_eq!(render(&mut s).0, [0; BLOCK]);
    s.end();
    let (block, info) = render(&mut s);
    assert_eq!(&block[..400], &[123; 400]);
    assert_eq!(&block[400..], &[0; 80]);
    assert!(info.ended);
    assert_eq!(s.underruns, 0);
}
#[test]
fn end_of_response_noop_while_draining() {
    let mut s = default_speaker();
    append(&mut s, 12 * BLOCK);
    assert_eq!(render(&mut s).0, [123; BLOCK]);
    s.end();
    assert_eq!(render(&mut s).0, [123; BLOCK]);
}
#[test]
fn underrun_counts_and_reprimes() {
    let mut s = default_speaker();
    append(&mut s, 6 * BLOCK);
    for _ in 0..6 {
        render(&mut s);
    }
    assert_eq!(s.underruns, 0);
    render(&mut s);
    assert_eq!(s.underruns, 1);
    append(&mut s, BLOCK);
    assert_eq!(render(&mut s).0, [0; BLOCK]);
}
#[test]
fn clean_end_no_underrun() {
    let mut s = default_speaker();
    append(&mut s, 6 * BLOCK);
    s.end();
    for _ in 0..7 {
        render(&mut s);
    }
    assert_eq!(s.underruns, 0);
}
#[test]
fn interrupt_during_priming_discards_partial() {
    let mut s = default_speaker();
    append(&mut s, 3 * BLOCK);
    s.interrupt();
    assert_eq!(render(&mut s).0, [0; BLOCK]);
    append(&mut s, BLOCK);
    assert_eq!(render(&mut s).0, [0; BLOCK]);
    assert_eq!(s.samples.len(), BLOCK);
}
#[test]
fn stale_end_of_response_ignored_after_interrupt() {
    let mut s = default_speaker();
    s.interrupt();
    s.end();
    assert!(!render(&mut s).1.ended);
    append(&mut s, BLOCK);
    assert_eq!(render(&mut s).0, [0; BLOCK]);
}
#[test]
fn prime_idle_valve_flushes_partial_buffer() {
    let mut s = default_speaker();
    append(&mut s, 400);
    for _ in 0..5 {
        assert_eq!(render(&mut s).0, [0; BLOCK]);
    }
    assert_eq!(render(&mut s).1.written, 400);
}
#[test]
fn priming_idle_releases_half_duplex_mute() {
    let mut s = default_speaker();
    append(&mut s, 6 * BLOCK);
    assert!(s.playing);
    s.end();
    for _ in 0..8 {
        render(&mut s);
    }
    assert!(!s.playing);
}
#[test]
fn prebuffer_zero_plays_first_byte() {
    let mut s = Speaker::new(RATE, Duration::ZERO);
    append(&mut s, 100);
    assert_eq!(render(&mut s).1.written, 100);
}
#[test]
fn realtime_speaker_buffer_is_bounded() {
    let mut s = default_speaker();
    assert_eq!(s.limit, 720_000);
    s.limit = 2;
    assert_eq!(s.append(b"123456", 0), 2);
    s.end();
    let (block, info) = render(&mut s);
    assert_eq!(info.written, 2);
    assert_eq!(block[0].to_le_bytes(), *b"12");
    assert_eq!(block[1].to_le_bytes(), *b"34");
}

#[test]
fn rejected_packets_do_not_restart_the_idle_timer() {
    let mut s = default_speaker();
    append(&mut s, BLOCK);
    let reserved = s.limit - BLOCK;
    for _ in 0..5 {
        assert_eq!(s.append(&[9, 0], reserved), 2);
        assert_eq!(render(&mut s).1.written, 0);
    }
    assert_eq!(render(&mut s).1.written, BLOCK);
}

#[test]
fn rendered_count_excludes_padding_and_flushed_audio() {
    let mut speaker = default_speaker();
    append(&mut speaker, 3);
    speaker.end();
    assert_eq!(speaker.render(&mut [0; 2]).written, 2);
    speaker.interrupt();
    assert_eq!(render(&mut speaker).0, [0; BLOCK]);
    assert_eq!(speaker.rendered_samples, 2);
    append(&mut speaker, 1);
    speaker.end();
    assert_eq!(render(&mut speaker).1.written, 1);
    assert_eq!(speaker.rendered_samples, 3);
}
