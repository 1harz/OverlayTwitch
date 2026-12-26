#![windows_subsystem = "windows"]

mod chat;
mod config;
mod gdi;
mod overlay;
mod panel;

fn main() -> windows::core::Result<()> {
    panel::run()
}
