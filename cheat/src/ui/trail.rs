use std::time::{Duration, Instant};

use egui::Color32;
use glam::Vec3;

pub struct Trail {
    pub trail: Vec<Vec3>,
    pub color: Color32,
    pub last_update: Instant,
}

impl Trail {
    pub const MAX_AGE: Duration = Duration::from_secs(2);
}
