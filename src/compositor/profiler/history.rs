//! Ring buffer of frame profiles with rolling statistics.
//!
//! Stores the most recent N frames of profiling data and computes
//! summary statistics (min/max/avg/p95) on demand.

use std::collections::VecDeque;

use super::frame_profile::FrameProfile;

/// Default ring buffer capacity: 300 frames (5 seconds at 60fps).
const DEFAULT_CAPACITY: usize = 300;

/// Rolling statistics for a single metric.
#[derive(Debug, Clone, Copy, Default)]
pub struct RollingStat {
    /// Minimum value in the window.
    pub min: f64,
    /// Maximum value in the window.
    pub max: f64,
    /// Mean value in the window.
    pub avg: f64,
    /// 95th percentile value.
    pub p95: f64,
}

/// Summary statistics computed from the profile history.
#[derive(Debug, Clone, Default)]
pub struct ProfileSummary {
    /// Wall-clock frame time statistics (microseconds).
    pub frame_time: RollingStat,
    /// GPU frame time statistics (microseconds). Zero if GPU profiling unavailable.
    pub gpu_time: RollingStat,
    /// Measured frames per second (from wall times).
    pub fps: f64,
    /// Per-phase CPU time statistics, keyed by label.
    pub cpu_phases: Vec<(&'static str, RollingStat)>,
    /// Number of frames in the history window.
    pub frame_count: usize,
}

/// Ring buffer of [`FrameProfile`]s with on-demand summary computation.
#[derive(Debug)]
pub struct ProfileHistory {
    frames: VecDeque<FrameProfile>,
    capacity: usize,
}

impl Default for ProfileHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl ProfileHistory {
    /// Creates a new history with the default capacity (300 frames).
    pub fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(DEFAULT_CAPACITY),
            capacity: DEFAULT_CAPACITY,
        }
    }

    /// Creates a new history with a custom capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// Pushes a new frame profile, evicting the oldest if at capacity.
    pub fn push(&mut self, profile: FrameProfile) {
        if self.frames.len() >= self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back(profile);
    }

    /// Returns the most recent frame profile.
    pub fn latest(&self) -> Option<&FrameProfile> {
        self.frames.back()
    }

    /// Returns the number of frames stored.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Returns `true` if no frames are stored.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Returns the ring buffer capacity.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Iterates over all stored frames from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &FrameProfile> {
        self.frames.iter()
    }

    /// Computes summary statistics from the stored frames.
    ///
    /// Returns `None` if the history is empty.
    pub fn summary(&self) -> Option<ProfileSummary> {
        if self.frames.is_empty() {
            return None;
        }

        let frame_time = self.compute_stat(|f| f.wall_time_us);

        #[cfg(feature = "gpu-profiler")]
        let gpu_time = {
            let gpu_values: Vec<f64> = self
                .frames
                .iter()
                .filter_map(|f| f.gpu_timing.as_ref().map(|t| t.gpu_total_us))
                .collect();
            if gpu_values.is_empty() {
                RollingStat::default()
            } else {
                compute_rolling_stat(&gpu_values)
            }
        };
        #[cfg(not(feature = "gpu-profiler"))]
        let gpu_time = RollingStat::default();

        let fps = if self.frames.len() >= 2 {
            let first = &self.frames[0];
            let last = self.frames.back()?;
            let elapsed = last.timestamp.duration_since(first.timestamp).as_secs_f64();
            if elapsed > 0.0 {
                (self.frames.len() - 1) as f64 / elapsed
            } else {
                0.0
            }
        } else {
            0.0
        };

        // Collect unique phase labels across all frames
        let mut phase_labels: Vec<&'static str> = Vec::new();
        for frame in &self.frames {
            for span in &frame.cpu_phases {
                if !phase_labels.contains(&span.label) {
                    phase_labels.push(span.label);
                }
            }
        }

        let cpu_phases: Vec<(&'static str, RollingStat)> = phase_labels
            .into_iter()
            .map(|label| {
                let values: Vec<f64> = self
                    .frames
                    .iter()
                    .filter_map(|f| f.cpu_phase_us(label))
                    .collect();
                let stat = if values.is_empty() {
                    RollingStat::default()
                } else {
                    compute_rolling_stat(&values)
                };
                (label, stat)
            })
            .collect();

        Some(ProfileSummary {
            frame_time,
            gpu_time,
            fps,
            cpu_phases,
            frame_count: self.frames.len(),
        })
    }

    /// Computes a [`RollingStat`] from a per-frame extractor function.
    fn compute_stat(&self, extractor: impl Fn(&FrameProfile) -> f64) -> RollingStat {
        let values: Vec<f64> = self.frames.iter().map(&extractor).collect();
        compute_rolling_stat(&values)
    }
}

/// Computes min/max/avg/p95 from a non-empty slice of values.
fn compute_rolling_stat(values: &[f64]) -> RollingStat {
    debug_assert!(!values.is_empty());

    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let avg = values.iter().sum::<f64>() / values.len() as f64;

    // P95: sort a copy, take the value at the 95th percentile index
    let p95 = {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let idx = ((sorted.len() as f64 * 0.95) as usize).min(sorted.len() - 1);
        sorted[idx]
    };

    RollingStat { min, max, avg, p95 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::profiler::cpu_spans::CpuSpan;
    use crate::compositor::resources::DeltaUploadStats;

    fn make_profile(frame_number: u64, wall_time_us: f64) -> FrameProfile {
        FrameProfile {
            frame_number,
            timestamp: web_time::Instant::now(),
            wall_time_us,
            cpu_phases: vec![
                CpuSpan {
                    label: "layout",
                    duration_us: wall_time_us * 0.3,
                },
                CpuSpan {
                    label: "encode",
                    duration_us: wall_time_us * 0.2,
                },
            ],
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
            quad_count: 100,
            text_region_count: 3,
            draw_call_count: 2,
            render_target_count: 1,
            delta_upload: DeltaUploadStats::default(),
            #[cfg(feature = "text")]
            text_cache: None,
            damage_region_count: 1,
            damage_area_fraction: 0.1,
        }
    }

    #[test]
    fn empty_history() {
        let history = ProfileHistory::new();
        assert!(history.is_empty());
        assert_eq!(history.len(), 0);
        assert!(history.latest().is_none());
        assert!(history.summary().is_none());
    }

    #[test]
    fn push_and_latest() {
        let mut history = ProfileHistory::new();
        history.push(make_profile(1, 8000.0));
        history.push(make_profile(2, 9000.0));

        assert_eq!(history.len(), 2);
        assert_eq!(history.latest().unwrap().frame_number, 2);
    }

    #[test]
    fn evicts_oldest_at_capacity() {
        let mut history = ProfileHistory::with_capacity(3);
        history.push(make_profile(1, 8000.0));
        history.push(make_profile(2, 9000.0));
        history.push(make_profile(3, 7000.0));
        history.push(make_profile(4, 10000.0));

        assert_eq!(history.len(), 3);
        // Frame 1 should be evicted
        let frames: Vec<u64> = history.iter().map(|f| f.frame_number).collect();
        assert_eq!(frames, vec![2, 3, 4]);
    }

    #[test]
    fn summary_frame_time_stats() {
        let mut history = ProfileHistory::with_capacity(10);
        for i in 0..5 {
            history.push(make_profile(i, 8000.0 + (i as f64) * 1000.0));
        }
        // wall times: 8000, 9000, 10000, 11000, 12000

        let summary = history.summary().unwrap();
        assert!((summary.frame_time.min - 8000.0).abs() < f64::EPSILON);
        assert!((summary.frame_time.max - 12000.0).abs() < f64::EPSILON);
        assert!((summary.frame_time.avg - 10000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn summary_cpu_phases() {
        let mut history = ProfileHistory::with_capacity(10);
        for i in 0..3 {
            history.push(make_profile(i, 10000.0));
        }

        let summary = history.summary().unwrap();
        assert_eq!(summary.cpu_phases.len(), 2);

        let layout = summary
            .cpu_phases
            .iter()
            .find(|(l, _)| *l == "layout")
            .unwrap();
        // layout = 10000 * 0.3 = 3000 for all frames
        assert!((layout.1.avg - 3000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn summary_single_frame() {
        let mut history = ProfileHistory::with_capacity(10);
        history.push(make_profile(0, 8000.0));

        let summary = history.summary().unwrap();
        // With only one frame, FPS should be 0 (need at least 2 to compute)
        assert!((summary.fps - 0.0).abs() < f64::EPSILON);
        assert_eq!(summary.frame_count, 1);
    }

    #[test]
    fn rolling_stat_p95() {
        // 20 values: 1..=20
        let values: Vec<f64> = (1..=20).map(|i| i as f64).collect();
        let stat = compute_rolling_stat(&values);
        assert!((stat.min - 1.0).abs() < f64::EPSILON);
        assert!((stat.max - 20.0).abs() < f64::EPSILON);
        assert!((stat.avg - 10.5).abs() < f64::EPSILON);
        // P95 of 1..20: index = floor(20 * 0.95) = 19, value = 20.0
        assert!((stat.p95 - 20.0).abs() < f64::EPSILON);
    }

    #[test]
    fn rolling_stat_single_value() {
        let stat = compute_rolling_stat(&[42.0]);
        assert!((stat.min - 42.0).abs() < f64::EPSILON);
        assert!((stat.max - 42.0).abs() < f64::EPSILON);
        assert!((stat.avg - 42.0).abs() < f64::EPSILON);
        assert!((stat.p95 - 42.0).abs() < f64::EPSILON);
    }

    #[test]
    fn iter_order() {
        let mut history = ProfileHistory::with_capacity(5);
        history.push(make_profile(10, 1.0));
        history.push(make_profile(11, 2.0));
        history.push(make_profile(12, 3.0));

        let numbers: Vec<u64> = history.iter().map(|f| f.frame_number).collect();
        assert_eq!(numbers, vec![10, 11, 12]);
    }
}
