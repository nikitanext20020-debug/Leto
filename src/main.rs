#![cfg_attr(windows, windows_subsystem = "windows")]
mod bridge;
mod checks;
mod health;
mod library;
mod mail;
mod policy;
mod profile;
mod servers;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod win;
#[cfg(windows)]
fn main() {
    win::run()
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Leto requires Windows 10/11 x64.")
}
