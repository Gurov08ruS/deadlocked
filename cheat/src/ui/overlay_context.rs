use std::sync::Arc;

use egui_glow::glow;
use glam::Vec2;
use winit::platform::wayland::ActiveEventLoopExtWayland;

use super::{
    app::App, gnome_overlay, wayland_overlay::WaylandOverlay, window_context::WindowContext,
};

pub enum OverlayContext {
    Window(WindowContext),
    Layer(WaylandOverlay),
}

impl Drop for OverlayContext {
    fn drop(&mut self) {
        let context_valid = self.make_current().is_ok();
        super::overlay::bvh::clear_gpu_cache(&self.glow(), context_valid);
    }
}

impl OverlayContext {
    pub fn new(
        event_loop: &winit::event_loop::ActiveEventLoop,
        accent: egui::Color32,
    ) -> Result<Self, String> {
        if !event_loop.is_wayland()
            || (std::env::var_os("DEADLOCKED_OVERLAY_DISPLAY").is_none()
                && gnome_overlay::available())
        {
            utils::info!(
                "overlay backend: {}",
                if event_loop.is_wayland() {
                    "Wayland with GNOME extension"
                } else {
                    "X11"
                }
            );
            return Ok(Self::Window(WindowContext::new(event_loop, true, accent)));
        }
        let overlay = WaylandOverlay::new(accent)?;
        utils::info!("overlay backend: Wayland layer-shell");
        Ok(Self::Layer(overlay))
    }

    pub fn egui(&self) -> &egui::Context {
        match self {
            Self::Window(window) => window.egui(),
            Self::Layer(layer) => layer.egui(),
        }
    }

    pub fn glow(&self) -> Arc<glow::Context> {
        match self {
            Self::Window(window) => window.glow(),
            Self::Layer(layer) => layer.glow(),
        }
    }

    pub fn make_current(&self) -> glutin::error::Result<()> {
        match self {
            Self::Window(window) => window.make_current(),
            Self::Layer(layer) => layer.make_current(),
        }
    }

    pub fn window(&self) -> Option<&WindowContext> {
        match self {
            Self::Window(window) => Some(window),
            Self::Layer(_) => None,
        }
    }

    pub fn window_mut(&mut self) -> Option<&mut WindowContext> {
        match self {
            Self::Window(window) => Some(window),
            Self::Layer(_) => None,
        }
    }

    pub fn render(
        &mut self,
        position: Vec2,
        game_size: Vec2,
        focused: bool,
        mut draw: impl FnMut(&mut egui::Ui),
    ) -> Result<(), String> {
        match self {
            Self::Window(window) => {
                App::update_overlay_window(window, position, game_size);
                let size = window.window().inner_size();
                if size.width == 0 || size.height == 0 {
                    return Ok(());
                }
                window.make_current().map_err(|e| e.to_string())?;
                window
                    .egui()
                    .set_pixels_per_point(size.width as f32 / game_size.x.max(1.0));
                window.run(|ui| {
                    if focused {
                        draw(ui);
                    }
                });
                window.clear();
                window.paint();
                window.swap_buffers().map_err(|e| e.to_string())
            }
            Self::Layer(layer) => layer.render(
                [game_size.x.max(1.0) as u32, game_size.y.max(1.0) as u32],
                focused,
                draw,
            ),
        }
    }
}
