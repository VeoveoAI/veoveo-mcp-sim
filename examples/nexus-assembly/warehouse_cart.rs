//! A separately built Rust controller for the authored warehouse cart and trailer.
#![no_std]

use core::sync::atomic::{AtomicU32, Ordering};

#[used]
#[unsafe(link_section = "ai.veoveo.vehicle")]
static MODEL: [u8; include_bytes!("model.json").len()] = *include_bytes!("model.json");

#[used]
#[unsafe(link_section = "ai.veoveo.vehicle.urdf")]
static ASSEMBLY: [u8; include_bytes!("cart.urdf").len()] = *include_bytes!("cart.urdf");

static OBSERVED: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
static TARGETS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static STEERING_GAIN: AtomicU32 = AtomicU32::new(2.5_f32.to_bits());
static DRIVE_SCALE: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static STEERING_TRIM: AtomicU32 = AtomicU32::new(0);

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
        1 if (1.0..=4.0).contains(&value) => &STEERING_GAIN,
        2 if (0.0..=1.0).contains(&value) => &DRIVE_SCALE,
        _ => return 0,
    };
    property.store(value.to_bits(), Ordering::Relaxed);
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_property(slot: i32) -> f32 {
    let property = match slot {
        1 => &STEERING_GAIN,
        2 => &DRIVE_SCALE,
        _ => return f32::NAN,
    };
    f32::from_bits(property.load(Ordering::Relaxed))
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_set_observation(slot: i32, value: f32) -> i32 {
    if let Some(input) = OBSERVED.get(slot.wrapping_sub(1) as usize) {
        input.store(value.to_bits(), Ordering::Relaxed);
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_step(_tick: i32, dt_s: f32) -> i32 {
    let [distance, cruise, heading, hitch, _, _] =
        core::array::from_fn(|index| f32::from_bits(OBSERVED[index].load(Ordering::Relaxed)));
    let old_trim = f32::from_bits(STEERING_TRIM.load(Ordering::Relaxed));
    let (turning, trim) = if distance > 0.42 {
        let trim = (old_trim + 1.8 * heading * dt_s).clamp(-2.0, 2.0);
        (
            (heading * vehicle_property(1) + trim).clamp(-3.5, 3.5),
            trim,
        )
    } else {
        (0.0, 0.0)
    };
    STEERING_TRIM.store(trim.to_bits(), Ordering::Relaxed);
    let turn_scale = (1.0 - heading.abs() / 1.5).clamp(0.20, 1.0);
    let hitch_scale = (1.0 - 0.25 * hitch.abs()).clamp(0.70, 1.0);
    let approach = ((distance - 0.26) * 1.1).clamp(0.0, cruise * 0.80);
    let cruise_rad_s = approach * turn_scale * hitch_scale / 0.16;
    // The calibrated ground assembly turns toward positive yaw when the
    // right wheel rotates faster than the left.
    for (value, target) in [cruise_rad_s - turning, cruise_rad_s + turning]
        .into_iter()
        .zip(&TARGETS)
    {
        let rate = value.clamp(-12.0, 12.0) * vehicle_property(2);
        target.store(rate.to_bits(), Ordering::Relaxed);
    }
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn vehicle_motor_target_rad_s(slot: i32) -> f32 {
    TARGETS
        .get(slot.wrapping_sub(1) as usize)
        .map_or(f32::NAN, |target| {
            f32::from_bits(target.load(Ordering::Relaxed))
        })
}
