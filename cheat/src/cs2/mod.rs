use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use glam::{IVec2, Mat4, Vec2, Vec3};
use shared::{Bones, Data, EntityInfo, PlayerData, Weapon, WeaponInfo};

use crate::{
    config::{
        Config,
        aim::{AimbotConfig, KeyMode, RcsConfig, TriggerbotConfig},
    },
    constants::cs2,
    cs2::{
        entity::{
            CachedEntityKind, Entity, grenade_info,
            planted_c4::PlantedC4,
            player::Player,
            weapon::{weapon_clip_ammo, weapon_reserve_ammo},
        },
        features::{
            aimbot::Aimbot, esp_toggle::EspToggle, grenade_align::GrenadeAlign, rcs::Recoil,
            triggerbot::Triggerbot,
        },
        input::Input,
        key_codes::KeyCode,
        offsets::Offsets,
        target::Target,
    },
    math::{angles_from_vector, vec2_clamp},
    os::{mouse::Mouse, process::Process},
    parser::{bvh::Bvh, load_map, read_map, save_map},
    ui::grenades::GrenadeList,
};

pub mod bvh;
pub mod class;
pub mod entity;
mod features;
mod input;
pub mod key_codes;
mod offsets;
mod schema;
mod target;

pub struct CS2 {
    is_valid: bool,
    process: Process,
    offsets: Offsets,
    input: Input,
    bvh: Option<Bvh>,
    current_bvh: String,
    target: Target,
    players: Vec<Player>,
    dead_players: Vec<Player>,
    entities: Vec<Entity>,
    vtable_cache: HashMap<usize, CachedEntityKind>,
    recoil: Recoil,
    aim: Aimbot,
    trigger: Triggerbot,
    esp: EspToggle,
    grenade_align: GrenadeAlign,
    grenades: GrenadeList,
    weapon: Weapon,
    planted_c4: Option<PlantedC4>,
    last_cache: Instant,
    last_bvh_check: Instant,
    previous_hits: Option<i32>,
    previous_kills: Option<i32>,
    hit_sequence: u64,
    kill_sequence: u64,
}

impl CS2 {
    pub fn set_grenades(&mut self, grenades: GrenadeList) {
        self.grenades = grenades;
    }

    pub fn is_valid(&self) -> bool {
        self.is_valid && self.process.is_valid()
    }

    pub fn setup(&mut self) {
        let Some(process) = Process::open(cs2::PROCESS_NAME) else {
            self.is_valid = false;
            return;
        };
        utils::info!("process found, pid: {}", process.pid);
        self.process = process;

        self.offsets = match self.find_offsets() {
            Some(offsets) => offsets,
            None => {
                self.process = Process::new(-1);
                self.is_valid = false;
                return;
            }
        };
        utils::info!("offsets found");

        self.vtable_cache.clear();
        self.is_valid = true;
    }

    pub fn run(&mut self, config: &Config, mouse: &mut Mouse) {
        if !self.process.is_valid() {
            self.is_valid = false;
            utils::debug!("process is no longer valid");
            return;
        }

        self.input.update(&self.process, &self.offsets);

        if self.last_cache.elapsed() > Duration::from_millis(50) {
            self.cache_entities();
            self.last_cache = Instant::now();
        }
        if self.last_bvh_check.elapsed() > Duration::from_millis(200) {
            self.check_bvh();
            self.last_bvh_check = Instant::now();
        }

        for entity in &self.entities {
            if let Entity::Smoke(smoke) = entity {
                if config.misc.no_smoke {
                    smoke.disable(self);
                }

                if config.misc.change_smoke_color {
                    smoke.color(self, &config.misc.smoke_color);
                }
            }
        }

        self.no_flash(config);
        self.fov_changer(config);

        self.esp_toggle(config);

        self.triggerbot(config, mouse);

        self.triggerbot_shoot(mouse);

        self.find_target(config);

        if !self.aimbot(config, mouse) {
            self.rcs(config, mouse);
        }

        self.grenade_align(config, mouse);
    }

    pub fn data(&mut self, config: &Config, data: &mut Data) {
        data.players.clear();
        data.friendlies.clear();
        data.spectators.clear();
        data.entities.clear();
        data.map_build_date.clear();
        data.bvh_available = false;
        data.grenade_prediction = None;

        let sdl_window: usize = self.process.read(self.offsets.direct.sdl_window);
        data.window_focused = sdl_window != 0;
        if sdl_window == 0 {
            data.window_position = Vec2::ZERO;
            data.window_size = Vec2::ONE;
        } else {
            data.window_position = self.process.read::<IVec2>(sdl_window + 0x18).as_vec2();
            data.window_size = self
                .process
                .read::<IVec2>(sdl_window + 0x18 + 0x08)
                .as_vec2();
        }

        let Some(local_player) = Player::local_player(self) else {
            self.previous_hits = None;
            self.previous_kills = None;
            data.weapon = Weapon::default();
            data.in_game = false;
            data.hit_sequence = self.hit_sequence;
            data.kill_sequence = self.kill_sequence;
            return;
        };
        let spectator_target = local_player.spectator_target(self);
        if spectator_target.is_none()
            && (!local_player.team(self).is_playing() || local_player.health(self) <= 0)
        {
            self.previous_hits = None;
            self.previous_kills = None;
            data.weapon = Weapon::default();
            data.in_game = false;
            data.esp_active = false;
            data.hit_sequence = self.hit_sequence;
            data.kill_sequence = self.kill_sequence;
            return;
        }
        let observer = spectator_target.as_ref().unwrap_or(&local_player);
        let local_team = observer.team(self);

        let current_hits = local_player.total_hits(self);
        let current_kills = local_player.round_kills(self);
        Self::update_counter(
            &mut self.previous_hits,
            current_hits,
            &mut self.hit_sequence,
        );
        Self::update_counter(
            &mut self.previous_kills,
            current_kills,
            &mut self.kill_sequence,
        );
        data.hit_sequence = self.hit_sequence;
        data.kill_sequence = self.kill_sequence;
        let is_ffa = self.is_ffa();
        let active_pawn = observer.pawn;
        let observer_eye = observer.eye_position(self);
        let need_full_skeleton = config.player.draw_model != crate::config::player::DrawMode::None;

        for player in &self.players {
            if spectator_target.is_some() && player.pawn == active_pawn {
                continue;
            }

            let (bones, skeleton, visible) =
                player.skeleton_and_bones_with_visibility(self, observer_eye, need_full_skeleton);
            let player_data = PlayerData {
                steam_id: player.steam_id(self),
                money: player.money(self),
                team: player.team(self),
                health: player.health(self),
                max_health: player.max_health(self),
                armor: player.armor(self),
                position: player.position(self),
                head: bones.get(&Bones::Head).copied().unwrap_or_default(),
                name: player.name(self),
                model_name: player.model_name(self),
                weapon: player.weapon(self),
                ammo: (player.clip_ammo(self), player.reserve_ammo(self)),
                bones,
                skeleton,
                has_defuser: player.has_defuser(self),
                has_helmet: player.has_helmet(self),
                has_bomb: player.has_bomb(self),
                visible,
                color: player.color(self),
                rotation: player.rotation(self),
                sound: player.is_making_sound(self),
                collision_mins: player.collision_bounds(self).0,
                collision_maxs: player.collision_bounds(self).1,
                collision_transform: player.collision_transform(self),
            };

            if !is_ffa && player.team(self) == local_team {
                data.friendlies.push(player_data);
            } else {
                data.players.push(player_data);
            }
        }

        for player in &self.dead_players {
            if let Some(target) = player.spectator_target(self)
                && target.pawn == active_pawn
            {
                data.spectators.push(player.name(self));
            }
        }

        data.local_player = PlayerData {
            steam_id: local_player.steam_id(self),
            money: local_player.money(self),
            team: local_team,
            health: local_player.health(self),
            max_health: local_player.max_health(self),
            armor: local_player.armor(self),
            position: observer.position(self),
            head: local_player.bone_position(self, Bones::Head.u64()),
            name: local_player.name(self),
            model_name: local_player.model_name(self),
            weapon: local_player.weapon(self),
            ammo: (
                local_player.clip_ammo(self),
                local_player.reserve_ammo(self),
            ),
            bones: std::collections::HashMap::new(),
            skeleton: Vec::new(),
            has_defuser: local_player.has_defuser(self),
            has_helmet: local_player.has_helmet(self),
            has_bomb: local_player.has_bomb(self),
            visible: true,
            color: local_player.color(self),
            rotation: local_player.rotation(self),
            sound: None,
            collision_mins: local_player.collision_bounds(self).0,
            collision_maxs: local_player.collision_bounds(self).1,
            collision_transform: local_player.collision_transform(self),
        };

        data.entities.clear();
        for entity in &self.entities {
            let info = match entity {
                Entity::Weapon { weapon, entity } => EntityInfo::Weapon(WeaponInfo {
                    weapon: weapon.clone(),
                    position: Player::entity(**entity).position(self),
                    ammo: (
                        weapon_clip_ammo(**entity, self),
                        weapon_reserve_ammo(**entity, self),
                    ),
                }),
                Entity::Inferno(inferno) => {
                    let info = inferno.info(self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Inferno(info)
                }
                Entity::Smoke(smoke) => {
                    let info = smoke.info(self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Smoke(info)
                }
                Entity::Molotov(molotov) => {
                    let info = molotov.info(self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Molotov(info)
                }
                Entity::Flashbang(entity, handle) => {
                    let info = grenade_info(*entity, *handle, "Flashbang", self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Flashbang(info)
                }
                Entity::HeGrenade(entity, handle) => {
                    let info = grenade_info(*entity, *handle, "HE Grenade", self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::HeGrenade(info)
                }
                Entity::Decoy(entity, handle) => {
                    let info = grenade_info(*entity, *handle, "Decoy", self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Decoy(info)
                }
                Entity::Chicken(chicken) => EntityInfo::Chicken(chicken.info(self)),
            };
            data.entities.push(info);
        }

        data.weapon = local_player.weapon(self);
        data.grenade_prediction = if spectator_target.is_none() {
            self.predict_grenade(config, &local_player, &data.weapon)
        } else {
            None
        };
        data.in_game = true;
        data.is_ffa = is_ffa;
        data.map_name = self.current_map();
        data.map_build_date = self.process.read_string(self.offsets.direct.build_date);
        data.bvh_available = self.bvh.is_some() && self.current_bvh == data.map_name;
        data.aimbot_active = if self.aimbot_config(config).mode == KeyMode::Toggle {
            self.aim.active
        } else {
            false
        };
        data.triggerbot_active = if self.triggerbot_config(config).mode == KeyMode::Toggle {
            self.trigger.active
        } else {
            false
        };
        data.grenade_align_active = self.grenade_align.is_aligning;
        data.esp_active = self.esp_enabled(config);

        data.view_matrix = self.process.read::<Mat4>(self.offsets.direct.view_matrix);
        data.view_angles = local_player.view_angles(self);

        if let Some(bomb) = &self.planted_c4 {
            data.bomb.planted = bomb.is_planted(self);
            data.bomb.timer = bomb.time_to_explosion(self);
            data.bomb.position = bomb.position(self);
            data.bomb.being_defused = bomb.is_being_defused(self);
            data.bomb.defuse_remain_time = bomb.time_to_defuse(self);
        } else {
            data.bomb.planted = false;
        }
    }

    pub fn new() -> Self {
        Self {
            is_valid: false,
            process: Process::new(-1),
            offsets: Offsets::default(),
            input: Input::new(),
            bvh: None,
            current_bvh: String::new(),
            target: Target::default(),
            players: Vec::with_capacity(64),
            dead_players: Vec::with_capacity(12),
            entities: Vec::with_capacity(128),
            vtable_cache: HashMap::with_capacity(64),
            recoil: Recoil::default(),
            aim: Aimbot::default(),
            trigger: Triggerbot::default(),
            esp: EspToggle::default(),
            grenade_align: GrenadeAlign::default(),
            grenades: GrenadeList::default(),
            weapon: Weapon::default(),
            planted_c4: None,
            last_cache: Instant::now(),
            last_bvh_check: Instant::now(),
            previous_hits: None,
            previous_kills: None,
            hit_sequence: 0,
            kill_sequence: 0,
        }
    }

    fn update_counter(previous: &mut Option<i32>, current: Option<i32>, sequence: &mut u64) {
        let Some(current) = current else {
            *previous = None;
            return;
        };
        if current < 0 {
            *previous = None;
            return;
        }

        if let Some(previous_value) = *previous
            && current > previous_value
        {
            let increment = (i64::from(current) - i64::from(previous_value)) as u64;
            *sequence = sequence.saturating_add(increment);
        }
        *previous = Some(current);
    }

    fn aimbot_config<'a>(&self, config: &'a Config) -> &'a AimbotConfig {
        if let Some(weapon_config) = config.aim.weapons.get(&self.weapon)
            && weapon_config.aimbot.enable_override
        {
            return &weapon_config.aimbot;
        }
        &config.aim.global.aimbot
    }

    fn rcs_config<'a>(&self, config: &'a Config) -> &'a RcsConfig {
        if let Some(weapon_config) = config.aim.weapons.get(&self.weapon)
            && weapon_config.rcs.enable_override
        {
            return &weapon_config.rcs;
        }
        &config.aim.global.rcs
    }

    fn triggerbot_config<'a>(&self, config: &'a Config) -> &'a TriggerbotConfig {
        if let Some(weapon_config) = config.aim.weapons.get(&self.weapon)
            && weapon_config.triggerbot.enable_override
        {
            return &weapon_config.triggerbot;
        }
        &config.aim.global.triggerbot
    }

    fn angle_to_target(&self, local_player: &Player, position: &Vec3, aim_punch: &Vec2) -> Vec2 {
        let eye_position = local_player.eye_position(self);
        let forward = (position - eye_position).normalize();

        let mut angles = angles_from_vector(&forward) - aim_punch;
        vec2_clamp(&mut angles);

        angles
    }

    fn entity_has_owner(&self, entity: usize) -> bool {
        self.process
            .read::<i32>(entity + self.offsets.entity.owner_entity)
            != -1
    }

    // convars
    fn get_sensitivity(&self) -> f32 {
        self.process.read(self.offsets.convar.sensitivity + 0x58)
    }

    fn is_ffa(&self) -> bool {
        self.process.read::<u8>(self.offsets.convar.ffa + 0x58) == 1
    }

    fn current_time(&self) -> f32 {
        let global_vars: usize = self.process.read(self.offsets.direct.global_vars);
        self.process.read(global_vars + 0x30)
    }

    fn current_map(&self) -> String {
        let global_vars: usize = self.process.read(self.offsets.direct.global_vars);
        self.process
            .read_string(self.process.read(global_vars + 0x198))
    }

    fn distance_scale(&self, distance: f32) -> f32 {
        if distance > 500.0 {
            1.0
        } else {
            5.0 - (distance / 125.0)
        }
    }

    fn check_bvh(&mut self) {
        let current_map = self.current_map();
        if current_map != self.current_bvh {
            let build_date = self.process.read_string(self.offsets.direct.build_date);
            self.bvh = load_map(&current_map, &build_date);
            let loaded_from_cache = self.bvh.is_some();

            if self.bvh.is_none()
                && let Some(bvh) = read_map(self)
            {
                save_map(&current_map, &build_date, &bvh);
                self.bvh = Some(bvh);
            }

            if self.bvh.is_some() {
                if loaded_from_cache {
                    utils::info!("loaded cached bvh for {current_map}");
                } else {
                    utils::info!("built bvh for {current_map}");
                }
                self.current_bvh = current_map;
            }
        }
    }

    fn check_hotkey(input: &Input, mode: KeyMode, key: KeyCode, active: &mut bool) -> bool {
        match mode {
            KeyMode::Hold => input.is_key_pressed(key),
            KeyMode::Toggle => {
                if input.key_just_pressed(key) {
                    *active = !*active;
                }
                *active
            }
        }
    }
}
