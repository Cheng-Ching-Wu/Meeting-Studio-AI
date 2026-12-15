//! Hardware detection. Facts are read from the OS and drivers (DXGI, WMI,
//! Win32, NVML); nothing is inferred from model names and nothing is invented.
//! A field that cannot be read is `None` and the reason is recorded in
//! `errors`, so the UI can show 「無法偵測」 instead of a guess.
//!
//! This only describes the hardware. Whether a model actually runs is decided
//! by a real load test in the AI engine (Phase 0 report, 4.3).

use serde::Serialize;

#[cfg(windows)]
mod windows_impl;

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HardwareReport {
    pub os: Option<OsInfo>,
    pub cpu: Option<CpuInfo>,
    pub memory: Option<MemoryInfo>,
    pub gpus: Vec<GpuInfo>,
    pub nvidia: Option<NvidiaInfo>,
    pub disks: Vec<DiskInfo>,
    pub errors: Vec<String>,
    pub detected_at: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    pub caption: Option<String>,
    pub version: Option<String>,
    pub build: Option<String>,
    pub architecture: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub name: Option<String>,
    pub manufacturer: Option<String>,
    pub cores: Option<u32>,
    pub logical_processors: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Stable adapter identity for the current boot; used to remember a choice.
    pub luid: String,
    pub dedicated_video_memory: u64,
    pub shared_system_memory: u64,
    pub driver_version: Option<String>,
    pub driver_date: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Microsoft,
    Qualcomm,
    Other,
}

impl GpuVendor {
    pub fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            0x1414 => Self::Microsoft,
            0x5143 => Self::Qualcomm,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NvidiaInfo {
    pub driver_version: Option<String>,
    /// Highest CUDA version the driver supports, not an installed toolkit.
    pub cuda_driver_version: Option<String>,
    pub devices: Vec<NvidiaDevice>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NvidiaDevice {
    pub index: u32,
    pub name: Option<String>,
    pub uuid: Option<String>,
    pub pci_bus_id: Option<String>,
    pub architecture: Option<String>,
    pub compute_capability: Option<String>,
    pub memory_total: Option<u64>,
    pub memory_used: Option<u64>,
    pub memory_free: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub root: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

/// Cheap snapshot for the status bar; polled while the app is open.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUsage {
    pub memory: Option<MemoryInfo>,
    /// Per NVIDIA device: (index, used, total). Empty when NVML is unavailable.
    pub gpu_memory: Vec<GpuMemory>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuMemory {
    pub index: u32,
    pub used: u64,
    pub total: u64,
}

pub fn detect() -> HardwareReport {
    let start = std::time::Instant::now();
    #[cfg(windows)]
    let mut r = windows_impl::detect();
    #[cfg(not(windows))]
    let mut r = HardwareReport { errors: vec!["目前只支援 Windows 硬體偵測".into()], ..Default::default() };
    r.detected_at = chrono::Utc::now().to_rfc3339();
    r.elapsed_ms = start.elapsed().as_millis() as u64;
    r
}

pub fn usage() -> ResourceUsage {
    #[cfg(windows)]
    return windows_impl::usage();
    #[cfg(not(windows))]
    ResourceUsage::default()
}

/// Free bytes on the volume holding `path` (for download space checks).
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    #[cfg(windows)]
    {
        windows_impl::free_space(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

pub fn is_remote_drive(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        windows_impl::is_remote_drive(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_ids() {
        assert_eq!(GpuVendor::from_pci_id(0x10DE), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_id(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_id(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci_id(0xABCD), GpuVendor::Other);
    }

    /// Runs against the real machine: whatever is present must be internally consistent.
    #[test]
    fn detect_is_consistent() {
        let r = detect();
        if let Some(m) = &r.memory {
            assert!(m.total_bytes > 0 && m.available_bytes <= m.total_bytes);
        }
        for d in &r.disks {
            assert!(d.free_bytes <= d.total_bytes);
        }
        if let Some(nv) = &r.nvidia {
            for d in &nv.devices {
                if let (Some(t), Some(f)) = (d.memory_total, d.memory_free) {
                    assert!(f <= t);
                }
            }
        }
    }
}
