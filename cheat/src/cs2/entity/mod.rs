use shared::{GrenadeInfo, Weapon};

use crate::{
    constants::cs2::class,
    cs2::{
        CS2,
        entity::{
            base_entity::BaseEntity, chicken::Chicken, inferno::Inferno, molotov::Molotov,
            planted_c4::PlantedC4, player::Player, smoke::Smoke, weapon::weapon_from_entity,
        },
    },
};

pub mod base_entity;
pub mod chicken;
pub mod inferno;
pub mod molotov;
pub mod planted_c4;
pub mod player;
pub mod player_hitbox_data;
pub mod smoke;
pub mod weapon;

pub enum Entity {
    Weapon { weapon: Weapon, entity: BaseEntity },
    Inferno(Inferno),
    Smoke(Smoke),
    Molotov(Molotov),
    Flashbang(BaseEntity, u32),
    HeGrenade(BaseEntity, u32),
    Decoy(BaseEntity, u32),
    Chicken(Chicken),
}

#[derive(Clone, Copy)]
pub enum DesignerNameKind {
    Inferno,
    Smoke,
    Molotov,
    Flashbang,
    HeGrenade,
    Decoy,
    Weapon,
    Ignore,
}

#[derive(Clone, Copy)]
pub enum CachedEntityKind {
    PlayerController,
    PlantedC4,
    Inferno,
    Smoke,
    Molotov,
    Flashbang,
    HeGrenade,
    Decoy,
    Chicken,
    Other,
}

pub fn grenade_info(
    entity: BaseEntity,
    handle: u32,
    name: &'static str,
    cs2: &CS2,
) -> GrenadeInfo {
    GrenadeInfo {
        entity: handle as usize,
        position: entity.position(cs2),
        name: name.to_owned(),
    }
}

impl CS2 {
    pub fn cache_entities(&mut self) {
        self.players.clear();
        self.dead_players.clear();
        self.entities.clear();
        self.planted_c4 = None;

        let Some(local_player) = Player::local_player(self) else {
            return;
        };

        self.weapon = local_player.weapon(self);

        const NUM_BUCKETS: usize = 64;
        let bucket_pointers = self
            .process
            .read_vec(self.offsets.interface.entity, 0x8 * NUM_BUCKETS);
        for bucket_index in 0..64 {
            let bucket_pointer =
                *bytemuck::from_bytes(&bucket_pointers[bucket_index * 8..(bucket_index + 1) * 8]);
            self.get_entities_in_bucket(bucket_index, bucket_pointer, &local_player);
        }
    }

    fn get_entities_in_bucket(
        &mut self,
        bucket_index: usize,
        bucket_ptr: usize,
        local_player: &Player,
    ) {
        if bucket_ptr == 0 || bucket_ptr >> 48 != 0 {
            return;
        }
        const IDENTITIES_PER_BUCKET: usize = 512;
        let bucket = self.process.read_vec(
            bucket_ptr,
            IDENTITIES_PER_BUCKET * self.offsets.entity_identity.size,
        );
        for index_in_bucket in 0..IDENTITIES_PER_BUCKET {
            let identity_offset = index_in_bucket * self.offsets.entity_identity.size;

            let entity: usize =
                *bytemuck::from_bytes(&bucket[identity_offset..identity_offset + 8]);
            if entity == 0 {
                continue;
            }

            let handle_start = identity_offset + 0x10;
            let handle: u32 = *bytemuck::from_bytes(&bucket[handle_start..handle_start + 4]);
            let handle_index = handle & 0x7FFF;
            let entity_index = (bucket_index * IDENTITIES_PER_BUCKET + index_in_bucket) as u32;
            if entity_index != handle_index {
                continue;
            }

            let vtable: usize = self.process.read(entity);
            let kind = if let Some(&cached) = self.vtable_cache.get(&vtable) {
                cached
            } else {
                let rtti: usize = self.process.read(vtable - 0x8);
                let name_ptr: usize = self.process.read(rtti + 0x8);
                let name = self.process.read_string(name_ptr);
                let kind = match name.as_str() {
                    class::PLAYER_CONTROLLER => CachedEntityKind::PlayerController,
                    class::PLANTED_C4 => CachedEntityKind::PlantedC4,
                    class::INFERNO => CachedEntityKind::Inferno,
                    class::SMOKE => CachedEntityKind::Smoke,
                    class::MOLOTOV => CachedEntityKind::Molotov,
                    class::FLASHBANG => CachedEntityKind::Flashbang,
                    class::HE_GRENADE => CachedEntityKind::HeGrenade,
                    class::DECOY => CachedEntityKind::Decoy,
                    class::CHICKEN => CachedEntityKind::Chicken,
                    _ => CachedEntityKind::Other,
                };
                self.vtable_cache.insert(vtable, kind);
                kind
            };

            match kind {
                CachedEntityKind::PlayerController => {
                    let Some(player) = Player::from_controller(entity, self) else {
                        continue;
                    };

                    if !player.is_valid(self) {
                        self.dead_players.push(player);
                        continue;
                    }

                    if player == *local_player {
                        self.target.local_pawn_index = (handle as u64 & 0x7FFF) - 1;
                    } else {
                        self.players.push(player);
                    }
                }
                CachedEntityKind::PlantedC4 => {
                    let planted_c4 = PlantedC4::new(entity);
                    if planted_c4.is_relevant(self) {
                        self.planted_c4 = Some(planted_c4)
                    }
                }
                CachedEntityKind::Inferno => {
                    self.entities
                        .push(Entity::Inferno(Inferno::new(entity, handle)));
                }
                CachedEntityKind::Smoke => {
                    self.entities
                        .push(Entity::Smoke(Smoke::new(entity, handle)));
                }
                CachedEntityKind::Molotov => {
                    self.entities
                        .push(Entity::Molotov(Molotov::new(entity, handle)));
                }
                CachedEntityKind::Flashbang => self
                    .entities
                    .push(Entity::Flashbang(BaseEntity::new(entity), handle)),
                CachedEntityKind::HeGrenade => self
                    .entities
                    .push(Entity::HeGrenade(BaseEntity::new(entity), handle)),
                CachedEntityKind::Decoy => self
                    .entities
                    .push(Entity::Decoy(BaseEntity::new(entity), handle)),
                CachedEntityKind::Chicken => {
                    self.entities.push(Entity::Chicken(Chicken::new(entity)))
                }
                CachedEntityKind::Other => {
                    let name_pointer: usize =
                        *bytemuck::from_bytes(&bucket[identity_offset + 0x20..identity_offset + 0x28]);
                    if name_pointer == 0 {
                        continue;
                    }

                    let designer_kind = if let Some(&cached) =
                        self.designer_name_cache.get(&name_pointer)
                    {
                        cached
                    } else {
                        let name = self.process.read_string(name_pointer);
                        let kind = match name.as_str() {
                            "inferno" => DesignerNameKind::Inferno,
                            "smokegrenade_projectile" => DesignerNameKind::Smoke,
                            "molotov_projectile" => DesignerNameKind::Molotov,
                            "flashbang_projectile" => DesignerNameKind::Flashbang,
                            "hegrenade_projectile" => DesignerNameKind::HeGrenade,
                            "decoy_projectile" => DesignerNameKind::Decoy,
                            _ if name.starts_with("weapon_") => DesignerNameKind::Weapon,
                            _ => DesignerNameKind::Ignore,
                        };
                        self.designer_name_cache.insert(name_pointer, kind);
                        kind
                    };

                    match designer_kind {
                        DesignerNameKind::Inferno => {
                            self.entities
                                .push(Entity::Inferno(Inferno::new(entity, handle)));
                        }
                        DesignerNameKind::Smoke => {
                            self.entities
                                .push(Entity::Smoke(Smoke::new(entity, handle)));
                        }
                        DesignerNameKind::Molotov => {
                            self.entities
                                .push(Entity::Molotov(Molotov::new(entity, handle)));
                        }
                        DesignerNameKind::Flashbang => {
                            self.entities
                                .push(Entity::Flashbang(BaseEntity::new(entity), handle));
                        }
                        DesignerNameKind::HeGrenade => {
                            self.entities
                                .push(Entity::HeGrenade(BaseEntity::new(entity), handle));
                        }
                        DesignerNameKind::Decoy => {
                            self.entities
                                .push(Entity::Decoy(BaseEntity::new(entity), handle));
                        }
                        DesignerNameKind::Weapon => {
                            if self.entity_has_owner(entity) {
                                continue;
                            }

                            let weapon = weapon_from_entity(entity, self);

                            self.entities.push(Entity::Weapon {
                                weapon,
                                entity: BaseEntity::new(entity),
                            });
                        }
                        DesignerNameKind::Ignore => {}
                    }
                }
            }
        }
    }
}
