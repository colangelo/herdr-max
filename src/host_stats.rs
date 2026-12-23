//! Host load, uptime, CPU use and memory for the tab bar's `load`, `uptime`,
//! `cpu` and `memory` entries (fork issues 502, 507).
//!
//! Pure data and arithmetic only: the OS reads live in `src/platform/<os>`.
//! A [`CpuSample`] holds cumulative per-core tick counters; a percentage is the
//! delta between two samples, so nothing here blocks or runs per render.

use std::ops::Range;

/// Cumulative scheduler ticks of one logical core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CoreTicks {
    pub(crate) busy: u64,
    pub(crate) total: u64,
}

/// Which logical cores are performance and which efficiency cores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoreSplit {
    pub(crate) performance: Range<usize>,
    pub(crate) efficiency: Range<usize>,
}

/// One read of every core's counters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CpuSample {
    pub(crate) cores: Vec<CoreTicks>,
    /// Present where the OS tells the core kinds apart (Apple silicon).
    pub(crate) split: Option<CoreSplit>,
    /// The counters wrap back to zero at this value (macOS ticks are 32 bit);
    /// `0` means they do not wrap in practice.
    pub(crate) wrap_at: u64,
}

/// CPU use between two samples, in percent (0 to 100).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CpuUsage {
    pub(crate) total: f64,
    /// `(performance, efficiency)`, only where the sample has a split.
    pub(crate) split: Option<(f64, f64)>,
}

fn counter_delta(previous: u64, current: u64, wrap_at: u64) -> Option<u64> {
    if current >= previous {
        Some(current - previous)
    } else if wrap_at > previous {
        Some(current.saturating_add(wrap_at - previous))
    } else {
        None
    }
}

/// Busy share of `cores` between the samples, or `None` when no tick elapsed.
fn range_percent(previous: &CpuSample, current: &CpuSample, cores: Range<usize>) -> Option<f64> {
    let (mut busy, mut total) = (0u64, 0u64);
    for index in cores {
        let (Some(before), Some(after)) = (previous.cores.get(index), current.cores.get(index))
        else {
            continue;
        };
        let (Some(core_busy), Some(core_total)) = (
            counter_delta(before.busy, after.busy, current.wrap_at),
            counter_delta(before.total, after.total, current.wrap_at),
        ) else {
            continue;
        };
        busy = busy.saturating_add(core_busy.min(core_total));
        total = total.saturating_add(core_total);
    }
    (total > 0).then(|| busy as f64 * 100.0 / total as f64)
}

/// CPU use between two samples. `None` when the core count changed, or no
/// tick elapsed (a zero delta shows the previous value, not a made-up zero).
pub(crate) fn cpu_usage(previous: &CpuSample, current: &CpuSample) -> Option<CpuUsage> {
    if previous.cores.len() != current.cores.len() {
        return None;
    }
    let total = range_percent(previous, current, 0..current.cores.len())?;
    let split = current.split.as_ref().and_then(|split| {
        Some((
            range_percent(previous, current, split.performance.clone())?,
            range_percent(previous, current, split.efficiency.clone())?,
        ))
    });
    Some(CpuUsage { total, split })
}

/// Memory in bytes: what is in use and what is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MemoryUsage {
    pub(crate) used: u64,
    pub(crate) total: u64,
}

/// `41.2G │ 64G`: used with one decimal, total in whole GB (GB = 1024^3), the
/// bar like the load and the cpu (fork issue 507).
pub(crate) fn format_memory(memory: MemoryUsage) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    format!(
        "{:.1}G │ {:.0}G",
        memory.used as f64 / GIB,
        memory.total as f64 / GIB
    )
}

/// `/proc/meminfo` -> total and in-use bytes (`MemTotal - MemAvailable`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_meminfo(text: &str) -> Option<MemoryUsage> {
    let field = |name: &str| -> Option<u64> {
        let rest = text
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
        let mut parts = rest.split_whitespace();
        let value: u64 = parts.next()?.parse().ok()?;
        match parts.next() {
            Some("kB") | None => value.checked_mul(1024),
            _ => None,
        }
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable")?;
    (total > 0).then(|| MemoryUsage {
        used: total.saturating_sub(available),
        total,
    })
}

fn whole_percent(value: f64) -> u32 {
    value.round().clamp(0.0, 100.0) as u32
}

pub(crate) fn format_cpu_total(usage: &CpuUsage) -> String {
    format!("{}%", whole_percent(usage.total))
}

/// `P 34% │ E 12%` (bar like the load, fork issue 506); a machine without a split shows the total.
pub(crate) fn format_cpu_split(usage: &CpuUsage) -> String {
    match usage.split {
        Some((performance, efficiency)) => format!(
            "P {}% │ E {}%",
            whole_percent(performance),
            whole_percent(efficiency)
        ),
        None => format_cpu_total(usage),
    }
}

pub(crate) fn format_load(load: [f64; 3]) -> String {
    // Thin bars between the three figures, like the user's tmux line (fork issue 505).
    format!("{:.2} │ {:.2} │ {:.2}", load[0], load[1], load[2])
}

/// `1d·16h·2m`, dropping leading zero units (`16h·2m`, `2m`).
pub(crate) fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = seconds % 86_400 / 3_600;
    let minutes = seconds % 3_600 / 60;
    if days > 0 {
        format!("{days}d·{hours}h·{minutes}m")
    } else if hours > 0 {
        format!("{hours}h·{minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Parses `/proc/stat` into per-core counters (the aggregate `cpu` line is
/// skipped). Busy is everything except idle and iowait.
// Read only by the Linux sampler; the tests exercise it on every OS.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_proc_stat(text: &str) -> Vec<CoreTicks> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            let index = name.strip_prefix("cpu")?;
            if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let values: Vec<u64> = fields.map_while(|field| field.parse().ok()).collect();
            if values.len() < 4 {
                return None;
            }
            // user nice system idle iowait irq softirq steal [guest guest_nice]
            let idle = values[3].saturating_add(values.get(4).copied().unwrap_or(0));
            // guest time is already counted in user and nice.
            let total: u64 = values.iter().take(8).sum();
            Some(CoreTicks {
                busy: total.saturating_sub(idle),
                total,
            })
        })
        .collect()
}

/// `/proc/loadavg` -> the three averages.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_proc_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut fields = text.split_whitespace();
    Some([
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ])
}

/// `/proc/uptime` -> whole seconds since boot.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_proc_uptime(text: &str) -> Option<u64> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cores: &[(u64, u64)], split: Option<CoreSplit>, wrap_at: u64) -> CpuSample {
        CpuSample {
            cores: cores
                .iter()
                .map(|&(busy, total)| CoreTicks { busy, total })
                .collect(),
            split,
            wrap_at,
        }
    }

    fn split() -> Option<CoreSplit> {
        Some(CoreSplit {
            efficiency: 0..2,
            performance: 2..4,
        })
    }

    #[test]
    fn tick_deltas_become_total_and_split_percentages() {
        let before = sample(&[(0, 0), (0, 0), (0, 0), (0, 0)], split(), 0);
        let after = sample(&[(10, 100), (20, 100), (80, 100), (60, 100)], split(), 0);
        let usage = cpu_usage(&before, &after).unwrap();
        assert!((usage.total - 42.5).abs() < 1e-9);
        let (performance, efficiency) = usage.split.unwrap();
        assert!((performance - 70.0).abs() < 1e-9);
        assert!((efficiency - 15.0).abs() < 1e-9);
        assert_eq!(format_cpu_total(&usage), "43%");
        assert_eq!(format_cpu_split(&usage), "P 70% │ E 15%");
    }

    #[test]
    fn deltas_not_absolute_counters_drive_the_result() {
        let before = sample(&[(900, 1000), (900, 1000)], None, 0);
        let after = sample(&[(910, 1100), (950, 1100)], None, 0);
        let usage = cpu_usage(&before, &after).unwrap();
        assert!((usage.total - 30.0).abs() < 1e-9);
        assert_eq!(
            format_cpu_split(&usage),
            "30%",
            "no split falls back to total"
        );
    }

    #[test]
    fn a_zero_delta_has_no_usage() {
        let same = sample(&[(5, 10), (5, 10)], split(), 0);
        assert_eq!(cpu_usage(&same, &same), None);
    }

    #[test]
    fn a_changed_core_count_has_no_usage() {
        let two = sample(&[(0, 0), (0, 0)], None, 0);
        let three = sample(&[(1, 2), (1, 2), (1, 2)], None, 0);
        assert_eq!(cpu_usage(&two, &three), None);
    }

    #[test]
    fn a_wrapped_counter_continues_and_an_unwrappable_one_is_skipped() {
        let wrap = 1u64 << 32;
        let before = sample(&[(wrap - 10, wrap - 20)], None, wrap);
        let after = sample(&[(40, 80)], None, wrap);
        let usage = cpu_usage(&before, &after).unwrap();
        // busy 10 + 40 = 50 of total 20 + 80 = 100.
        assert!((usage.total - 50.0).abs() < 1e-9);

        let no_wrap_before = sample(&[(100, 200)], None, 0);
        let no_wrap_after = sample(&[(5, 8)], None, 0);
        assert_eq!(cpu_usage(&no_wrap_before, &no_wrap_after), None);
    }

    #[test]
    fn busy_never_exceeds_total() {
        let before = sample(&[(0, 0)], None, 0);
        let after = sample(&[(500, 100)], None, 0);
        assert!((cpu_usage(&before, &after).unwrap().total - 100.0).abs() < 1e-9);
    }

    #[test]
    fn uptime_drops_leading_zero_units() {
        assert_eq!(format_uptime(0), "0m");
        assert_eq!(format_uptime(59), "0m");
        assert_eq!(format_uptime(125 * 60), "2h·5m");
        assert_eq!(
            format_uptime(86_400 + 16 * 3_600 + 2 * 60 + 30),
            "1d·16h·2m"
        );
        assert_eq!(format_uptime(400 * 86_400), "400d·0h·0m");
    }

    #[test]
    fn load_shows_two_decimals() {
        assert_eq!(format_load([1.5, 0.256, 12.0]), "1.50 │ 0.26 │ 12.00");
    }

    #[test]
    fn memory_shows_used_with_a_decimal_and_total_in_whole_gb() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let memory = MemoryUsage {
            used: 41 * GIB + GIB / 5,
            total: 64 * GIB,
        };
        assert_eq!(format_memory(memory), "41.2G │ 64G");
        let small = MemoryUsage {
            used: GIB / 2,
            total: 8 * GIB,
        };
        assert_eq!(format_memory(small), "0.5G │ 8G");
    }

    #[test]
    fn meminfo_used_is_total_minus_available() {
        let text =
            "MemTotal:       16384000 kB\nMemFree:         1000 kB\nMemAvailable:    4096000 kB\n";
        assert_eq!(
            parse_meminfo(text),
            Some(MemoryUsage {
                used: 12_288_000 * 1024,
                total: 16_384_000 * 1024,
            })
        );
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None, "no MemAvailable");
        assert_eq!(parse_meminfo("MemTotal: x kB\nMemAvailable: 1 kB\n"), None);
        assert_eq!(parse_meminfo("MemTotal: 0 kB\nMemAvailable: 0 kB\n"), None);
        assert_eq!(parse_meminfo(""), None);
    }

    #[test]
    fn proc_files_parse() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\n\
                    cpu0 40 0 10 400 50 0 0 0 0 0\n\
                    cpu1 60 0 40 400 0 0 0 0 0 0\n\
                    intr 1 2 3\n";
        let cores = parse_proc_stat(stat);
        assert_eq!(
            cores,
            vec![
                CoreTicks {
                    busy: 50,
                    total: 500
                },
                CoreTicks {
                    busy: 100,
                    total: 500
                },
            ]
        );
        assert_eq!(
            parse_proc_loadavg("0.52 0.58 0.59 1/467 12345\n"),
            Some([0.52, 0.58, 0.59])
        );
        assert_eq!(parse_proc_loadavg("garbage"), None);
        assert_eq!(parse_proc_uptime("350735.47 234388.90\n"), Some(350_735));
        assert_eq!(parse_proc_uptime(""), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_host_reads_work_here() {
        let cpu = crate::platform::cpu_sample().expect("per-core ticks");
        assert!(!cpu.cores.is_empty());
        assert!(cpu.cores.iter().all(|core| core.busy <= core.total));
        let load = crate::platform::load_average().expect("load average");
        assert!(load.iter().all(|value| value.is_finite() && *value >= 0.0));
        assert!(crate::platform::uptime_seconds().expect("uptime") > 0);
        let memory = crate::platform::memory_usage().expect("memory");
        assert!(memory.total > 0 && memory.used > 0 && memory.used <= memory.total);
    }

    /// The split names real, disjoint ranges that cover every core.
    #[cfg(target_os = "macos")]
    #[test]
    fn apple_silicon_split_covers_every_core_once() {
        let cpu = crate::platform::cpu_sample().expect("per-core ticks");
        if let Some(split) = cpu.split {
            assert_eq!(split.efficiency.start, 0);
            assert_eq!(split.efficiency.end, split.performance.start);
            assert_eq!(split.performance.end, cpu.cores.len());
        }
    }
}
