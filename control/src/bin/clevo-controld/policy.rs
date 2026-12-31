//! Units are tenths of a degree C, percent busy and MHz. Called once per second.
use clevo_control::Mode;
use std::collections::VecDeque;

const THREADS: [u32; 6] = [32, 24, 16, 8, 4, 2];
const PARK_SECS: [u32; 6] = [15, 30, 45, 60, 90, 0];
const PARK_BELOW: [u32; 6] = [200, 150, 125, 70, 40, 0];
const RESTORE_AT: [u32; 6] = [0, 700, 500, 300, 170, 70];
const CPU: &[(u16, u8)] = &[(55, 42), (85, 48), (90, 55), (93, 75), (94, 190), (95, 255)];
const GPU: &[(u16, u8)] = &[
    (60, 38),
    (78, 45),
    (84, 50),
    (85, 55),
    (87, 85),
    (89, 185),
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
    stage: usize,
    idle: u32,
    demand: u32,
    high: u32,
    low: u32,
    pending: u32,
    dwell: u32,
    hot: bool,
    prev: Plan,
}
impl Policy {
    fn park(&mut self, busy: u32) {
        let s = self.stage;
        let active = busy * THREADS[s];
        if s > 0 && active >= RESTORE_AT[s] {
            self.demand += 1;
            if self.demand >= 5 || ((s == 5 || busy >= 85) && self.demand >= 2) {
                self.stage -= 1;
            }
        } else {
            self.demand = 0
        }
        if s < 5 && active <= PARK_BELOW[s] {
            self.idle += 1;
            if self.idle >= PARK_SECS[s] {
                self.stage += 1;
            }
        } else {
            self.idle = self.idle.saturating_sub(2)
        }
        if self.stage != s {
            self.loads.clear();
            self.idle = 0;
            self.demand = 0;
        }
    }
    pub fn tick(&mut self, mode: Mode, cpu: Option<u16>, gpu: Option<u16>, busy: u32) -> Plan {
        let mut p = self.prev;
        let t = cpu.unwrap_or(1200);
        let avg = smooth(&mut self.temps, t.into(), 10) as u16;
        let load = smooth(&mut self.loads, busy.min(100), 3);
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
            self.park(load);
            p.threads = THREADS[self.stage];
            if load > 50 && t < 860 {
                self.high += 1
            } else {
                self.high = 0
            }
            if load < 26 {
                self.low += 1
            } else {
                self.low = 0
            }
            if t >= 860 || self.low >= 8 {
                p.boost = false
            } else if self.high >= 3 {
                p.boost = true
            }
            let want = if load < 30 || t >= 900 {
                2200
            } else if avg < 820 {
                3500
            } else if avg >= 860 || (avg <= 840 && p.mhz == 2200) {
                2800
            } else {
                p.mhz
            };
            if self.pending != want {
                self.pending = want;
                self.dwell = 0;
            }
            self.dwell += 1;
            if self.dwell >= 3 || t >= 900 {
                p.mhz = want;
            }
            let c = slew(p.fans.0, curve(avg / 10, CPU));
            let g = slew(p.fans.1, curve(gpu.unwrap_or(900) / 10, GPU));
            p.fans = (
                if self.hot {
                    255
                } else if t >= 940 {
                    c.max(190)
                } else {
                    c
                },
                match gpu {
                    None | Some(900..) => 255,
                    Some(890..) => g.max(185),
                    _ => g,
                },
            );
            p.limited = self.hot || gpu.is_none_or(|t| t >= 900);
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
            assert_eq!(hot.fans, (255, 255));
            assert!(!hot.boost);
            assert!(hot.limited);
            let missing = p.tick(mode, None, None, 99);
            assert_eq!(missing.mhz, 2200);
            assert_eq!(missing.fans, (255, 255));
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
}
