mod boot;
mod hardware;
mod policy;

use boot::Platform;
use clevo_control::{Mode, Reply, Request, SOCKET, Status};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{PermissionsExt, chown},
        net::{UnixDatagram, UnixListener, UnixStream},
    },
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const CHOICE: &str = "/run/clevo-control/mode";
type Change = (Mode, mpsc::Sender<()>);
fn serve(
    mut stream: UnixStream,
    state: &Mutex<Status>,
    tx: &mpsc::Sender<Change>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut stream)
        .take(4097)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Ok(());
    }
    let req: Request = serde_json::from_slice(&bytes)?;
    let reply = match req {
        Request::Status => Reply::State(state.lock().unwrap().clone()),
        Request::Mode(mode) => {
            let (ack, rx) = mpsc::channel();
            if tx.send((mode, ack)).is_ok() && rx.recv_timeout(Duration::from_secs(8)).is_ok() {
                Reply::State(state.lock().unwrap().clone())
            } else {
                Reply::Error("Could not apply the mode. Check the service.".into())
            }
        }
        Request::Firmware => boot::Linux
            .read()
            .map(Reply::Firmware)
            .unwrap_or_else(Reply::Error),
        Request::Boot {
            expected,
            target,
            restart,
        } => boot::apply(&boot::Linux, expected, target, restart)
            .map(Reply::Done)
            .unwrap_or_else(Reply::Error),
    };
    stream.write_all(&serde_json::to_vec(&reply)?)
}
fn notify(msg: &str) {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    let Some(path) = env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    let addr = match path.as_encoded_bytes().strip_prefix(b"@") {
        Some(name) => SocketAddr::from_abstract_name(name),
        None => SocketAddr::from_pathname(path),
    };
    if let (Ok(s), Ok(dest)) = (UnixDatagram::unbound(), addr) {
        let _ = s.send_to_addr(msg.as_bytes(), &dest);
    }
}
// Keep existing idle-tuning monitors usable after the change of service.
// The status file is nonessential. A logging failure must not stop cooling.
fn stage_file(status: &Status, policy: &policy::Policy, (cpu, gpu): (u8, u8)) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    const STAGE: &str = "/run/thermal-throttle-core-stage";
    let n = status.threads;
    let profile = format!("{}C/{n}T", n / 2);
    let temp = status.cpu.unwrap_or_default() / 10;
    let gpu_temp = status
        .gpu
        .map_or_else(|| "unknown".to_owned(), |t| (t / 10).to_string());
    let line = format!(
        "stage={} profile={profile} online=0-{} busy={} active_threads_x100={} idle_credit_s={} cpu_c={temp} gpu_c={gpu_temp} cpu_fan_pwm={cpu} gpu_fan_pwm={gpu}\n",
        policy.stage,
        n - 1,
        policy.busy,
        policy.busy * n,
        policy.idle
    );
    let tmp = "/run/.thermal-throttle-core-stage.tmp";
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(tmp)?;
    f.write_all(line.as_bytes())?;
    f.set_permissions(fs::Permissions::from_mode(0o644))?;
    fs::rename(tmp, STAGE)
}

fn main() -> io::Result<()> {
    match env::args().nth(1).as_deref() {
        Some("recover") => return hardware::recover(),
        Some("check") => return hardware::verify(),
        Some(_) => return Err(io::Error::other("Invalid command")),
        None => (),
    }
    let uid = env::var("CONTROL_UID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|u| *u > 0 && *u < u32::MAX)
        .ok_or_else(|| io::Error::other("Missing CONTROL_UID"))?;
    hardware::init()?;
    let mut mode = if fs::read_to_string(CHOICE).is_ok_and(|v| v.trim() == "fast") {
        Mode::Fast
    } else {
        Mode::Silent
    };
    let mut device = hardware::Device::default();
    let mut policy = policy::Policy::default();
    let (tx, rx) = mpsc::channel::<Change>();
    let state = Arc::new(Mutex::new(Status::default()));
    let shared = state.clone();
    let _ = fs::remove_file(SOCKET);
    let socket = UnixListener::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o600))?;
    chown(SOCKET, Some(uid), None)?;
    thread::spawn(move || {
        for item in socket.incoming() {
            match item {
                Ok(stream) => {
                    if let Err(e) = serve(stream, &shared, &tx) {
                        eprintln!("Request: {e}")
                    }
                }
                Err(e) => {
                    eprintln!("Listener: {e}");
                    thread::sleep(Duration::from_millis(500));
                }
            }
        }
    });
    let clock = Instant::now();
    let mut previous = 0;
    let mut first = true;
    let mut last_plan = None;
    let mut reported = false;
    let mut pending = None;
    loop {
        let start = Instant::now();
        let sensor = device.read()?;
        let now = clock.elapsed().as_secs();
        let plan = policy.update(
            mode,
            sensor.cpu,
            sensor.gpu,
            sensor.asleep,
            sensor.busy,
            now - previous,
        );
        previous = now;
        device.apply(plan)?;
        let status = Status {
            busy: policy.busy,
            avg_cpu: policy.average,
            gpu_asleep: sensor.asleep,
            mode,
            cpu: sensor.cpu,
            gpu: sensor.gpu,
            cpu_rpm: sensor.cpu_rpm,
            gpu_rpm: sensor.gpu_rpm,
            threads: plan.threads,
            boost: plan.boost,
            max_mhz: plan.mhz,
            limited: plan.limited,
        };
        let transition = (plan.threads, plan.boost, plan.mhz, plan.limited);
        if last_plan != Some(transition) {
            eprintln!(
                "{}  {} threads, boost {}, {} MHz, CPU {:?} GPU {:?} (tenths C), thermal limit {}",
                mode.label(),
                plan.threads,
                plan.boost,
                plan.mhz,
                status.cpu,
                status.gpu,
                plan.limited
            );
            last_plan = Some(transition);
        }
        if let Err(err) = stage_file(&status, &policy, device.duty())
            && !reported
        {
            eprintln!("Stage file unavailable: {err}");
            reported = true;
        }
        *state.lock().unwrap() = status;
        if first {
            notify("READY=1");
            first = false;
        }
        notify("WATCHDOG=1");
        if let Some(ack) = pending.take() {
            fs::write(CHOICE, if mode == Mode::Fast { "fast" } else { "silent" })?;
            let _: Result<_, _> = mpsc::Sender::<()>::send(&ack, ());
        }
        match rx.recv_timeout(Duration::from_secs(1).saturating_sub(start.elapsed())) {
            Ok((next, ack)) => {
                if next != mode {
                    mode = next;
                    policy = policy::Policy::default();
                    eprintln!("Mode: {mode:?}");
                }
                pending = Some(ack);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(_) => return Err(io::Error::other("Listener exited")),
        }
    }
}
