use glam::Vec3;

use crate::cs2::CS2;

#[derive(Clone, Copy, Debug, Default)]
pub struct NetworkVelocityVector {
    x: f32,
    y: f32,
    z: f32,
}

impl NetworkVelocityVector {
    pub fn read(cs2: &CS2, address: usize) -> Self {
        let offsets = &cs2.offsets.network_velocity;
        // x = +0x10, y = +0x18, z = +0x20 (5 floats = 20 bytes)
        let mut buf = [0.0f32; 5];
        cs2.process.read_slice(address + offsets.x, &mut buf);
        let y_idx = ((offsets.y - offsets.x) / 4).min(4);
        let z_idx = ((offsets.z - offsets.x) / 4).min(4);
        Self {
            x: buf[0],
            y: buf[y_idx],
            z: buf[z_idx],
        }
    }

    pub fn to_vec(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }
}
