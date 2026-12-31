//! Units are tenths of a degree C, percent busy and MHz. Called once per second.
use clevo_control::Mode;
use std::collections::VecDeque;

const THREADS: [u32; 6] = [32, 24, 16, 8, 4, 2];
const PARK_SECS: [u32; 6] = [15, 30, 45, 60, 90, 0];
const PARK_BELOW: [u32; 6] = [200, 150, 125, 70, 40, 0];
const RESTORE_AT: [u32; 6] = [0, 700, 500, 300, 170, 70];
// The original thermal-throttle curve uses whole degrees of the ten-sample mean.
const CPU: &[(u16, u8)] = &[
    (55, 42),
    (85, 48),
    (90, 55),
    (93, 75),
    (96, 190),
    (98, 235),
    (99, 255),
];
const GPU: &[(u16, u8)] = &[
    (60, 38),
    (78, 45),
    (84, 50),
    (85, 55),
    (87, 85),
    (89, 130),
    (90, 255),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub threads: u32,
    pub boost: bool,
    pub mhz: u32,
    pub fans: (u8, u8),
    pub limited: bool,
}
impl Default for Plan {
    fn default() -> Self {
        Self {
            threads: 32,
            boost: false,
            mhz: 2200,
            fans: (255, 255),
            limited: false,
        }
    }
}

fn curve(temp: u16, points: &[(u16, u8)]) -> u8 {
    if temp <= points[0].0 {
        return points[0].1;
    }
    for w in points.windows(2) {
        let [(a, x), (b, y)] = [w[0], w[1]];
        if temp <= b {
            return x + ((temp - a) * u16::from(y - x) / (b - a)) as u8;
        }
    }
    points.last().unwrap().1
}
fn slew(current: u8, goal: u8) -> u8 {
    goal.clamp(current.saturating_sub(7), current.saturating_add(20))
}
fn smooth(values: &mut VecDeque<u32>, sample: u32, window: usize) -> u32 {
    values.push_back(sample);
    if values.len() > window {
        values.pop_front();
    }
    values.iter().sum::<u32>() / values.len() as u32
}

#[derive(Default)]
pub struct Policy {
    temps: VecDeque<u32>,
    loads: VecDeque<u32>,
    pub stage: usize,
    pub idle: u32,
    pub busy: u32,
    pub average: u16,
    demand: u32,
    high: u32,
    low: u32,
    pending: u32,
    dwell: u32,
    hot: bool,
    prev: Plan,
}
impl Policy {
    fn park(&mut self, busy: u32, seconds: u32) {
        let s = self.stage;
        let active = busy * THREADS[s];
        if s > 0 && active >= RESTORE_AT[s] {
            self.demand = self.demand.saturating_add(seconds);
            if self.demand >= 5 || ((s == 5 || busy >= 85) && self.demand >= 2) {
                self.stage -= 1;
            }
        } else {
            self.demand = 0
        }
        if s < 5 && active <= PARK_BELOW[s] {
            self.idle += seconds;
            if self.idle >= PARK_SECS[s] {
                self.stage += 1;
            }
        } else {
            self.idle = self.idle.saturating_sub(2 * seconds)
        }
        if self.stage != s {
            self.loads.clear();
            self.idle = 0;
            self.demand = 0;
        }
    }
    #[cfg(test)]
    fn tick(&mut self, mode: Mode, cpu: Option<u16>, gpu: Option<u16>, busy: u32) -> Plan {
        self.update(mode, cpu, gpu, false, busy, 1)
    }
    pub fn update(
        &mut self,
        mode: Mode,
        cpu: Option<u16>,
        gpu: Option<u16>,
        asleep: bool,
        busy: u32,
        elapsed: u64,
    ) -> Plan {
        // Elapsed time controls dwell and idle credit, never sensor sample counts.
        let seconds = match elapsed {
            1..=5 => elapsed as u32,
            _ => 1,
        };
        let first = self.temps.is_empty();
        let mut p = self.prev;
        let t = cpu.unwrap_or(1200);
        // Check the previous reading before adding this sample. A late tick
        // is still only one reading. Missing sensors override both fans below.
        let cpu_emergency = t >= 980 && self.temps.back().is_some_and(|&prev| prev >= 980);
        let avg = smooth(&mut self.temps, t.into(), 10) as u16;
        let load = smooth(&mut self.loads, busy.min(100), 3);
        self.busy = load;
        self.average = avg;
        if t >= 950 {
            self.hot = true
        } else if t < 900 {
            self.hot = false
        }
        if mode == Mode::Fast {
            p = Plan {
                threads: 32,
                boost: !self.hot,
                mhz: if t >= 980 {
                    2200
                } else if self.hot {
                    2800
                } else {
                    3500
                },
                fans: (255, 255),
                limited: self.hot,
            };
        } else {
            self.park(load, seconds);
            p.threads = THREADS[self.stage];
            // A burst can saturate a few online cores. Restore cores first
            // and require fresh samples at the full count before boosting.
            if self.prev.threads == THREADS[0] && self.stage == 0 && load > 50 && t < 860 {
                self.high = self.high.saturating_add(seconds)
            } else {
                self.high = 0
            }
            if load < 26 {
                self.low = self.low.saturating_add(seconds)
            } else {
                self.low = 0
            }
            if self.stage != 0 || t >= 860 || self.low >= 8 {
                p.boost = false
            } else if self.high >= 3 {
                p.boost = true
            }
            // Each P-state has its own thermal release point. In particular,
            // a hot CPU must never climb from 2.2 GHz to 2.8 GHz until cool.
            let want = if load < 30 || t >= 900 {
                2200
            } else if avg < 820 {
                3500
            } else {
                match p.mhz {
                    3500 if avg >= 860 => 2800,
                    2800 if avg >= 900 => 2200,
                    2200 if avg <= 840 => 2800,
                    level => level,
                }
            };
            if self.pending != want || want == p.mhz {
                self.pending = want;
                self.dwell = 0;
            }
            if want != p.mhz {
                self.dwell += seconds;
                if self.dwell >= 3 || t >= 900 {
                    p.mhz = want;
                    self.dwell = 0;
                }
            }
            // Start from the script's quiet floor. Raw readings bypass the
            // normal ramp at 96 C, independently of the 95 C thermal alert.
            let c_target = curve(avg / 10, CPU);
            let c = slew(if first { CPU[0].1 } else { p.fans.0 }, c_target);
            let g_target = curve(gpu.unwrap_or(900) / 10, GPU);
            let g = if first && gpu.is_some_and(|temp| temp < 850) {
                g_target
            } else {
                slew(p.fans.1, g_target)
            };
            p.fans = (
                if cpu_emergency {
                    255
                } else if t >= 960 {
                    c.max(190)
                } else {
                    c
                },
                match gpu {
                    _ if asleep => GPU[0].1,
                    None | Some(900..) => 255,
                    Some(890..) => g.max(185),
                    _ => g,
                },
            );
            p.limited = self.hot || (!asleep && gpu.is_none_or(|t| t >= 900));
        }
        if cpu.is_none() {
            p.fans = (255, 255);
            p.mhz = 2200;
            p.boost = false;
            p.limited = true;
        }
        self.prev = p;
        p
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demand_restores_all_pairs() {
        let mut policy = Policy::default();
        for _ in 0..245 {
            policy.tick(Mode::Silent, Some(750), Some(650), 0);
        }
        assert_eq!(policy.prev.threads, 2);
        assert_eq!(policy.prev.fans, (46, 39));
        for _ in 0..18 {
            policy.tick(Mode::Silent, Some(750), Some(650), 95);
        }
        assert_eq!(policy.prev.threads, 32);
        assert!(policy.prev.boost);
        assert_eq!(policy.prev.mhz, 3500);
    }
    #[test]
    fn hot_and_missing_sensors() {
        for mode in [Mode::Silent, Mode::Fast] {
            let mut p = Policy::default();
            for _ in 0..35 {
                p.tick(mode, Some(800), Some(660), 70);
            }
            let cool = p.tick(mode, Some(900), Some(680), 70);
            if mode == Mode::Fast {
                assert!(cool.boost);
                assert_eq!(cool.fans, (255, 255));
            }
            let hot = p.tick(mode, Some(950), Some(900), 99);
            assert_eq!(hot.fans.1, 255);
            assert!(!hot.boost);
            assert!(hot.limited);
            let missing = p.tick(mode, None, None, 99);
            assert_eq!(missing.mhz, 2200);
            assert_eq!(missing.fans, (255, 255));
        }
    }

    #[test]
    fn silent_spikes_through_95_use_the_smoothed_curve() {
        let mut p = Policy::default();
        for _ in 0..10 {
            p.tick(Mode::Silent, Some(800), Some(700), 70);
        }
        for temp in [940, 950, 959] {
            let plan = p.tick(Mode::Silent, Some(temp), Some(700), 70);
            assert!(plan.fans.0 <= 48);
            assert_eq!(plan.mhz, 2200);
            assert!(!plan.boost);
        }
        assert!(p.prev.limited);
        // Sustained heat still moves the mean along the old curve.
        for temp in [930, 940, 950] {
            for _ in 0..15 {
                p.tick(Mode::Silent, Some(temp), Some(700), 70);
            }
            assert_eq!(p.prev.fans.0, curve(temp / 10, CPU));
        }
        assert_eq!(p.prev.fans.0, 151);
    }

    #[test]
    fn silent_requires_two_consecutive_98_readings_and_releases_without_a_latch() {
        let mut p = Policy::default();
        for _ in 0..10 {
            p.tick(Mode::Silent, Some(800), Some(670), 30);
        }
        for (temp, expected) in [
            (960, 190),
            (970, 190),
            (990, 190),
            (979, 190),
            (980, 190),
            (980, 255),
            (950, 248),
            (920, 241),
        ] {
            let plan = p.update(Mode::Silent, Some(temp), Some(670), false, 30, 4);
            assert_eq!(plan.fans.0, expected, "temperature {temp}");
            assert!(plan.limited);
        }
    }

    #[test]
    fn silent_start_and_missing_sensor() {
        let mut p = Policy::default();
        assert_eq!(p.tick(Mode::Silent, Some(950), Some(670), 0).fans.0, 62);
        let mut p = Policy::default();
        assert_eq!(p.tick(Mode::Silent, Some(990), Some(670), 0).fans.0, 190);
        let missing = p.tick(Mode::Silent, None, Some(670), 0);
        assert_eq!(missing.fans, (255, 255));
        assert!(missing.limited);
        assert!(!missing.boost);
        assert_eq!(missing.mhz, 2200);
    }

    #[test]
    fn silent_restores_cores_before_enabling_boost() {
        for stage in [3, 4] {
            let mut p = Policy {
                stage,
                ..Default::default()
            };
            for _ in 0..(stage * 5) {
                let plan = p.tick(Mode::Silent, Some(805), Some(670), 65);
                assert!(!plan.boost);
            }
            assert_eq!(p.prev.threads, 32);
            for expected in [false, false, true] {
                assert_eq!(
                    p.tick(Mode::Silent, Some(805), Some(670), 65).boost,
                    expected
                );
            }
        }
    }

    #[test]
    fn fast_holds_boost_off_until_cool_and_keeps_fans_high() {
        let mut policy = Policy::default();
        for (cpu, boost, mhz) in [
            (900, true, 3500),
            (955, false, 2800),
            (985, false, 2200),
            (920, false, 2800),
            (900, false, 2800),
            (899, true, 3500),
        ] {
            let plan = policy.tick(Mode::Fast, Some(cpu), Some(600), 100);
            assert_eq!((plan.boost, plan.mhz), (boost, mhz));
            assert_eq!(plan.threads, 32);
            assert_eq!(plan.fans, (255, 255));
        }
    }
    #[test]
    fn silent_raises_gpu_fan_immediately_on_missing_data() {
        let mut policy = Policy::default();
        for _ in 0..60 {
            policy.tick(Mode::Silent, Some(750), Some(600), 1);
        }
        let plan = policy.tick(Mode::Silent, Some(750), None, 1);
        assert_eq!(plan.fans.1, 255);
        assert!(plan.limited);
    }

    #[test]
    fn idle_credit_and_fast_recovery_use_elapsed_time() {
        let mut p = Policy {
            stage: 3,
            idle: 40,
            ..Default::default()
        };
        p.park(15, 2);
        assert_eq!(p.idle, 36);
        for _ in 0..8 {
            p.park(2, 3);
        }
        assert_eq!(p.stage, 4);
        p.park(45, 1);
        assert_eq!(p.stage, 4);
        p.park(45, 4);
        assert_eq!(p.stage, 3);
        p.park(95, 2);
        assert_eq!(p.stage, 2);
        let mut p = Policy {
            stage: 4,
            ..Default::default()
        };
        p.update(Mode::Silent, Some(700), Some(600), false, 0, 600);
        assert_eq!(p.idle, 1);
        for _ in 0..88 {
            p.park(1, 1);
        }
        assert_eq!(p.stage, 4);
        p.park(1, 1);
        assert_eq!(p.stage, 5);
        p.park(35, 1);
        assert_eq!(p.stage, 5);
        p.park(35, 1);
        assert_eq!(p.stage, 4);
    }
    #[test]
    fn clock_cap_must_wait_for_cooldown() {
        let mut p = Policy::default();
        for _ in 0..12 {
            p.tick(Mode::Silent, Some(750), Some(600), 60);
        }
        assert_eq!(p.prev.mhz, 3500);
        p.tick(Mode::Silent, Some(900), Some(600), 60);
        assert_eq!(p.prev.mhz, 2200);
        // High load cannot undo the temperature cap at 88 C.
        let mut p = Policy::default();
        for _ in 0..15 {
            assert_eq!(p.tick(Mode::Silent, Some(880), Some(600), 60).mhz, 2200);
        }
        for _ in 0..14 {
            p.tick(Mode::Silent, Some(840), Some(600), 60);
        }
        assert_eq!(p.prev.mhz, 2800);
        for _ in 0..14 {
            p.tick(Mode::Silent, Some(810), Some(600), 60);
        }
        assert_eq!(p.prev.mhz, 3500);
        for _ in 0..15 {
            p.tick(Mode::Silent, Some(890), Some(600), 60);
        }
        assert_eq!(p.prev.mhz, 2800);
        assert!(!p.prev.boost);
    }
    #[test]
    fn quiet_targets_and_gpu_sleep() {
        // The 185 guard uses the raw reading at 89, not the interpolation knot.
        assert_eq!(curve(88, GPU), 107);
        let mut p = Policy::default();
        let initial = p.tick(Mode::Silent, Some(700), Some(550), 5);
        assert_eq!(initial.fans, (45, 38));
        for _ in 0..15 {
            p.tick(Mode::Silent, Some(900), Some(840), 40);
        }
        assert_eq!(p.prev.fans, (55, 50));
        assert_eq!(p.tick(Mode::Silent, Some(900), Some(850), 40).fans.1, 55);
        assert_eq!(p.tick(Mode::Silent, Some(900), Some(890), 40).fans.1, 185);
        assert_eq!(p.tick(Mode::Silent, Some(900), Some(900), 40).fans.1, 255);
        let sleeping = p.update(Mode::Silent, Some(700), None, true, 0, 1);
        assert_eq!(sleeping.fans.1, 38);
        assert!(!sleeping.limited);
        assert_eq!(p.tick(Mode::Silent, Some(700), None, 0).fans.1, 255);
    }
}
