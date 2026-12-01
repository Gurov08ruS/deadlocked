use std::{
    num::NonZeroU32, os::unix::net::UnixStream, path::PathBuf, ptr::NonNull, sync::Arc,
    time::Instant,
};

use egui_glow::glow;
use glutin::{
    display::{Display, DisplayApiPreference},
    prelude::*,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::WaylandError,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_callback, wl_compositor, wl_output, wl_region, wl_registry, wl_surface},
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use winit::raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};

use super::window_context::prep_ctx;

struct Output {
    global: u32,
    proxy: wl_output::WlOutput,
    name: String,
    scale: i32,
}

#[derive(Default)]
struct LayerState {
    outputs: Vec<Output>,
    entered_outputs: Vec<wl_output::WlOutput>,
    selected_output: Option<u32>,
    logical_size: [u32; 2],
    scale: i32,
    configured: bool,
    closed: bool,
    frame_ready: bool,
}

struct PrivateDisplay(Display);

impl Drop for PrivateDisplay {
    fn drop(&mut self) {
        let Display::Egl(display) = &self.0;
        // This EGLDisplay belongs exclusively to our dedicated Wayland connection.
        // All its contexts and surfaces are dropped before this field. Termination
        // must precede wl_display_disconnect so Mesa cannot retain stale protocol IDs.
        unsafe {
            display.clone().terminate();
        }
    }
}

/// A separate connection keeps EGL's event queue independent of winit's xdg-shell windows.
/// GPU objects are declared first so they are destroyed before their native handles.
pub struct WaylandOverlay {
    gl_context: glutin::context::PossiblyCurrentContext,
    gl_surface: glutin::surface::Surface<glutin::surface::WindowSurface>,
    _gl_display: PrivateDisplay,
    glow: Arc<glow::Context>,
    painter: egui_glow::Painter,
    egui: egui::Context,
    buffer_size: [u32; 2],
    viewport_size: [u32; 2],
    buffer_scale: i32,
    visible: bool,
    started: Instant,
    viewport: Option<wp_viewport::WpViewport>,
    _layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    surface: wl_surface::WlSurface,
    queue: EventQueue<LayerState>,
    state: LayerState,
    connection: Connection,
}

impl WaylandOverlay {
    pub fn new(accent: egui::Color32) -> Result<Self, String> {
        let connection = match std::env::var_os("DEADLOCKED_OVERLAY_DISPLAY") {
            Some(display) => {
                let mut path = PathBuf::from(display);
                if path.is_relative() {
                    let runtime =
                        std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is missing")?;
                    path = PathBuf::from(runtime).join(path);
                }
                let socket = UnixStream::connect(path).map_err(|e| e.to_string())?;
                Connection::from_socket(socket).map_err(|e| e.to_string())?
            }
            None => Connection::connect_to_env().map_err(|e| e.to_string())?,
        };
        let (globals, mut queue) =
            registry_queue_init::<LayerState>(&connection).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ())
            .map_err(|_| "The compositor does not provide layer-shell. On GNOME 50, run deadlocked --install-gnome-extension, then sign out and back in to load the updated extension.".to_owned())?;
        let compositor: wl_compositor::WlCompositor =
            globals.bind(&qh, 4..=6, ()).map_err(|e| e.to_string())?;
        let mut state = LayerState {
            scale: 1,
            frame_ready: true,
            ..Default::default()
        };
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" {
                state.add_output(globals.registry(), global.name, global.version, &qh);
            }
        }
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
        let output = match std::env::var("DEADLOCKED_OVERLAY_OUTPUT") {
            Ok(name) => {
                let output = state
                    .outputs
                    .iter()
                    .find(|output| output.name == name)
                    .ok_or_else(|| {
                        format!(
                            "Overlay output {name:?} was not found. Available outputs: {}",
                            state
                                .outputs
                                .iter()
                                .map(|output| output.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })?;
                state.selected_output = Some(output.global);
                Some(output.proxy.clone())
            }
            Err(_) => None,
        };
        let surface = compositor.create_surface(&qh, ());
        let region = compositor.create_region(&qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        let layer = shell.get_layer_surface(
            &surface,
            output.as_ref(),
            zwlr_layer_shell_v1::Layer::Overlay,
            "deadlocked_overlay".into(),
            &qh,
            (),
        );
        layer.set_anchor(
            zwlr_layer_surface_v1::Anchor::Top
                | zwlr_layer_surface_v1::Anchor::Bottom
                | zwlr_layer_surface_v1::Anchor::Left
                | zwlr_layer_surface_v1::Anchor::Right,
        );
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        let viewport = globals
            .bind::<wp_viewporter::WpViewporter, _, _>(&qh, 1..=1, ())
            .ok()
            .map(|manager| {
                let viewport = manager.get_viewport(&surface, &qh, ());
                manager.destroy();
                viewport
            });
        surface.commit();
        flush_connection(&connection)?;

        let display_handle = WaylandDisplayHandle::new(
            NonNull::new(connection.backend().display_ptr().cast())
                .ok_or("Missing Wayland display")?,
        );
        let surface_handle = WaylandWindowHandle::new(
            NonNull::new(surface.id().as_ptr().cast()).ok_or("Missing Wayland surface")?,
        );
        // The connection and wl_surface stay alive until after all EGL resources are dropped.
        let gl_display = PrivateDisplay(
            unsafe {
                Display::new(
                    RawDisplayHandle::Wayland(display_handle),
                    DisplayApiPreference::Egl,
                )
            }
            .map_err(|e| e.to_string())?,
        );
        let template = glutin::config::ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_transparency(true)
            .prefer_hardware_accelerated(Some(true))
            .build();
        let config = unsafe { gl_display.0.find_configs(template) }
            .map_err(|e| e.to_string())?
            .max_by_key(|config| config.hardware_accelerated())
            .ok_or("No transparent EGL configuration")?;
        let raw_window = RawWindowHandle::Wayland(surface_handle);
        let attributes = glutin::context::ContextAttributesBuilder::new()
            .with_context_api(glutin::context::ContextApi::OpenGl(Some(
                glutin::context::Version::new(3, 3),
            )))
            .build(Some(raw_window));
        let context = unsafe { gl_display.0.create_context(&config, &attributes) }
            .map_err(|e| e.to_string())?;
        let attributes =
            glutin::surface::SurfaceAttributesBuilder::<glutin::surface::WindowSurface>::new()
                .build(raw_window, NonZeroU32::MIN, NonZeroU32::MIN);
        let gl_surface = unsafe { gl_display.0.create_window_surface(&config, &attributes) }
            .map_err(|e| e.to_string())?;
        let gl_context = context
            .make_current(&gl_surface)
            .map_err(|e| e.to_string())?;
        // wl_surface.frame provides backpressure without a blocking vsync wait on the GUI thread.
        if let Err(error) =
            gl_surface.set_swap_interval(&gl_context, glutin::surface::SwapInterval::DontWait)
        {
            utils::warn!("could not disable EGL swap interval: {error}");
        }
        let glow = Arc::new(unsafe {
            glow::Context::from_loader_function(|name| {
                gl_display
                    .0
                    .get_proc_address(&std::ffi::CString::new(name).unwrap())
            })
        });
        let painter =
            egui_glow::Painter::new(glow.clone(), "", None, true).map_err(|e| e.to_string())?;
        let egui = egui::Context::default();
        prep_ctx(&egui, accent);
        Ok(Self {
            gl_context,
            gl_surface,
            _gl_display: gl_display,
            glow,
            painter,
            egui,
            buffer_size: [1, 1],
            viewport_size: [0, 0],
            buffer_scale: 1,
            visible: false,
            started: Instant::now(),
            viewport,
            _layer: layer,
            surface,
            queue,
            state,
            connection,
        })
    }

    pub fn egui(&self) -> &egui::Context {
        &self.egui
    }
    pub fn glow(&self) -> Arc<glow::Context> {
        self.glow.clone()
    }
    pub fn make_current(&self) -> glutin::error::Result<()> {
        self.gl_context.make_current(&self.gl_surface)
    }

    pub fn render(
        &mut self,
        game_size: [u32; 2],
        visible: bool,
        mut draw: impl FnMut(&mut egui::Ui),
    ) -> Result<(), String> {
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| e.to_string())?;
        flush_connection(&self.connection)?;
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| e.to_string())?;
        if self.state.closed {
            return Err("The compositor closed the overlay surface".into());
        }
        if !self.state.configured || !self.state.frame_ready || (!visible && !self.visible) {
            return Ok(());
        }
        self.make_current().map_err(|e| e.to_string())?;
        // With viewporter we draw at the game's resolution and let the compositor map the
        // buffer to the output. This also handles fractional desktop scaling without copies.
        let size = if let Some(viewport) = &self.viewport {
            if self.viewport_size != self.state.logical_size {
                viewport.set_destination(
                    self.state.logical_size[0] as i32,
                    self.state.logical_size[1] as i32,
                );
                self.viewport_size = self.state.logical_size;
            }
            if visible {
                game_size.map(|size| size.max(1))
            } else {
                [1, 1]
            }
        } else {
            if self.buffer_scale != self.state.scale {
                self.surface.set_buffer_scale(self.state.scale);
                self.buffer_scale = self.state.scale;
            }
            self.state
                .logical_size
                .map(|size| size * self.state.scale as u32)
        };
        if size
            .iter()
            .any(|dimension| *dimension as usize > self.painter.max_texture_side())
        {
            return Err("The overlay resolution exceeds the GPU texture limit".into());
        }
        let pixels_per_point = size[0] as f32 / game_size[0].max(1) as f32;
        self.egui.set_pixels_per_point(pixels_per_point);
        if self.buffer_size != size {
            self.gl_surface.resize(
                &self.gl_context,
                NonZeroU32::new(size[0]).unwrap(),
                NonZeroU32::new(size[1]).unwrap(),
            );
            self.buffer_size = size;
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32, size[1] as f32) / pixels_per_point,
            )),
            time: Some(self.started.elapsed().as_secs_f64()),
            max_texture_side: Some(self.painter.max_texture_side()),
            ..Default::default()
        };
        let mut output = self.egui.run_ui(input, |ui| {
            if visible {
                draw(ui);
            }
        });
        let primitives = self.egui.tessellate(output.shapes, output.pixels_per_point);
        self.painter.clear(size, [0.0; 4]);
        self.painter.paint_and_update_textures(
            size,
            output.pixels_per_point,
            &primitives,
            &mut output.textures_delta,
        );
        self.surface.frame(&self.queue.handle(), ());
        self.state.frame_ready = false;
        self.visible = visible;
        self.gl_surface
            .swap_buffers(&self.gl_context)
            .map_err(|e| e.to_string())?;
        flush_connection(&self.connection)?;
        Ok(())
    }
}

fn flush_connection(connection: &Connection) -> Result<(), String> {
    match connection.flush() {
        Ok(()) => Ok(()),
        Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

impl Drop for WaylandOverlay {
    fn drop(&mut self) {
        if self.make_current().is_ok() {
            self.painter.destroy();
            let _ = self.gl_context.make_not_current_in_place();
        }
        // Closing the dedicated connection releases the protocol objects after EGL teardown.
    }
}

impl LayerState {
    fn add_output(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        version: u32,
        qh: &QueueHandle<Self>,
    ) {
        let proxy = registry.bind(name, version.min(4), qh, ());
        self.outputs.push(Output {
            global: name,
            proxy,
            name: String::new(),
            scale: 1,
        });
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for LayerState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => state.add_output(registry, name, version, qh),
            wl_registry::Event::GlobalRemove { name } => {
                if state.selected_output == Some(name) {
                    state.closed = true;
                }
                state.outputs.retain(|output| output.global != name);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for LayerState {
    fn event(
        state: &mut Self,
        proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(output) = state
            .outputs
            .iter_mut()
            .find(|output| output.proxy == *proxy)
        {
            match event {
                wl_output::Event::Name { name } => output.name = name,
                wl_output::Event::Scale { factor } => output.scale = factor.max(1),
                _ => {}
            }
        }
        state.scale = state
            .outputs
            .iter()
            .filter(|output| state.entered_outputs.contains(&output.proxy))
            .map(|output| output.scale)
            .max()
            .unwrap_or(1);
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for LayerState {
    fn event(
        state: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::Enter { output } => {
                if !state.entered_outputs.contains(&output) {
                    state.entered_outputs.push(output);
                }
            }
            wl_surface::Event::Leave { output } => {
                state.entered_outputs.retain(|entered| *entered != output)
            }
            wl_surface::Event::PreferredBufferScale { factor } => state.scale = factor.max(1),
            _ => {}
        }
        if !state.entered_outputs.is_empty() {
            state.scale = state
                .outputs
                .iter()
                .filter(|output| state.entered_outputs.contains(&output.proxy))
                .map(|output| output.scale)
                .max()
                .unwrap_or(1);
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for LayerState {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                state.logical_size = [width.max(1), height.max(1)];
                state.configured = true;
                state.frame_ready = true;
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for LayerState {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.frame_ready = true;
        }
    }
}

wayland_client::delegate_noop!(LayerState: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(LayerState: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(LayerState: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
wayland_client::delegate_noop!(LayerState: ignore wp_viewporter::WpViewporter);
wayland_client::delegate_noop!(LayerState: ignore wp_viewport::WpViewport);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a running Wayland compositor with layer-shell and EGL"]
    fn layer_surface_renders_resizes_and_reopens() {
        for _ in 0..2 {
            let mut overlay = WaylandOverlay::new(egui::Color32::BLUE).unwrap();
            let mut frames = 0;
            for tick in 0..100 {
                let size = if tick < 50 { [640, 360] } else { [800, 450] };
                overlay
                    .render(size, true, |ui| {
                        frames += 1;
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(20.0, 20.0),
                                egui::vec2(200.0, 100.0),
                            ),
                            0.0,
                            egui::Color32::from_rgba_unmultiplied(40, 100, 220, 180),
                        );
                    })
                    .unwrap();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(frames > 3, "received only {frames} frame callbacks");
            assert!(overlay.state.configured);
            assert!(overlay.state.logical_size.iter().all(|size| *size > 1));
            if overlay.viewport.is_some() {
                assert_eq!(overlay.buffer_size, [800, 450]);
            }
            for _ in 0..20 {
                overlay
                    .render([800, 450], false, |_| panic!("drew while unfocused"))
                    .unwrap();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(!overlay.visible);
            let frames_before_refocus = frames;
            for _ in 0..20 {
                overlay.render([800, 450], true, |_| frames += 1).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(
                frames > frames_before_refocus,
                "rendering did not resume on focus"
            );
        }
    }
}
