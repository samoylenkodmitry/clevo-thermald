//! Hardware access is restricted to the verified Clevo board and CPU layout.
use super::policy::Plan;
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    process::Command,
};

const CPUS: &str = "/sys/devices/system/cpu";
fn read(path: impl AsRef<Path>) -> io::Result<String> {
    Ok(fs::read_to_string(path)?.trim().to_string())
}
fn write(path: impl AsRef<Path>, value: impl ToString) -> io::Result<()> {
    let path = path.as_ref();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        // acpi_call interprets each write as a new command. A separate newline
        // write would replace the result with AE_BAD_PARAMETER.
        .and_then(|mut file| file.write_all(format!("{}\n", value.to_string()).as_bytes()))
        .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))
}
fn acpi(args: &str) -> io::Result<String> {
    write("/proc/acpi/call", format!("\\_SB.WMI.WMBB 0x0 {args}"))?;
    acpi_reply(fs::File::open("/proc/acpi/call")?)
}

fn acpi_reply(mut input: impl Read) -> io::Result<String> {
    // acpi_call returns EOF if the first buffer cannot hold the whole reply.
    // read_to_string starts with 32 bytes for zero-length proc files.
    let mut buf = [0; 4096];
    let len = input.read(&mut buf)?;
    let r = std::str::from_utf8(&buf[..len])
        .map_err(io::Error::other)?
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    if r.starts_with("Error") || r.is_empty() {
        return Err(io::Error::other(format!("EC command failed: {r}")));
    }
    Ok(r)
}
pub fn verify() -> io::Result<()> {
    if read("/sys/class/dmi/id/board_name")? != "NH5xAx"
        || read(format!("{CPUS}/present"))? != "0-31"
        || read(format!("{CPUS}/cpufreq/policy0/scaling_driver"))? != "acpi-cpufreq"
        || !read("/proc/cpuinfo")?.contains("Ryzen 9 3950X")
    {
        return Err(io::Error::other(
            "Unsupported board, CPU or frequency driver",
        ));
    }
    let supported = read(format!(
        "{CPUS}/cpufreq/policy0/scaling_available_frequencies"
    ))?;
    if !["3500000", "2800000", "2200000"]
        .iter()
        .all(|v| supported.split_whitespace().any(|s| s == *v))
    {
        return Err(io::Error::other("Unexpected frequency table"));
    }
    if !Path::new("/proc/acpi/call").exists()
        && !Command::new("/usr/bin/modprobe")
            .arg("acpi_call")
            .status()?
            .success()
    {
        return Err(io::Error::other("Install acpi_call for the running kernel"));
    }
    Ok(())
}
fn topology() -> io::Result<()> {
    for n in 0..32 {
        if read(format!("{CPUS}/cpu{n}/topology/core_id"))? != (n / 2).to_string() {
            return Err(io::Error::other("Unexpected core topology"));
        }
    }
    Ok(())
}
fn online(count: u32) -> io::Result<()> {
    for n in 2..count {
        let f = format!("{CPUS}/cpu{n}/online");
        if read(&f)? != "1" {
            write(f, 1)?;
        }
    }
    for n in (count..32).rev() {
        let f = format!("{CPUS}/cpu{n}/online");
        if read(&f)? != "0" {
            write(f, 0)?;
        }
    }
    if read(format!("{CPUS}/online"))? != format!("0-{}", count - 1) {
        return Err(io::Error::other("CPU online check failed"));
    }
    Ok(())
}
fn boost(on: bool) -> io::Result<()> {
    write(format!("{CPUS}/cpufreq/boost"), u8::from(on))
}
fn cap(n: u32, mhz: u32) -> io::Result<()> {
    // CPU frequency QoS workers can update scaling_max_freq after write returns.
    // Submit the complete batch before checking any policy.
    let target = (mhz * 1000).to_string();
    let paths: Vec<_> = (0..n)
        .map(|i| format!("{CPUS}/cpufreq/policy{i}/scaling_max_freq"))
        .collect();
    for path in &paths {
        write(path, &target)?;
    }
    let start = std::time::Instant::now();
    for path in paths {
        loop {
            let actual = read(&path)?;
            if actual == target {
                break;
            }
            if start.elapsed() > std::time::Duration::from_secs(2) {
                return Err(io::Error::other(format!(
                    "{path} stayed at {actual}, expected {target}"
                )));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    Ok(())
}
fn fans(c: u8, g: u8) -> io::Result<()> {
    let r = acpi(&format!("0x68 0x{g:02x}{g:02x}{g:02x}{c:02x}"))?;
    if r != "0x68" {
        return Err(io::Error::other(format!("Fan controller replied {r}")));
    }
    Ok(())
}
pub fn recover() -> io::Result<()> {
    verify()?;
    let ec = acpi("0x69 0x0000000f");
    let off = boost(false);
    let cores = online(32);
    let limit = cap(32, 2200);
    ec?;
    off?;
    cores?;
    limit
}
pub fn init() -> io::Result<()> {
    verify()?;
    fans(255, 255)?;
    boost(false)?;
    online(32)?;
    cap(32, 2200)?;
    topology()
}
fn cpu_sample() -> io::Result<(u64, u64)> {
    let s = read("/proc/stat")?;
    let parts: Vec<u64> = s
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|s| s.parse().ok())
        .collect();
    if parts.len() != 8 {
        return Err(io::Error::other("Missing CPU counters"));
    }
    Ok((parts[3] + parts[4], parts.iter().sum()))
}
fn temperature() -> Option<u16> {
    let hw = fs::read_dir("/sys/class/hwmon")
        .ok()?
        .flatten()
        .find(|d| read(d.path().join("name")).is_ok_and(|v| v == "k10temp"))?;
    hottest(hw.path().as_path())
}

fn hottest(hw: &Path) -> Option<u16> {
    fs::read_dir(hw)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let channel = name
                .to_str()?
                .strip_prefix("temp")?
                .strip_suffix("_input")?;
            channel.parse::<u32>().ok()?;
            let value = read(entry.path()).ok()?.parse::<u32>().ok()?;
            (1000..=130000)
                .contains(&value)
                .then_some((value / 100) as u16)
        })
        .max()
}
fn rpm(hi: u8, lo: u8) -> Option<u32> {
    let raw = u16::from_be_bytes([hi, lo]);
    (raw != 0).then(|| (2_156_250.0 / f64::from(raw)).round() as u32)
}
#[derive(Default)]
pub struct Sensors {
    pub cpu: Option<u16>,
    pub gpu: Option<u16>,
    pub cpu_rpm: Option<u32>,
    pub gpu_rpm: Option<u32>,
    pub asleep: bool,
    pub busy: u32,
}
fn telemetry(text: &str) -> Option<Sensors> {
    let bytes: Vec<u8> = text
        .strip_prefix('{')?
        .split(',')
        .take(22)
        .map(|v| u8::from_str_radix(v.trim().strip_prefix("0x")?, 16).ok())
        .collect::<Option<_>>()?;
    if bytes.len() != 22 {
        return None;
    }
    Some(Sensors {
        cpu_rpm: rpm(bytes[2], bytes[3]),
        gpu_rpm: rpm(bytes[4], bytes[5]),
        gpu: (1..120)
            .contains(&bytes[21])
            .then_some(u16::from(bytes[21]) * 10),
        ..Default::default()
    })
}
#[derive(Default)]
pub struct Device {
    sample: Option<(u64, u64)>,
    last: Option<Plan>,
    last_fans: Option<(u8, u8)>,
    ticks: u32,
}
impl Device {
    pub fn read(&mut self) -> io::Result<Sensors> {
        let now = cpu_sample()?;
        let mut result = acpi("0x0c 0x0")
            .ok()
            .and_then(|text| telemetry(&text))
            .unwrap_or_default();
        result.cpu = temperature();
        result.asleep = read("/sys/bus/pci/devices/0000:07:00.0/power/runtime_status")
            .is_ok_and(|v| v == "suspended");
        if result.asleep {
            result.gpu = None;
        }
        if let Some((idle, total)) = self.sample.replace(now) {
            let all = now.1.saturating_sub(total);
            result.busy =
                (all.saturating_sub(now.0.saturating_sub(idle)) * 100 / all.max(1)) as u32;
        }
        Ok(result)
    }
    pub fn duty(&self) -> (u8, u8) {
        self.last_fans.unwrap_or_default()
    }
    pub fn apply(&mut self, p: Plan) -> io::Result<()> {
        self.ticks = self.ticks.wrapping_add(1);
        let (c, g) = p.fans;
        if self.last_fans.is_none_or(|(x, y)| {
            x.abs_diff(c) >= 8
                || y.abs_diff(g) >= 8
                || (c == 255 && x != 255)
                || (g == 255 && y != 255)
                || (c >= 190 && x < 190)
                || (g >= 185 && y < 185)
        }) || self.ticks.is_multiple_of(30)
        {
            fans(c, g)?;
            self.last_fans = Some(p.fans);
        }
        let old = self.last;
        let changed = old.is_none_or(|v| v.threads != p.threads);
        if !p.boost && old.is_none_or(|v| v.boost) {
            boost(false)?;
        }
        if changed {
            online(p.threads)?;
            self.sample = Some(cpu_sample()?);
        }
        if changed || old.is_none_or(|v| v.mhz != p.mhz) {
            cap(p.threads, p.mhz)?;
        }
        if p.boost && old.is_none_or(|v| !v.boost) {
            boost(true)?;
        }
        if self.ticks.is_multiple_of(10) {
            let actual = read(format!("{CPUS}/online"))?;
            if actual != format!("0-{}", p.threads - 1) {
                online(p.threads)?;
                cap(p.threads, p.mhz)?;
            }
            if read(format!("{CPUS}/cpufreq/boost"))? != u8::from(p.boost).to_string() {
                boost(p.boost)?;
            }
            if read(format!("{CPUS}/cpufreq/policy0/scaling_max_freq"))?
                != (p.mhz * 1000).to_string()
            {
                cap(p.threads, p.mhz)?;
            }
        }
        self.last = Some(p);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_proc_response_must_fit_in_first_read() {
        struct ProcReply(Vec<u8>);
        impl Read for ProcReply {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let size = self.0.len();
                if buf.len() < size {
                    return Ok(0);
                }
                buf[..size].copy_from_slice(&self.0);
                self.0.clear();
                Ok(size)
            }
        }
        let raw = format!(
            "{{0x00, 0x00, 0x01, 0xda, 0x01, 0x96, {}0x40, {}\0",
            "0x00, ".repeat(15),
            "0x00, ".repeat(20)
        );
        let text = acpi_reply(ProcReply(raw.into_bytes())).unwrap();
        let data = telemetry(&text).unwrap();
        assert_eq!(data.gpu, Some(640));
        assert_eq!(data.cpu_rpm, Some(4549));
        assert!(acpi_reply(ProcReply(b"Error: AE_BAD_PARAMETER\0".to_vec())).is_err());
    }
    #[test]
    fn decodes_ec_bytes() {
        let t=telemetry("{0x00, 0x00, 0x01, 0xda, 0x01, 0x96, 0x00, 0x00, 0x00, 0x75, 0x49, 0x30, 0x00, 0x00, 0x00, 0x00, 0x75, 0x46, 0x5f, 0xff, 0x01, 0x50, 0x00").unwrap();
        assert_eq!(t.cpu_rpm, Some(4549));
        assert_eq!(t.gpu_rpm, Some(5311));
        assert_eq!(t.gpu, Some(800));
        assert!(telemetry("Error").is_none());
        assert!(telemetry("{0x01}").is_none());
    }

    #[test]
    fn uses_hottest_valid_core_or_package_sensor() {
        let dir = std::env::temp_dir().join(format!("clevo-sensors-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for (name, v) in [
            ("temp1_input", "68125"),
            ("temp3_input", "incorrect"),
            ("temp4_input", "88125"),
            ("temp1_max", "99000"),
        ] {
            fs::write(dir.join(name), v).unwrap();
        }
        assert_eq!(hottest(&dir), Some(881));
        fs::remove_dir_all(dir).unwrap();
    }
}
