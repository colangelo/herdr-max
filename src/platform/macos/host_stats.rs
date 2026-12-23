//! Host load, uptime, memory and per-core CPU ticks (fork issues 502, 507).

use std::sync::OnceLock;

use crate::host_stats::{CoreSplit, CoreTicks, CpuSample, MemoryUsage};

/// `host_processor_info` reports 32-bit tick counters.
const TICK_WRAP: u64 = 1 << 32;

fn sysctl_u32(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>();
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut u32).cast::<libc::c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && size == std::mem::size_of::<u32>()).then_some(value)
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut value: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut u64).cast::<libc::c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && size == std::mem::size_of::<u64>()).then_some(value)
}

/// Apple silicon numbers its logical CPUs with the efficiency cores first
/// (`hw.perflevel1`), then the performance cores (`hw.perflevel0`).
fn core_split(core_count: usize) -> Option<CoreSplit> {
    static COUNTS: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    let (performance, efficiency) = (*COUNTS.get_or_init(|| {
        let performance = sysctl_u32("hw.perflevel0.logicalcpu")? as usize;
        let efficiency = sysctl_u32("hw.perflevel1.logicalcpu")? as usize;
        Some((performance, efficiency))
    }))?;
    (performance > 0 && efficiency > 0 && performance + efficiency == core_count).then_some(
        CoreSplit {
            efficiency: 0..efficiency,
            performance: efficiency..core_count,
        },
    )
}

pub(crate) fn cpu_sample() -> Option<CpuSample> {
    let mut processor_count: libc::natural_t = 0;
    let mut info: libc::processor_info_array_t = std::ptr::null_mut();
    let mut info_count: libc::mach_msg_type_number_t = 0;
    // The host port from `mach_host_self` is a send right; the task port below
    // is the process's own, so neither needs releasing here.
    #[allow(deprecated)] // the libc crate's only spelling of these Mach calls.
    let status = unsafe {
        libc::host_processor_info(
            libc::mach_host_self(),
            libc::PROCESSOR_CPU_LOAD_INFO,
            &mut processor_count,
            &mut info,
            &mut info_count,
        )
    };
    if status != libc::KERN_SUCCESS || info.is_null() {
        return None;
    }
    let states = libc::CPU_STATE_MAX as usize;
    let cores = if info_count as usize >= processor_count as usize * states {
        // SAFETY: the kernel returned `processor_count` records of
        // `CPU_STATE_MAX` integers each in the array at `info`.
        let ticks = unsafe { std::slice::from_raw_parts(info, processor_count as usize * states) };
        Some(
            ticks
                .chunks_exact(states)
                .map(|core| {
                    let tick = |state: libc::c_int| u64::from(core[state as usize] as u32);
                    let idle = tick(libc::CPU_STATE_IDLE);
                    let busy = tick(libc::CPU_STATE_USER)
                        + tick(libc::CPU_STATE_SYSTEM)
                        + tick(libc::CPU_STATE_NICE);
                    CoreTicks {
                        busy,
                        total: busy + idle,
                    }
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    // The array is out-of-line memory owned by this task until deallocated.
    #[allow(deprecated)] // `mach_task_self` is the libc crate's only spelling.
    unsafe {
        libc::vm_deallocate(
            libc::mach_task_self(),
            info as libc::vm_address_t,
            info_count as libc::vm_size_t * std::mem::size_of::<libc::integer_t>(),
        );
    }
    let cores = cores?;
    let split = core_split(cores.len());
    Some(CpuSample {
        cores,
        split,
        wrap_at: TICK_WRAP,
    })
}

pub(crate) fn uptime_seconds() -> Option<u64> {
    let name = std::ffi::CString::new("kern.boottime").ok()?;
    let mut boot: libc::timeval = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::timeval>();
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut boot as *mut libc::timeval).cast::<libc::c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let mut now: libc::time_t = 0;
    if unsafe { libc::time(&mut now) } == -1 {
        return None;
    }
    u64::try_from(now.saturating_sub(boot.tv_sec)).ok()
}

pub(crate) fn load_average() -> Option<[f64; 3]> {
    let mut load = [0.0_f64; 3];
    (unsafe { libc::getloadavg(load.as_mut_ptr(), 3) } == 3).then_some(load)
}

/// Activity Monitor's "Memory Used": app memory (anonymous pages minus the
/// purgeable ones) plus wired plus compressed, from `host_statistics64`;
/// the total is `hw.memsize` (fork issue 507).
pub(crate) fn memory_usage() -> Option<MemoryUsage> {
    let total = sysctl_u64("hw.memsize")?;
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    // SAFETY: `vm_statistics64` is plain integers, so all-zero is valid.
    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // The host port from `mach_host_self` is a send right owned by the task.
    #[allow(deprecated)] // the libc crate's only spelling of this Mach call.
    let status = unsafe {
        libc::host_statistics64(
            libc::mach_host_self(),
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast::<libc::integer_t>(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    let pages = u64::from(
        stats
            .internal_page_count
            .saturating_sub(stats.purgeable_count),
    ) + u64::from(stats.wire_count)
        + u64::from(stats.compressor_page_count);
    Some(MemoryUsage {
        used: pages.saturating_mul(page_size).min(total),
        total,
    })
}
