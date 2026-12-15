use std::collections::HashMap;

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::HSTRING;

use super::*;

type Row = HashMap<String, wmi::Variant>;

pub fn detect() -> HardwareReport {
    let mut r = HardwareReport::default();
    let wmi = match wmi::WMIConnection::new() {
        Ok(c) => Some(c),
        Err(e) => {
            r.errors.push(format!("WMI 無法連線：{e}"));
            None
        }
    };
    if let Some(w) = &wmi {
        r.os = query_os(w, &mut r.errors);
        r.cpu = query_cpu(w, &mut r.errors);
    }
    r.memory = memory(&mut r.errors);
    let drivers = wmi.as_ref().map(|w| query_video_drivers(w, &mut r.errors)).unwrap_or_default();
    r.gpus = query_dxgi(&drivers, &mut r.errors);
    r.nvidia = query_nvml(&mut r.errors);
    r.disks = query_disks(&mut r.errors);
    r
}

pub fn usage() -> ResourceUsage {
    let mut errs = vec![];
    let gpu_memory = nvml_wrapper::Nvml::init()
        .ok()
        .map(|n| {
            (0..n.device_count().unwrap_or(0))
                .filter_map(|i| {
                    let m = n.device_by_index(i).ok()?.memory_info().ok()?;
                    Some(GpuMemory { index: i, used: m.used, total: m.total })
                })
                .collect()
        })
        .unwrap_or_default();
    ResourceUsage { memory: memory(&mut errs), gpu_memory }
}

fn s(row: &Row, k: &str) -> Option<String> {
    match row.get(k) {
        Some(wmi::Variant::String(v)) => Some(v.trim().to_string()),
        _ => None,
    }
}

fn u(row: &Row, k: &str) -> Option<u32> {
    match row.get(k) {
        Some(wmi::Variant::UI4(v)) => Some(*v),
        Some(wmi::Variant::I4(v)) => u32::try_from(*v).ok(),
        _ => None,
    }
}

fn query_os(w: &wmi::WMIConnection, errors: &mut Vec<String>) -> Option<OsInfo> {
    match w.raw_query::<Row>("SELECT Caption, Version, BuildNumber, OSArchitecture FROM Win32_OperatingSystem") {
        Ok(rows) => rows.first().map(|row| OsInfo {
            caption: s(row, "Caption"),
            version: s(row, "Version"),
            build: s(row, "BuildNumber"),
            architecture: s(row, "OSArchitecture"),
        }),
        Err(e) => {
            errors.push(format!("作業系統資訊：{e}"));
            None
        }
    }
}

fn query_cpu(w: &wmi::WMIConnection, errors: &mut Vec<String>) -> Option<CpuInfo> {
    match w.raw_query::<Row>("SELECT Name, Manufacturer, NumberOfCores, NumberOfLogicalProcessors FROM Win32_Processor") {
        Ok(rows) if !rows.is_empty() => {
            let first = &rows[0];
            Some(CpuInfo {
                name: s(first, "Name"),
                manufacturer: s(first, "Manufacturer"),
                cores: Some(rows.iter().filter_map(|r| u(r, "NumberOfCores")).sum()),
                logical_processors: Some(rows.iter().filter_map(|r| u(r, "NumberOfLogicalProcessors")).sum()),
            })
        }
        Ok(_) => None,
        Err(e) => {
            errors.push(format!("CPU 資訊：{e}"));
            None
        }
    }
}

fn query_video_drivers(w: &wmi::WMIConnection, errors: &mut Vec<String>) -> Vec<(String, Option<String>, Option<String>)> {
    match w.raw_query::<Row>("SELECT Name, DriverVersion, DriverDate FROM Win32_VideoController") {
        Ok(rows) => {
            rows.iter().filter_map(|row| Some((s(row, "Name")?, s(row, "DriverVersion"), s(row, "DriverDate")))).collect()
        }
        Err(e) => {
            errors.push(format!("顯示卡驅動資訊：{e}"));
            vec![]
        }
    }
}

fn memory(errors: &mut Vec<String>) -> Option<MemoryInfo> {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: m is a properly sized MEMORYSTATUSEX with dwLength set.
    match unsafe { GlobalMemoryStatusEx(&mut m) } {
        Ok(()) => Some(MemoryInfo { total_bytes: m.ullTotalPhys, available_bytes: m.ullAvailPhys }),
        Err(e) => {
            errors.push(format!("記憶體資訊：{e}"));
            None
        }
    }
}

fn query_dxgi(drivers: &[(String, Option<String>, Option<String>)], errors: &mut Vec<String>) -> Vec<GpuInfo> {
    // SAFETY: plain COM factory creation.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(e) => {
            errors.push(format!("DXGI：{e}"));
            return vec![];
        }
    };
    let mut out = vec![];
    let mut i = 0;
    // SAFETY: EnumAdapters1 returns DXGI_ERROR_NOT_FOUND past the last adapter, which ends the loop.
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        // SAFETY: adapter is a valid IDXGIAdapter1 returned above.
        let desc = match unsafe { adapter.GetDesc1() } {
            Ok(d) => d,
            Err(e) => {
                errors.push(format!("DXGI 顯示卡 {i}：{e}"));
                continue;
            }
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue; // Microsoft Basic Render Driver
        }
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len]);
        let drv = drivers.iter().find(|(n, _, _)| *n == name);
        out.push(GpuInfo {
            vendor: GpuVendor::from_pci_id(desc.VendorId),
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            luid: format!("{:08x}-{:08x}", desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart),
            dedicated_video_memory: desc.DedicatedVideoMemory as u64,
            shared_system_memory: desc.SharedSystemMemory as u64,
            driver_version: drv.and_then(|d| d.1.clone()),
            driver_date: drv.and_then(|d| d.2.clone()),
            name,
        });
    }
    out
}

fn query_nvml(errors: &mut Vec<String>) -> Option<NvidiaInfo> {
    // nvml.dll ships with the NVIDIA driver; failing here just means no NVIDIA driver.
    let nvml = match nvml_wrapper::Nvml::init() {
        Ok(n) => n,
        Err(e) => {
            tracing::debug!("NVML unavailable: {e}");
            return None;
        }
    };
    let cuda = nvml.sys_cuda_driver_version().ok().map(|v| {
        format!("{}.{}", nvml_wrapper::cuda_driver_version_major(v), nvml_wrapper::cuda_driver_version_minor(v))
    });
    let mut devices = vec![];
    for idx in 0..nvml.device_count().unwrap_or(0) {
        let d = match nvml.device_by_index(idx) {
            Ok(d) => d,
            Err(e) => {
                errors.push(format!("NVIDIA 裝置 {idx}：{e}"));
                continue;
            }
        };
        let mem = d.memory_info().ok();
        devices.push(NvidiaDevice {
            index: idx,
            name: d.name().ok(),
            uuid: d.uuid().ok(),
            pci_bus_id: d.pci_info().ok().map(|p| p.bus_id),
            architecture: d.architecture().ok().map(|a| format!("{a:?}")),
            compute_capability: d.cuda_compute_capability().ok().map(|c| format!("{}.{}", c.major, c.minor)),
            memory_total: mem.as_ref().map(|m| m.total),
            memory_used: mem.as_ref().map(|m| m.used),
            memory_free: mem.as_ref().map(|m| m.free),
        });
    }
    Some(NvidiaInfo { driver_version: nvml.sys_driver_version().ok(), cuda_driver_version: cuda, devices })
}

fn query_disks(errors: &mut Vec<String>) -> Vec<DiskInfo> {
    let mut buf = [0u16; 512];
    // SAFETY: buf is a valid writable buffer; the return value is the written length.
    let n = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    let mut out = vec![];
    for root in String::from_utf16_lossy(&buf[..n.min(buf.len())]).split('\0').filter(|s| !s.is_empty()) {
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: out-pointers are valid u64s.
        match unsafe { GetDiskFreeSpaceExW(&HSTRING::from(root), None, Some(&mut total), Some(&mut free)) } {
            Ok(()) => out.push(DiskInfo { root: root.to_string(), total_bytes: total, free_bytes: free }),
            Err(e) => tracing::debug!("disk {root} unavailable: {e}"), // e.g. empty card reader
        }
    }
    if out.is_empty() {
        errors.push("無法讀取磁碟空間".into());
    }
    out
}

pub fn free_space(path: &std::path::Path) -> Option<u64> {
    let mut free = 0u64;
    // SAFETY: the out-pointer is a valid u64; the path is a valid HSTRING.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(path.as_os_str()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// A mapped network drive (UNC paths are recognised by the caller).
pub fn is_remote_drive(path: &std::path::Path) -> bool {
    const DRIVE_REMOTE: u32 = 4;
    let Some(std::path::Component::Prefix(prefix)) = path.components().next() else { return false };
    let root = format!("{}\\", prefix.as_os_str().to_string_lossy());
    // SAFETY: the root is a valid HSTRING.
    unsafe { GetDriveTypeW(&HSTRING::from(root)) == DRIVE_REMOTE }
}
