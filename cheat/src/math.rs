use glam::{Vec2, Vec3};
use shared::Data;

pub fn angles_from_vector(forward: &Vec3) -> Vec2 {
    let yaw = forward.y.atan2(forward.x).to_degrees();
    let pitch = (-forward.z)
        .atan2(Vec2::new(forward.x, forward.y).length())
        .to_degrees();

    Vec2::new(pitch, yaw)
}

pub fn angles_to_fov(view_angles: &Vec2, aim_angles: &Vec2) -> f32 {
    let delta = view_angles - aim_angles;

    let pitch = (delta.x + 180.0).rem_euclid(360.0) - 180.0;
    let yaw = (delta.y + 180.0).rem_euclid(360.0) - 180.0;

    Vec2::new(pitch.abs(), yaw.abs()).length()
}

pub fn vec2_clamp(vec: &mut Vec2) {
    if vec.x > 89.0 && vec.x <= 180.0 {
        vec.x = 89.0;
    }
    if vec.x > 180.0 {
        vec.x -= 360.0;
    }
    if vec.x < -89.0 {
        vec.x = -89.0;
    }
    vec.y = (vec.y + 180.0).rem_euclid(360.0) - 180.0;
}

pub const CYLINDER_SAMPLES: usize = 64;

pub fn world_to_screen(position: &Vec3, data: &Data) -> Option<egui::Pos2> {
    let vm = &data.view_matrix;
    let mut screen_position = Vec2::new(
        vm.x_axis.x * position.x
            + vm.x_axis.y * position.y
            + vm.x_axis.z * position.z
            + vm.x_axis.w,
        vm.y_axis.x * position.x
            + vm.y_axis.y * position.y
            + vm.y_axis.z * position.z
            + vm.y_axis.w,
    );

    let w = vm.w_axis.x * position.x
        + vm.w_axis.y * position.y
        + vm.w_axis.z * position.z
        + vm.w_axis.w;

    if w < 0.0001 {
        return None;
    }

    screen_position /= w;

    let half_size = Vec2::new(data.window_size.x * 0.5, data.window_size.y * 0.5);

    screen_position.x = half_size.x + 0.5 * screen_position.x * data.window_size.x + 0.5;
    screen_position.y = half_size.y - 0.5 * screen_position.y * data.window_size.y + 0.5;

    if screen_position.x < 0.0
        || screen_position.x > data.window_size.x
        || screen_position.y < 0.0
        || screen_position.y > data.window_size.y
    {
        return None;
    }

    Some(egui::pos2(screen_position.x, screen_position.y))
}

pub fn project_line_segment(a: &Vec3, b: &Vec3, data: &Data) -> Option<[egui::Pos2; 2]> {
    const W_MIN: f32 = 0.001;
    let vm = &data.view_matrix;

    let clip_a = [
        vm.x_axis.x * a.x + vm.x_axis.y * a.y + vm.x_axis.z * a.z + vm.x_axis.w,
        vm.y_axis.x * a.x + vm.y_axis.y * a.y + vm.y_axis.z * a.z + vm.y_axis.w,
        vm.w_axis.x * a.x + vm.w_axis.y * a.y + vm.w_axis.z * a.z + vm.w_axis.w,
    ];
    let clip_b = [
        vm.x_axis.x * b.x + vm.x_axis.y * b.y + vm.x_axis.z * b.z + vm.x_axis.w,
        vm.y_axis.x * b.x + vm.y_axis.y * b.y + vm.y_axis.z * b.z + vm.y_axis.w,
        vm.w_axis.x * b.x + vm.w_axis.y * b.y + vm.w_axis.z * b.z + vm.w_axis.w,
    ];

    if clip_a[2] < W_MIN && clip_b[2] < W_MIN {
        return None;
    }

    let lerp_clip = |from: [f32; 3], to: [f32; 3]| -> [f32; 3] {
        let t = (W_MIN - from[2]) / (to[2] - from[2]);
        [
            from[0] + (to[0] - from[0]) * t,
            from[1] + (to[1] - from[1]) * t,
            W_MIN,
        ]
    };

    let ca = if clip_a[2] < W_MIN {
        lerp_clip(clip_a, clip_b)
    } else {
        clip_a
    };
    let cb = if clip_b[2] < W_MIN {
        lerp_clip(clip_b, clip_a)
    } else {
        clip_b
    };

    let half_size = Vec2::new(data.window_size.x * 0.5, data.window_size.y * 0.5);
    let to_screen = |clip: [f32; 3]| -> egui::Pos2 {
        let ndc_x = clip[0] / clip[2];
        let ndc_y = clip[1] / clip[2];
        egui::pos2(
            half_size.x + 0.5 * ndc_x * data.window_size.x + 0.5,
            half_size.y - 0.5 * ndc_y * data.window_size.y + 0.5,
        )
    };

    Some([to_screen(ca), to_screen(cb)])
}

pub fn world_to_screen_normalized(position: &Vec3, data: &Data) -> egui::Pos2 {
    let vm = &data.view_matrix;
    let mut screen_position = Vec2::new(
        vm.x_axis.x * position.x
            + vm.x_axis.y * position.y
            + vm.x_axis.z * position.z
            + vm.x_axis.w,
        vm.y_axis.x * position.x
            + vm.y_axis.y * position.y
            + vm.y_axis.z * position.z
            + vm.y_axis.w,
    );

    let w = vm.w_axis.x * position.x
        + vm.w_axis.y * position.y
        + vm.w_axis.z * position.z
        + vm.w_axis.w;

    if w > 0.0 {
        screen_position /= w;
    }

    let half_size = Vec2::new(data.window_size.x * 0.5, data.window_size.y * 0.5);

    screen_position.x = half_size.x + 0.5 * screen_position.x * data.window_size.x + 0.5;
    screen_position.y = half_size.y - 0.5 * screen_position.y * data.window_size.y + 0.5;

    egui::pos2(screen_position.x, screen_position.y)
}
fn weighted_average_component(
    history: &std::collections::VecDeque<Vec2>,
    component: impl Fn(&Vec2) -> f32,
) -> f32 {
    if history.is_empty() {
        return 0.0;
    }

    let (sum, weight_sum) = history
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(s, w), (i, v)| {
            let weight = 1.0 + i as f32 * 0.15;
            (s + component(v) * weight, w + weight)
        });
    sum / weight_sum
}

pub fn compute_max_acceleration_component(
    history: &std::collections::VecDeque<Vec2>,
    component: impl Fn(&Vec2) -> f32,
    multiplier: f32,
    range: (f32, f32),
    fallback: f32,
) -> f32 {
    if history.len() < 3 {
        return fallback;
    }

    (weighted_average_component(history, component) * multiplier).clamp(range.0, range.1)
}

pub fn soft_clamp_acceleration(accel: f32, max_accel: f32, decay_rate: f32) -> f32 {
    if accel.abs() <= max_accel {
        return accel;
    }

    let excess = accel.abs() - max_accel;
    accel.signum() * (max_accel + excess * (-excess * decay_rate).exp())
}

pub fn record_acceleration(
    history: &mut std::collections::VecDeque<Vec2>,
    value: Vec2,
    max_size: usize,
) {
    if value.x.abs() < 25.0 && value.y.abs() < 25.0 {
        history.push_front(value.abs());
        if history.len() > max_size {
            history.pop_back();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;

    fn test_data() -> Data {
        let mut data = Data::default();
        data.window_size = Vec2::new(1920.0, 1080.0);
        // Row-major view matrix: x_axis = X, y_axis = Y, w_axis = Z (maps z -> w)
        data.view_matrix = Mat4::from_cols_array(&[
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0,
        ]);
        data
    }

    #[test]
    fn project_line_segment_handles_front_clip_and_behind() {
        let data = test_data();

        // Both endpoints in front
        let seg = project_line_segment(&Vec3::new(0.0, 0.0, 2.0), &Vec3::new(1.0, 0.0, 2.0), &data);
        assert!(seg.is_some());

        // One endpoint behind camera (w < 0), one in front (w > 0) -> clipped to near plane
        let clipped =
            project_line_segment(&Vec3::new(0.0, 0.0, -5.0), &Vec3::new(0.0, 0.0, 5.0), &data);
        assert!(clipped.is_some());

        // Both endpoints behind camera -> None
        let behind =
            project_line_segment(&Vec3::new(0.0, 0.0, -5.0), &Vec3::new(1.0, 0.0, -2.0), &data);
        assert!(behind.is_none());
    }
}
