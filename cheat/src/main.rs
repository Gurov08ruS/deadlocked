use std::sync::Arc;

use shared::Data;
use utils::{
    Channel, Mutex,
    log::{Level, LoggerOptions},
};
use winit::platform::{
    wayland::{EventLoopBuilderExtWayland, EventLoopExtWayland},
    x11::EventLoopBuilderExtX11,
};

use crate::{config::BASE_PATH, os::mouse::check_uinput, parser::clear_cache, ui::app::App};

mod audio;
mod config;
mod constants;
mod cs2;
mod font;
mod game;
mod math;
mod message;
mod os;
mod parser;
mod radar;
mod ui;
mod update;

#[cfg(not(target_os = "linux"))]
compile_error!("only linux is supported.");

fn main() {
    if std::env::args().any(|arg| arg == "--install-gnome-extension") {
        if let Err(error) = ui::gnome_overlay::install() {
            eprintln!("Could not install the GNOME overlay extension: {error}");
            std::process::exit(1);
        }
        return;
    }
    let debug = std::env::args().any(|arg| arg == "--debug");
    utils::log::init_ext(
        LoggerOptions::default()
            .level(if debug { Level::Debug } else { Level::Info })
            .file(BASE_PATH.join("deadlocked.log"))
            .truncate(true),
    )
    .expect("failed to initialize logger");

    if std::env::args().any(|arg| arg == "--clear-cache") {
        utils::info!("clearing bvh cache");
        clear_cache();
    }

    if !check_uinput() {
        return;
    }

    let (channel_gui_game, channel_game) = Channel::new();
    let (channel_gui_radar, channel_radar) = Channel::new();
    let data = Arc::new(Mutex::new(Data::default()));
    let data_game = data.clone();
    let data_radar = data.clone();

    std::thread::spawn(move || {
        game::GameManager::new(channel_game, data_game).run();
    });

    std::thread::spawn(move || {
        radar::Radar::new(channel_radar, data_radar).run();
    });

    let mut event_loop_builder = winit::event_loop::EventLoop::builder();
    if std::env::args().any(|arg| arg == "--wayland") {
        event_loop_builder.with_wayland();
    } else if std::env::args().any(|arg| arg == "--x11") {
        event_loop_builder.with_x11();
    }
    let event_loop = match event_loop_builder.build() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            utils::error!("failed to create event loop: {err}");
            return;
        }
    };
    utils::info!(
        "window backend: {}",
        if event_loop.is_wayland() {
            "Wayland"
        } else {
            "X11"
        }
    );
    event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
    let mut app = App::new(channel_gui_game, channel_gui_radar, data);
    event_loop.run_app(&mut app).unwrap();
}
