# Clevo Control

Clevo Control provides a Cranpose panel and an XFCE tray menu. The Rust service
owns the fans and CPU settings even when the panel is closed. It runs on the
Clevo NH5xAx with a Ryzen 9 3950X and the acpi-cpufreq driver.

## Use

Click the fan icon or open **Clevo Control** from the applications menu. Right-click
the icon for the mode switches.

* **Silent** adapts fan speed and CPU limits to temperature and load. After
  sustained idle time it parks cores in pairs of hardware threads. It restores
  them as demand rises. The minimum is one physical core.
* **Loud and fast** runs both fans at full duty and keeps 32 threads online.
  It requests the highest CPU P-state and permits boost. At 95 C the service
  cuts boost and requests 2.8 GHz. At 98 C it requests 2.2 GHz. Boost can resume
  below 90 C. Hardware protection stays active.

The selection lasts until the next boot. The machine starts in Silent.
The system service remembers the choice in /run across service restarts.
The panel shows the hottest valid k10temp reading and the GPU temperature
from the embedded controller. Its speed counters provide estimated fan RPM.
Silent uses minimum airflow for a suspended GPU. Missing data from an active
GPU triggers full GPU fan speed. The service never invokes nvidia-smi.

Silent uses the original idle timings. On rising demand it restores cores
first. Boost requires three seconds above 50 percent load with all cores
online. At 86 C it disables boost. At 90 C it immediately requests
2.2 GHz. With sustained demand it can move to 2.8 GHz once the smoothed
temperature reaches 84 C or lower. Full speed requires a smoothed reading
below 82 C.

Silent follows the original samarch CPU fan curve. It averages ten readings.
A brief rise to 95 C leaves the fan on this curve. A sustained average of
95 C sets a target of 151 out of 255. At 96 C a single reading raises the
fan to at least 190. Two consecutive readings at or above 98 C request
full speed. When the spike ends, the fan can slow by seven steps per
reading. A missing CPU reading immediately sets both fans to full speed.

[AMD lists 95 C as the maximum operating temperature for the Ryzen 9 3950X](https://www.amd.com/en/support/downloads/drivers.html/processors/ryzen/ryzen-3000-series/amd-ryzen-9-3950x.html).
The 95 C alert remains active until the hottest reading falls below 90 C.
The 98 C fan setting exceeds this rating. The controller leaves hardware
thermal protection enabled.

The GPU fan target at 85 C is 55 out of 255. The GPU uses stronger cooling
at 89 C and full cooling on the first 90 C reading.

The service publishes the current core stage and fan duty in
`/run/thermal-throttle-core-stage` for the existing idle monitors.
The tray reports thermal events. When the CPU is warm and busy, it samples
which process has the highest CPU use every ten seconds for these alerts.

## Choose a one-time boot

Select an active entry in **Next boot**. The four digits identify the firmware
entry. The panel lists CranOS and Windows first when present. It reads the
current IDs from the firmware each time.

* **Set next boot** writes BootNext. You can restart later.
* **Clear override** removes BootNext. Firmware will follow the normal order.
* **Restart...** shows the selected name and ID for confirmation. Save your
  work and close Thorium before choosing **Restart now**.

The service checks for Thorium before writing a restart choice and again before
it requests a normal systemd reboot. It honors shutdown inhibitors. It checks
the selected entry and verifies BootNext and BootOrder. If a restart request
fails, it tries to restore the previous override. If a restart was accepted and
later cancelled, check the displayed next boot setting. The firmware decides
whether a device or boot image can start.

## Install or upgrade

Use Linux with systemd and an X11 session with a StatusNotifier tray. Install
Rust 1.100 or newer, the build dependencies for Cranpose desktop with wgpu,
and a working Vulkan driver. The system needs acpi_call for the running kernel,
efibootmgr, procps-ng, wmctrl and sudo. The tray uses notify-send for errors.

From this directory run the following as the desktop user.

```sh
cargo test --locked --release
./install.sh
clevo-control --tray &
clevo-control
```

Use `./install.sh --fast` to start in Loud and fast for this boot. Quit the old
tray and panel before an upgrade. The installer builds locally, checks the
hardware and installs the service with sudo. It disables thermal-throttle.service
and clevo-thermald.service if present. It leaves the old scripts on disk.
Do not run other fan writers while the service is active.

With an existing service, `./install.sh --panel-only` updates the desktop
launcher and tray for your account without sudo. The controller keeps its
installed policy until you run `./install.sh`. On XFCE, the user launcher
also provides the **Update cooling service** action for that step.

The installer places the launcher in the user's applications directory and the
tray entry in the user's XDG autostart directory. The service runs as root.
Only install for an account that you trust to control cooling and request a
reboot. Processes running under that UID have access to the service socket.
The socket accepts typed requests with no arbitrary command or path arguments.

## Check operation

```sh
clevo-control --status
systemctl status clevo-control.service
journalctl -u clevo-control.service -b
efibootmgr
```

For a panel with simulated actions, run `cargo run --release -- --preview`.
It reads the local EFI list if available. All changes stay in memory.

The service uses a systemd watchdog. On stop or failure its recovery command
requests automatic firmware fan control, restores all threads and requests
2.2 GHz with boost off. Inspect the journal if the controller fails to respond.

## Return to thermal-throttle

Quit the tray and close the panel. To restore the earlier thermal-throttle
service on a machine that has it installed, run the following.

```sh
sudo systemctl disable --now clevo-control.service
sudo systemctl enable --now thermal-throttle.service
mv "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/clevo-control-tray.desktop" \
   "${XDG_CONFIG_HOME:-$HOME/.config}/clevo-control-tray.desktop.disabled"
```

This preserves any pending EFI override. Clear it in the panel first if needed.
