//! Exercise the parser resolved by Uzu's async-openai dependency (RUSTSEC-2026-0733).
use eventsource_stream::Eventsource;
use futures_util::{FutureExt, TryStreamExt, stream};

#[test]
fn only_a_leading_utf8_marker_is_skipped_across_chunk_boundaries() {
    let bytes = "\u{feff}data: a\u{feff}b\n\n".as_bytes();
    for split in 0..=bytes.len() {
        let (head, tail) = bytes.split_at(split);
        let events = stream::iter([Ok::<_, ()>(head), Ok(tail)])
            .eventsource()
            .try_collect::<Vec<_>>()
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(events.len(), 1, "split at {split}");
        assert_eq!(events[0].data, "a\u{feff}b", "split at {split}");
    }
}
