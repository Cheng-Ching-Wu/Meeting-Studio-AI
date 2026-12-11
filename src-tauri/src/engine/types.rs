//! Wire types shared with the Python engine (engine/src/meeting_engine) and
//! the frontend (src/types/backend.ts). See docs/IPC_PROTOCOL.md.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Incompatible engines are refused instead of half-working.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub engine_version: String,
    pub protocol_version: u32,
    pub python: String,
    pub executable: String,
    pub packages: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum EngineState {
    /// No runtime found on disk; the user has to install or repair it.
    NotInstalled { message: String },
    Stopped,
    Starting,
    Ready { info: EngineInfo },
    Failed { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatmulCheck {
    pub ok: bool,
    #[serde(default)]
    pub max_abs_error: Option<f64>,
    #[serde(default)]
    pub elapsed_ms: Option<f64>,
    #[serde(default)]
    pub dtype: Option<String>,
    /// Exception type name when the check could not run.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorchProbe {
    pub version: String,
    pub cuda_build: Option<String>,
    pub cudnn: Option<i64>,
    pub cuda_available: bool,
    pub arch_list: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CudaDeviceProbe {
    pub index: u32,
    pub name: String,
    pub uuid: Option<String>,
    pub compute_capability: String,
    pub total_memory: u64,
    #[serde(default)]
    pub free_memory: Option<u64>,
    pub binary_compatible: bool,
    pub matmul: MatmulCheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuProbe {
    pub threads: u32,
    pub matmul: MatmulCheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ct2Probe {
    pub version: Option<String>,
    #[serde(default)]
    pub cuda_device_count: Option<u32>,
    #[serde(default)]
    pub cpu_compute_types: Vec<String>,
    #[serde(default)]
    pub cuda_compute_types: Vec<Vec<String>>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeTimings {
    pub import_torch_ms: u64,
    pub total_ms: u64,
}

/// Measured inference capability of this machine. Facts only: what to
/// recommend from them is decided elsewhere.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub torch: TorchProbe,
    pub cuda_devices: Vec<CudaDeviceProbe>,
    pub cpu: CpuProbe,
    pub ctranslate2: Ct2Probe,
    pub timings: ProbeTimings,
    /// Filled in by the app, not the engine.
    #[serde(default)]
    pub probed_at: Option<String>,
}
