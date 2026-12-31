mod alerts;
mod model;
mod panel;
mod tray;

use clevo_control::{PANEL_TITLE, Reply, Request, request};
use std::{env, fs::File, process::Command};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arg = env::args().nth(1);
    let role = match arg.as_deref() {
        Some("--status") => {
            if let Reply::State(s) = request(&Request::Status)? {
                println!("{s:?}");
            }
            if let Reply::Firmware(f) = request(&Request::Firmware)? {
                println!(
                    "Current {:?}, next {:?}, {} active entries",
                    f.current,
                    f.next,
                    f.entries.len()
                );
            }
            return Ok(());
        }
        None => "panel",
        Some("--preview") => "preview",
        Some("--tray") => "tray",
        _ => return Err("Usage: clevo-control [--tray | --preview | --status]".into()),
    };
    let title = if role == "preview" {
        "Clevo Control Preview"
    } else {
        PANEL_TITLE
    };
    let path =
        std::path::PathBuf::from(env::var_os("XDG_RUNTIME_DIR").ok_or("Missing XDG_RUNTIME_DIR")?)
            .join(format!("clevo-control-{role}.lock"));
    let lock = File::create(path)?;
    if let Err(e) = lock.try_lock() {
        if !matches!(e, std::fs::TryLockError::WouldBlock) {
            return Err(e.into());
        }
        if role != "tray" {
            Command::new("wmctrl").args(["-F", "-a", title]).status()?;
        }
        return Ok(());
    }
    if role == "tray" {
        tray::run()?;
    } else {
        panel::run(title, role == "preview")?;
    }
    Ok(())
}
