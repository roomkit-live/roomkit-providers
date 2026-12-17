//! Local, short-lived tracks. Time advances on successful analyses only.
use super::Hit;
use roomkit::video::{FilterEvent, VideoDetectionEvent};
use serde_json::json;

const MAX_MISSES: u8 = 2;
const MIN_OVERLAP: f64 = 0.2;

#[derive(Clone, Copy)]
struct Rect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Rect {
    fn normalized(hit: &Hit, (width, height): (u32, u32)) -> Self {
        let [left, top, right, bottom] = hit.pixels.map(f64::from);
        Self {
            left: left / f64::from(width),
            top: top / f64::from(height),
            right: right / f64::from(width),
            bottom: bottom / f64::from(height),
        }
    }

    fn area(self) -> f64 {
        (self.right - self.left).max(0.) * (self.bottom - self.top).max(0.)
    }

    fn iou(self, other: Self) -> f64 {
        let intersection = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
        .area();
        intersection / (self.area() + other.area() - intersection)
    }
}

#[derive(Clone)]
struct Track {
    id: u64,
    label: String,
    last: Rect,
    velocity: (f64, f64),
    missed: u8,
}

impl Track {
    fn score(&self, rect: Rect) -> f64 {
        let elapsed = f64::from(self.missed + 1);
        let (dx, dy) = (self.velocity.0 * elapsed, self.velocity.1 * elapsed);
        let predicted = Rect {
            left: self.last.left + dx,
            right: self.last.right + dx,
            top: self.last.top + dy,
            bottom: self.last.bottom + dy,
        };
        // Favor motion through crossings, but keep a match if the object stops.
        // Prefer recent observations when two tracks compete for one box.
        predicted.iou(rect).max(0.65 * self.last.iou(rect)) / (1. + 0.1 * f64::from(self.missed))
    }

    fn observe(&mut self, rect: Rect) {
        let scale = 2. * f64::from(self.missed);
        self.velocity = (
            (rect.left + rect.right - self.last.left - self.last.right) / scale,
            (rect.top + rect.bottom - self.last.top - self.last.bottom) / scale,
        );
        self.last = rect;
        self.missed = 0;
    }
}

#[derive(Clone, Default)]
pub(super) struct Tracker {
    tracks: Vec<Track>,
    last_id: u64,
}

impl Tracker {
    /// Include recently missed tracks. Cover the last position and the
    /// projected motion until the track expires, including after a resize.
    pub(super) fn regions(&self) -> impl Iterator<Item = [f64; 4]> + '_ {
        self.tracks.iter().map(|track| {
            let rect = track.last;
            let dx = track.velocity.0 * f64::from(track.missed);
            let dy = track.velocity.1 * f64::from(track.missed);
            [
                rect.left + dx.min(0.),
                rect.top + dy.min(0.),
                rect.right + dx.max(0.),
                rect.bottom + dy.max(0.),
            ]
        })
    }

    pub(super) fn update(
        &mut self,
        hits: &mut [Hit],
        size: (u32, u32),
        sequence: u64,
        publish: bool,
    ) -> Vec<FilterEvent> {
        self.match_tracks(hits, size);
        self.tracks.retain(|track| track.missed <= MAX_MISSES);
        let mut events = Vec::new();
        for hit in hits.iter_mut().filter(|hit| hit.track_id.is_none()) {
            self.last_id += 1;
            hit.track_id = Some(self.last_id);
            self.tracks.push(Track {
                id: self.last_id,
                label: hit.label.clone(),
                last: Rect::normalized(hit, size),
                velocity: (0., 0.),
                missed: 0,
            });
            if publish {
                events.push(start_event(hit, self.last_id, sequence));
            }
        }
        // Blur uses motion internally even when the caller did not opt into IDs.
        if !publish {
            for hit in hits {
                hit.track_id = None;
            }
        }
        events
    }

    fn match_tracks(&mut self, hits: &mut [Hit], size: (u32, u32)) {
        let mut candidates = Vec::new();
        for (index, track) in self.tracks.iter_mut().enumerate() {
            for (slot, hit) in hits.iter().enumerate() {
                if track.label == hit.label {
                    let score = track.score(Rect::normalized(hit, size));
                    if score >= MIN_OVERLAP {
                        candidates.push((score, index, slot));
                    }
                }
            }
            track.missed += 1;
        }

        // Match the strongest overlaps first, independent of confidence order.
        // Stable ties follow creation order, then detector order.
        candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, index, slot) in candidates {
            if let (Some(track), Some(hit)) = (self.tracks.get_mut(index), hits.get_mut(slot))
                && track.missed > 0
                && hit.track_id.is_none()
            {
                track.observe(Rect::normalized(hit, size));
                hit.track_id = Some(track.id);
            }
        }
    }
}

fn start_event(hit: &Hit, id: u64, sequence: u64) -> FilterEvent {
    let mut data = VideoDetectionEvent::new("object_track".into());
    data.frame_sequence = sequence;
    data.labels.push(hit.label.clone());
    data.confidence = hit.confidence;
    data.metadata.insert("box".into(), json!(hit.pixels));
    data.metadata.insert("track_id".into(), json!(id));
    FilterEvent {
        kind: data.kind.clone(),
        data: Some(data),
    }
}
