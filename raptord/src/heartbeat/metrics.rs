//! Where the numbers come from. `root` is `/`, except in tests.

use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statvfs, statx};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

fn odd(what: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what)
}

/// Time since boot, in ticks of all CPUs.
#[derive(Default)]
pub struct Cpu {
    idle: u64,
    total: u64,
}

impl Cpu {
    /// Over the time since `earlier`.
    pub fn used_pct(&self, earlier: &Cpu) -> Option<f64> {
        let total = self.total.checked_sub(earlier.total).filter(|t| *t > 0)?;
        // The kernel's iowait can go back a little.
        let idle = self.idle.saturating_sub(earlier.idle).min(total);
        Some(100.0 * (total - idle) as f64 / total as f64)
    }
}

pub fn cpu(root: &Path) -> io::Result<Cpu> {
    let raw = fs::read_to_string(root.join("proc/stat"))?;
    let all = raw.lines().find_map(|l| l.strip_prefix("cpu "));
    // user nice system idle iowait irq softirq steal, then guest time, which is
    // in user already.
    let ticks: Option<Vec<u64>> = all
        .unwrap_or_default()
        .split_whitespace()
        .take(8)
        .map(|t| t.parse().ok())
        .collect();
    match ticks.as_deref() {
        Some(t @ [_, _, _, idle, iowait, ..]) => Ok(Cpu {
            idle: idle + iowait,
            total: t.iter().sum(),
        }),
        _ => Err(odd("no cpu line")),
    }
}

/// Used memory, in percent. What the kernel could free counts as unused.
pub fn memory(root: &Path) -> io::Result<f64> {
    let raw = fs::read_to_string(root.join("proc/meminfo"))?;
    let kib = |name: &str| {
        let line = raw.lines().find_map(|l| l.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u64>().ok()
    };
    match (kib("MemTotal:"), kib("MemAvailable:")) {
        (Some(total), Some(free)) if total > 0 => {
            Ok(100.0 * total.saturating_sub(free) as f64 / total as f64)
        }
        _ => Err(odd("no MemTotal and MemAvailable")),
    }
}

/// The hottest zone, in °C.
pub fn temperature(root: &Path) -> io::Result<f64> {
    fs::read_dir(root.join("sys/class/thermal"))?
        .flatten()
        // A zone that is off gives an error.
        .filter_map(|zone| fs::read_to_string(zone.path().join("temp")).ok())
        .filter_map(|milli| milli.trim().parse::<i32>().ok())
        .max()
        .map(|milli| f64::from(milli) / 1000.0)
        .ok_or_else(|| ErrorKind::NotFound.into())
}

/// Used space, in percent as `df` has it.
pub fn disk(path: &Path) -> io::Result<f64> {
    // Without its filesystem, the directory would show the one below it.
    let st = statx(CWD, path, AtFlags::empty(), StatxFlags::empty())?;
    let mount = StatxAttributes::MOUNT_ROOT;
    // Linux before 5.8 can't tell.
    if st.stx_attributes_mask.contains(mount) && !st.stx_attributes.contains(mount) {
        return Err(io::Error::other("nothing is mounted there"));
    }
    let fs = statvfs(path)?;
    used_pct(fs.f_blocks, fs.f_bfree, fs.f_bavail).ok_or_else(|| odd("it has no size"))
}

/// `available` leaves out what is reserved for root.
pub fn used_pct(blocks: u64, free: u64, available: u64) -> Option<f64> {
    let used = blocks.saturating_sub(free);
    let all = used.saturating_add(available);
    (all > 0).then_some(100.0 * used as f64 / all as f64)
}
