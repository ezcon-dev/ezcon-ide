//! Bản ghi OSV và luật xác định một phiên bản có bị ảnh hưởng không.
use crate::version::compare;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(default)]
    pub modified: String,
    pub withdrawn: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub details: String,
    #[serde(default)]
    pub severity: Vec<Severity>,
    #[serde(default)]
    pub affected: Vec<Affected>,
    #[serde(default)]
    pub database_specific: serde_json::Value,
}

#[derive(Deserialize)]
pub struct Severity {
    #[serde(rename = "type")]
    pub kind: String,
    pub score: String,
}

#[derive(Deserialize)]
pub struct Affected {
    pub package: Option<Package>,
    #[serde(default)]
    pub ranges: Vec<Range>,
    #[serde(default)]
    pub versions: Vec<String>,
}

#[derive(Deserialize)]
pub struct Package {
    pub ecosystem: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Range {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Event {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub introduced: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_affected: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Safe,
    Affected { fixed: Option<String> },
    /// Có phiên bản không so sánh được: phải báo cho người dùng tự xem.
    Unknown,
}

pub fn evaluate(eco: &str, version: &str, ranges: &[Range], versions: &[String]) -> Verdict {
    let mut unknown = false;
    let mut hit = false;
    let mut fix: Option<&str> = None;
    for r in ranges.iter().filter(|r| r.kind != "GIT") {
        match in_range(eco, version, &r.events) {
            None => unknown = true,
            Some((false, _)) => {}
            Some((true, f)) => {
                hit = true;
                fix = fix.or(f);
            }
        }
    }
    let same = |v: &String| {
        v == version || (eco != "Go" && compare(eco, v, version) == Some(Ordering::Equal))
    };
    hit |= versions.iter().any(same);
    match (hit, unknown) {
        (true, _) => Verdict::Affected { fixed: fix.map(Into::into) },
        // Danh sách phiên bản tường minh đã trả lời thay cho khoảng không đọc được.
        (false, true) if versions.is_empty() => Verdict::Unknown,
        _ => Verdict::Safe,
    }
}

/// (có nằm trong khoảng, bản vá gần nhất phía trên).
fn in_range<'a>(eco: &str, version: &str, events: &'a [Event]) -> Option<(bool, Option<&'a str>)> {
    compare(eco, version, version)?;
    // `introduced: "0"` nghĩa là từ phiên bản đầu tiên, trước cả bản thử.
    let cmp = |v: &str| if v == "0" { Some(Ordering::Less) } else { compare(eco, v, version) };
    let mut last: Option<(&str, bool)> = None;
    let mut fix: Option<&str> = None;
    for e in events {
        let (v, on, at_or_before) = if let Some(v) = &e.introduced {
            (v, true, cmp(v)? != Ordering::Greater)
        } else if let Some(v) = &e.fixed {
            let c = cmp(v)?;
            if c == Ordering::Greater
                && fix.is_none_or(|f| compare(eco, v, f) == Some(Ordering::Less))
            {
                fix = Some(v);
            }
            (v, false, c != Ordering::Greater)
        } else if let Some(v) = &e.last_affected {
            (v, false, cmp(v)? == Ordering::Less)
        } else {
            continue;
        };
        // Sự kiện gần `version` nhất từ phía dưới quyết định; không dựa vào thứ tự ghi.
        let later = |p: &str| p == "0" || (v != "0" && compare(eco, v, p) != Some(Ordering::Less));
        if at_or_before && last.is_none_or(|(p, _)| later(p)) {
            last = Some((v, on));
        }
    }
    let hit = last.is_some_and(|l| l.1);
    Some((hit, fix.filter(|_| hit)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Unknown,
    Low,
    Medium,
    High,
    Critical,
}

impl Record {
    /// Mức độ và điểm CVSS v3 nếu tính được.
    pub fn level(&self) -> (Level, Option<f32>) {
        let score = self.severity.iter().filter(|s| s.kind == "CVSS_V3").filter_map(|s| cvss3(&s.score)).reduce(f32::max);
        let level = match (self.id.starts_with("MAL-"), score, self.database_specific["severity"].as_str()) {
            (true, ..) => Level::Critical,
            (_, Some(s), _) if s >= 9.0 => Level::Critical,
            (_, Some(s), _) if s >= 7.0 => Level::High,
            (_, Some(s), _) if s >= 4.0 => Level::Medium,
            (_, Some(_), _) => Level::Low,
            (_, _, Some("CRITICAL")) => Level::Critical,
            (_, _, Some("HIGH")) => Level::High,
            (_, _, Some("MODERATE" | "MEDIUM")) => Level::Medium,
            (_, _, Some("LOW")) => Level::Low,
            _ => Level::Unknown,
        };
        (level, score)
    }
}

/// Điểm cơ sở CVSS v3.x, theo công thức trong đặc tả của FIRST.
fn cvss3(vector: &str) -> Option<f32> {
    let get = |k: &str| vector.split('/').find_map(|p| p.strip_prefix(k)?.strip_prefix(':'));
    let changed = get("S")? == "C";
    let av = match get("AV")? { "N" => 0.85, "A" => 0.62, "L" => 0.55, "P" => 0.2, _ => return None };
    let ac = match get("AC")? { "L" => 0.77, "H" => 0.44, _ => return None };
    let pr = match (get("PR")?, changed) {
        ("N", _) => 0.85, ("L", false) => 0.62, ("L", true) => 0.68, ("H", false) => 0.27, ("H", true) => 0.5,
        _ => return None,
    };
    let ui = match get("UI")? { "N" => 0.85, "R" => 0.62, _ => return None };
    let imp = |k| Some(match get(k)? { "H" => 0.56_f64, "L" => 0.22, "N" => 0.0, _ => return None });
    let iss = 1.0 - (1.0 - imp("C")?) * (1.0 - imp("I")?) * (1.0 - imp("A")?);
    let impact = if changed {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02).powi(15)
    } else {
        6.42 * iss
    };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let raw = (impact + 8.22 * av * ac * pr * ui) * if changed { 1.08 } else { 1.0 };
    let n = (raw.min(10.0) * 100_000.0).round() as i64;
    Some(if n % 10_000 == 0 { n as f32 / 100_000.0 } else { ((n / 10_000) + 1) as f32 / 10.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(events: &str) -> Vec<Range> {
        vec![Range { kind: "SEMVER".into(), events: serde_json::from_str(events).unwrap() }]
    }
    fn hit(f: &str) -> Verdict {
        Verdict::Affected { fixed: Some(f.into()) }
    }

    #[test]
    fn ranges() {
        let two = r(r#"[{"introduced":"0"},{"fixed":"1.2.0"},{"introduced":"2.0.0"},{"fixed":"2.3.1"}]"#);
        let e = |v| evaluate("npm", v, &two, &[]);
        assert_eq!(e("0.0.1-alpha"), hit("1.2.0"));
        assert_eq!(e("1.1.9"), hit("1.2.0"));
        assert_eq!(e("1.2.0"), Verdict::Safe);
        assert_eq!(e("1.9.0"), Verdict::Safe);
        assert_eq!(e("2.0.0"), hit("2.3.1"));
        assert_eq!(e("2.3.1"), Verdict::Safe);
        assert_eq!(e("không-phải-số"), Verdict::Unknown);
    }

    #[test]
    fn unordered_events_and_last_affected() {
        let x = r(r#"[{"fixed":"2.3.1"},{"introduced":"2.0.0"},{"fixed":"1.2.0"},{"introduced":"0"}]"#);
        assert_eq!(evaluate("npm", "1.9.0", &x, &[]), Verdict::Safe);
        assert_eq!(evaluate("npm", "2.1.0", &x, &[]), hit("2.3.1"));
        let l = r(r#"[{"introduced":"1.0.0"},{"last_affected":"1.5.0"}]"#);
        assert_eq!(evaluate("npm", "1.5.0", &l, &[]), Verdict::Affected { fixed: None });
        assert_eq!(evaluate("npm", "1.5.1", &l, &[]), Verdict::Safe);
        assert_eq!(evaluate("npm", "0.9.0", &l, &[]), Verdict::Safe);
    }

    #[test]
    fn explicit_versions() {
        assert_eq!(evaluate("npm", "1.0.1", &[], &["1.0.1".into()]), Verdict::Affected { fixed: None });
        assert_eq!(evaluate("npm", "1.0.2", &[], &["1.0.1".into()]), Verdict::Safe);
        assert_eq!(evaluate("PyPI", "1.0", &[], &["1.0.0".into()]), Verdict::Affected { fixed: None });
    }

    #[test]
    fn cvss() {
        // Điểm công bố của NVD cho các vector này.
        assert_eq!(cvss3("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:N"), Some(9.1));
        assert_eq!(cvss3("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:H"), Some(7.5));
        assert_eq!(cvss3("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H"), Some(10.0));
        assert_eq!(cvss3("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"), Some(6.1));
        assert_eq!(cvss3("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N"), Some(0.0));
        assert_eq!(cvss3("CVSS:3.1/rác"), None);
    }
}
