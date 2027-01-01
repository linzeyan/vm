//! The window of vm.exe.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod app;
mod docker;
mod host;
mod kinds;
mod kube;
mod look;
mod pages;
#[cfg(all(test, unix))]
mod tests;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod window;

fn main() {
    #[cfg(windows)]
    window::run();
}
