// A separately published, standard WebAssembly Rust vehicle component.
#![no_std]

use core::sync::atomic::{AtomicU32, Ordering};

#[used]
#[unsafe(link_section = "ai.veoveo.vehicle")]
static MODEL: [u8; include_bytes!("model.json").len()] = *include_bytes!("model.json");

static TRACTION_GAIN: AtomicU32 = AtomicU32::new(24.0_f32.to_bits());

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_abi_version() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_half_extent_m(axis: i32) -> f32 {
    match axis {
        0 => 0.34,
        1 => 0.22,
        2 => 0.60,
        _ => f32::NAN,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_mass_kg() -> f32 {
    12.0
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_set_property(slot: i32, value: f32) -> i32 {
    if slot == 1 && (10.0..=60.0).contains(&value) {
        TRACTION_GAIN.store(value.to_bits(), Ordering::Relaxed);
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_property(slot: i32) -> f32 {
    match slot {
        1 => f32::from_bits(TRACTION_GAIN.load(Ordering::Relaxed)),
        2 => vehicle_mass_kg(),
        _ => f32::NAN,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_traction_n(
    _tick: i32,
    _dt_s: f32,
    distance_m: f32,
    forward_mps: f32,
    cruise_mps: f32,
) -> f32 {
    let desired_mps = ((distance_m - 0.27) * 1.8).clamp(0.0, cruise_mps);
    let gain = vehicle_property(1);
    ((desired_mps - forward_mps) * gain).clamp(-75.0, 75.0)
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_yaw_torque_nm(
    _tick: i32,
    _dt_s: f32,
    heading_error_rad: f32,
    yaw_rad_s: f32,
) -> f32 {
    (12.0 * heading_error_rad - 3.0 * yaw_rad_s).clamp(-12.0, 12.0)
}
