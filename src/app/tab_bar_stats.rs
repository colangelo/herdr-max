//! Load, uptime, CPU and memory entries of `ui.tab_bar_right` (fork issue 502).
//!
//! One sampler for all four entry types, driven by the app's status
//! deadline: it reads the OS once per period and updates the segments. Render
//! only draws the stored text. Values are the server's, so a `--remote` client
//! shows the far machine's.

use std::time::{Duration, Instant};

use super::state::TabBarStatusSegment;
use crate::{
    config::{TabBarCpuMode, TabBarRightEntryConfig, MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS},
    host_stats::{self, CpuSample, CpuUsage, MemoryUsage},
};

/// A CPU figure needs two samples; the first follows soon after startup or
/// reload so the entry does not stay empty for a whole period.
const FIRST_CPU_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatsKind {
    Load,
    Uptime,
    Memory,
    Cpu(TabBarCpuMode),
}

#[derive(Debug)]
struct StatsEntry {
    segment_index: usize,
    kind: StatsKind,
}

#[derive(Debug, Default)]
pub(super) struct TabBarStatsRuntime {
    entries: Vec<StatsEntry>,
    interval: Duration,
    next_sample_at: Option<Instant>,
    previous_cpu: Option<CpuSample>,
    usage: Option<CpuUsage>,
}

impl TabBarStatsRuntime {
    /// The kind and period of a stats entry that can run, else `None`.
    fn entry_kind(entry: &TabBarRightEntryConfig) -> Option<(StatsKind, u64)> {
        let (kind, interval_seconds) = match entry {
            TabBarRightEntryConfig::Load {
                interval_seconds, ..
            } => (StatsKind::Load, *interval_seconds),
            TabBarRightEntryConfig::Uptime {
                interval_seconds, ..
            } => (StatsKind::Uptime, *interval_seconds),
            TabBarRightEntryConfig::Memory {
                interval_seconds, ..
            } => (StatsKind::Memory, *interval_seconds),
            TabBarRightEntryConfig::Cpu {
                mode,
                interval_seconds,
                ..
            } => (StatsKind::Cpu(*mode), *interval_seconds),
            _ => return None,
        };
        (1..=MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS)
            .contains(&interval_seconds)
            .then_some((kind, interval_seconds))
    }

    /// Whether `entry` is a stats entry the sampler will serve.
    pub(super) fn serves(entry: &TabBarRightEntryConfig) -> bool {
        Self::entry_kind(entry).is_some()
    }

    /// Registers the entry shown at `segment_index`. The sampler's period is
    /// the shortest asked for.
    pub(super) fn register(&mut self, entry: &TabBarRightEntryConfig, segment_index: usize) {
        let Some((kind, interval_seconds)) = Self::entry_kind(entry) else {
            return;
        };
        let interval = Duration::from_secs(interval_seconds);
        self.interval = if self.entries.is_empty() {
            interval
        } else {
            self.interval.min(interval)
        };
        self.entries.push(StatsEntry {
            segment_index,
            kind,
        });
    }

    fn wants_cpu(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.kind, StatsKind::Cpu(_)))
    }

    /// Reads the OS now and schedules the next read. Returns whether a
    /// segment changed.
    pub(super) fn start(&mut self, now: Instant, segments: &mut [TabBarStatusSegment]) -> bool {
        if self.entries.is_empty() {
            self.next_sample_at = None;
            return false;
        }
        let changed = self.sample(segments);
        let delay = if self.wants_cpu() {
            FIRST_CPU_DELAY.min(self.interval)
        } else {
            self.interval
        };
        self.next_sample_at = Some(now + delay);
        changed
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.next_sample_at
    }

    /// Samples if due; returns whether a segment changed.
    pub(super) fn tick(&mut self, now: Instant, segments: &mut [TabBarStatusSegment]) -> bool {
        if self.next_sample_at.is_none_or(|deadline| now < deadline) {
            return false;
        }
        let changed = self.sample(segments);
        self.next_sample_at = Some(now.checked_add(self.interval).unwrap_or(now));
        changed
    }

    fn sample(&mut self, segments: &mut [TabBarStatusSegment]) -> bool {
        let wants = |matches: fn(&StatsKind) -> bool| self.entries.iter().any(|e| matches(&e.kind));
        let cpu = wants(|kind| matches!(kind, StatsKind::Cpu(_)))
            .then(crate::platform::cpu_sample)
            .flatten();
        let load = wants(|kind| *kind == StatsKind::Load)
            .then(crate::platform::load_average)
            .flatten();
        let uptime = wants(|kind| *kind == StatsKind::Uptime)
            .then(crate::platform::uptime_seconds)
            .flatten();
        let memory = wants(|kind| *kind == StatsKind::Memory)
            .then(crate::platform::memory_usage)
            .flatten();
        self.apply(segments, cpu, load, uptime, memory)
    }

    /// Stores the readings in the segments. A reading that failed hides its
    /// entry; a CPU figure with no elapsed tick keeps the previous one.
    fn apply(
        &mut self,
        segments: &mut [TabBarStatusSegment],
        cpu: Option<CpuSample>,
        load: Option<[f64; 3]>,
        uptime: Option<u64>,
        memory: Option<MemoryUsage>,
    ) -> bool {
        match cpu {
            Some(current) => {
                if let Some(previous) = self.previous_cpu.as_ref() {
                    if let Some(usage) = host_stats::cpu_usage(previous, &current) {
                        self.usage = Some(usage);
                    }
                }
                self.previous_cpu = Some(current);
            }
            None => {
                self.previous_cpu = None;
                self.usage = None;
            }
        }
        let mut changed = false;
        for entry in &self.entries {
            let value = match entry.kind {
                StatsKind::Load => load.map(host_stats::format_load),
                StatsKind::Uptime => uptime.map(host_stats::format_uptime),
                StatsKind::Memory => memory.map(host_stats::format_memory),
                StatsKind::Cpu(TabBarCpuMode::Total) => {
                    self.usage.as_ref().map(host_stats::format_cpu_total)
                }
                StatsKind::Cpu(TabBarCpuMode::Split) => {
                    self.usage.as_ref().map(host_stats::format_cpu_split)
                }
            };
            if let Some(TabBarStatusSegment::Text(current)) = segments.get_mut(entry.segment_index)
            {
                changed |= *current != value;
                *current = value;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::TabBarEntryStyle,
        host_stats::{CoreSplit, CoreTicks},
    };

    fn entry(kind: &str, mode: TabBarCpuMode) -> TabBarRightEntryConfig {
        let style = TabBarEntryStyle::default();
        match kind {
            "load" => TabBarRightEntryConfig::Load {
                interval_seconds: 2,
                style,
            },
            "uptime" => TabBarRightEntryConfig::Uptime {
                interval_seconds: 2,
                style,
            },
            "memory" => TabBarRightEntryConfig::Memory {
                interval_seconds: 2,
                style,
            },
            _ => TabBarRightEntryConfig::Cpu {
                mode,
                interval_seconds: 2,
                style,
            },
        }
    }

    fn sample(busy: u64, total: u64) -> CpuSample {
        CpuSample {
            cores: vec![
                CoreTicks { busy, total },
                CoreTicks {
                    busy: busy * 2,
                    total,
                },
            ],
            split: Some(CoreSplit {
                efficiency: 0..1,
                performance: 1..2,
            }),
            wrap_at: 0,
        }
    }

    fn runtime(
        entries: &[TabBarRightEntryConfig],
    ) -> (TabBarStatsRuntime, Vec<TabBarStatusSegment>) {
        let mut runtime = TabBarStatsRuntime::default();
        let mut segments = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            runtime.register(entry, index);
            segments.push(TabBarStatusSegment::Text(None));
        }
        (runtime, segments)
    }

    fn text(segment: &TabBarStatusSegment) -> Option<&str> {
        match segment {
            TabBarStatusSegment::Text(text) => text.as_deref(),
            TabBarStatusSegment::Zoom | TabBarStatusSegment::Notification => None,
        }
    }

    #[test]
    fn cpu_waits_for_a_second_sample_then_fills_every_entry() {
        let (mut runtime, mut segments) = runtime(&[
            entry("cpu", TabBarCpuMode::Total),
            entry("cpu", TabBarCpuMode::Split),
            entry("load", TabBarCpuMode::Total),
            entry("uptime", TabBarCpuMode::Total),
        ]);
        let changed = runtime.apply(
            &mut segments,
            Some(sample(0, 0)),
            Some([1.0, 2.0, 3.0]),
            Some(90_061),
            None,
        );
        assert!(changed);
        assert_eq!(text(&segments[0]), None, "no delta from one sample");
        assert_eq!(text(&segments[2]), Some("1.00 │ 2.00 │ 3.00"));
        assert_eq!(text(&segments[3]), Some("1d·1h·1m"));

        assert!(runtime.apply(
            &mut segments,
            Some(sample(10, 100)),
            Some([1.0, 2.0, 3.0]),
            Some(90_063),
            None,
        ));
        assert_eq!(text(&segments[0]), Some("15%"));
        assert_eq!(text(&segments[1]), Some("P 20% │ E 10%"));
    }

    #[test]
    fn memory_fills_its_entry_and_hides_when_unreadable() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let (mut runtime, mut segments) = runtime(&[entry("memory", TabBarCpuMode::Total)]);
        let reading = MemoryUsage {
            used: 20 * GIB + GIB / 2,
            total: 32 * GIB,
        };
        assert!(runtime.apply(&mut segments, None, None, None, Some(reading)));
        assert_eq!(text(&segments[0]), Some("20.5G │ 32G"));
        assert!(!runtime.apply(&mut segments, None, None, None, Some(reading)));
        assert!(runtime.apply(&mut segments, None, None, None, None));
        assert_eq!(text(&segments[0]), None);
    }

    #[test]
    fn an_unchanged_reading_is_not_a_change_and_a_missing_one_hides() {
        let (mut runtime, mut segments) = runtime(&[entry("load", TabBarCpuMode::Total)]);
        assert!(runtime.apply(&mut segments, None, Some([0.5, 0.5, 0.5]), None, None));
        assert!(!runtime.apply(&mut segments, None, Some([0.5, 0.5, 0.5]), None, None));
        assert!(runtime.apply(&mut segments, None, None, None, None));
        assert_eq!(text(&segments[0]), None);
    }

    #[test]
    fn a_zero_delta_keeps_the_last_cpu_figure() {
        let (mut runtime, mut segments) = runtime(&[entry("cpu", TabBarCpuMode::Total)]);
        runtime.apply(&mut segments, Some(sample(0, 0)), None, None, None);
        runtime.apply(&mut segments, Some(sample(10, 100)), None, None, None);
        assert_eq!(text(&segments[0]), Some("15%"));
        assert!(!runtime.apply(&mut segments, Some(sample(10, 100)), None, None, None));
        assert_eq!(text(&segments[0]), Some("15%"));
    }

    #[test]
    fn the_period_is_the_shortest_and_only_due_ticks_sample() {
        let mut slow = entry("load", TabBarCpuMode::Total);
        if let TabBarRightEntryConfig::Load {
            interval_seconds, ..
        } = &mut slow
        {
            *interval_seconds = 10;
        }
        let (mut runtime, mut segments) = runtime(&[slow, entry("uptime", TabBarCpuMode::Total)]);
        assert_eq!(runtime.interval, Duration::from_secs(2));
        let now = Instant::now();
        runtime.next_sample_at = Some(now + Duration::from_secs(2));
        assert!(!runtime.tick(now + Duration::from_secs(1), &mut segments));
        assert_eq!(
            runtime.next_deadline(),
            Some(now + Duration::from_secs(2)),
            "an early tick does not move the deadline"
        );
        runtime.tick(now + Duration::from_secs(2), &mut segments);
        assert_eq!(runtime.next_deadline(), Some(now + Duration::from_secs(4)));
    }

    #[test]
    fn out_of_range_intervals_are_not_served() {
        for interval_seconds in [0, MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS + 1] {
            let entry = TabBarRightEntryConfig::Load {
                interval_seconds,
                style: TabBarEntryStyle::default(),
            };
            assert!(!TabBarStatsRuntime::serves(&entry));
        }
        assert!(!TabBarStatsRuntime::serves(&TabBarRightEntryConfig::Zoom {
            style: TabBarEntryStyle::default()
        }));
    }
}
