use clevo_control::{Entry, Firmware};
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, String>;

pub trait Platform {
    fn read(&self) -> Result<Firmware>;
    fn set(&self, id: Option<u16>) -> Result<()>;
    fn check_browser(&self) -> Result<()>;
    fn reboot(&self) -> Result<()>;
}
pub struct Linux;
fn run(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr)
            .trim()
            .chars()
            .take(130)
            .collect::<String>();
        return Err(if msg.is_empty() {
            format!("{program} failed")
        } else {
            msg
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
impl Platform for Linux {
    fn read(&self) -> Result<Firmware> {
        Firmware::parse(&run("/usr/bin/efibootmgr", &[])?)
    }
    fn set(&self, id: Option<u16>) -> Result<()> {
        match id {
            Some(id) => run("/usr/bin/efibootmgr", &["--bootnext", &format!("{id:04X}")])?,
            None => run("/usr/bin/efibootmgr", &["--delete-bootnext"])?,
        };
        Ok(())
    }
    fn check_browser(&self) -> Result<()> {
        match Command::new("/usr/bin/pgrep")
            .args(["-ifa", "[t]horium"])
            .stdout(Stdio::null())
            .status()
            .ok()
            .and_then(|s| s.code())
        {
            Some(1) => Ok(()),
            Some(0) => {
                Err("Close Thorium yourself before restarting. No restart was requested.".into())
            }
            _ => Err("Could not check Thorium. Restart cancelled.".into()),
        }
    }
    fn reboot(&self) -> Result<()> {
        run(
            "/usr/bin/systemctl",
            &["--no-block", "--check-inhibitors=yes", "reboot"],
        )
        .map(|_| ())
    }
}

pub fn apply(
    os: &impl Platform,
    expected: Option<u16>,
    target: Option<Entry>,
    restart: bool,
) -> Result<String> {
    let f = os.read()?;
    if f.next != expected {
        return Err("Next boot changed elsewhere. Select the entry again.".into());
    }
    if let Some(ref entry) = target {
        if !f.entries.contains(entry) {
            return Err("The selected boot entry has changed. Refresh the list.".into());
        }
    } else if restart {
        return Err("Select an active boot entry first.".into());
    }
    let wanted = target.as_ref().map(|e| e.id);
    if restart {
        os.check_browser()?;
    }
    let changed = wanted != expected;
    let finish = || -> Result<String> {
        if changed {
            os.set(wanted)?;
        }
        let check = os.read()?;
        if check.next != wanted
            || check.order != f.order
            || target
                .as_ref()
                .is_some_and(|entry| !check.entries.contains(entry))
        {
            return Err("Could not verify the one-time boot setting.".into());
        }
        if restart {
            os.check_browser()?;
            os.reboot()?;
            return Ok("Restart requested".into());
        }
        Ok(match target {
            Some(entry) => format!("Next boot set to {}", entry.name),
            None => "Normal boot order restored".into(),
        })
    };
    match finish() {
        Err(e) if changed => {
            // Do not undo another program's newer choice.
            match os.read() {
                Ok(now) if now.next == expected => (),
                Ok(now)
                    if now.next == wanted
                        && os.set(expected).is_ok()
                        && os.read().is_ok_and(|after| after.next == expected) => {}
                _ => return Err(format!("{e} Check the next boot setting.")),
            }
            Err(e)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    struct Mock {
        fw: RefCell<Firmware>,
        browser: Cell<bool>,
        fail: Cell<bool>,
        rebooted: Cell<bool>,
    }
    impl Platform for Mock {
        fn read(&self) -> Result<Firmware> {
            Ok(self.fw.borrow().clone())
        }
        fn set(&self, id: Option<u16>) -> Result<()> {
            self.fw.borrow_mut().next = id;
            Ok(())
        }
        fn check_browser(&self) -> Result<()> {
            if self.browser.get() {
                Err("busy".into())
            } else {
                Ok(())
            }
        }
        fn reboot(&self) -> Result<()> {
            if self.fail.get() {
                return Err("inhibited".into());
            }
            self.rebooted.set(true);
            Ok(())
        }
    }
    // Race a second process against the read-back after a successful write.
    struct RacingFirmware {
        state: RefCell<Firmware>,
        concurrent: bool,
        writes: Cell<usize>,
    }
    impl Platform for RacingFirmware {
        fn read(&self) -> Result<Firmware> {
            Ok(self.state.borrow().clone())
        }
        fn set(&self, id: Option<u16>) -> Result<()> {
            self.writes.set(self.writes.get() + 1);
            self.state.borrow_mut().next = if self.concurrent { Some(3) } else { id };
            Ok(())
        }
        fn check_browser(&self) -> Result<()> {
            if self.writes.get() == 0 {
                Ok(())
            } else {
                Err("Browser opened".into())
            }
        }
        fn reboot(&self) -> Result<()> {
            panic!("Unsafe restart")
        }
    }
    #[test]
    fn respect_a_newer_choice_and_recheck_browser() {
        for concurrent in [false, true] {
            let fw=Firmware::parse("BootCurrent: 0003\nBootNext: 0002\nBootOrder: 0003,0002,0005\nBoot0005* CranOS\nBoot0002* Windows\nBoot0003* Arch").unwrap();
            let target = fw.entries[0].clone();
            let platform = RacingFirmware {
                state: RefCell::new(fw),
                concurrent,
                writes: Cell::new(0),
            };
            assert!(apply(&platform, Some(2), Some(target), true).is_err());
            assert_eq!(
                platform.read().unwrap().next,
                Some(if concurrent { 3 } else { 2 })
            );
            assert_eq!(platform.writes.get(), if concurrent { 1 } else { 2 });
        }
    }
    #[test]
    fn change_clear_guard_and_rollback() {
        let fw = Firmware::parse(
            "BootCurrent: 0003\nBootOrder: 0003,0005,0002\nBoot0005* CranOS\nBoot0002* Windows",
        )
        .unwrap();
        let a = fw.entries[0].clone();
        let b = fw.entries[1].clone();
        let m = Mock {
            fw: RefCell::new(fw),
            browser: Cell::new(false),
            fail: Cell::new(false),
            rebooted: Cell::new(false),
        };
        assert!(
            apply(
                &m,
                None,
                Some(Entry {
                    id: 55,
                    name: "unknown".into()
                }),
                true
            )
            .is_err()
        );
        apply(&m, None, Some(a.clone()), false).unwrap();
        assert_eq!(m.read().unwrap().next, Some(5));
        assert!(apply(&m, None, Some(b.clone()), true).is_err());
        m.browser.set(true);
        assert!(apply(&m, Some(5), Some(b.clone()), true).is_err());
        assert_eq!(m.read().unwrap().next, Some(5));
        m.browser.set(false);
        m.fail.set(true);
        assert!(apply(&m, Some(5), Some(b.clone()), true).is_err());
        assert_eq!(m.read().unwrap().next, Some(5));
        apply(&m, Some(5), None, false).unwrap();
        assert_eq!(m.read().unwrap().next, None);
        assert!(!m.rebooted.get());
        m.fail.set(false);
        apply(&m, None, Some(b), true).unwrap();
        assert!(m.rebooted.get());
        assert_eq!(m.read().unwrap().order, [3, 5, 2]);
    }
}
