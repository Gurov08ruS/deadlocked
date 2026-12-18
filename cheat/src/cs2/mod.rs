use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use glam::{IVec2, Mat4, Vec2, Vec3};
use shared::{Bones, Data, EntityInfo, PlayerData, Team, Weapon, WeaponInfo};

use crate::{
    config::{
        Config,
        aim::{AimbotConfig, KeyMode, RcsConfig, TriggerbotConfig},
    },
    constants::cs2,
    cs2::{
        entity::{
            CachedEntityKind, DesignerNameKind, Entity, grenade_info,
            planted_c4::PlantedC4,
            player::Player,
            weapon::{WeaponVData, weapon_clip_ammo, weapon_reserve_ammo},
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

pub struct CachedPlayerInfo {
    pub steam_id: u64,
    pub name: String,
    pub color: i32,
    pub max_health: i32,
    pub model_name: String,
    pub money: i32,
    pub has_defuser: bool,
    pub has_helmet: bool,
    pub has_bomb: bool,
}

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
    designer_name_cache: HashMap<usize, DesignerNameKind>,
    vdata_cache: RefCell<HashMap<usize, Option<WeaponVData>>>,
    player_cache: HashMap<usize, CachedPlayerInfo>,
    build_date: String,
    cached_map: String,
    cached_is_ffa: bool,
    cached_sensitivity: f32,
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
        self.designer_name_cache.clear();
        self.vdata_cache.borrow_mut().clear();
        self.player_cache.clear();
        self.build_date = self.process.read_string(self.offsets.direct.build_date);
        self.cached_map.clear();
        self.cached_is_ffa = false;
        self.cached_sensitivity = 1.0;
        self.last_cache = Instant::now() - Duration::from_secs(1);
        self.last_bvh_check = Instant::now() - Duration::from_secs(1);
        self.is_valid = true;
    }

    pub fn run(&mut self, config: &Config, mouse: &mut Mouse) {
        if !self.process.is_valid() {
            self.is_valid = false;
            utils::debug!("process is no longer valid");
            return;
        }

        self.input.update(&self.process, &self.offsets);

        let local_player = Player::local_player(self);

        if self.last_cache.elapsed() > Duration::from_millis(50) {
            self.cache_entities();
            self.last_cache = Instant::now();
        }
        if self.last_bvh_check.elapsed() > Duration::from_millis(200) {
            self.refresh_slow_cache(local_player.as_ref());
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

        self.esp_toggle(config);

        let Some(local_player) = local_player else {
            self.cancel_triggerbot(mouse);
            self.triggerbot_shoot(mouse);
            self.target.reset();
            self.grenade_align.is_aligning = false;
            return;
        };

        self.no_flash(config, &local_player);
        self.fov_changer(config, &local_player);

        self.triggerbot(config, mouse, &local_player);

        self.triggerbot_shoot(mouse);

        self.find_target(config, &local_player);

        if !self.aimbot(config, mouse, &local_player) {
            self.rcs(config, mouse, &local_player);
        }

        self.grenade_align(config, mouse, &local_player);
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
        let show_friendlies = config.player.show_friendlies;
        let radar_enabled = config.radar.enabled;
        let sound_enabled = config.player.sound.enabled;

        for player in &self.players {
            if spectator_target.is_some() && player.pawn == active_pawn {
                continue;
            }

            let team = player.team(self);
            let is_friendly = !is_ffa && team == local_team;
            if is_friendly && !show_friendlies && !radar_enabled {
                continue;
            }

            let gs_node = player.game_scene_node(self);
            let position: Vec3 = if gs_node != 0 {
                self.process
                    .read(gs_node + self.offsets.game_scene_node.origin)
            } else {
                Vec3::ZERO
            };
            let (weapon, clip_ammo, reserve_ammo) = player.active_weapon_info(self);
            let cached = self.player_cache.get(&player.controller());
            let (
                steam_id,
                name,
                color,
                max_health,
                model_name,
                money,
                has_defuser,
                has_helmet,
                has_bomb,
            ) = if let Some(c) = cached {
                (
                    c.steam_id,
                    c.name.clone(),
                    c.color,
                    c.max_health,
                    c.model_name.clone(),
                    c.money,
                    c.has_defuser,
                    c.has_helmet,
                    c.has_bomb,
                )
            } else {
                (
                    player.steam_id(self),
                    player.name(self),
                    player.color(self),
                    player.max_health(self),
                    player.model_name(self),
                    player.money(self),
                    player.has_defuser(self),
                    player.has_helmet(self),
                    team == Team::T && player.has_bomb(self),
                )
            };

            let radar_only = is_friendly && !show_friendlies;
            let (bones, skeleton, visible, collision_mins, collision_maxs, collision_transform, sound) =
                if radar_only {
                    (
                        HashMap::new(),
                        Vec::new(),
                        false,
                        Vec3::ZERO,
                        Vec3::ZERO,
                        Mat4::IDENTITY,
                        None,
                    )
                } else {
                    let (bones, skeleton, visible) = player.skeleton_and_bones_with_visibility(
                        self,
                        gs_node,
                        observer_eye,
                        need_full_skeleton,
                    );
                    let (mins, maxs) = player.collision_bounds(self);
                    let transform = player.collision_transform_with_node(self, gs_node, position);
                    let sound = if sound_enabled {
                        player.is_making_sound(self, &weapon)
                    } else {
                        None
                    };
                    (bones, skeleton, visible, mins, maxs, transform, sound)
                };

            let player_data = PlayerData {
                steam_id,
                money,
                team,
                health: player.health(self),
                max_health,
                armor: player.armor(self),
                position,
                head: bones.get(&Bones::Head).copied().unwrap_or_default(),
                name,
                model_name,
                weapon,
                ammo: (clip_ammo, reserve_ammo),
                bones,
                skeleton,
                has_defuser,
                has_helmet,
                has_bomb,
                visible,
                color,
                rotation: player.rotation(self),
                sound,
                collision_mins,
                collision_maxs,
                collision_transform,
            };

            if is_friendly {
                data.friendlies.push(player_data);
            } else {
                data.players.push(player_data);
            }
        }

        for player in &self.dead_players {
            if let Some(target) = player.spectator_target(self)
                && target.pawn == active_pawn
            {
                let name = self
                    .player_cache
                    .get(&player.controller())
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| player.name(self));
                data.spectators.push(name);
            }
        }

        let local_gs_node = local_player.game_scene_node(self);
        let observer_pos = if observer.pawn == local_player.pawn {
            if local_gs_node != 0 {
                self.process
                    .read(local_gs_node + self.offsets.game_scene_node.origin)
            } else {
                Vec3::ZERO
            }
        } else {
            observer.position(self)
        };
        let (local_weapon, local_clip, local_reserve) = local_player.active_weapon_info(self);
        let (local_mins, local_maxs) = local_player.collision_bounds(self);
        let local_cached = self.player_cache.get(&local_player.controller());
        let (
            local_steam_id,
            local_name,
            local_color,
            local_max_health,
            local_model_name,
            local_money,
            local_defuser,
            local_helmet,
            local_bomb,
        ) = if let Some(c) = local_cached {
            (
                c.steam_id,
                c.name.clone(),
                c.color,
                c.max_health,
                c.model_name.clone(),
                c.money,
                c.has_defuser,
                c.has_helmet,
                c.has_bomb,
            )
        } else {
            (
                local_player.steam_id(self),
                local_player.name(self),
                local_player.color(self),
                local_player.max_health(self),
                local_player.model_name(self),
                local_player.money(self),
                local_player.has_defuser(self),
                local_player.has_helmet(self),
                local_team == Team::T && local_player.has_bomb(self),
            )
        };

        data.local_player = PlayerData {
            steam_id: local_steam_id,
            money: local_money,
            team: local_team,
            health: local_player.health(self),
            max_health: local_max_health,
            armor: local_player.armor(self),
            position: observer_pos,
            head: local_player.bone_position(self, Bones::Head.u64()),
            name: local_name,
            model_name: local_model_name,
            weapon: local_weapon.clone(),
            ammo: (local_clip, local_reserve),
            bones: HashMap::new(),
            skeleton: Vec::new(),
            has_defuser: local_defuser,
            has_helmet: local_helmet,
            has_bomb: local_bomb,
            visible: true,
            color: local_color,
            rotation: local_player.rotation(self),
            sound: None,
            collision_mins: local_mins,
            collision_maxs: local_maxs,
            collision_transform: local_player.collision_transform_with_node(
                self,
                local_gs_node,
                observer_pos,
            ),
        };

        let want_weapons = config.hud.dropped_weapons || radar_enabled;
        let want_grenades = config.hud.grenade_trails.enabled || radar_enabled;
        let want_chickens = config.player.chicken;

        data.entities.clear();
        for entity in &self.entities {
            let info = match entity {
                Entity::Weapon { weapon, entity } => {
                    if !want_weapons {
                        continue;
                    }
                    EntityInfo::Weapon(WeaponInfo {
                        weapon: weapon.clone(),
                        position: Player::entity(**entity).position(self),
                        ammo: (
                            weapon_clip_ammo(**entity, self),
                            weapon_reserve_ammo(**entity, self),
                        ),
                    })
                }
                Entity::Inferno(inferno) => {
                    if !want_grenades {
                        continue;
                    }
                    let info = inferno.info(self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Inferno(info)
                }
                Entity::Smoke(smoke) => {
                    if !want_grenades {
                        continue;
                    }
                    let info = smoke.info(self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Smoke(info)
                }
                Entity::Molotov(molotov) => {
                    if !want_grenades {
                        continue;
                    }
                    let info = molotov.info(self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Molotov(info)
                }
                Entity::Flashbang(entity, handle) => {
                    if !want_grenades {
                        continue;
                    }
                    let info = grenade_info(*entity, *handle, "Flashbang", self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Flashbang(info)
                }
                Entity::HeGrenade(entity, handle) => {
                    if !want_grenades {
                        continue;
                    }
                    let info = grenade_info(*entity, *handle, "HE Grenade", self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::HeGrenade(info)
                }
                Entity::Decoy(entity, handle) => {
                    if !want_grenades {
                        continue;
                    }
                    let info = grenade_info(*entity, *handle, "Decoy", self);
                    if !info.position.is_finite() || info.position.length_squared() < 1.0 {
                        continue;
                    }
                    EntityInfo::Decoy(info)
                }
                Entity::Chicken(chicken) => {
                    if !want_chickens {
                        continue;
                    }
                    EntityInfo::Chicken(chicken.info(self, &local_player))
                }
            };
            data.entities.push(info);
        }

        data.weapon = local_weapon;
        data.grenade_prediction = if spectator_target.is_none() {
            self.predict_grenade(config, &local_player, &data.weapon)
        } else {
            None
        };
        data.in_game = true;
        data.is_ffa = is_ffa;
        data.map_name = self.cached_map.clone();
        data.map_build_date = self.build_date.clone();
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
            designer_name_cache: HashMap::with_capacity(128),
            vdata_cache: RefCell::new(HashMap::with_capacity(32)),
            player_cache: HashMap::with_capacity(64),
            build_date: String::new(),
            cached_map: String::new(),
            cached_is_ffa: false,
            cached_sensitivity: 1.0,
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

    // convars (cached every 200ms)
    fn get_sensitivity(&self) -> f32 {
        self.cached_sensitivity
    }

    fn is_ffa(&self) -> bool {
        self.cached_is_ffa
    }

    fn current_time(&self) -> f32 {
        let global_vars: usize = self.process.read(self.offsets.direct.global_vars);
        self.process.read(global_vars + 0x30)
    }

    fn current_map(&self) -> String {
        self.cached_map.clone()
    }

    fn current_map_live(&self) -> String {
        let global_vars: usize = self.process.read(self.offsets.direct.global_vars);
        self.process
            .read_string(self.process.read(global_vars + 0x198))
    }

    fn refresh_slow_cache(&mut self, local_player: Option<&Player>) {
        self.cached_map = self.current_map_live();
        self.cached_is_ffa = self.process.read::<u8>(self.offsets.convar.ffa + 0x58) == 1;
        self.cached_sensitivity = self.process.read(self.offsets.convar.sensitivity + 0x58);

        let mut active_controllers = HashSet::with_capacity(self.players.len() + self.dead_players.len() + 1);
        for p in self.players.iter().chain(self.dead_players.iter()).chain(local_player) {
            let controller = p.controller();
            if controller != 0 {
                active_controllers.insert(controller);
            }
        }
        self.player_cache.retain(|k, _| active_controllers.contains(k));

        let mut updates = Vec::with_capacity(self.players.len() + 1);
        for p in self.players.iter().chain(local_player) {
            let controller = p.controller();
            if controller == 0 {
                continue;
            }
            let team = p.team(self);
            let max_health = p.max_health(self);
            let model_name = p.model_name(self);
            let money = p.money(self);
            let has_defuser = p.has_defuser(self);
            let has_helmet = p.has_helmet(self);
            let has_bomb = team == Team::T && p.has_bomb(self);
            let existing = self.player_cache.contains_key(&controller);
            let (steam_id, name, color) = if existing {
                (0, String::new(), 0)
            } else {
                (p.steam_id(self), p.name(self), p.color(self))
            };
            updates.push((
                controller,
                existing,
                steam_id,
                name,
                color,
                max_health,
                model_name,
                money,
                has_defuser,
                has_helmet,
                has_bomb,
            ));
        }

        for (
            controller,
            existing,
            steam_id,
            name,
            color,
            max_health,
            model_name,
            money,
            has_defuser,
            has_helmet,
            has_bomb,
        ) in updates
        {
            if existing {
                if let Some(entry) = self.player_cache.get_mut(&controller) {
                    entry.max_health = max_health;
                    entry.model_name = model_name;
                    entry.money = money;
                    entry.has_defuser = has_defuser;
                    entry.has_helmet = has_helmet;
                    entry.has_bomb = has_bomb;
                }
            } else {
                self.player_cache.insert(
                    controller,
                    CachedPlayerInfo {
                        steam_id,
                        name,
                        color,
                        max_health,
                        model_name,
                        money,
                        has_defuser,
                        has_helmet,
                        has_bomb,
                    },
                );
            }
        }
    }

    fn distance_scale(&self, distance: f32) -> f32 {
        if distance > 500.0 {
            1.0
        } else {
            5.0 - (distance / 125.0)
        }
    }

    fn check_bvh(&mut self) {
        let current_map = self.cached_map.clone();
        if current_map != self.current_bvh {
            let build_date = &self.build_date;
            self.bvh = load_map(&current_map, build_date);
            let loaded_from_cache = self.bvh.is_some();

            if self.bvh.is_none()
                && let Some(bvh) = read_map(self)
            {
                save_map(&current_map, build_date, &bvh);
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
