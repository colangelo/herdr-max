//! Host load, uptime and per-core CPU ticks from `/proc` (fork issue 502).
//! The parsing lives in `crate::host_stats` so it is tested on every OS.

use crate::host_stats::{
    parse_meminfo, parse_proc_loadavg, parse_proc_stat, parse_proc_uptime, CpuSample, MemoryUsage,
};

pub(crate) fn cpu_sample() -> Option<CpuSample> {
    let cores = parse_proc_stat(&std::fs::read_to_string("/proc/stat").ok()?);
    (!cores.is_empty()).then_some(CpuSample {
        cores,
        // Linux does not name performance and efficiency cores uniformly.
        split: None,
        wrap_at: 0,
    })
}

pub(crate) fn load_average() -> Option<[f64; 3]> {
    parse_proc_loadavg(&std::fs::read_to_string("/proc/loadavg").ok()?)
}

pub(crate) fn uptime_seconds() -> Option<u64> {
    parse_proc_uptime(&std::fs::read_to_string("/proc/uptime").ok()?)
}

pub(crate) fn memory_usage() -> Option<MemoryUsage> {
    parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}
