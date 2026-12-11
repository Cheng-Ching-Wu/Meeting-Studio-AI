//! Phase 0 spike: can cpal capture the microphone and the system output
//! (WASAPI loopback) at the same time? Prints format and RMS/peak levels
//! for each stream. No audio is written to disk.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SupportedStreamConfig};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Stats {
    frames: u64,
    sum_sq: f64,
    peak: f32,
    callbacks: u64,
    first_cb: Option<Instant>,
}

fn open(
    label: &'static str,
    dev: &cpal::Device,
    cfg: SupportedStreamConfig,
    stats: Arc<Mutex<Stats>>,
) -> anyhow::Result<cpal::Stream> {
    let ch = cfg.channels() as usize;
    println!("[{label}] {} | {:?} {} Hz {} ch", dev.description().map(|d| d.name().to_string()).unwrap_or_default(),
        cfg.sample_format(), cfg.sample_rate(), ch);
    anyhow::ensure!(cfg.sample_format() == SampleFormat::F32, "spike only handles f32 shared-mode format");
    let s = dev.build_input_stream(
        cfg.config(),
        move |data: &[f32], _| {
            let mut st = stats.lock().unwrap();
            st.first_cb.get_or_insert_with(Instant::now);
            st.callbacks += 1;
            st.frames += (data.len() / ch) as u64;
            for &x in data {
                st.sum_sq += (x as f64) * (x as f64);
                st.peak = st.peak.max(x.abs());
            }
        },
        move |e| eprintln!("[{label}] stream error: {e}"),
        None,
    )?;
    s.play()?;
    Ok(s)
}

fn report(label: &str, st: &Stats, rate: u32, ch: u16, secs: f64) {
    let samples = st.frames * ch as u64;
    let rms = if samples > 0 { (st.sum_sq / samples as f64).sqrt() } else { 0.0 };
    let db = |v: f64| if v > 0.0 { 20.0 * v.log10() } else { f64::NEG_INFINITY };
    println!(
        "[{label}] callbacks={} frames={} (expected ≈{:.0}) rms={:.1} dBFS peak={:.1} dBFS",
        st.callbacks, st.frames, rate as f64 * secs, db(rms), db(st.peak as f64)
    );
}

fn main() -> anyhow::Result<()> {
    let host = cpal::default_host();
    println!("host: {:?}", host.id());
    for d in host.input_devices()? {
        println!("  input : {}", d.description().map(|d| d.name().to_string()).unwrap_or_default());
    }
    for d in host.output_devices()? {
        println!("  output: {}", d.description().map(|d| d.name().to_string()).unwrap_or_default());
    }

    let mic = host.default_input_device().ok_or_else(|| anyhow::anyhow!("no default input device"))?;
    let out = host.default_output_device().ok_or_else(|| anyhow::anyhow!("no default output device"))?;
    let mic_cfg = mic.default_input_config()?;
    // An input stream on a render endpoint is WASAPI loopback in cpal.
    let lb_cfg = out.default_output_config()?;

    let (ms, ls) = (Arc::new(Mutex::new(Stats::default())), Arc::new(Mutex::new(Stats::default())));
    let secs = 3.0;
    let t = Instant::now();
    let _m = open("mic", &mic, mic_cfg.clone(), ms.clone())?;
    let _l = open("loopback", &out, lb_cfg.clone(), ls.clone());
    if let Err(e) = &_l {
        println!("[loopback] FAILED: {e}");
    }
    std::thread::sleep(Duration::from_secs_f64(secs));
    drop(_m);
    drop(_l);
    let el = t.elapsed().as_secs_f64();
    report("mic", &ms.lock().unwrap(), mic_cfg.sample_rate(), mic_cfg.channels(), el);
    let l = ls.lock().unwrap();
    report("loopback", &l, lb_cfg.sample_rate(), lb_cfg.channels(), el);
    println!("note: loopback delivers no packets while nothing is playing; silence ≠ failure");
    Ok(())
}
