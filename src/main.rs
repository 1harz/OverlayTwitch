#![windows_subsystem = "windows"]

mod chat;
mod config;
mod gdi;
mod overlay;
mod panel;
mod tiktok;
mod twitch;

fn main() -> windows::core::Result<()> {
    panel::run()
}
