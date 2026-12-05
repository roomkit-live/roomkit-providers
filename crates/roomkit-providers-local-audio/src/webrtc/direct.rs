//! Attenuate a direct speaker return while AEC3 adapts to the room.
const BINS_PER_BLOCK: usize = 20;

#[derive(Debug)]
pub(super) struct DirectEcho {
    render: Vec<f32>,
    microphone: Vec<f32>,
    coarse_render: Vec<f32>,
    coarse_mic: Vec<f32>,
    block_len: usize,
    remaining: usize,
    next_offset: Option<usize>,
}

impl DirectEcho {
    pub(super) fn new(block: usize) -> Self {
        Self {
            // Search up to the device-delay limit of AEC3. Two 10 ms blocks
            // distinguish matching waveforms from a single voiced pitch period.
            render: vec![0.0; 52 * block],
            microphone: vec![0.0; 2 * block],
            coarse_render: vec![0.0; 52 * BINS_PER_BLOCK],
            coarse_mic: vec![0.0; 2 * BINS_PER_BLOCK],
            block_len: block,
            remaining: 0,
            next_offset: None,
        }
    }

    pub(super) fn feed(&mut self, block: &[f32]) {
        if block.iter().any(|s| s.abs() > 0.001) {
            self.remaining = self.render.len();
        } else if self.remaining == 0 {
            return;
        } else {
            self.remaining = self.remaining.saturating_sub(block.len());
        }
        replace_oldest(&mut self.render, block);
        replace_oldest(&mut self.coarse_render, &downsample(block));
        self.next_offset = self.next_offset.and_then(|i| i.checked_sub(block.len()));
    }

    pub(super) fn clear(&mut self) {
        self.render.fill(0.0);
        self.microphone.fill(0.0);
        self.coarse_mic.fill(0.0);
        self.coarse_render.fill(0.0);
        self.remaining = 0;
        self.next_offset = None;
    }

    pub(super) fn subtract(&mut self, block: &mut [f32]) -> bool {
        replace_oldest(&mut self.microphone, block);
        replace_oldest(&mut self.coarse_mic, &downsample(block));
        let next = self.next_offset.take();
        if self.remaining == 0 || self.microphone.iter().all(|s| s.abs() < 0.001) {
            return false;
        }
        let energy = self.microphone.iter().map(|s| s * s).sum::<f32>();
        // A periodic vowel can resemble the same signal one pitch period away.
        // Trust the tracked delay directly only while it still explains almost
        // the whole waveform; otherwise compare it with a fresh delay estimate.
        let tracked = next.and_then(|i| self.refine(i, energy * 0.85));
        let matched = if tracked.is_some_and(|m| m.power > 0.995 * energy) {
            tracked
        } else {
            self.refine(
                self.coarse_offset(),
                tracked.map_or(0.85 * energy, |m| m.power),
            )
            .or(tracked)
        };
        let Some(matched) = matched else { return false };
        let start = matched.offset + block.len();
        self.next_offset = Some(start);
        for (sample, pair) in block.iter_mut().zip(self.render.windows(2).skip(start)) {
            if let [a, b] = *pair {
                *sample = (*sample - matched.left * a - matched.right * b).clamp(-1.0, 1.0);
            }
        }
        true
    }

    fn coarse_offset(&self) -> usize {
        self.coarse_render
            .windows(self.coarse_mic.len())
            .enumerate()
            .map(|(i, window)| (i, projected_power(&self.coarse_mic, window, 1)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0, |(i, _)| i * self.block_len / BINS_PER_BLOCK)
    }

    fn refine(&self, offset: usize, minimum: f32) -> Option<Match> {
        let radius = self.block_len.div_ceil(BINS_PER_BLOCK);
        let first = offset.saturating_sub(radius);
        let search = self.render.get(first..)?;
        let count = offset - first + radius + 1;
        let step = self.block_len.div_ceil(80);
        let (integer, _) = search
            .windows(self.microphone.len())
            .take(count)
            .enumerate()
            .map(|(i, reference)| {
                (
                    first + i,
                    projected_power(&self.microphone, reference, step),
                )
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        // Check both sides of the strongest integer lag. The gain and the
        // acceptance threshold use every sample at the native device rate.
        [integer.saturating_sub(1), integer]
            .into_iter()
            .filter_map(|i| {
                let reference = self.render.get(i..i + self.microphone.len() + 1)?;
                Some(fit(&self.microphone, reference, i))
            })
            .filter(|m| m.power > minimum)
            .max_by(|a, b| a.power.total_cmp(&b.power))
    }
}

#[derive(Clone, Copy)]
struct Match {
    offset: usize,
    power: f32,
    left: f32,
    right: f32,
}

// Least-squares projection onto a scaled, fractionally delayed speaker signal.
// Adjacent samples bracket the delay when the device clocks do not align.
fn fit(mic: &[f32], reference: &[f32], offset: usize) -> Match {
    let (mut aa, mut bb, mut ab, mut xa, mut xb) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (&x, pair) in mic.iter().zip(reference.windows(2)) {
        if let [a, b] = *pair {
            aa += a * a;
            bb += b * b;
            ab += a * b;
            xa += x * a;
            xb += x * b;
        }
    }
    let det = aa * bb - ab * ab;
    let (mut left, mut right) = (0.0, 0.0);
    if det > 1e-5 * aa * bb {
        left = (xa * bb - xb * ab) / det;
        right = (xb * aa - xa * ab) / det;
    }
    // Interpolation has weights of the same sign, including for inverted echo.
    // For an ill-conditioned pair, use the better single-sample projection.
    if left * right <= 0.0 {
        let a = xa / aa.max(f32::EPSILON);
        let b = xb / bb.max(f32::EPSILON);
        (left, right) = if a * xa >= b * xb { (a, 0.0) } else { (0.0, b) };
    }
    Match {
        offset,
        left,
        right,
        power: xa * left + xb * right,
    }
}

// Average each half-millisecond interval before comparing possible delays.
fn downsample(block: &[f32]) -> [f32; BINS_PER_BLOCK] {
    let mut input = block;
    std::array::from_fn(|i| {
        let count = (i + 1) * block.len() / BINS_PER_BLOCK - i * block.len() / BINS_PER_BLOCK;
        let (bin, rest) = input.split_at(count);
        input = rest;
        bin.iter().sum::<f32>() / f32::from(u16::try_from(count).unwrap_or(u16::MAX))
    })
}

fn replace_oldest(history: &mut [f32], block: &[f32]) {
    history.rotate_left(block.len());
    for (dst, src) in history.iter_mut().rev().zip(block.iter().rev()) {
        *dst = *src;
    }
}

// Squared norm of the projected signal for ranking candidate delays.
fn projected_power(mic: &[f32], reference: &[f32], step: usize) -> f32 {
    let mut cross = 0.0;
    let mut power = 0.0;
    for (&x, &y) in mic.iter().zip(reference).step_by(step) {
        cross += x * y;
        power += y * y;
    }
    cross * cross / power.max(f32::EPSILON)
}
