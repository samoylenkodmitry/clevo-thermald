// Keep all service calls off the UI thread, including firmware reads.
use clevo_control::{Entry, Firmware, Mode, Reply, Request, Status, request};
use std::{
    process::Command,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Default, PartialEq)]
pub struct View {
    pub status: Option<Status>,
    pub firmware: Firmware,
    pub offline: String,
    pub efi_error: String,
    pub note: String,
    pub error: bool,
    pub busy: bool,
}
#[derive(Clone, PartialEq)]
pub struct Restart {
    pub target: Entry,
    pub expected: Option<u16>,
}

#[derive(Clone)]
pub struct Client {
    pub state: Arc<Mutex<View>>,
    tx: mpsc::Sender<Request>,
}
impl Client {
    pub fn send(&self, req: Request) {
        let mut v = self.state.lock().unwrap();
        if !v.busy && self.tx.send(req).is_ok() {
            v.busy = true;
        }
    }
    pub fn start(preview: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let client = Self {
            state: Default::default(),
            tx,
        };
        let shared = client.state.clone();
        thread::spawn(move || {
            let mut snapshot = View::default();
            let mut demo = preview.then(Preview::new);
            let mut last = None;
            let mut action = None;
            loop {
                let mut call = |r| match &mut demo {
                    Some(p) => p.request(r),
                    None => request(&r),
                };
                if let Some(req) = action.take() {
                    last = None;
                    snapshot.error = false;
                    snapshot.note = match call(req) {
                        Ok(Reply::Done(msg)) => msg,
                        Ok(Reply::State(s)) => format!("{} applied", s.mode.label()),
                        Err(e) => {
                            snapshot.error = true;
                            e
                        }
                        _ => String::new(),
                    };
                }
                match call(Request::Status) {
                    Ok(Reply::State(s)) => {
                        snapshot.status = Some(s);
                        snapshot.offline.clear();
                    }
                    Err(e) => {
                        snapshot.offline = e;
                        snapshot.status = None;
                        last = None;
                    }
                    _ => (),
                }
                if snapshot.status.is_some()
                    && last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_secs(10))
                {
                    last = Some(Instant::now());
                    match call(Request::Firmware) {
                        Ok(Reply::Firmware(f)) => {
                            snapshot.firmware = f;
                            snapshot.efi_error.clear();
                        }
                        Err(e) => {
                            snapshot.efi_error = e;
                            snapshot.firmware = Firmware::default();
                        }
                        _ => (),
                    }
                }
                *shared.lock().unwrap() = snapshot.clone();
                match rx.recv_timeout(Duration::from_millis(950)) {
                    Ok(req) => action = Some(req),
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                    Err(_) => return,
                }
            }
        });
        client
    }
}

struct Preview {
    status: Status,
    fw: Firmware,
}
impl Preview {
    fn new() -> Self {
        let fw=Command::new("efibootmgr").output().ok().and_then(|o|Firmware::parse(&String::from_utf8_lossy(&o.stdout)).ok())
            .unwrap_or_else(||Firmware::parse("BootCurrent: 0003\nBootOrder: 0003,0002,0005\nBoot0003* Arch\nBoot0005* CranOS\nBoot0002* Windows Boot Manager").unwrap());
        Self {
            status: Status {
                mode: Mode::Fast,
                cpu: Some(812),
                gpu: Some(623),
                cpu_rpm: Some(4700),
                gpu_rpm: Some(4950),
                threads: 32,
                boost: true,
                max_mhz: 3500,
                limited: false,
                ..Default::default()
            },
            fw,
        }
    }
    fn request(&mut self, r: Request) -> Result<Reply, String> {
        match r {
            Request::Status => Ok(Reply::State(self.status.clone())),
            Request::Firmware => Ok(Reply::Firmware(self.fw.clone())),
            Request::Mode(m) => {
                self.status.mode = m;
                self.status.boost = m == Mode::Fast;
                Ok(Reply::State(self.status.clone()))
            }
            Request::Boot {
                target, restart, ..
            } => {
                self.fw.next = target.map(|e| e.id);
                Ok(Reply::Done(
                    if restart {
                        "Simulated restart"
                    } else {
                        "Simulated boot selection"
                    }
                    .into(),
                ))
            }
        }
    }
}
