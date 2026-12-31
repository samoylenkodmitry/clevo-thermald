use crate::model::{Client, Restart, View};
use clevo_control::{Entry, Mode, Request, Status};
use cranpose::*;
use cranpose_text::{TextUnit, font::FontWeight};
use std::{sync::OnceLock, time::Duration};

static CLIENT: OnceLock<Client> = OnceLock::new();
fn client() -> &'static Client {
    CLIENT.get().unwrap()
}
const BG: Color = Color::from_rgb_u8(14, 20, 28);
const CARD: Color = Color::from_rgb_u8(26, 36, 49);
const LINE: Color = Color::from_rgb_u8(49, 65, 82);
const TEXT: Color = Color::from_rgb_u8(236, 242, 249);
const DIM: Color = Color::from_rgb_u8(159, 179, 199);
const GREEN: Color = Color::from_rgb_u8(100, 228, 199);
const ACTIVE: Color = Color::from_rgb_u8(23, 56, 57);
const AMBER: Color = Color::from_rgb_u8(255, 181, 124);

fn m() -> Modifier {
    Modifier::empty()
}
fn col(gap: f32) -> ColumnSpec {
    ColumnSpec::default().vertical_arrangement(LinearArrangement::spaced_by(gap))
}
fn row(gap: f32) -> RowSpec {
    RowSpec::default()
        .horizontal_arrangement(LinearArrangement::spaced_by(gap))
        .vertical_alignment(VerticalAlignment::CenterVertically)
}
fn style(px: f32, color: Color, w: u16) -> TextStyle {
    TextStyle::from_span_style(SpanStyle {
        color: Some(color),
        font_size: TextUnit::Sp(px * 0.76),
        font_weight: Some(FontWeight(w)),
        ..Default::default()
    })
}
fn label(value: impl Into<String>, px: f32, color: Color, weight: u16) {
    Text(value.into(), m(), style(px, color, weight));
}
fn stretch() {
    Spacer(m().weight(1.));
}
fn disc(color: Color, d: f32) {
    Spacer(
        m().width(d)
            .height(d)
            .rounded_corners(d / 2.)
            .background(color),
    );
}
fn button(text: &'static str, primary: bool, enabled: bool, action: impl Fn() + 'static) {
    let bg = if primary && enabled { GREEN } else { LINE };
    let fg = if !enabled {
        DIM
    } else if primary {
        BG
    } else {
        TEXT
    };
    let base = m().height(43.).rounded_corners(10.).background(bg);
    Box(
        if enabled {
            base.clickable(move |_| action())
        } else {
            base
        }
        .padding_symmetric(18., 0.),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || label(text, 15., fg, 600),
    );
}
fn mode_button(mode: Mode, active: bool, enabled: bool) {
    let bg = if active { ACTIVE } else { CARD };
    let ink = if active { GREEN } else { DIM };
    let mut base = m().weight(1.).rounded_corners(13.).background(bg).border(
        1.3,
        if active { GREEN } else { LINE },
        RoundedCornerShape::uniform(13.),
    );
    if enabled && !active {
        base = base.clickable(move |_| client().send(Request::Mode(mode)));
    }
    Column(base.padding_symmetric(18., 15.), col(5.), move || {
        Row(m().fill_max_width(), row(8.), move || {
            label(mode.label(), 20., if active { GREEN } else { TEXT }, 600);
            stretch();
            disc(if active { ink } else { LINE }, 10.);
        });
        label(
            if mode == Mode::Fast {
                "All cores and maximum fans"
            } else {
                "Adaptive cores and fan speed"
            },
            14.,
            if active { TEXT } else { DIM },
            400,
        );
    });
}
fn temp(v: Option<u16>) -> String {
    v.map_or_else(|| "--".into(), |t| format!("{:.1} °C", f32::from(t) / 10.))
}
fn rpm(v: Option<u32>) -> String {
    v.map_or_else(|| "Fan unavailable".into(), |r| format!("{r} RPM"))
}
fn metric(name: &'static str, value: String, extra: String) {
    Column(m().weight(1.), col(3.), move || {
        label(name, 13., DIM, 600);
        label(value.clone(), 22., TEXT, 600);
        label(extra.clone(), 14., DIM, 400);
    });
}
fn cooling(status: Option<Status>, enabled: bool) {
    let mode = status.as_ref().map(|s| s.mode);
    Row(m().fill_max_width(), row(12.), move || {
        for choice in [Mode::Silent, Mode::Fast] {
            mode_button(choice, mode == Some(choice), enabled);
        }
    });
    let s = status.unwrap_or_default();
    Row(
        m().fill_max_width()
            .rounded_corners(13.)
            .background(CARD)
            .padding_symmetric(19., 14.),
        row(18.),
        move || {
            metric("CPU", temp(s.cpu), rpm(s.cpu_rpm));
            Spacer(m().width(1.).height(48.).background(LINE));
            metric(
                "GPU",
                if s.gpu_asleep {
                    "Asleep".into()
                } else {
                    temp(s.gpu)
                },
                rpm(s.gpu_rpm),
            );
            Spacer(m().width(1.).height(48.).background(LINE));
            metric(
                "THREADS",
                if mode.is_some() {
                    format!("{} / 32", s.threads)
                } else {
                    "--".into()
                },
                if mode.is_none() {
                    "No data"
                } else if s.boost {
                    "Boost on"
                } else {
                    "Boost off"
                }
                .into(),
            );
        },
    );
}
type Pick = MutableState<Option<Entry>>;
type Confirm = MutableState<Option<Restart>>;
fn entry(e: Entry, selected: bool, badge: &'static str, pick: Pick) {
    let choice = e.clone();
    Row(
        m().fill_max_width()
            .height(44.)
            .rounded_corners(8.)
            .background(if selected { ACTIVE } else { CARD })
            .clickable(move |_| pick.set_value(Some(choice.clone())))
            .padding_symmetric(13., 0.),
        row(12.),
        move || {
            Box(
                m().width(16.)
                    .height(16.)
                    .rounded_corners(8.)
                    .background(if selected { GREEN } else { LINE }),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                move || {
                    disc(
                        if selected { BG } else { CARD },
                        if selected { 7. } else { 12. },
                    )
                },
            );
            Text(
                e.name.clone(),
                m().weight(1.),
                style(15., if selected { GREEN } else { TEXT }, 500),
            );
            if !badge.is_empty() {
                label(badge, 13., if badge == "Next" { GREEN } else { DIM }, 500);
            }
            label(format!("{:04X}", e.id), 14., DIM, 400);
        },
    );
}
fn confirm_restart(r: Restart, confirm: Confirm) {
    Column(
        m().fill_max_width()
            .weight(1.)
            .rounded_corners(14.)
            .background(CARD)
            .padding(23.),
        col(14.),
        move || {
            label("Restart now?", 23., TEXT, 600);
            label(
                format!("{}   /   EFI {:04X}", r.target.name, r.target.id),
                18.,
                GREEN,
                600,
            );
            label(
                "Save your work and close Thorium. This choice applies to one boot.",
                16.,
                DIM,
                400,
            );
            stretch();
            let req = Request::Boot {
                expected: r.expected,
                target: Some(r.target.clone()),
                restart: true,
            };
            Row(m().fill_max_width(), row(10.), move || {
                let req = req.clone();
                button("Restart now", true, true, move || {
                    confirm.set_value(None);
                    client().send(req.clone());
                });
                stretch();
                button("Cancel", false, true, move || confirm.set_value(None));
            });
        },
    );
}
fn firmware(v: View, pick: Pick, confirm: Confirm, scroll: ScrollState) {
    let fw = v.firmware;
    let expected = fw.next;
    let ready = v.status.is_some() && !v.busy && !fw.entries.is_empty();
    let normal = fw.default_id();
    let description = match expected {
        Some(id) => format!("Once   /   {}", fw.name(id)),
        None => normal
            .map(|id| format!("Default   /   {}", fw.name(id)))
            .unwrap_or_default(),
    };
    Row(m().fill_max_width(), row(12.), move || {
        label("Next boot", 21., TEXT, 600);
        stretch();
        label(
            description.clone(),
            14.,
            if expected.is_some() { GREEN } else { DIM },
            500,
        );
    });
    let selected = pick.get().filter(|e| fw.entries.contains(e)).or_else(|| {
        fw.entries
            .iter()
            .find(|e| Some(e.id) == expected.or(normal))
            .cloned()
    });
    let chosen = selected.as_ref().map(|e| e.id);
    let current = fw.current;
    Row(
        m().fill_max_width()
            .weight(1.)
            .rounded_corners(13.)
            .background(CARD)
            .padding(6.),
        row(4.),
        move || {
            let fw = fw.clone();
            let v = v.efi_error.clone();
            Column(
                m().weight(1.)
                    .fill_max_height()
                    .vertical_scroll(scroll, false),
                col(2.),
                move || {
                    if !v.is_empty() {
                        label(v.clone(), 15., AMBER, 400);
                    }
                    for e in &fw.entries {
                        let id = Some(e.id);
                        let badge = if id == expected {
                            "Next"
                        } else if id == current {
                            "Current"
                        } else if id == normal {
                            "Default"
                        } else {
                            ""
                        };
                        entry(e.clone(), id == chosen, badge, pick);
                    }
                },
            );
            widgets::scrollbar::VerticalScrollbar(m().fill_max_height().width(8.), scroll);
        },
    );
    Row(m().fill_max_width(), row(10.), move || {
        button(
            "Clear override",
            false,
            ready && expected.is_some(),
            move || {
                pick.set_value(None);
                client().send(Request::Boot {
                    expected,
                    target: None,
                    restart: false,
                });
            },
        );
        stretch();
        let target = selected.clone();
        button(
            "Set next boot",
            false,
            ready && chosen.is_some() && chosen != expected,
            move || {
                client().send(Request::Boot {
                    expected,
                    target: target.clone(),
                    restart: false,
                });
            },
        );
        let target = selected.clone();
        button("Restart...", true, ready && chosen.is_some(), move || {
            if let Some(e) = target.clone() {
                confirm.set_value(Some(Restart {
                    target: e,
                    expected,
                }));
            }
        });
    });
}
#[composable]
fn Panel(preview: bool) {
    let state = rememberMutableStateOf(View::default);
    let pick = rememberMutableStateOf(|| None::<Entry>);
    let confirm = rememberMutableStateOf(|| None::<Restart>);
    let scroll = remember(|| ScrollState::new(0.)).with(|s| *s);
    LaunchedEffect((), move |_| async move {
        loop {
            let view = client().state.lock().unwrap().clone();
            state.set_value(view);
            delay(Duration::from_millis(150)).await;
        }
    });
    let v = state.get();
    Column(
        m().fill_max_size().background(BG).padding(24.),
        col(14.),
        move || {
            let online = v.status.is_some();
            let limited = v.status.as_ref().is_some_and(|s| s.limited);
            Row(m().fill_max_width(), row(8.), move || {
                label("Clevo Control", 26., TEXT, 700);
                stretch();
                let c = if online && !limited && !preview {
                    GREEN
                } else {
                    AMBER
                };
                disc(c, 8.);
                label(
                    if preview {
                        "Preview"
                    } else if !online {
                        "Offline"
                    } else if limited {
                        "Thermal limit"
                    } else {
                        "Live"
                    },
                    14.,
                    c,
                    500,
                );
            });
            let r = confirm.get();
            cooling(v.status.clone(), online && !v.busy && r.is_none());
            if let Some(r) = r {
                confirm_restart(r, confirm);
            } else {
                firmware(v.clone(), pick, confirm, scroll);
                let (note, color) = if !v.offline.is_empty() {
                    (v.offline.as_str(), AMBER)
                } else if v.busy {
                    ("Applying change...", DIM)
                } else if !v.note.is_empty() {
                    (v.note.as_str(), if v.error { AMBER } else { GREEN })
                } else {
                    (
                        "Select an entry for one boot. The normal boot order stays the same.",
                        DIM,
                    )
                };
                Text(note.to_owned(), m().height(42.), style(14., color, 400));
            }
        },
    );
}
pub fn run(title: &str, preview: bool) -> Result<(), std::boxed::Box<dyn std::error::Error>> {
    CLIENT
        .set(Client::start(preview))
        .ok()
        .expect("Single application instance");
    let icon = ImageBitmap::from_rgba8(64, 64, crate::tray::icon())?;
    AppLauncher::new()
        .with_title(title.to_string())
        .with_application_id("clevo-control")
        .with_window_icon(icon)
        .with_size(630, 740)
        .try_run(move || Panel(preview))?;
    Ok(())
}
