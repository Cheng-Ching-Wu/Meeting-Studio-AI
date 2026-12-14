//! cpal streams for the microphone and for system audio (WASAPI loopback:
//! an input stream opened on a render device). The data callback runs on
//! cpal's real-time thread (MMCSS via the `realtime` feature) and only
//! copies samples and the capture timestamp into lock-free SPSC rings; it
//! never allocates, locks or touches the disk.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::{Deserialize, Serialize};

use super::writer::Track;
use crate::error::{AppError, AppResult};

/// Seconds of audio the ring holds before the writer must catch up.
const RING_SECONDS: usize = 2;
const MAX_PACKETS: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceList {
    pub microphones: Vec<DeviceInfo>,
    /// Render devices; recording one captures what it plays.
    pub outputs: Vec<DeviceInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum DeviceChoice {
    /// Whatever Windows uses by default when recording starts.
    Default,
    Id(String),
}

fn device_info(d: &cpal::Device, default_id: Option<&str>) -> Option<DeviceInfo> {
    let id = d.id().ok()?.to_string();
    let name = d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| id.clone());
    Some(DeviceInfo { is_default: default_id == Some(id.as_str()), id, name })
}

pub fn list_devices() -> AppResult<DeviceList> {
    let host = cpal::default_host();
    let def_in = host.default_input_device().and_then(|d| d.id().ok()).map(|i| i.to_string());
    let def_out = host.default_output_device().and_then(|d| d.id().ok()).map(|i| i.to_string());
    let microphones = host
        .input_devices()
        .map_err(device_error)?
        .filter_map(|d| device_info(&d, def_in.as_deref()))
        .collect();
    let outputs = host
        .output_devices()
        .map_err(device_error)?
        .filter_map(|d| device_info(&d, def_out.as_deref()))
        .collect();
    Ok(DeviceList { microphones, outputs })
}

fn resolve(track: Track, choice: &DeviceChoice) -> AppResult<(cpal::Device, DeviceInfo)> {
    let host = cpal::default_host();
    let default = match track {
        Track::Mic => host.default_input_device(),
        Track::System => host.default_output_device(),
    };
    let default_id = default.as_ref().and_then(|d| d.id().ok()).map(|i| i.to_string());
    let device = match choice {
        DeviceChoice::Default => default,
        DeviceChoice::Id(want) => {
            let mut all = match track {
                Track::Mic => host.input_devices().map_err(device_error)?,
                Track::System => host.output_devices().map_err(device_error)?,
            };
            all.find(|d| d.id().map(|i| i.to_string() == *want).unwrap_or(false))
        }
    };
    let device = device.ok_or_else(|| {
        AppError::coded(
            "RECORDING_DEVICE_NOT_FOUND",
            match track {
                Track::Mic => "找不到麥克風，請確認已連接並在 Windows 音效設定中啟用",
                Track::System => "找不到要錄製的輸出裝置，請確認已連接並在 Windows 音效設定中啟用",
            },
        )
    })?;
    let info = device_info(&device, default_id.as_deref())
        .ok_or_else(|| AppError::coded("RECORDING_DEVICE_NOT_FOUND", "錄音裝置已無法使用，可能已被拔除"))?;
    Ok((device, info))
}

fn device_error(e: cpal::Error) -> AppError {
    use cpal::ErrorKind as K;
    tracing::warn!("audio device error: {e}");
    match e.kind() {
        K::DeviceNotAvailable | K::StreamInvalidated => {
            AppError::coded("RECORDING_DEVICE_NOT_FOUND", "錄音裝置已無法使用，可能已被拔除")
        }
        K::DeviceBusy => AppError::coded("RECORDING_DEVICE_BUSY", "裝置正被其他程式獨佔使用，請關閉該程式後再試"),
        K::PermissionDenied => AppError::coded(
            "RECORDING_PERMISSION_DENIED",
            "Windows 不允許此應用程式使用麥克風。請到「設定 → 隱私權與安全性 → 麥克風」開啟桌面應用程式的存取權",
        ),
        _ => AppError::coded("RECORDING_DEVICE_FAILED", "無法開啟錄音裝置，請換一個裝置或重新連接後再試"),
    }
}

#[derive(Debug, Clone, Copy)]
struct Packet {
    /// QPC time of the first frame, in ns.
    ts: u64,
    frames: u32,
}

/// Problems reported from the audio thread, read by the session.
#[derive(Debug, Default)]
pub struct CaptureHealth {
    /// Packets thrown away because the ring was full.
    pub dropped_packets: AtomicU64,
    /// WASAPI data discontinuities (the device lost data before we saw it).
    pub xruns: AtomicU64,
    /// The device went away or the stream was invalidated.
    pub device_lost: AtomicBool,
    /// MMCSS / real-time priority was refused.
    pub realtime_denied: AtomicBool,
    pub other_errors: AtomicU64,
}

pub struct CaptureRx {
    meta: Consumer<Packet>,
    samples: Consumer<f32>,
    channels: usize,
}

impl CaptureRx {
    /// Next packet into `out` (interleaved f32); returns its capture time.
    pub fn pop(&mut self, out: &mut Vec<f32>) -> Option<u64> {
        let p = *self.meta.peek().ok()?;
        let n = p.frames as usize * self.channels;
        // The callback pushes samples before the packet header, so they are there.
        let chunk = self.samples.read_chunk(n).ok()?;
        out.clear();
        let (a, b) = chunk.as_slices();
        out.extend_from_slice(a);
        out.extend_from_slice(b);
        chunk.commit_all();
        let _ = self.meta.pop();
        Some(p.ts)
    }
}

pub struct Capture {
    pub track: Track,
    pub stream: cpal::Stream,
    pub rx: CaptureRx,
    pub health: Arc<CaptureHealth>,
    pub sample_rate: u32,
    pub channels: u16,
    pub device: DeviceInfo,
}

/// Build (but do not start) the stream for `track`.
pub fn open(track: Track, choice: &DeviceChoice) -> AppResult<Capture> {
    let (device, info) = resolve(track, choice)?;
    let supported = match track {
        Track::Mic => device.default_input_config(),
        // Loopback captures in the render device's own mix format.
        Track::System => device.default_output_config(),
    }
    .map_err(device_error)?;
    let config = supported.config();
    let (rate, channels) = (config.sample_rate, config.channels);
    if channels == 0 || rate == 0 {
        return Err(AppError::coded("RECORDING_DEVICE_FAILED", "錄音裝置回報的格式不正確"));
    }
    let (s_tx, s_rx) = RingBuffer::<f32>::new(rate as usize * channels as usize * RING_SECONDS);
    let (m_tx, m_rx) = RingBuffer::<Packet>::new(MAX_PACKETS);
    let health = Arc::new(CaptureHealth::default());
    let h = health.clone();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config, s_tx, m_tx, h),
        SampleFormat::F64 => build::<f64>(&device, &config, s_tx, m_tx, h),
        SampleFormat::I16 => build::<i16>(&device, &config, s_tx, m_tx, h),
        SampleFormat::I32 => build::<i32>(&device, &config, s_tx, m_tx, h),
        SampleFormat::U16 => build::<u16>(&device, &config, s_tx, m_tx, h),
        SampleFormat::I24 => build::<cpal::I24>(&device, &config, s_tx, m_tx, h),
        other => {
            tracing::warn!(?other, "unsupported capture sample format");
            return Err(AppError::coded("RECORDING_DEVICE_FAILED", "此錄音裝置的音訊格式不受支援，請換一個裝置"));
        }
    }
    .map_err(device_error)?;
    tracing::info!(track = track.as_str(), rate, channels, format = ?supported.sample_format(), "capture stream built");
    Ok(Capture {
        track,
        stream,
        rx: CaptureRx { meta: m_rx, samples: s_rx, channels: channels as usize },
        health,
        sample_rate: rate,
        channels,
        device: info,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut samples: Producer<f32>,
    mut meta: Producer<Packet>,
    health: Arc<CaptureHealth>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let ch = config.channels as usize;
    let cb_health = health.clone();
    device.build_input_stream::<T, _, _>(
        *config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let n = data.len();
            if n == 0 {
                return;
            }
            let ts = info.timestamp().capture.as_nanos() as u64;
            if samples.slots() < n || meta.slots() == 0 {
                // The writer fell behind; the timestamp gap becomes silence.
                cb_health.dropped_packets.fetch_add(1, Ordering::Relaxed);
                return;
            }
            if let Ok(chunk) = samples.write_chunk_uninit(n) {
                chunk.fill_from_iter(data.iter().map(|&s| f32::from_sample_(s)));
            }
            let _ = meta.push(Packet { ts, frames: (n / ch) as u32 });
        },
        move |e: cpal::Error| {
            use cpal::ErrorKind as K;
            match e.kind() {
                K::Xrun => {
                    health.xruns.fetch_add(1, Ordering::Relaxed);
                }
                K::RealtimeDenied => health.realtime_denied.store(true, Ordering::Relaxed),
                K::DeviceNotAvailable | K::StreamInvalidated | K::DeviceChanged => {
                    health.device_lost.store(true, Ordering::Relaxed)
                }
                _ => {
                    health.other_errors.fetch_add(1, Ordering::Relaxed);
                }
            }
        },
        None,
    )
}
