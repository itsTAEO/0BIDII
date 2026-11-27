//! What to ask the car for next: tiered polling plus a dense "pull mode" at wide-open throttle.
//!
//! Readings are grouped into **requests** of at most 6 mode-01 PIDs (the CAN limit for one
//! multi-PID request). Values that get compared with each other always share a request, so a
//! log row never pairs an actual with a target from a different moment:
//!
//! * fast, as often as the adapter answers: `rpm speed map timing lambda lambda_cmd` (lambda
//!   vs. its target, timing vs. MAP and RPM, gear from RPM and speed) and
//!   `throttle pedal cmd_throttle load maf fuel_rate`;
//! * medium, every ~2 s: fuel trims (short and long in one request), intake temps, downstream
//!   O2, rail pressure, boost control;
//! * slow, every ~10 s: coolant, fuel level, voltage, barometer, ambient, oil and catalyst temp;
//! * Mode 06 misfire counters every ~30 s.
//!
//! When the pedal (or throttle, if the car has no pedal PID) passes ~85 %, only
//! `rpm map timing lambda lambda_cmd iat2` is read for ~10 s so the pull is recorded densely,
//! then the normal tiers resume.
//!
//! All rates live in config.json under `"polling"`:
//! `{"fast_s": 0, "medium_s": 2, "slow_s": 10, "misfire_s": 30, "pull_enter_pct": 85, "pull_hold_s": 10}`.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::pids;
use crate::session::MAX_PIDS_PER_REQUEST;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Startup,
    Fast,
    Medium,
    Slow,
    Pull,
    Custom,
    /// Mode 06 misfire counters (not a mode-01 request).
    Misfire,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Startup => "startup",
            Tier::Fast => "fast",
            Tier::Medium => "medium",
            Tier::Slow => "slow",
            Tier::Pull => "pull",
            Tier::Custom => "custom",
            Tier::Misfire => "misfire",
        }
    }
}

fn owned(groups: &[&[&str]]) -> Vec<Vec<String>> {
    groups.iter().map(|g| g.iter().map(|s| s.to_string()).collect()).collect()
}

/// If the car doesn't have the first, use the second.
const ALTERNATES: &[(&str, &str)] = &[("o2_lambda", "o2_lambda_wb"), ("ect_f", "coolant_f"), ("iat1_f", "iat_std_f")];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PollConfig {
    /// Minimum seconds between fast reads (0 = as fast as the adapter answers).
    pub fast_s: f64,
    pub medium_s: f64,
    pub slow_s: f64,
    /// Mode 06 misfire counters. 0 = off.
    pub misfire_s: f64,
    pub pull_enter_pct: f64,
    pub pull_hold_s: f64,
    pub fast: Vec<Vec<String>>,
    pub medium: Vec<Vec<String>>,
    pub slow: Vec<Vec<String>>,
    pub pull: Vec<String>,
}

impl Default for PollConfig {
    fn default() -> Self {
        PollConfig {
            fast_s: 0.0,
            medium_s: 2.0,
            slow_s: 10.0,
            misfire_s: 30.0,
            pull_enter_pct: 85.0,
            pull_hold_s: 10.0,
            fast: owned(&[
                &["rpm", "speed_mph", "map_kpa", "timing_deg", "o2_lambda", "lambda_cmd"],
                &["throttle_pct", "pedal_pct", "cmd_throttle_pct", "load_pct", "maf_gs", "fuel_rate_lph"],
            ]),
            medium: owned(&[&[
                "stft_pct",
                "ltft_pct",
                "iat1_f",
                "iat2_f",
                "iat3_f",
                "o2_s2_v",
                "rail_psi",
                "boost_cmd_kpa",
                "boost_act_kpa",
            ]]),
            slow: owned(&[
                &["ect_f", "coolant_f", "fuel_level_pct", "module_v", "baro_kpa", "ambient_f"],
                &["oil_temp_f", "cat_temp_f", "runtime_s"],
            ]),
            pull: ["rpm", "map_kpa", "timing_deg", "o2_lambda", "lambda_cmd", "iat2_f"].iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl PollConfig {
    /// Defaults with any `"polling"` overrides from config.json.
    pub fn from_config(cfg: &Map<String, Value>) -> Self {
        let mut c = PollConfig::default();
        if let Some(o) = cfg.get("polling").and_then(Value::as_object) {
            let f = |k: &str, d: f64| o.get(k).and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(d);
            c.fast_s = f("fast_s", c.fast_s);
            c.medium_s = f("medium_s", c.medium_s);
            c.slow_s = f("slow_s", c.slow_s);
            c.misfire_s = f("misfire_s", c.misfire_s);
            c.pull_enter_pct = f("pull_enter_pct", c.pull_enter_pct);
            c.pull_hold_s = f("pull_hold_s", c.pull_hold_s);
        }
        c
    }

    /// One tier of the given keys, read every `interval_s` (a log with keys picked by hand).
    pub fn custom(keys: &[String], interval_s: f64) -> Self {
        PollConfig {
            fast_s: interval_s.max(0.0),
            misfire_s: 0.0,
            fast: vec![keys.to_vec()],
            medium: vec![],
            slow: vec![],
            pull: vec![],
            pull_enter_pct: f64::INFINITY,
            ..PollConfig::default()
        }
    }

    /// Keep only what this car answers (swapping in alternates), and split any request that
    /// would need more than 6 PIDs.
    pub fn resolve(&self, available: &[String]) -> PollConfig {
        let has = |k: &str| available.iter().any(|a| a == k);
        let pick = |k: &String| -> Option<String> {
            if has(k) {
                return Some(k.clone());
            }
            ALTERNATES.iter().find(|(a, _)| a == k).map(|(_, b)| b.to_string()).filter(|b| has(b))
        };
        let fix_group = |g: &Vec<String>| -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for k in g.iter().filter_map(pick) {
                if !out.contains(&k) {
                    out.push(k);
                }
            }
            out
        };
        let fix = |groups: &[Vec<String>]| -> Vec<Vec<String>> { groups.iter().map(fix_group).flat_map(|g| split(&g)).collect() };
        PollConfig {
            fast: fix(&self.fast),
            medium: fix(&self.medium),
            slow: fix(&self.slow),
            pull: split(&fix_group(&self.pull)).into_iter().next().unwrap_or_default(),
            ..self.clone()
        }
    }

    /// Every reading this config can produce, in a stable order.
    pub fn all_keys(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for g in self.fast.iter().chain(&self.medium).chain(&self.slow).chain(std::iter::once(&self.pull)) {
            for k in g {
                if !out.contains(k) {
                    out.push(k.clone());
                }
            }
        }
        out
    }
}

/// Split a group so no request needs more than 6 distinct PIDs. Non-mode-01 readings each
/// get their own request. Keeps the order.
pub fn split(group: &[String]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut cur_pids: Vec<u8> = Vec::new();
    for k in group {
        let Some(r) = pids::by_key(k) else { continue };
        if r.service != 0x01 {
            out.push(vec![k.clone()]);
            continue;
        }
        let pid = r.pid[0];
        if !cur_pids.contains(&pid) && cur_pids.len() == MAX_PIDS_PER_REQUEST {
            out.push(std::mem::take(&mut cur));
            cur_pids.clear();
        }
        if !cur_pids.contains(&pid) {
            cur_pids.push(pid);
        }
        cur.push(k.clone());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Number of distinct requests (PIDs) a group needs.
pub fn distinct_pids(group: &[String]) -> usize {
    let mut seen: Vec<pids::RequestKey> = Vec::new();
    for k in group {
        if let Some(r) = pids::by_key(k) {
            if !seen.contains(&r.request()) {
                seen.push(r.request());
            }
        }
    }
    seen.len()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Read { tier: Tier, keys: Vec<String> },
    Misfire,
}

/// Decides, cycle by cycle, which requests are due. Pure: the caller passes the time.
#[derive(Debug, Clone)]
pub struct Scheduler {
    pub cfg: PollConfig,
    last: HashMap<Tier, f64>,
    last_misfire: Option<f64>,
    pull_until: Option<f64>,
    /// How many pulls were recorded.
    pub pulls: u32,
}

impl Scheduler {
    pub fn new(cfg: PollConfig) -> Self {
        Scheduler { cfg, last: HashMap::new(), last_misfire: None, pull_until: None, pulls: 0 }
    }

    pub fn in_pull(&self, now: f64) -> bool {
        self.pull_until.is_some_and(|u| now < u)
    }

    fn due(&self, tier: Tier, every: f64, now: f64) -> bool {
        self.last.get(&tier).is_none_or(|t| now - t >= every)
    }

    /// Seconds until the next fast read is allowed.
    pub fn wait_s(&self, now: f64) -> f64 {
        let t = if self.in_pull(now) { Tier::Pull } else { Tier::Fast };
        self.last.get(&t).map(|l| (self.cfg.fast_s - (now - l)).max(0.0)).unwrap_or(0.0)
    }

    /// What to read this cycle. Marks the tiers it returns as read.
    pub fn plan(&mut self, now: f64) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.in_pull(now) {
            if !self.cfg.pull.is_empty() && self.due(Tier::Pull, self.cfg.fast_s, now) {
                self.last.insert(Tier::Pull, now);
                steps.push(Step::Read { tier: Tier::Pull, keys: self.cfg.pull.clone() });
            }
            return steps;
        }
        if self.pull_until.is_some() {
            self.pull_until = None; // pull over: back to the normal tiers
        }
        if self.due(Tier::Fast, self.cfg.fast_s, now) {
            self.last.insert(Tier::Fast, now);
            let tier =
                if self.cfg.medium.is_empty() && self.cfg.slow.is_empty() && self.cfg.pull.is_empty() { Tier::Custom } else { Tier::Fast };
            steps.extend(self.cfg.fast.iter().map(|g| Step::Read { tier, keys: g.clone() }));
        }
        for (tier, every) in [(Tier::Medium, self.cfg.medium_s), (Tier::Slow, self.cfg.slow_s)] {
            let groups = if tier == Tier::Medium { &self.cfg.medium } else { &self.cfg.slow };
            if !groups.is_empty() && self.due(tier, every, now) {
                self.last.insert(tier, now);
                steps.extend(groups.iter().map(|g| Step::Read { tier, keys: g.clone() }));
            }
        }
        if self.cfg.misfire_s > 0.0 && self.last_misfire.is_none_or(|t| now - t >= self.cfg.misfire_s) {
            self.last_misfire = Some(now);
            steps.push(Step::Misfire);
        }
        steps
    }

    /// Feed fresh values; returns true when this starts a pull.
    pub fn observe(&mut self, values: &HashMap<String, f64>, now: f64) -> bool {
        if self.cfg.pull.is_empty() || self.in_pull(now) {
            return false;
        }
        let pedal = values.get("pedal_pct").or_else(|| values.get("throttle_pct"));
        if pedal.is_some_and(|p| *p >= self.cfg.pull_enter_pct) {
            self.pull_until = Some(now + self.cfg.pull_hold_s);
            self.pulls += 1;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_available() -> Vec<String> {
        pids::READINGS.iter().map(|r| r.key.to_string()).collect()
    }

    fn reads(steps: &[Step]) -> Vec<(Tier, Vec<String>)> {
        steps
            .iter()
            .filter_map(|s| match s {
                Step::Read { tier, keys } => Some((*tier, keys.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn default_groups_fit_one_request_each_and_pair_comparisons() {
        let c = PollConfig::default().resolve(&all_available());
        for g in c.fast.iter().chain(&c.medium).chain(&c.slow).chain(std::iter::once(&c.pull)) {
            assert!(distinct_pids(g) <= 6, "{g:?}");
        }
        let together = |a: &str, b: &[&str]| c.fast.iter().any(|g| g.iter().any(|k| k == a) && b.iter().all(|x| g.iter().any(|k| k == x)));
        assert!(together("o2_lambda", &["lambda_cmd"]));
        assert!(together("timing_deg", &["map_kpa", "rpm"]));
        assert!(together("rpm", &["speed_mph"]));
        assert!(c.medium.iter().any(|g| g.contains(&"stft_pct".to_string()) && g.contains(&"ltft_pct".to_string())));
    }

    #[test]
    fn unsupported_readings_drop_out_and_alternates_step_in() {
        let avail: Vec<String> = all_available().into_iter().filter(|k| k != "o2_lambda" && k != "oil_temp_f").collect();
        let c = PollConfig::default().resolve(&avail);
        assert!(c.fast[0].contains(&"o2_lambda_wb".to_string()));
        assert!(!c.all_keys().contains(&"oil_temp_f".to_string()));
        assert!(c.pull.contains(&"o2_lambda_wb".to_string()));
    }

    #[test]
    fn split_respects_six_pids() {
        let g: Vec<String> = ["rpm", "speed_mph", "map_kpa", "timing_deg", "load_pct", "throttle_pct", "maf_gs", "iat1_f", "iat2_f"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let s = split(&g);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].len(), 6);
        assert_eq!(s[1], ["maf_gs", "iat1_f", "iat2_f"]); // iat1/iat2 share PID 68
        assert_eq!(split(&["knock_control".to_string(), "rpm".to_string()]).len(), 2);
    }

    #[test]
    fn tiers_run_at_their_rates() {
        let mut s = Scheduler::new(PollConfig::default().resolve(&all_available()));
        let mut counts: HashMap<Tier, usize> = HashMap::new();
        let mut misfire = 0;
        let mut t = 0.0;
        while t < 20.0 {
            for st in s.plan(t) {
                match st {
                    Step::Read { tier, .. } => *counts.entry(tier).or_default() += 1,
                    Step::Misfire => misfire += 1,
                }
            }
            t += 0.25;
        }
        // 80 cycles x 2 fast requests; medium every 2 s (10); slow every 10 s x 2 requests (4); misfire at 0 only
        assert_eq!(counts[&Tier::Fast], 160);
        assert_eq!(counts[&Tier::Medium], 10);
        assert_eq!(counts[&Tier::Slow], 4);
        assert_eq!(misfire, 1);
    }

    #[test]
    fn fast_rate_limit_is_configurable() {
        let cfg: Map<String, Value> = serde_json::from_value(serde_json::json!({"polling": {"fast_s": 0.5, "medium_s": 5}})).unwrap();
        let c = PollConfig::from_config(&cfg);
        assert_eq!((c.fast_s, c.medium_s, c.slow_s), (0.5, 5.0, 10.0));
        let mut s = Scheduler::new(c.resolve(&all_available()));
        assert!(!reads(&s.plan(0.0)).is_empty());
        assert!(reads(&s.plan(0.2)).is_empty());
        assert!((s.wait_s(0.2) - 0.3).abs() < 1e-9);
        assert_eq!(reads(&s.plan(0.5)).len(), 2);
    }

    #[test]
    fn pull_mode_switches_and_resumes() {
        let mut s = Scheduler::new(PollConfig::default().resolve(&all_available()));
        s.plan(0.0);
        let mut v = HashMap::from([("pedal_pct".to_string(), 40.0)]);
        assert!(!s.observe(&v, 0.1));
        v.insert("pedal_pct".into(), 92.0);
        assert!(s.observe(&v, 0.2));
        assert!(!s.observe(&v, 0.3)); // already pulling
        for t in [0.3, 2.0, 9.9] {
            let r = reads(&s.plan(t));
            assert_eq!(r.len(), 1, "only the pull group at {t}");
            assert_eq!(r[0].0, Tier::Pull);
            assert_eq!(r[0].1, ["rpm", "map_kpa", "timing_deg", "o2_lambda", "lambda_cmd", "iat2_f"]);
        }
        let after = reads(&s.plan(10.3));
        assert!(after.iter().any(|(t, _)| *t == Tier::Fast));
        assert!(after.iter().any(|(t, _)| *t == Tier::Medium)); // overdue tiers catch up
        assert_eq!(s.pulls, 1);
        // throttle stands in when there's no pedal PID
        let mut s2 = Scheduler::new(PollConfig::default());
        assert!(s2.observe(&HashMap::from([("throttle_pct".to_string(), 88.0)]), 0.0));
    }

    #[test]
    fn custom_keys_are_one_tier_without_pulls() {
        let keys = vec!["rpm".to_string(), "knock_control".to_string()];
        let mut s = Scheduler::new(PollConfig::custom(&keys, 0.5).resolve(&all_available()));
        let r = reads(&s.plan(0.0));
        assert!(r.iter().all(|(t, _)| *t == Tier::Custom));
        assert_eq!(r.len(), 2);
        assert!(!s.observe(&HashMap::from([("throttle_pct".to_string(), 99.0)]), 0.0));
        assert!(!s.plan(0.6).contains(&Step::Misfire));
    }
}
