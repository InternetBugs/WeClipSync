#![cfg_attr(windows, windows_subsystem = "windows")]

mod clipboard;
mod file_panel;
mod settings;
mod shell;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    shell::launch()
}
