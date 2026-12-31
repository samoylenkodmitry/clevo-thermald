use clevo_control::{Mode, PANEL_TITLE, Reply, Request, Status, request};
use ksni::blocking::TrayMethods;
use std::{process::Command, thread, time::Duration};

pub fn icon() -> Vec<u8> {
    // Six curved blades on a dark disc. RGBA for the window, ARGB for SNI.
    let mut pixels = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            let (x, y) = (x as f32 - 31.5, y as f32 - 31.5);
            let r = x.hypot(y);
            let phase = ((y.atan2(x) - r * 0.025) * 6.).cos();
            pixels.extend_from_slice(if r > 31.5 {
                &[0, 0, 0, 0]
            } else if r < 5.0 {
                &[233, 248, 255, 255]
            } else if (7.0..25.5).contains(&r) && phase > ((r - 16.) / 14.).powi(4) - 0.3 {
                &[93, 226, 202, 255]
            } else {
                &[20, 35, 48, 255]
            });
        }
    }
    pixels
}
struct Tray(Option<Mode>);
fn open() {
    thread::spawn(|| {
        if let Ok(path) = std::env::current_exe() {
            let _ = Command::new(path).status();
        }
    });
}
fn status() -> Option<Status> {
    if let Ok(Reply::State(s)) = request(&Request::Status) {
        Some(s)
    } else {
        None
    }
}
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "clevo-control".to_owned()
    }
    fn title(&self) -> String {
        PANEL_TITLE.into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = icon();
        for p in data.as_chunks_mut::<4>().0 {
            p.rotate_right(1);
        }
        vec![ksni::Icon {
            width: 64,
            height: 64,
            data,
        }]
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        open()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: PANEL_TITLE.into(),
            description: self.0.map_or("Service offline", Mode::label).into(),
            ..Default::default()
        }
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items = vec![
            StandardItem {
                label: "Open Clevo Control".to_owned(),
                activate: Box::new(|_| open()),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];
        for m in [Mode::Silent, Mode::Fast] {
            items.push(
                CheckmarkItem {
                    label: m.label().into(),
                    checked: self.0 == Some(m),
                    activate: Box::new(move |this: &mut Tray| match request(&Request::Mode(m)) {
                        Ok(Reply::State(s)) => this.0 = Some(s.mode),
                        Err(e) => {
                            let _ = Command::new("notify-send").args([PANEL_TITLE, &e]).status();
                        }
                        _ => (),
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.extend([
            MenuItem::Separator,
            StandardItem {
                label: "Quit tray".into(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let handle = Tray(status().map(|s| s.mode)).spawn()?;
    let mut alerts = crate::alerts::Alerts::default();
    loop {
        thread::sleep(Duration::from_secs(1));
        let current = status().map(|s| {
            alerts.observe(&s);
            s.mode
        });
        if handle.update(|this| this.0 = current).is_none() {
            return Err("Tray closed".into());
        }
    }
}
