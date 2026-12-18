use glam::{Vec2, Vec3};
use shared::{GrenadePrediction, Weapon};

use crate::{
    config::Config,
    constants::cs2,
    cs2::{CS2, entity::player::Player},
    parser::bvh::Bvh,
};

const TICK_INTERVAL: f32 = 1.0 / 64.0;
const GRENADE_GRAVITY: f32 = 800.0 * 0.4;
const BOUNCE_ELASTICITY: f32 = 0.45;
const STOP_SPEED_SQ: f32 = 400.0;

pub fn simulate_grenade_trajectory(
    bvh: &Bvh,
    eye_position: Vec3,
    view_angles: Vec2,
    player_velocity: Vec3,
    throw_strength: f32,
    weapon: &Weapon,
) -> GrenadePrediction {
    let mut pitch = view_angles.x;
    if pitch > 90.0 {
        pitch -= 360.0;
    } else if pitch < -90.0 {
        pitch += 360.0;
    }
    pitch -= (90.0 - pitch.abs()) * 10.0 / 90.0;

    let pitch_rad = pitch.to_radians();
    let yaw_rad = view_angles.y.to_radians();
    let forward = Vec3::new(
        pitch_rad.cos() * yaw_rad.cos(),
        pitch_rad.cos() * yaw_rad.sin(),
        -pitch_rad.sin(),
    )
    .normalize();

    let mut origin = eye_position;
    origin.z += throw_strength * 12.0 - 12.0;
    let throw_end = origin + forward * 16.0;
    let mut pos = match bvh.trace_ray(origin, throw_end) {
        Some(hit) => hit.position + hit.normal * 2.0,
        None => throw_end,
    };

    let speed = (750.0_f32 * 0.9).min(750.0) * (throw_strength * 0.7 + 0.3);
    let mut vel = forward * speed + player_velocity * 1.25;

    let max_time = match weapon {
        Weapon::Flashbang | Weapon::HE => 1.5,
        Weapon::Molotov | Weapon::Incendiary => 2.0,
        _ => 3.5,
    };
    let max_steps = (max_time / TICK_INTERVAL) as usize;

    let mut points = Vec::with_capacity(max_steps / 2 + 4);
    let mut bounces = Vec::new();
    points.push(pos);

    for step in 0..max_steps {
        let next_vel_z = vel.z - GRENADE_GRAVITY * TICK_INTERVAL;
        let delta = Vec3::new(
            vel.x * TICK_INTERVAL,
            vel.y * TICK_INTERVAL,
            (vel.z + next_vel_z) * 0.5 * TICK_INTERVAL,
        );
        vel.z = next_vel_z;

        if let Some(hit) = bvh.trace_ray(pos, pos + delta) {
            pos = hit.position + hit.normal * 2.0;
            bounces.push(pos);
            points.push(pos);

            if matches!(weapon, Weapon::Molotov | Weapon::Incendiary) && hit.normal.z > 0.7 {
                break;
            }

            vel = (vel - hit.normal * (vel.dot(hit.normal) * 2.0)) * BOUNCE_ELASTICITY;
            if vel.length_squared() < STOP_SPEED_SQ && hit.normal.z > 0.7 {
                break;
            }
        } else {
            pos += delta;
            if step % 2 == 0 {
                points.push(pos);
            }
        }
    }

    if points.last().copied() != Some(pos) {
        points.push(pos);
    }

    GrenadePrediction {
        weapon: weapon.clone(),
        points,
        bounces,
        end: pos,
    }
}

impl CS2 {
    pub fn predict_grenade(
        &self,
        config: &Config,
        local_player: &Player,
        weapon: &Weapon,
    ) -> Option<GrenadePrediction> {
        if !config.hud.grenade_trails.enabled
            || !config.hud.grenade_trails.prediction
            || !cs2::GRENADES.contains(weapon)
        {
            return None;
        }

        let bvh = self.bvh.as_ref()?;
        let state = local_player.weapon_entity(self)?.grenade_state(self);
        if state.throw_time > 0.0 || state.redraw {
            return None;
        }
        let throw_strength =
            if !state.pin_pulled && (!state.throw_strength.is_finite() || state.throw_strength <= 0.0)
            {
                1.0
            } else if state.throw_strength.is_finite() {
                state.throw_strength.clamp(0.0, 1.0)
            } else {
                1.0
            };

        let eye_position = local_player.eye_position(self);
        let view_angles = local_player.view_angles(self);
        let player_velocity = local_player.velocity(self);

        Some(simulate_grenade_trajectory(
            bvh,
            eye_position,
            view_angles,
            player_velocity,
            throw_strength,
            weapon,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::bvh::{SurfaceMaterial, Triangle};

    fn floor_bvh(z: f32) -> Bvh {
        let mut bvh = Bvh::new();
        let triangles = vec![
            Triangle::new(
                Vec3::new(-2000.0, -2000.0, z),
                Vec3::new(2000.0, -2000.0, z),
                Vec3::new(2000.0, 2000.0, z),
                0,
                0,
            ),
            Triangle::new(
                Vec3::new(-2000.0, -2000.0, z),
                Vec3::new(2000.0, 2000.0, z),
                Vec3::new(-2000.0, 2000.0, z),
                0,
                0,
            ),
        ];
        bvh.set(triangles, vec![SurfaceMaterial::default()]);
        bvh.build();
        bvh
    }

    #[test]
    fn smoke_trajectory_bounces_on_floor() {
        let bvh = floor_bvh(0.0);
        let pred = simulate_grenade_trajectory(
            &bvh,
            Vec3::new(0.0, 0.0, 64.0),
            Vec2::new(10.0, 0.0),
            Vec3::ZERO,
            1.0,
            &Weapon::Smoke,
        );
        assert!(pred.points.len() > 2);
        assert!(!pred.bounces.is_empty());
        assert!(pred.end.z >= 0.0);
    }

    #[test]
    fn molotov_stops_on_floor_impact() {
        let bvh = floor_bvh(0.0);
        let pred = simulate_grenade_trajectory(
            &bvh,
            Vec3::new(0.0, 0.0, 64.0),
            Vec2::new(20.0, 0.0),
            Vec3::ZERO,
            1.0,
            &Weapon::Molotov,
        );
        assert_eq!(pred.bounces.len(), 1);
        assert!((pred.end - pred.bounces[0]).length() < 1e-3);
    }
}
