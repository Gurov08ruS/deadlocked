use std::{collections::HashMap, time::Instant};

use egui::{Color32, Painter, Pos2, Stroke, vec2};
use shared::{ChickenBones, ChickenInfo, Data, EntityInfo, GrenadeInfo, InfernoInfo, MolotovInfo, Weapon};

use crate::{
    config::player::DrawMode,
    math::{project_line_segment, world_to_screen},
    ui::{app::AppState, overlay::convex_hull, trail::Trail},
};

impl AppState {
    pub fn draw_entity(&self, painter: &Painter, entity: &EntityInfo, data: &Data) {
        match entity {
            EntityInfo::Weapon(info) => {
                if !self.config.hud.dropped_weapons {
                    return;
                }
                let Some(screen) = world_to_screen(&info.position, data) else {
                    return;
                };
                let cat = &self.config.hud.overlay_text.weapon_name;
                let anchor = super::hud::point_anchor(screen, cat.position, cat.font_size * 0.3);
                self.text_sized(
                    painter,
                    format!("{}", info.weapon),
                    anchor,
                    cat.align.to_align2(),
                    cat.color,
                    cat.font_size,
                );
                if info.ammo.0 >= 0 {
                    self.text_sized(
                        painter,
                        format!("{}/{}", info.ammo.0, info.ammo.1),
                        anchor + vec2(0.0, cat.font_size),
                        cat.align.to_align2(),
                        cat.color,
                        cat.font_size,
                    );
                }
            }
            EntityInfo::Inferno(inferno) => self.inferno(painter, data, inferno),
            EntityInfo::Molotov(molotov) => self.molotov(painter, data, molotov),
            EntityInfo::Smoke(info) => self.draw_grenade(painter, data, info),
            EntityInfo::Flashbang(info) => self.draw_grenade(painter, data, info),
            EntityInfo::HeGrenade(info) => self.draw_grenade(painter, data, info),
            EntityInfo::Decoy(info) => self.draw_grenade(painter, data, info),
            EntityInfo::Chicken(info) => self.draw_chicken(painter, data, info),
        };
    }

    fn draw_grenade(&self, painter: &Painter, data: &Data, info: &GrenadeInfo) {
        if !self.config.hud.grenade_trails.enabled {
            return;
        }
        let Some(screen) = world_to_screen(&info.position, data) else {
            return;
        };
        let cat = &self.config.hud.overlay_text.grenade_name;
        let anchor = super::hud::point_anchor(screen, cat.position, cat.font_size * 0.3);
        self.text_sized(
            painter,
            &info.name,
            anchor,
            cat.align.to_align2(),
            cat.color,
            cat.font_size,
        );
    }

    pub fn draw_trails(&self, painter: &Painter, data: &Data) {
        if !self.config.hud.grenade_trails.enabled {
            return;
        }
        for trail in self.trails.values() {
            if trail.color == Color32::TRANSPARENT || trail.trail.len() < 2 {
                continue;
            }
            let stroke = Stroke::new(self.config.hud.grenade_trails.line_width, trail.color);
            for window in trail.trail.windows(2) {
                if let [v1, v2] = window
                    && let Some(segment) = project_line_segment(v1, v2, data)
                {
                    painter.line_segment(segment, stroke);
                }
            }
        }
    }

    pub fn draw_grenade_prediction(&self, painter: &Painter, data: &Data) {
        if !self.config.hud.grenade_trails.enabled || !self.config.hud.grenade_trails.prediction {
            return;
        }
        let Some(prediction) = &data.grenade_prediction else {
            return;
        };
        if prediction.points.len() < 2 {
            return;
        }

        let colors = &self.config.hud.grenade_trails;
        let color = match prediction.weapon {
            Weapon::Smoke => colors.smoke,
            Weapon::Molotov => colors.molotov,
            Weapon::Incendiary => colors.incendiary,
            Weapon::Flashbang => colors.flash,
            Weapon::HE => colors.he,
            Weapon::Decoy => colors.decoy,
            _ => return,
        };

        let stroke = Stroke::new(self.config.hud.grenade_trails.line_width, color);
        for window in prediction.points.windows(2) {
            if let [v1, v2] = window
                && let Some(segment) = project_line_segment(v1, v2, data)
            {
                painter.line_segment(segment, stroke);
            }
        }

        for bounce in &prediction.bounces {
            if let Some(screen) = world_to_screen(bounce, data) {
                painter.circle_filled(screen, 3.5, color);
            }
        }

        if let Some(end_screen) = world_to_screen(&prediction.end, data) {
            painter.circle_stroke(end_screen, 8.0, stroke);
            painter.circle_filled(end_screen, 3.0, color);
        }
    }

    fn inferno(&self, painter: &Painter, data: &Data, inferno: &InfernoInfo) {
        use egui::Shape;

        if !self.config.hud.grenade_trails.enabled || !self.config.hud.grenade_trails.inferno_poly {
            return;
        }

        let hull: Vec<Pos2> = convex_hull(&inferno.hull)
            .iter()
            .filter_map(|p| {
                use crate::math::world_to_screen;

                let dir = (*p - inferno.position).normalize_or_zero();
                let p = *p + dir * 60.0;
                world_to_screen(&p, data)
            })
            .collect();
        if hull.len() < 3 {
            return;
        }

        let shape = Shape::convex_polygon(
            hull,
            Color32::from_rgba_unmultiplied(255, 0, 0, 127),
            Stroke::NONE,
        );
        painter.add(shape);

        self.draw_grenade(painter, data, &inferno.grenade());
    }

    fn molotov(&self, painter: &Painter, data: &Data, molotov: &MolotovInfo) {
        if !self.config.hud.grenade_trails.enabled {
            return;
        }
        self.draw_grenade(painter, data, &molotov.grenade());
    }

    pub fn update_trails(&mut self, data: &Data) {
        if !data.in_game {
            self.trails.clear();
            return;
        }
        let now = Instant::now();
        let colors = &self.config.hud.grenade_trails;
        for entity in &data.entities {
            let (entity, position, color) = match entity {
                EntityInfo::Smoke(info) => (info.entity, info.position, colors.smoke),
                EntityInfo::Molotov(info) => (
                    info.entity,
                    info.position,
                    if info.is_incendiary {
                        colors.incendiary
                    } else {
                        colors.molotov
                    },
                ),
                EntityInfo::Flashbang(info) => (info.entity, info.position, colors.flash),
                EntityInfo::HeGrenade(info) => (info.entity, info.position, colors.he),
                EntityInfo::Decoy(info) => (info.entity, info.position, colors.decoy),
                _ => continue,
            };
            if !position.is_finite() || position.length_squared() < 1.0 {
                continue;
            }
            if let Some(trail) = self.trails.get_mut(&entity) {
                trail.last_update = now;
                trail.color = color;
                if trail
                    .trail
                    .last()
                    .is_none_or(|last| (position - *last).length() >= 1.0)
                {
                    trail.trail.push(position);
                }
            } else {
                self.trails.insert(
                    entity,
                    Trail {
                        trail: vec![position],
                        color,
                        last_update: now,
                    },
                );
            }
        }

        self.trails
            .retain(|_k, trail| now.duration_since(trail.last_update) < Trail::MAX_AGE);
    }

    fn draw_chicken(&self, painter: &Painter, data: &Data, chicken: &ChickenInfo) {
        if !self.config.player.chicken {
            return;
        }

        let screen_bones: HashMap<ChickenBones, Pos2> = chicken
            .bones
            .iter()
            .filter_map(|(bone, pos)| world_to_screen(pos, data).map(|s| (*bone, s)))
            .collect();

        if screen_bones.is_empty() {
            return;
        }

        // box
        if self.config.player.draw_box != DrawMode::None {
            let Some((tl, tr, bl, br)) = Self::calculate_box_corners(&screen_bones) else {
                return;
            };

            let box_color = if chicken.visible {
                self.config.player.box_visible_color
            } else {
                self.config.player.box_invisible_color
            };
            let stroke = Stroke::new(self.config.hud.line_width, box_color);
            self.draw_gap_box(painter, tl, tr, bl, br, stroke);
        }

        // skeleton
        let color = match &self.config.player.draw_skeleton {
            DrawMode::None => return,
            DrawMode::Health => self.health_color(100, 100, self.config.player.skeleton_color.a()),
            DrawMode::Color => self.config.player.skeleton_color,
            DrawMode::PlayerColor => self.config.player.skeleton_color,
        };

        let stroke = Stroke::new(self.config.hud.grenade_trails.line_width, color);
        for (bone_a, bone_b) in &ChickenBones::CONNECTIONS {
            let (Some(a_screen), Some(b_screen)) =
                (screen_bones.get(bone_a), screen_bones.get(bone_b))
            else {
                continue;
            };

            painter.line_segment([*a_screen, *b_screen], stroke);
        }
    }
}
