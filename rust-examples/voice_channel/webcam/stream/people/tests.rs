use super::*;
use std::time::Duration;

const STEP: Duration = Duration::from_millis(250);

#[test]
fn a_count_increase_needs_two_matching_observations() {
    let mut view = History::default();
    let start = Instant::now();
    let at = |i| start + STEP * i;
    assert_eq!(view.report(start), None);
    assert_eq!(view.observe(start, [1].into()), None);
    assert_eq!(view.observe(at(1), [1].into()), Some(1));
    assert!(view.report(at(1)).unwrap().contains("No recent increase"));
    // A single extra box and a replacement ID at the same count are not arrivals.
    for (i, ids) in [
        (2, vec![1, 2]),
        (3, vec![3]),
        (4, vec![3, 4]),
        (5, vec![3, 5]),
    ] {
        assert_eq!(view.observe(at(i), ids.into_iter().collect()), None);
        assert!(view.report(at(i)).unwrap().contains("No recent increase"));
    }
    assert_eq!(view.observe(at(6), [5, 3].into()), Some(2));
    let text = view.report(at(6)).unwrap();
    assert!(text.contains("now: 2") && text.contains("from 1 to 2"));
    for i in 7..46 {
        view.observe(at(i), [3, 5].into());
    }
    assert!(view.report(at(45)).unwrap().contains("from 1 to 2"));
    assert!(view.report(at(46)).unwrap().contains("No recent increase"));
}

#[test]
fn a_brief_miss_does_not_create_an_arrival_and_stale_counts_expire() {
    let mut view = History::default();
    let start = Instant::now();
    let at = |i| start + STEP * i;
    for i in [0, 1, 4, 5] {
        if i == 4 {
            view.observe(at(2), [].into());
            view.observe(at(3), [].into());
        }
        view.observe(at(i), [7].into());
    }
    assert!(view.report(at(5)).unwrap().contains("No recent increase"));
    for i in 6..9 {
        view.observe(at(i), [].into());
    }
    assert!(view.report(at(8)).unwrap().contains("now: 0"));
    assert_eq!(view.report(at(16)), None);
    view.observe(at(16), [9].into());
    view.observe(at(17), [9].into());
    assert!(view.report(at(17)).unwrap().contains("No recent increase"));
}

struct Detector;

impl VideoFilterProvider for Detector {
    fn name(&self) -> &'static str {
        "test detector"
    }
    fn filter(
        &self,
        frame: &VideoFrame,
        ctx: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        if frame.sequence == 3 {
            return Err("lost camera".into());
        }
        ctx.metadata.insert(
            "detections".into(),
            serde_json::json!([
                {"label":"person", "track_id":1},
                {"label":"car", "track_id":2}
            ]),
        );
        Ok(frame.clone())
    }
}

#[tokio::test(start_paused = true)]
async fn counts_are_scoped_to_the_session_and_cleared_on_error() -> Result<(), ChannelError> {
    use super::super::tests::frame;
    let monitor = Monitor {
        detector: Box::new(Detector),
        views: Mutex::default(),
        profiling: false,
    };
    let mut ctx = FilterContext {
        session_id: "front".into(),
        ..Default::default()
    };
    let report = || {
        monitor
            .views()
            .get("front")
            .and_then(|v| v.report(Instant::now()))
    };
    monitor.filter(&frame(0, 0.)?, &mut ctx)?;
    monitor.filter(&frame(1, 1.)?, &mut ctx)?;
    assert_eq!(report(), None);
    tokio::time::advance(STEP).await;
    monitor.filter(&frame(2, 250.)?, &mut ctx)?;
    assert!(report().unwrap().contains("now: 1"));
    monitor.reset_session("rear");
    assert!(report().is_some());
    tokio::time::advance(STEP).await;
    assert!(monitor.filter(&frame(3, 500.)?, &mut ctx).is_err());
    assert!(report().is_none());
    Ok(())
}
