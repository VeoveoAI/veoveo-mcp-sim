//! Local four-wheel skid-steer controller for the measured delivery route.
#![no_std]

use core::sync::atomic::{AtomicU32, Ordering};

#[used]
#[unsafe(link_section = "ai.veoveo.vehicle")]
static MODEL: [u8; include_bytes!("model.json").len()] = *include_bytes!("model.json");
#[used]
#[unsafe(link_section = "ai.veoveo.vehicle.urdf")]
static URDF: [u8; include_bytes!("husky.urdf").len()] = *include_bytes!("husky.urdf");

static OBSERVED: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static TARGETS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static STEERING: AtomicU32 = AtomicU32::new(2.5_f32.to_bits());
static POWER: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
const WHEEL_RADIUS_M: f32 = 0.1651;
const HALF_TRACK_M: f32 = 0.2775;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_abi_version() -> i32 {
    2
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_set_property(slot: i32, value: f32) -> i32 {
    let property = match slot {
        1 if (1.0..=4.0).contains(&value) => &STEERING,
        2 if (0.0..=1.0).contains(&value) => &POWER,
        _ => return 0,
    };
    property.store(value.to_bits(), Ordering::Relaxed);
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_property(slot: i32) -> f32 {
    let property = match slot {
        1 => &STEERING,
        2 => &POWER,
        _ => return f32::NAN,
    };
    f32::from_bits(property.load(Ordering::Relaxed))
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_set_observation(slot: i32, value: f32) -> i32 {
    let Some(input) = OBSERVED.get(slot.wrapping_sub(1) as usize) else {
        return 0;
    };
    input.store(value.to_bits(), Ordering::Relaxed);
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_step(_tick: i32, _dt_s: f32) -> i32 {
    let [distance, cruise, heading] =
        core::array::from_fn(|slot| f32::from_bits(OBSERVED[slot].load(Ordering::Relaxed)));
    let (forward, yaw) = if distance > 0.38 {
        let speed = ((distance - 0.32) * 1.8).clamp(0.0, cruise);
        let heading_scale = (1.0 - heading.abs() / 1.5).clamp(0.05, 1.0);
        let yaw = (vehicle_property(1) * heading).clamp(-2.5, 2.5);
        (speed * heading_scale, yaw)
    } else {
        (0.0, 0.0)
    };
    let offset = yaw * HALF_TRACK_M;
    for (velocity, target) in [forward - offset, forward + offset]
        .into_iter()
        .zip(&TARGETS)
    {
        let speed = (velocity / WHEEL_RADIUS_M).clamp(-15.0, 15.0) * vehicle_property(2);
        target.store(speed.to_bits(), Ordering::Relaxed);
    }
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_motor_target_rad_s(slot: i32) -> f32 {
    let target = match slot {
        1 | 2 => &TARGETS[0],
        3 | 4 => &TARGETS[1],
        _ => return f32::NAN,
    };
    f32::from_bits(target.load(Ordering::Relaxed))
}
