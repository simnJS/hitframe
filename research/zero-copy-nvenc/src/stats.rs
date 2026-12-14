//! CPU time of this process and its reaped children (ffmpeg), and GPU /
//! NVENC load sampled with nvidia-smi while a run is going.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread::JoinHandle,
};

/// User + system seconds of this process, and of its waited-for children.
pub fn cpu_seconds() -> (f64, f64) {
    let get = |who| unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(who, &mut u);
        let tv = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 * 1e-6;
        tv(u.ru_utime) + tv(u.ru_stime)
    };
    (get(libc::RUSAGE_SELF), get(libc::RUSAGE_CHILDREN))
}

#[derive(Default, Clone, Copy, Debug)]
pub struct GpuLoad {
    pub gpu: f64,
    pub enc: f64,
    /// Most NVENC sessions open at once on the GPU (all processes).
    pub max_sessions: u32,
}

/// `nvidia-smi` sampling GPU and encoder utilisation every 100 ms.
pub struct Sampler {
    child: Child,
    reader: Option<JoinHandle<()>>,
    acc: Arc<Mutex<Vec<(f64, f64, u32)>>>,
}

impl Sampler {
    pub fn start() -> Option<Sampler> {
        let mut child = Command::new("nvidia-smi")
            .args([
                "--query-gpu=utilization.gpu,utilization.encoder,encoder.stats.sessionCount",
                "--format=csv,noheader,nounits",
                "-lms",
                "100",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let out = child.stdout.take()?;
        let acc = Arc::new(Mutex::new(Vec::new()));
        let a = acc.clone();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let mut it = line.split(',').map(|s| s.trim().parse::<f64>());
                if let (Some(Ok(g)), Some(Ok(e)), Some(Ok(n))) = (it.next(), it.next(), it.next()) {
                    a.lock().unwrap().push((g, e, n as u32));
                }
            }
        });
        Some(Sampler {
            child,
            reader: Some(reader),
            acc,
        })
    }

    /// Discard what was sampled so far (startup of nvidia-smi).
    pub fn reset(&self) {
        self.acc.lock().unwrap().clear();
    }

    pub fn stop(mut self) -> GpuLoad {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
        let v = self.acc.lock().unwrap();
        let n = v.len().max(1) as f64;
        GpuLoad {
            gpu: v.iter().map(|s| s.0).sum::<f64>() / n,
            enc: v.iter().map(|s| s.1).sum::<f64>() / n,
            max_sessions: v.iter().map(|s| s.2).max().unwrap_or(0),
        }
    }
}

/// GPU load, NVENC load and NVENC sessions right now (other processes).
pub fn snapshot() -> Option<(f64, f64, u32)> {
    let out = Command::new("nvidia-smi")
        .args([
            "--query-gpu=utilization.gpu,utilization.encoder,encoder.stats.sessionCount",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut it = text.trim().split(',').map(|s| s.trim().parse::<f64>().ok());
    Some((it.next()??, it.next()??, it.next()?? as u32))
}

/// Wait (up to `max_s`) until no other process encodes on the GPU and its
/// load is low; returns what was seen last.
pub fn wait_quiet(max_s: u64) -> Option<(f64, f64, u32)> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(max_s);
    let mut quiet = 0;
    loop {
        let s = snapshot()?;
        quiet = if s.2 == 0 && s.0 < 30.0 { quiet + 1 } else { 0 };
        if quiet >= 3 || std::time::Instant::now() > deadline {
            return Some(s);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Idle load from other processes, sampled for `ms` before a run.
pub fn baseline(ms: u64) -> GpuLoad {
    let Some(s) = Sampler::start() else {
        return GpuLoad::default();
    };
    std::thread::sleep(std::time::Duration::from_millis(250));
    s.reset();
    std::thread::sleep(std::time::Duration::from_millis(ms));
    s.stop()
}

/// 1-minute load average (other workers' builds compete for the CPU).
pub fn loadavg() -> f64 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .unwrap_or(f64::NAN)
}
