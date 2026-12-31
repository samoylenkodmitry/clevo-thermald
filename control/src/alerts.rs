// Desktop notifications and process sampling belong to the user session.
// Nothing here can block the privileged temperature control loop.
use clevo_control::{Mode, PANEL_TITLE, Status};
use std::{
    collections::HashMap,
    process::Command,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Alerts {
    emergency: bool,
    capped: bool,
    samples: HashMap<String, u32>,
    last: Option<Instant>,
}
fn top_process() -> Option<String> {
    let out = Command::new("/usr/bin/ps")
        .args(["-eo", "pid=,comm=", "--sort=-%cpu"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (pid, name) = text.lines().next()?.trim().split_once(' ')?;
    let name: String = name
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || ".-_ ".contains(*c))
        .take(32)
        .collect();
    Some(format!("{name} (PID {})", pid.parse::<u32>().ok()?))
}
fn notify(tag: &str, title: &str, body: &str, emergency: bool) {
    let (level, timeout) = if emergency {
        ("critical", "0")
    } else {
        ("low", "8000")
    };
    let _ = Command::new("notify-send")
        .args([
            "-a",
            PANEL_TITLE,
            "-u",
            level,
            "-t",
            timeout,
            "-h",
            &format!("string:x-dunst-stack-tag:clevo-{tag}"),
            title,
            body,
        ])
        .status();
}
impl Alerts {
    fn transitions(&mut self, s: &Status) -> Vec<(&'static str, &'static str, bool)> {
        let mut events = Vec::new();
        let emergency = s.limited || s.gpu.is_some_and(|v| v >= 900);
        if self.emergency != emergency {
            self.emergency = emergency;
            events.push((
                "fan",
                if emergency {
                    "Thermal protection active"
                } else {
                    "Thermal protection cleared"
                },
                emergency,
            ));
        }
        let throttled = s.max_mhz == 2200
            && s.mode == Mode::Silent
            && s.busy >= 30
            && (s.cpu.is_none_or(|v| v >= 900) || s.avg_cpu >= 900);
        if throttled && !self.capped {
            self.capped = true;
            events.push(("clock", "CPU limited to 2.2 GHz under load", true));
        } else if self.capped && s.max_mhz == 3500 {
            self.capped = false;
            events.push(("clock", "CPU clock limit restored", false));
        }
        events
    }
    pub fn observe(&mut self, s: &Status) {
        if s.avg_cpu < 850 {
            self.samples.clear();
            self.last = None;
        } else if s.busy >= 15
            && self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.last = Some(Instant::now());
            if let Some(top) = top_process() {
                *self.samples.entry(top).or_default() += 1;
            }
        }
        let events = self.transitions(s);
        if events.is_empty() {
            return;
        }
        let mut top: Vec<_> = self.samples.iter().collect();
        top.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        let names = top
            .iter()
            .take(2)
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let temperature = |v: Option<u16>| {
            v.map_or_else(
                || "unavailable".into(),
                |v| format!("{:.1} °C", f32::from(v) / 10.),
            )
        };
        let mut body = format!("CPU {}    GPU {}", temperature(s.cpu), temperature(s.gpu));
        if !names.is_empty() {
            body.push_str(&format!("\nHigh CPU use by {names}"));
        }
        for (tag, title, critical) in events {
            notify(tag, title, &body, critical);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alert_only_on_transitions_and_never_for_normal_idle() {
        let mut a = Alerts::default();
        let mut s = Status {
            mode: Mode::Silent,
            max_mhz: 2200,
            cpu: Some(700),
            ..Default::default()
        };
        assert!(a.transitions(&s).is_empty());
        s.busy = 65;
        s.cpu = Some(900);
        assert_eq!(a.transitions(&s)[0].0, "clock");
        s.limited = true;
        assert_eq!(a.transitions(&s)[0].0, "fan");
        assert!(a.transitions(&s).is_empty());
        s.cpu = Some(700);
        s.limited = false;
        s.max_mhz = 3500;
        assert_eq!(a.transitions(&s).len(), 2);
    }
}
