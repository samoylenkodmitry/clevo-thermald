//! Protocol shared by the unprivileged panel and the hardware service.
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

pub const SOCKET: &str = "/run/clevo-control/control.sock";
pub const PANEL_TITLE: &str = "Clevo Control";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Silent,
    Fast,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Silent => "Silent",
            Self::Fast => "Loud and fast",
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub busy: u32,
    pub avg_cpu: u16,
    pub gpu_asleep: bool,
    pub mode: Mode,
    pub cpu: Option<u16>, // tenths of a degree
    pub gpu: Option<u16>,
    pub cpu_rpm: Option<u32>,
    pub gpu_rpm: Option<u32>,
    pub threads: u32,
    pub boost: bool,
    pub max_mhz: u32,
    pub limited: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u16,
    pub name: String,
}
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Firmware {
    pub current: Option<u16>,
    pub next: Option<u16>,
    pub order: Vec<u16>,
    pub entries: Vec<Entry>,
}
impl Firmware {
    pub fn default_id(&self) -> Option<u16> {
        self.order
            .iter()
            .copied()
            .find(|id| self.entries.iter().any(|e| e.id == *id))
    }
    pub fn name(&self, id: u16) -> String {
        self.entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| format!("EFI {id:04X}"))
    }
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut out = Self::default();
        fn code(x: &str) -> Option<u16> {
            (x.len() == 4 && x.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u16::from_str_radix(x, 16).ok())
                .flatten()
        }
        for line in raw.lines() {
            if let Some(x) = line.strip_prefix("BootCurrent: ") {
                out.current = code(x.trim());
            } else if let Some(x) = line.strip_prefix("BootNext: ") {
                out.next = Some(code(x.trim()).ok_or("Malformed BootNext")?);
            } else if let Some(x) = line.strip_prefix("BootOrder: ") {
                out.order = x.trim().split(',').filter_map(code).collect();
            } else if let Some(x) = line.strip_prefix("Boot") {
                let Some((id, tail)) = x.split_once('*') else {
                    continue;
                };
                let Some(id) = code(id) else { continue };
                let name = tail.trim_start().split('\t').next().unwrap_or("").trim();
                if !name.is_empty() && !out.entries.iter().any(|e| e.id == id) {
                    out.entries.push(Entry {
                        id,
                        name: name.to_owned(),
                    });
                }
            }
        }
        if out.entries.is_empty() {
            return Err("No active EFI boot entries found".into());
        }
        let default = out.default_id();
        out.entries.sort_by_key(|e| {
            let n = e.name.to_ascii_lowercase();
            if n.contains("cranos") {
                0
            } else if n.contains("windows boot") {
                1
            } else if Some(e.id) == default {
                2
            } else {
                3 + out
                    .order
                    .iter()
                    .position(|v| *v == e.id)
                    .unwrap_or(out.order.len())
            }
        });
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    Status,
    Mode(Mode),
    Firmware,
    Boot {
        expected: Option<u16>,
        target: Option<Entry>,
        restart: bool,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Reply {
    State(Status),
    Firmware(Firmware),
    Done(String),
    Error(String),
}

pub fn request(req: &Request) -> Result<Reply, String> {
    let mut stream =
        UnixStream::connect(SOCKET).map_err(|e| format!("Service unavailable ({e})"))?;
    let timeout = Some(Duration::from_secs(12));
    stream
        .set_read_timeout(timeout)
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(timeout)
        .map_err(|e| e.to_string())?;
    stream
        .write_all(&serde_json::to_vec(req).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    stream
        .take(131072)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    match serde_json::from_slice(&buf).map_err(|e| e.to_string())? {
        Reply::Error(e) => Err(e),
        r => Ok(r),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_efi_shape_and_order() {
        let f=Firmware::parse("BootCurrent: 0003\nBootNext: 00AF\nBootOrder: 0009,0003,00AF,0002\nBoot0009  Offline\nBoot0003* Arch UKI\tHD(1)\nBoot0002* Windows Boot Manager\tHD(1)\nBoot00AF* CranOS Bare-Metal AI\tHD(1)\nBootXXXX* bad").unwrap();
        assert_eq!(f.current, Some(3));
        assert_eq!(f.default_id(), Some(3));
        assert_eq!(f.next, Some(175));
        assert_eq!(
            f.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [175, 2, 3]
        );
        assert_eq!(f.name(175), "CranOS Bare-Metal AI");
        assert!(Firmware::parse("BootNext: bad\nBoot0000* Enabled").is_err());
        assert!(Firmware::parse("Boot0001  Disabled").is_err());
    }
}
