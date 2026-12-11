//! Phase 0 spike: verify that every hardware fact the app needs can be read
//! on Windows without hard-coding any model. Anything that cannot be read is
//! reported as `null` plus an entry in `errors`, never a guessed value.

use serde::Serialize;
use std::collections::HashMap;
use windows::core::HSTRING;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDriveStringsW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Serialize, Default)]
struct Report {
    os: Option<OsInfo>,
    cpu: Option<CpuInfo>,
    memory: Option<MemoryInfo>,
    gpus: Vec<GpuInfo>,
    nvidia: Option<NvidiaInfo>,
    disks: Vec<DiskInfo>,
    errors: Vec<String>,
    elapsed_ms: u128,
}

#[derive(Serialize)]
struct OsInfo {
    caption: Option<String>,
    version: Option<String>,
    build: Option<String>,
    architecture: Option<String>,
}

#[derive(Serialize)]
struct CpuInfo {
    name: Option<String>,
    manufacturer: Option<String>,
    cores: Option<u32>,
    logical_processors: Option<u32>,
}

#[derive(Serialize)]
struct MemoryInfo {
    total_bytes: u64,
    available_bytes: u64,
}

#[derive(Serialize)]
struct GpuInfo {
    /// From DXGI.
    name: String,
    vendor: &'static str,
    vendor_id: u32,
    device_id: u32,
    luid: String,
    dedicated_video_memory: u64,
    shared_system_memory: u64,
    /// From WMI Win32_VideoController, matched by name.
    driver_version: Option<String>,
    driver_date: Option<String>,
}

#[derive(Serialize)]
struct NvidiaInfo {
    driver_version: Option<String>,
    /// CUDA version the driver supports (not an installed toolkit).
    cuda_driver_version: Option<String>,
    devices: Vec<NvidiaDevice>,
}

#[derive(Serialize)]
struct NvidiaDevice {
    index: u32,
    name: Option<String>,
    uuid: Option<String>,
    pci_bus_id: Option<String>,
    architecture: Option<String>,
    compute_capability: Option<String>,
    memory_total: Option<u64>,
    memory_used: Option<u64>,
    memory_free: Option<u64>,
}

#[derive(Serialize)]
struct DiskInfo {
    root: String,
    total_bytes: u64,
    free_bytes: u64,
}

fn vendor_name(id: u32) -> &'static str {
    match id {
        0x10DE => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x1414 => "Microsoft",
        0x5143 => "Qualcomm",
        _ => "其他",
    }
}

fn main() {
    let start = std::time::Instant::now();
    let mut r = Report::default();

    let wmi = match wmi::WMIConnection::new() {
        Ok(c) => Some(c),
        Err(e) => {
            r.errors.push(format!("wmi: {e}"));
            None
        }
    };

    if let Some(w) = &wmi {
        r.os = query_os(w, &mut r.errors);
        r.cpu = query_cpu(w, &mut r.errors);
    }
    r.memory = query_memory(&mut r.errors);

    let drivers = wmi.as_ref().map(|w| query_video_drivers(w, &mut r.errors)).unwrap_or_default();
    r.gpus = query_dxgi(&drivers, &mut r.errors);
    r.nvidia = query_nvml(&mut r.errors);
    r.disks = query_disks(&mut r.errors);

    r.elapsed_ms = start.elapsed().as_millis();
    println!("{}", serde_json::to_string_pretty(&r).unwrap());
}

type Row = HashMap<String, wmi::Variant>;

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
            errors.push(format!("wmi os: {e}"));
            None
        }
    }
}

fn query_cpu(w: &wmi::WMIConnection, errors: &mut Vec<String>) -> Option<CpuInfo> {
    match w.raw_query::<Row>("SELECT Name, Manufacturer, NumberOfCores, NumberOfLogicalProcessors FROM Win32_Processor") {
        Ok(rows) => rows.first().map(|row| CpuInfo {
            name: s(row, "Name"),
            manufacturer: s(row, "Manufacturer"),
            // Multi-socket systems: sum across processors.
            cores: Some(rows.iter().filter_map(|r| u(r, "NumberOfCores")).sum()),
            logical_processors: Some(rows.iter().filter_map(|r| u(r, "NumberOfLogicalProcessors")).sum()),
        }),
        Err(e) => {
            errors.push(format!("wmi cpu: {e}"));
            None
        }
    }
}

fn query_video_drivers(w: &wmi::WMIConnection, errors: &mut Vec<String>) -> Vec<(String, Option<String>, Option<String>)> {
    match w.raw_query::<Row>("SELECT Name, DriverVersion, DriverDate FROM Win32_VideoController") {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| Some((s(row, "Name")?, s(row, "DriverVersion"), s(row, "DriverDate"))))
            .collect(),
        Err(e) => {
            errors.push(format!("wmi video: {e}"));
            vec![]
        }
    }
}

fn query_memory(errors: &mut Vec<String>) -> Option<MemoryInfo> {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut m) } {
        Ok(()) => Some(MemoryInfo { total_bytes: m.ullTotalPhys, available_bytes: m.ullAvailPhys }),
        Err(e) => {
            errors.push(format!("GlobalMemoryStatusEx: {e}"));
            None
        }
    }
}

fn query_dxgi(drivers: &[(String, Option<String>, Option<String>)], errors: &mut Vec<String>) -> Vec<GpuInfo> {
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(e) => {
            errors.push(format!("dxgi factory: {e}"));
            return vec![];
        }
    };
    let mut out = vec![];
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let desc = match unsafe { adapter.GetDesc1() } {
            Ok(d) => d,
            Err(e) => {
                errors.push(format!("dxgi desc {i}: {e}"));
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
            vendor: vendor_name(desc.VendorId),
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
    // nvml.dll ships with the NVIDIA driver; absence just means no NVIDIA driver.
    let nvml = match nvml_wrapper::Nvml::init() {
        Ok(n) => n,
        Err(e) => {
            errors.push(format!("nvml init（無 NVIDIA 驅動時屬正常）: {e}"));
            return None;
        }
    };
    let cuda = nvml.sys_cuda_driver_version().ok().map(|v| {
        format!("{}.{}", nvml_wrapper::cuda_driver_version_major(v), nvml_wrapper::cuda_driver_version_minor(v))
    });
    let count = nvml.device_count().unwrap_or(0);
    let mut devices = vec![];
    for idx in 0..count {
        let d = match nvml.device_by_index(idx) {
            Ok(d) => d,
            Err(e) => {
                errors.push(format!("nvml device {idx}: {e}"));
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
    let mut buf = [0u16; 256];
    let n = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    let mut out = vec![];
    for root in String::from_utf16_lossy(&buf[..n]).split('\0').filter(|s| !s.is_empty()) {
        let (mut free, mut total) = (0u64, 0u64);
        match unsafe { GetDiskFreeSpaceExW(&HSTRING::from(root), None, Some(&mut total), Some(&mut free)) } {
            Ok(()) => out.push(DiskInfo { root: root.to_string(), total_bytes: total, free_bytes: free }),
            Err(e) => errors.push(format!("disk {root}: {e}")),
        }
    }
    out
}
