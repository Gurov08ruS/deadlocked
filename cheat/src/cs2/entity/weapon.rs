use shared::Weapon;

use crate::cs2::{CS2, entity::player::Player};

#[derive(Clone, Copy)]
pub struct WeaponEntity {
    entity: usize,
}

impl WeaponEntity {
    pub fn new(entity: usize) -> Self {
        Self { entity }
    }

    pub fn vdata(&self, cs2: &CS2) -> Option<WeaponVData> {
        let address: usize = cs2
            .process
            .read(self.entity + cs2.offsets.entity.subclass_vdata);
        if address == 0 {
            return None;
        }
        if let Some(cached) = cs2.vdata_cache.borrow().get(&address).copied() {
            return cached;
        }

        let offsets = &cs2.offsets.weapon_vdata;
        let mut data = WeaponVData {
            damage: 0,
            headshot_multiplier: 0.0,
            armor_ratio: 0.0,
            penetration: 0.0,
            range: 0.0,
            range_modifier: 0.0,
        };
        cs2.process.read_batch(&mut [
            (
                address + offsets.damage,
                bytemuck::bytes_of_mut(&mut data.damage),
            ),
            (
                address + offsets.headshot_multiplier,
                bytemuck::bytes_of_mut(&mut data.headshot_multiplier),
            ),
            (
                address + offsets.armor_ratio,
                bytemuck::bytes_of_mut(&mut data.armor_ratio),
            ),
            (
                address + offsets.penetration,
                bytemuck::bytes_of_mut(&mut data.penetration),
            ),
            (
                address + offsets.range,
                bytemuck::bytes_of_mut(&mut data.range),
            ),
            (
                address + offsets.range_modifier,
                bytemuck::bytes_of_mut(&mut data.range_modifier),
            ),
        ]);
        let result = data.is_valid().then_some(data);
        cs2.vdata_cache.borrow_mut().insert(address, result);
        result
    }

    pub fn grenade_state(&self, cs2: &CS2) -> GrenadeState {
        let throw_strength: f32 = cs2
            .process
            .read(self.entity + cs2.offsets.grenade.throw_strength);
        let pin_pulled = cs2
            .process
            .read::<u8>(self.entity + cs2.offsets.grenade.pin_pulled)
            != 0;
        let throw_time: f32 = cs2
            .process
            .read(self.entity + cs2.offsets.grenade.throw_time);
        let redraw = cs2
            .process
            .read::<u8>(self.entity + cs2.offsets.grenade.redraw)
            != 0;
        GrenadeState {
            throw_strength,
            pin_pulled,
            throw_time,
            redraw,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GrenadeState {
    pub throw_strength: f32,
    pub pin_pulled: bool,
    pub throw_time: f32,
    pub redraw: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct WeaponVData {
    pub damage: i32,
    pub headshot_multiplier: f32,
    pub armor_ratio: f32,
    pub penetration: f32,
    pub range: f32,
    pub range_modifier: f32,
}

impl WeaponVData {
    fn is_valid(&self) -> bool {
        self.damage > 0
            && self.headshot_multiplier.is_finite()
            && self.headshot_multiplier >= 0.0
            && self.armor_ratio.is_finite()
            && self.armor_ratio >= 0.0
            && self.penetration.is_finite()
            && self.penetration > 0.0
            && self.range.is_finite()
            && self.range > 0.0
            && self.range_modifier.is_finite()
            && self.range_modifier > 0.0
    }
}

pub fn weapon_from_handle(handle: i32, cs2: &CS2) -> Option<Weapon> {
    if handle == 0 {
        return None;
    }
    let index = handle as usize & 0xFFF;
    let entity = Player::get_client_entity(cs2, index)?;
    Some(weapon_from_entity(entity, cs2))
}

pub fn weapon_from_entity(entity: usize, cs2: &CS2) -> Weapon {
    let weapon_index: u16 = cs2.process.read(
        entity
            + cs2.offsets.weapon.attribute_manager
            + cs2.offsets.weapon.item
            + cs2.offsets.econ_item_view.item_definition_index,
    );
    Weapon::from_index(weapon_index)
}

pub fn weapon_clip_ammo(entity: usize, cs2: &CS2) -> i32 {
    cs2.process.read(entity + cs2.offsets.weapon.clip_primary)
}

pub fn weapon_reserve_ammo(entity: usize, cs2: &CS2) -> i32 {
    cs2.process.read(entity + cs2.offsets.weapon.reserve_ammo)
}
