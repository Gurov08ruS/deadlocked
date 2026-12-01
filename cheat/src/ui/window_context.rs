use std::{num::NonZeroU32, sync::Arc};

use egui::{Color32, Stroke, Style};
use egui_glow::glow::{self, HasContext as _};
use glutin::prelude::PossiblyCurrentGlContext;
use winit::platform::wayland::{ActiveEventLoopExtWayland, WindowAttributesExtWayland};
use winit::platform::x11::{WindowAttributesExtX11, WindowType};

use crate::{font::Font, ui::color::Colors};

pub struct WindowContext {
    gl_context: glutin::context::PossiblyCurrentContext,
    gl_surface: glutin::surface::Surface<glutin::surface::WindowSurface>,
    _gl_display: glutin::display::Display,
    glow: Arc<glow::Context>,
    egui_glow: egui_glow::EguiGlow,
    clear_color: Color32,
    // Native handles must outlive the EGL context and surface.
    window: winit::window::Window,
}

impl WindowContext {
    pub fn new(
        event_loop: &winit::event_loop::ActiveEventLoop,
        overlay: bool,
        accent_color: egui::Color32,
    ) -> Self {
        use glutin::context::NotCurrentGlContext as _;
        use glutin::display::GetGlDisplay as _;
        use glutin::display::GlDisplay as _;
        use glutin::prelude::GlSurface as _;
        use winit::raw_window_handle::HasWindowHandle as _;

        let wayland = event_loop.is_wayland();
        let winit_window_builder = if overlay {
            let attributes = winit::window::WindowAttributes::default()
                .with_decorations(false)
                .with_inner_size(winit::dpi::PhysicalSize::new(1, 1))
                .with_position(winit::dpi::PhysicalPosition::new(0, 0))
                .with_resizable(true)
                .with_transparent(true)
                .with_active(false)
                .with_title("deadlocked_overlay");
            if wayland {
                WindowAttributesExtWayland::with_name(
                    attributes,
                    "org.deadlocked.Overlay",
                    "deadlocked_overlay",
                )
            } else {
                attributes
                    .with_resizable(false)
                    .with_window_level(winit::window::WindowLevel::AlwaysOnTop)
                    .with_override_redirect(true)
                    .with_x11_window_type(vec![WindowType::Tooltip])
            }
        } else {
            winit::window::WindowAttributes::default()
                .with_inner_size(winit::dpi::LogicalSize::new(750, 450))
                .with_visible(true)
                .with_title("deadlocked")
        };

        let config_template_builder = if overlay {
            glutin::config::ConfigTemplateBuilder::new()
                .prefer_hardware_accelerated(Some(true))
                .with_transparency(true)
        } else {
            glutin::config::ConfigTemplateBuilder::new()
                .prefer_hardware_accelerated(Some(true))
                .with_transparency(false)
        };

        let (mut window, gl_config) =
            glutin_winit::DisplayBuilder::new() // let glutin-winit helper crate handle the complex parts of opengl context creation
                .with_preference(glutin_winit::ApiPreference::FallbackEgl) // https://github.com/emilk/egui/issues/2520#issuecomment-1367841150
                .with_window_attributes(Some(winit_window_builder.clone()))
                .build(
                    event_loop,
                    config_template_builder,
                    |mut config_iterator| {
                        config_iterator.next().expect(
                            "failed to find a matching configuration for creating glutin config",
                        )
                    },
                )
                .expect("failed to create gl_config");
        let gl_display = gl_config.display();

        let raw_window_handle = window.as_ref().map(|w| {
            w.window_handle()
                .expect("failed to get window handle")
                .as_raw()
        });
        let context_attributes =
            glutin::context::ContextAttributesBuilder::new().build(raw_window_handle);
        let fallback_context_attributes = glutin::context::ContextAttributesBuilder::new()
            .with_context_api(glutin::context::ContextApi::Gles(None))
            .build(raw_window_handle);
        let not_current_gl_context = unsafe {
            gl_display
                .create_context(&gl_config, &context_attributes)
                .unwrap_or_else(|_| {
                    gl_config
                        .display()
                        .create_context(&gl_config, &fallback_context_attributes)
                        .expect("failed to create context even with fallback attributes")
                })
        };

        // this is where the window is created, if it has not been created while searching for suitable gl_config
        let window = window.take().unwrap_or_else(|| {
            glutin_winit::finalize_window(event_loop, winit_window_builder.clone(), &gl_config)
                .expect("failed to finalize glutin window")
        });
        let (width, height): (u32, u32) = window.inner_size().into();
        let width = NonZeroU32::new(width).unwrap_or(NonZeroU32::MIN);
        let height = NonZeroU32::new(height).unwrap_or(NonZeroU32::MIN);
        let surface_attributes =
            glutin::surface::SurfaceAttributesBuilder::<glutin::surface::WindowSurface>::new()
                .build(
                    window
                        .window_handle()
                        .expect("failed to get window handle")
                        .as_raw(),
                    width,
                    height,
                );
        let gl_surface = unsafe {
            gl_display
                .create_window_surface(&gl_config, &surface_attributes)
                .unwrap()
        };
        let gl_context = not_current_gl_context.make_current(&gl_surface).unwrap();

        if let Err(error) =
            gl_surface.set_swap_interval(&gl_context, glutin::surface::SwapInterval::DontWait)
        {
            utils::warn!("could not disable EGL swap interval: {error}");
        }

        if overlay {
            window.set_cursor_hittest(false).unwrap();
            if !wayland {
                window.set_outer_position(winit::dpi::PhysicalPosition::new(0, 0));
            }
        }

        let glow = unsafe {
            glow::Context::from_loader_function(|s| {
                let s = std::ffi::CString::new(s)
                    .expect("failed to construct C string from string for gl proc address");

                gl_display.get_proc_address(&s)
            })
        };

        let glow = Arc::new(glow);
        let egui_glow = egui_glow::EguiGlow::new(event_loop, glow.clone(), None, None, true);
        prep_ctx(&egui_glow.egui_ctx, accent_color);

        let clear_color = if overlay {
            Color32::TRANSPARENT
        } else {
            Color32::BLACK
        };

        Self {
            window,
            gl_context,
            _gl_display: gl_display,
            gl_surface,
            glow,
            egui_glow,
            clear_color,
        }
    }

    pub fn window(&self) -> &winit::window::Window {
        &self.window
    }

    pub fn is_wayland(&self) -> bool {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        matches!(
            self.window.window_handle().map(|handle| handle.as_raw()),
            Ok(RawWindowHandle::Wayland(_))
        )
    }

    pub fn resize(&self, physical_size: winit::dpi::PhysicalSize<u32>) {
        use glutin::surface::GlSurface as _;
        let width = NonZeroU32::new(physical_size.width).unwrap_or(NonZeroU32::MIN);
        let height = NonZeroU32::new(physical_size.height).unwrap_or(NonZeroU32::MIN);
        self.gl_surface.resize(&self.gl_context, width, height);
    }

    pub fn swap_buffers(&self) -> glutin::error::Result<()> {
        use glutin::surface::GlSurface as _;
        self.window.pre_present_notify();
        self.gl_surface.swap_buffers(&self.gl_context)
    }

    pub fn make_current(&self) -> glutin::error::Result<()> {
        self.gl_context.make_current(&self.gl_surface)
    }

    pub fn process_event(&mut self, event: &winit::event::WindowEvent) -> egui_glow::EventResponse {
        self.egui_glow.on_window_event(&self.window, event)
    }

    pub fn process_modifier(&mut self, modifiers: egui::Modifiers, pressed: bool, repeat: bool) {
        self.egui_glow.egui_ctx.input_mut(|i| {
            i.events.push(egui::Event::Key {
                key: egui::Key::F35,
                physical_key: None,
                pressed,
                repeat,
                modifiers,
            });
        });
    }

    pub fn run(&mut self, func: impl FnMut(&mut egui::Ui)) {
        self.egui_glow.run(&self.window, func);
    }

    pub fn clear(&self) {
        let [r, g, b, a] = self.clear_color.to_normalized_gamma_f32();
        unsafe {
            self.glow.clear_color(r, g, b, a);
            self.glow.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    pub fn paint(&mut self) {
        self.egui_glow.paint(&self.window);
    }

    pub fn egui(&self) -> &egui::Context {
        &self.egui_glow.egui_ctx
    }

    pub fn glow(&self) -> Arc<glow::Context> {
        self.glow.clone()
    }
}

impl Drop for WindowContext {
    fn drop(&mut self) {
        if self.make_current().is_ok() {
            self.egui_glow.destroy();
            let _ = self.gl_context.make_not_current_in_place();
        }
    }
}

pub(super) fn prep_ctx(ctx: &egui::Context, accent_color: egui::Color32) {
    Font::install(ctx);

    ctx.style_mut_of(egui::Theme::Dark, |style| {
        gui_style(style, accent_color);
    });
}

fn gui_style(style: &mut Style, accent_color: egui::Color32) {
    style.interaction.selectable_labels = false;
    for font in style.text_styles.iter_mut() {
        font.1.size = 16.0;
    }
    //style.visuals.override_text_color = Some(Color32::WHITE);

    style.visuals.window_fill = Colors::BASE;
    style.visuals.panel_fill = Colors::BASE;
    style.visuals.extreme_bg_color = Colors::BACKDROP;

    let bg_stroke = Stroke::new(1.0f32, Colors::SUBTEXT);
    let fg_stroke = Stroke::new(1.0f32, Colors::TEXT);
    let dark_stroke = Stroke::new(1.0f32, Colors::BASE);

    style.visuals.selection.bg_fill = accent_color;
    style.visuals.selection.stroke = dark_stroke;

    style.visuals.widgets.active.bg_fill = Colors::HIGHLIGHT;
    style.visuals.widgets.active.bg_stroke = bg_stroke;
    style.visuals.widgets.active.fg_stroke = fg_stroke;
    style.visuals.widgets.active.weak_bg_fill = Colors::HIGHLIGHT;

    style.visuals.widgets.hovered.bg_fill = Colors::HIGHLIGHT;
    style.visuals.widgets.hovered.bg_stroke = bg_stroke;
    style.visuals.widgets.hovered.fg_stroke = fg_stroke;
    style.visuals.widgets.hovered.weak_bg_fill = Colors::HIGHLIGHT;

    style.visuals.widgets.inactive.bg_fill = Colors::HIGHLIGHT;
    style.visuals.widgets.inactive.fg_stroke = fg_stroke;
    style.visuals.widgets.inactive.weak_bg_fill = Colors::HIGHLIGHT;

    style.visuals.widgets.noninteractive.bg_fill = Colors::HIGHLIGHT;
    style.visuals.widgets.noninteractive.fg_stroke = fg_stroke;
    style.visuals.widgets.noninteractive.weak_bg_fill = Colors::HIGHLIGHT;

    style.visuals.widgets.open.bg_fill = Colors::HIGHLIGHT;
    style.visuals.widgets.open.bg_stroke = bg_stroke;
    style.visuals.widgets.open.fg_stroke = fg_stroke;
    style.visuals.widgets.open.weak_bg_fill = Colors::HIGHLIGHT;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow},
    };

    struct AlphaFixture {
        window: Option<WindowContext>,
        deadline: Instant,
        alpha_checked: bool,
    }

    impl ApplicationHandler for AlphaFixture {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let window = WindowContext::new(event_loop, true, Color32::BLUE);
            assert!(window.is_wayland());
            window.window().request_redraw();
            self.window = Some(window);
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            _: winit::window::WindowId,
            event: WindowEvent,
        ) {
            let window = self.window.as_mut().unwrap();
            let _ = window.process_event(&event);
            match event {
                WindowEvent::Resized(size) => window.resize(size),
                WindowEvent::RedrawRequested => {
                    window.make_current().unwrap();
                    window.run(|ui| {
                        ui.painter()
                            .circle_filled(egui::pos2(80.0, 80.0), 30.0, Color32::BLUE);
                    });
                    window.clear();
                    window.paint();
                    let size = window.window().inner_size();
                    if !self.alpha_checked && size.width >= 640 && size.height >= 400 {
                        let mut pixel = [0; 4];
                        unsafe {
                            window.glow.read_pixels(
                                600,
                                300,
                                1,
                                1,
                                glow::RGBA,
                                glow::UNSIGNED_BYTE,
                                glow::PixelPackData::Slice(Some(&mut pixel)),
                            );
                        }
                        assert_eq!(pixel[3], 0, "overlay framebuffer background is opaque");
                        self.alpha_checked = true;
                    }
                    window.swap_buffers().unwrap();
                    window.window().request_redraw();
                }
                WindowEvent::CloseRequested => event_loop.exit(),
                _ => {}
            }
        }

        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            if Instant::now() >= self.deadline {
                event_loop.exit();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.deadline));
        }
    }

    #[test]
    #[ignore = "fixture for tools/test_gnome_overlay.py in an isolated GNOME session"]
    fn gnome_overlay_alpha_fixture() {
        use winit::platform::wayland::EventLoopBuilderExtWayland;
        assert!(
            super::super::gnome_overlay::available(),
            "fixed GNOME extension did not respond"
        );
        let mut builder = winit::event_loop::EventLoop::builder();
        builder.with_wayland().with_any_thread(true);
        let event_loop = builder.build().unwrap();
        let mut app = AlphaFixture {
            window: None,
            deadline: Instant::now() + Duration::from_secs(20),
            alpha_checked: false,
        };
        event_loop.run_app(&mut app).unwrap();
    }

    struct Smoke {
        window: Option<WindowContext>,
        overlay: Option<super::super::overlay_context::OverlayContext>,
        frames: usize,
        deadline: Instant,
    }

    impl ApplicationHandler for Smoke {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let window = WindowContext::new(event_loop, false, Color32::BLUE);
            assert!(window.is_wayland());
            window.window().request_redraw();
            self.window = Some(window);
            self.overlay = Some(
                super::super::overlay_context::OverlayContext::new(event_loop, Color32::BLUE)
                    .unwrap(),
            );
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            window_id: winit::window::WindowId,
            event: WindowEvent,
        ) {
            let window = self.window.as_mut().unwrap();
            if window.window().id() != window_id {
                if let Some(overlay) = self
                    .overlay
                    .as_mut()
                    .and_then(|overlay| overlay.window_mut())
                {
                    if let WindowEvent::Resized(size) = event {
                        overlay.resize(size);
                    }
                    let _ = overlay.process_event(&event);
                }
                return;
            }
            let _ = window.process_event(&event);
            match event {
                WindowEvent::Resized(size) => window.resize(size),
                WindowEvent::RedrawRequested => {
                    window.make_current().unwrap();
                    window.run(|ui| {
                        ui.label("Wayland presentation test");
                    });
                    window.clear();
                    window.paint();
                    assert_eq!(unsafe { window.glow.get_error() }, glow::NO_ERROR);
                    window.swap_buffers().unwrap();
                    self.overlay
                        .as_mut()
                        .unwrap()
                        .render(glam::Vec2::ZERO, glam::vec2(640.0, 360.0), true, |ui| {
                            ui.painter()
                                .circle_filled(egui::pos2(80.0, 80.0), 40.0, Color32::BLUE);
                        })
                        .unwrap();
                    self.frames += 1;
                    if self.frames == 5 {
                        event_loop.exit();
                    }
                    window.window().request_redraw();
                }
                _ => {}
            }
        }

        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            if Instant::now() >= self.deadline {
                event_loop.exit();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.deadline));
        }
    }

    #[test]
    #[ignore = "requires a running Wayland compositor and EGL"]
    fn native_window_presents_and_receives_frame_callbacks() {
        use winit::platform::wayland::EventLoopBuilderExtWayland;
        let mut builder = winit::event_loop::EventLoop::builder();
        builder.with_wayland().with_any_thread(true);
        let event_loop = builder.build().unwrap();
        let mut app = Smoke {
            window: None,
            overlay: None,
            frames: 0,
            deadline: Instant::now() + Duration::from_secs(5),
        };
        event_loop.run_app(&mut app).unwrap();
        assert_eq!(app.frames, 5);
    }
}
