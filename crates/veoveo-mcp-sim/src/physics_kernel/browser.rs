//! Share the existing Bevy render device and queue with Nexus.
use super::WORKGROUP_STORAGE_BYTES;
use anyhow::{Result, ensure};
use bevy::render::{
    renderer::{RenderAdapter, RenderDevice, RenderInstance, RenderQueue},
    settings::{WgpuSettings, WgpuSettingsPriority},
};
use khal::backend::{GpuBackend, WebGpu};

/// Apply before Bevy creates the device, on an executing page.
pub fn settings() -> WgpuSettings {
    let mut settings = WgpuSettings {
        priority: WgpuSettingsPriority::Functionality,
        ..Default::default()
    };
    settings.limits.max_compute_workgroup_storage_size = WORKGROUP_STORAGE_BYTES;
    settings
}

/// Open Nexus on the render app's already initialized WebGPU handles.
pub fn backend(
    instance: &RenderInstance,
    adapter: &RenderAdapter,
    device: &RenderDevice,
    queue: &RenderQueue,
) -> Result<GpuBackend> {
    let raw = device.wgpu_device();
    let limits = raw.limits();
    ensure!(
        adapter.get_info().backend == wgpu::Backend::BrowserWebGpu
            && limits.max_compute_workgroup_storage_size >= WORKGROUP_STORAGE_BYTES
            && limits.max_storage_buffers_per_shader_stage >= 8,
        "this browser's WebGPU device does not meet the Nexus solver limits"
    );
    Ok(GpuBackend::WebGpu(WebGpu::from_device(
        (**instance).clone(),
        (**adapter).clone(),
        raw.clone(),
        (**queue).clone(),
    )))
}
