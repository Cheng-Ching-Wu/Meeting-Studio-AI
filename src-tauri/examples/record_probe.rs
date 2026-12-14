//! Hardware probe for the recording engine (docs/RECORDING_PLAN.md §10).
//! Records the microphone and system audio with the real engine and prints
//! metrics only: levels, gaps, overruns, drift, CPU. The audio is deleted
//! after the report unless --keep is given.
//!
//!   cargo run --release --example record_probe -- --list
//!   cargo run --release --example record_probe -- --seconds 600
//!   cargo run --release --example record_probe -- --recover <folder>
//!
//! Options: --seconds N (default 60), --no-mic, --no-system, --out DIR, --keep

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use meeting_studio_ai_lib::recording::capture::{self, DeviceChoice};
use meeting_studio_ai_lib::recording::session::{Recorder, RecorderConfig, TrackReport};
use meeting_studio_ai_lib::recording::writer::{ChunkEvent, Track};
use meeting_studio_ai_lib::recording::{CHUNK_SECS, wav};

const PROGRESS_FILE: &str = "probe-progress.txt";

struct Args {
    list: bool,
    recover: Option<PathBuf>,
    seconds: u64,
    mic: bool,
    system: bool,
    out: Option<PathBuf>,
    keep: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args { list: false, recover: None, seconds: 60, mic: true, system: true, out: None, keep: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--list" => a.list = true,
            "--recover" => a.recover = Some(it.next().ok_or("--recover needs a folder")?.into()),
            "--seconds" => {
                a.seconds = it.next().and_then(|s| s.parse().ok()).ok_or("--seconds needs a number")?;
            }
            "--no-mic" => a.mic = false,
            "--no-system" => a.system = false,
            "--out" => a.out = Some(it.next().ok_or("--out needs a folder")?.into()),
            "--keep" => a.keep = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(a)
}

fn db(v: f32) -> String {
    if v <= 0.0 { "  -inf".into() } else { format!("{:6.1}", 20.0 * v.log10()) }
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Process CPU time as a share of one wall-clock second across all cores.
struct Cpu {
    wall: Instant,
    busy: Duration,
}

fn process_busy() -> Duration {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).is_ok() {
            let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) * 100;
            return Duration::from_nanos(t(k) + t(u));
        }
    }
    Duration::ZERO
}

impl Cpu {
    fn start() -> Self {
        Self { wall: Instant::now(), busy: process_busy() }
    }

    fn percent(&self) -> f64 {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
        let wall = self.wall.elapsed().as_secs_f64();
        if wall <= 0.0 { 0.0 } else { (process_busy() - self.busy).as_secs_f64() / wall / cores * 100.0 }
    }
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let result = if args.list {
        list()
    } else if let Some(dir) = &args.recover {
        recover(dir, args.keep)
    } else {
        record(&args)
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn list() -> Result<(), String> {
    let d = capture::list_devices().map_err(|e| e.to_string())?;
    println!("Microphones:");
    for x in &d.microphones {
        println!("  {} {}", if x.is_default { "*" } else { " " }, x.name);
    }
    println!("Outputs (system audio):");
    for x in &d.outputs {
        println!("  {} {}", if x.is_default { "*" } else { " " }, x.name);
    }
    println!("(* = Windows default; the probe records the defaults)");
    Ok(())
}

fn record(args: &Args) -> Result<(), String> {
    let out = args.out.clone().unwrap_or_else(|| {
        std::env::temp_dir().join("meeting-studio-probe").join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string())
    });
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let sink = Arc::new(|_: &ChunkEvent| {});
    let cpu = Cpu::start();
    let rec = Recorder::start(
        RecorderConfig {
            dir: out.clone(),
            mic: args.mic.then_some(DeviceChoice::Default),
            system: args.system.then_some(DeviceChoice::Default),
            chunk_secs: CHUNK_SECS,
        },
        sink,
    )
    .map_err(|e| format!("{} ({})", e, e.code()))?;

    let first = rec.status();
    println!("Recording to {}", out.display());
    for t in &first.tracks {
        println!("  {:6} {} | {} Hz, {} ch", t.track.as_str(), t.device.name, t.sample_rate, t.channels);
    }
    println!("Running {} s. Kill the process at any time to test recovery.\n", args.seconds);

    let mut max_peak = [0f32; 2];
    let started = Instant::now();
    let mut last_print = Instant::now();
    let mut window_peak = [0f32; 2];
    let mut window_rms = [0f32; 2];
    while started.elapsed() < Duration::from_secs(args.seconds) {
        std::thread::sleep(Duration::from_millis(200));
        let st = rec.status();
        let _ = std::fs::write(out.join(PROGRESS_FILE), st.recorded_ms.to_string());
        for t in &st.tracks {
            let i = t.track as usize;
            max_peak[i] = max_peak[i].max(t.peak);
            window_peak[i] = window_peak[i].max(t.peak);
            window_rms[i] = window_rms[i].max(t.rms);
        }
        if last_print.elapsed() >= Duration::from_secs(5) {
            last_print = Instant::now();
            let mut line = format!("[{}]", clock(st.recorded_ms));
            for t in &st.tracks {
                let i = t.track as usize;
                line += &format!(
                    " {} peak {} rms {} dBFS gaps {} drop {} xrun {}{} |",
                    t.track.as_str(),
                    db(window_peak[i]),
                    db(window_rms[i]),
                    t.stats.gaps,
                    t.dropped_packets,
                    t.xruns,
                    if t.device_lost { " DEVICE LOST" } else { "" }
                );
            }
            println!("{line} cpu {:.1}%", cpu.percent());
            window_peak = [0.0; 2];
            window_rms = [0.0; 2];
        }
    }
    let cpu_pct = cpu.percent();
    let reports = rec.stop();
    let _ = std::fs::remove_file(out.join(PROGRESS_FILE));
    report(&reports, &max_peak, cpu_pct);
    finish_files(&out, args.keep);
    Ok(())
}

fn report(reports: &[TrackReport], max_peak: &[f32; 2], cpu: f64) {
    println!("\n==== Report ====");
    for r in reports {
        println!("[{}] {}", r.track.as_str(), r.device.name);
        if let Some(e) = &r.error {
            println!("  WRITER ERROR: {e}");
        }
        if let Some(s) = &r.summary {
            let file_ms = s.stats.frames * 1000 / s.sample_rate as u64;
            let wall_ms = s.recorded_ns / 1_000_000;
            println!("  format            {} Hz, {} ch", s.sample_rate, s.channels);
            println!("  wall clock        {} ms", wall_ms);
            println!("  file length       {} ms ({} chunks)", file_ms, s.stats.chunks);
            println!("  drift             {:+.1} ppm ({:+.0} ms per hour)", s.drift_ppm(), s.drift_ppm() * 3.6);
            println!(
                "  silence filled    {} ms in {} gaps",
                s.stats.filled_frames * 1000 / s.sample_rate as u64,
                s.stats.gaps
            );
            println!("  overlaps          {}", s.stats.overlaps);
        }
        println!("  dropped packets   {} (ring full)", r.dropped_packets);
        println!("  xruns             {} (WASAPI discontinuity)", r.xruns);
        println!("  max peak          {} dBFS", db(max_peak[r.track as usize]));
        println!("  device lost       {}", r.device_lost);
        println!("  realtime denied   {}", r.realtime_denied);
        if r.track == Track::System {
            let heard = max_peak[1] > 0.001;
            println!("  loopback heard    {}", if heard { "yes" } else { "no (nothing played?)" });
        }
    }
    println!("process CPU         {cpu:.1}% of all cores");
}

fn finish_files(out: &Path, keep: bool) {
    if keep {
        println!("Audio kept in {}", out.display());
    } else {
        match std::fs::remove_dir_all(out) {
            Ok(()) => println!("Audio deleted."),
            Err(e) => println!("Could not delete {}: {e}", out.display()),
        }
    }
}

/// After killing a recording: repair the chunks and compare their length
/// with the last progress the probe wrote.
fn recover(dir: &Path, keep: bool) -> Result<(), String> {
    let progress: Option<u64> =
        std::fs::read_to_string(dir.join(PROGRESS_FILE)).ok().and_then(|s| s.trim().parse().ok());
    println!("Recovering {}", dir.display());
    for track in [Track::Mic, Track::System] {
        let tdir = dir.join(track.as_str());
        let Ok(entries) = std::fs::read_dir(&tdir) else { continue };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wav"))
            .collect();
        files.sort();
        let mut ms = 0u64;
        let mut repaired = 0;
        for f in &files {
            match wav::repair(f) {
                Ok(i) => {
                    ms += i.frames * 1000 / i.sample_rate as u64;
                    repaired += 1;
                }
                Err(e) => println!("  {}: unreadable ({e})", f.display()),
            }
        }
        print!("[{}] {} chunks repaired, {} ms of audio", track.as_str(), repaired, ms);
        match progress {
            Some(p) => println!(", last progress {p} ms, loss {} ms", p.saturating_sub(ms)),
            None => println!(),
        }
    }
    finish_files(dir, keep);
    Ok(())
}
