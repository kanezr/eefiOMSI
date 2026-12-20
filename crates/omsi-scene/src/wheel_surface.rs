//! What each wheel of the player's bus rolls on, told to its scripts as Omsi.exe does
//! (`Axle_SurfaceID_<axle>_L/_R`: the `[surface]` id of the road's or the ground's texture
//! under the wheel, see `World::surface_under`), and to the body's dirt (`host.offroad`).

/// How much a wheel on a `[surface]` throws up of the ground (0 a road): dirt (mud when
/// wet) the whole, grass 0.6, gravel 0.4 - the ids 3, 4 and 5.
pub fn offroad_of(surface: u8) -> f32 {
    match surface {
        3 => 1.0,
        4 => 0.6,
        5 => 0.4,
        _ => 0.0,
    }
}

/// Set the bus's `Axle_SurfaceID_` variables for this frame.
pub fn tell_scripts(w: &crate::World, v: &mut omsi_sim::VehicleInstance) {
    const MAX_WHEELS: usize = 32;
    let Some(rb) = v.rigid.as_ref() else { return };
    let rot = v.body_rotation();
    let mut offroad = 0.0f32;
    let mut count = 0usize;
    let mut wheels = [(0usize, "R", glam::Vec3::ZERO, false, 0.0f64, 0.0f32); MAX_WHEELS];
    let wheel_count = rb.wheels.len().min(MAX_WHEELS);
    for (k, wh) in rb.wheels.iter().take(wheel_count).enumerate() {
        wheels[k] = (
            rb.wheel_axle.get(k).copied().unwrap_or(0),
            if wh.attach.x < 0.0 { "L" } else { "R" },
            wh.attach,
            wh.ground_seen,
            wh.ground_z,
            wh.radius,
        );
    }
    for &(axle, side, attach, ground_seen, ground_z, radius) in wheels.iter().take(wheel_count) {
        let hub = v.position + rot.transform_vector3(attach).as_dvec3();
        let contact = glam::DVec3::new(
            hub.x,
            hub.y,
            if ground_seen { ground_z } else { hub.z - radius as f64 },
        );
        let id = w.surface_under(contact).unwrap_or(0);
        offroad += offroad_of(id);
        count += 1;
        v.set_wheel_surface(axle, side, id as f32);
    }
    if count != 0 {
        v.host.offroad = offroad / count as f32;
    }
}

#[cfg(test)]
mod tests {
    /// Only the ground off the road soils the bus: dirt most, gravel least.
    #[test]
    fn the_ground_off_the_road_soils_the_bus() {
        assert_eq!([0, 1, 2, 6].map(super::offroad_of), [0.0; 4]);
        assert!(super::offroad_of(3) > super::offroad_of(4) && super::offroad_of(4) > super::offroad_of(5) && super::offroad_of(5) > 0.0);
    }
}
