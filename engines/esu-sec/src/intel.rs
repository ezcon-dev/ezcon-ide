//! Nguồn bổ sung cho OSV: CVE List (cảnh báo sớm), CISA KEV (đang bị khai thác)
//! và FIRST EPSS (xác suất bị khai thác).
use crate::db::normalize;
use crate::osv::{Event, Level, Range};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Cảnh báo được đưa ra dựa vào đâu, chắc dần từ dưới lên.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// Chỉ trùng tên sản phẩm: cần người xem lại.
    Name,
    /// Trùng kho mã nguồn.
    Repo,
    /// Bản ghi CVE ghi rõ gói và hệ sinh thái.
    Package,
}

/// Một gói bị nêu trong bản ghi CVE.
#[derive(Debug)]
pub struct Target {
    pub eco: String,
    pub name: String,
    pub via: Via,
    pub ranges: Vec<Range>,
    pub versions: Vec<String>,
}

#[derive(Debug)]
pub struct Notice {
    pub id: String,
    pub title: String,
    pub published: String,
    pub level: Level,
    pub score: Option<f32>,
    pub targets: Vec<Target>,
}

/// Khoá trong DB cho hai kiểu khớp không theo hệ sinh thái.
pub const BY_REPO: &str = "repo";
pub const BY_NAME: &str = "name";

fn from_purl(purl: &str) -> Option<(&'static str, String)> {
    let rest = purl.strip_prefix("pkg:")?;
    let rest = rest.split(['?', '#']).next()?;
    let (kind, name) = rest.split_once('/')?;
    let eco = eco_of(kind)?;
    // Phiên bản đi sau `@` cuối; `@` đầu là phạm vi npm.
    let name = name.replace("%40", "@").replace("%2F", "/").replace("%2f", "/");
    let end = name.rfind('@').filter(|i| *i > 0).unwrap_or(name.len());
    Some((eco, normalize(eco, &name[..end])))
}

fn eco_of(purl_kind: &str) -> Option<&'static str> {
    Some(match purl_kind {
        "golang" => "Go",
        "npm" => "npm",
        "cargo" => "crates.io",
        "pypi" => "PyPI",
        "composer" => "Packagist",
        "pub" => "Pub",
        _ => return None,
    })
}

fn from_collection(url: &str) -> Option<&'static str> {
    let host = url.split("//").nth(1).unwrap_or(url).split('/').next()?.trim_start_matches("www.");
    Some(match host {
        "pkg.go.dev" | "proxy.golang.org" => "Go",
        "npmjs.com" | "registry.npmjs.org" | "npmjs.org" => "npm",
        "crates.io" => "crates.io",
        "pypi.org" | "pypi.python.org" => "PyPI",
        "packagist.org" => "Packagist",
        "pub.dev" => "Pub",
        _ => return None,
    })
}

/// `github.com/chủ/kho` viết thường, từ một URL bất kỳ trên GitHub.
fn github(url: &str) -> Option<String> {
    let rest = url.split("github.com/").nth(1)?;
    let mut p = rest.split(['/', '#', '?']);
    let (owner, repo) = (p.next()?, p.next()?.trim_end_matches(".git"));
    let internal = matches!(owner, "advisories" | "orgs" | "sponsors" | "apps");
    (!owner.is_empty() && !repo.is_empty() && !internal).then(|| format!("github.com/{owner}/{repo}").to_lowercase())
}

/// Tên mô-đun Go đưa về kho chứa nó.
pub fn repo_of(module: &str) -> Option<String> {
    module.starts_with("github.com/").then(|| github(module)).flatten()
}

fn event(introduced: Option<&str>, fixed: Option<&str>, last: Option<&str>) -> Event {
    let own = |s: Option<&str>| s.map(String::from);
    Event { introduced: own(introduced), fixed: own(fixed), last_affected: own(last) }
}

/// Đổi khoảng phiên bản của CVE List sang dạng OSV. Phần không hiểu được trở
/// thành khoảng không so được, để kết quả là "chưa rõ" chứ không phải "an toàn".
fn versions(a: &Value) -> (Vec<Range>, Vec<String>) {
    let clean = |s: &str| s.trim().trim_start_matches(['v', 'V']).to_string();
    let any = |s: &str| matches!(s, "" | "*" | "unspecified" | "n/a" | "unknown" | "latest" | "all");
    let unknown = || Range { kind: "ECOSYSTEM".into(), events: vec![event(Some("?"), None, None)] };
    let (mut ranges, mut exact) = (vec![], vec![]);
    for v in a["versions"].as_array().into_iter().flatten().filter(|v| v["status"] == "affected") {
        let raw = v["version"].as_str().unwrap_or("").trim().to_lowercase();
        let start = if any(&raw) { "0".into() } else { clean(&raw) };
        let bound = |k: &str| v[k].as_str().map(|s| s.trim().to_lowercase());
        let events = if let Some(end) = bound("lessThan").or_else(|| bound("lessThanOrEqual")) {
            if any(&end) {
                ranges.push(unknown());
                continue;
            }
            let end = clean(&end);
            let closed = v["lessThan"].is_null();
            vec![event(Some(&start), None, None), event(None, (!closed).then_some(&end), closed.then_some(&end))]
        } else if raw.contains(['<', '>', '=']) {
            // Kiểu GitHub ghi: ">= 1.0.0, < 1.4.2".
            let mut ev = vec![];
            let mut from = None;
            for part in raw.split(',').map(str::trim) {
                let at = part.find(|c: char| !matches!(c, '<' | '>' | '=' | ' ')).unwrap_or(part.len());
                let (op, ver) = (part[..at].trim(), clean(&part[at..]));
                match op {
                    ">=" => from = Some(ver),
                    "<" => ev.push(event(None, Some(&ver), None)),
                    "<=" => ev.push(event(None, None, Some(&ver))),
                    "=" | "==" => exact.push(ver),
                    // `> x` và các kiểu lạ không diễn đạt được bằng dạng OSV.
                    _ => {
                        ev.clear();
                        from = Some("?".into());
                        break;
                    }
                }
            }
            if ev.is_empty() && from.is_none() {
                continue;
            }
            ev.insert(0, event(Some(from.as_deref().unwrap_or("0")), None, None));
            ev
        } else if any(&raw) || raw == "0" {
            ranges.push(unknown());
            continue;
        } else {
            exact.push(clean(&raw));
            continue;
        };
        ranges.push(Range { kind: "ECOSYSTEM".into(), events });
    }
    if ranges.is_empty() && exact.is_empty() {
        ranges.push(unknown());
    }
    (ranges, exact)
}

fn level(containers: &Value) -> (Level, Option<f32>) {
    let adp = containers["adp"].as_array().into_iter().flatten();
    for c in std::iter::once(&containers["cna"]).chain(adp) {
        for m in c["metrics"].as_array().into_iter().flatten() {
            for k in ["cvssV4_0", "cvssV3_1", "cvssV3_0"] {
                let Some(s) = m[k]["baseScore"].as_f64() else { continue };
                let l = match s {
                    9.0.. => Level::Critical,
                    7.0.. => Level::High,
                    4.0.. => Level::Medium,
                    _ => Level::Low,
                };
                return (l, Some(s as f32));
            }
        }
    }
    (Level::Unknown, None)
}

/// `None` khi bản ghi đã bị rút.
pub fn parse(r: &Value) -> Option<Notice> {
    let (meta, cna) = (&r["cveMetadata"], &r["containers"]["cna"]);
    if meta["state"] != "PUBLISHED" {
        return None;
    }
    let refs: Vec<String> =
        cna["references"].as_array().into_iter().flatten().filter_map(|x| github(x["url"].as_str()?)).collect();
    let mut targets: Vec<Target> = vec![];
    for a in cna["affected"].as_array().into_iter().flatten() {
        let s = |k: &str| a[k].as_str().unwrap_or("").trim();
        let mut keys: Vec<(String, String, Via)> = vec![];
        if let Some((eco, name)) = from_purl(s("packageURL")) {
            keys.push((eco.into(), name, Via::Package));
        } else if let (Some(eco), false) = (from_collection(s("collectionURL")), s("packageName").is_empty()) {
            keys.push((eco.into(), normalize(eco, s("packageName")), Via::Package));
        } else if s("packageURL").is_empty() && (s("collectionURL").is_empty() || s("collectionURL").contains("github.com")) {
            // Bản ghi không nói gói thuộc đâu: dựa vào kho mã nguồn, rồi tới tên.
            let product = s("product").to_lowercase();
            let tail = product.rsplit('/').next().unwrap_or("").to_string();
            let named = |r: &&String| r.rsplit('/').next() == Some(&tail);
            let repo = github(s("repo")).or_else(|| refs.iter().find(named).cloned());
            let owned = product.contains('/') || s("vendor").to_lowercase() == tail || repo.as_ref().is_some_and(|r| named(&r));
            if tail.len() >= 3 && owned {
                keys.push((BY_NAME.into(), tail, Via::Name));
            }
            if let Some(r) = repo {
                keys.push((BY_REPO.into(), r, Via::Repo));
            }
        }
        for (eco, name, via) in keys {
            let (ranges, versions) = versions(a);
            targets.push(Target { eco, name, via, ranges, versions });
        }
    }
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(|s| s.chars().take(300).collect::<String>());
    let (level, score) = level(&r["containers"]);
    Some(Notice {
        id: meta["cveId"].as_str()?.into(),
        title: text(&cna["title"]).or_else(|| text(&cna["descriptions"][0]["value"])).unwrap_or_default(),
        published: meta["datePublished"].as_str().unwrap_or("").into(),
        level,
        score,
        targets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osv::{Verdict, evaluate};
    use serde_json::json;

    fn rec(affected: Value, refs: &[&str]) -> Value {
        let refs: Vec<_> = refs.iter().map(|u| json!({"url": u})).collect();
        json!({"cveMetadata":{"cveId":"CVE-2026-1","state":"PUBLISHED","datePublished":"2026-12-23"},
               "containers":{"cna":{"title":"t","affected":[affected],"references":refs,"metrics":[{"cvssV3_1":{"baseScore":9.8}}]}}})
    }

    #[test]
    fn package_urls() {
        assert_eq!(from_purl("pkg:npm/%40scope/a@1.0"), Some(("npm", "@scope/a".into())));
        assert_eq!(from_purl("pkg:golang/github.com/a/b"), Some(("Go", "github.com/a/b".into())));
        assert_eq!(from_purl("pkg:pypi/Foo_Bar?x=1"), Some(("PyPI", "foo-bar".into())));
        assert_eq!(from_purl("pkg:hex/ejabberd"), None);
    }

    #[test]
    fn exact_package_wins_over_guesses() {
        let a = json!({"vendor":"seaweedfs","product":"seaweedfs","packageURL":"pkg:golang/github.com/seaweedfs/seaweedfs",
            "repo":"https://github.com/seaweedfs/seaweedfs","versions":[{"version":"0","lessThanOrEqual":"4.59","status":"affected"}]});
        let n = parse(&rec(a, &[])).unwrap();
        assert_eq!((n.level, n.targets.len(), n.targets[0].via), (Level::Critical, 1, Via::Package));
        let t = &n.targets[0];
        assert_ne!(evaluate("npm", "4.59.0", &t.ranges, &t.versions), Verdict::Safe);
        assert_eq!(evaluate("npm", "4.60.0", &t.ranges, &t.versions), Verdict::Safe);
    }

    #[test]
    fn guesses_need_evidence() {
        let v = json!([{"version":"unspecified","lessThanOrEqual":"latest","status":"affected"}]);
        let n = parse(&rec(json!({"vendor":"nltk","product":"nltk/nltk","versions":v}), &[])).unwrap();
        assert_eq!((n.targets[0].eco.as_str(), n.targets[0].name.as_str()), (BY_NAME, "nltk"));
        assert_eq!(evaluate("PyPI", "3.9", &n.targets[0].ranges, &n.targets[0].versions), Verdict::Unknown);
        // Một sản phẩm thương mại trùng tên, không có gì nối tới gói mã nguồn mở.
        assert!(parse(&rec(json!({"vendor":"Acme","product":"Cookie"}), &[])).unwrap().targets.is_empty());
        // Gói của bản phân phối Linux không phải gói npm cùng tên.
        let rh = json!({"vendor":"debug","product":"debug","packageName":"debug","collectionURL":"https://access.redhat.com/downloads/"});
        assert!(parse(&rec(rh, &[])).unwrap().targets.is_empty());
        let go = parse(&rec(json!({"vendor":"x","product":"Tool"}), &["https://github.com/Own/tool/pull/1"])).unwrap();
        assert!(go.targets.iter().any(|t| t.via == Via::Repo && t.name == "github.com/own/tool"));
    }

    #[test]
    fn github_style_ranges() {
        let check = |spec: &str, v: &str| {
            let (r, e) = versions(&json!({"versions":[{"version":spec,"status":"affected"}]}));
            evaluate("npm", v, &r, &e)
        };
        let hit = |f: Option<&str>| Verdict::Affected { fixed: f.map(Into::into) };
        assert_eq!(check(">= 1.0.0, < 1.4.2", "1.4.1"), hit(Some("1.4.2")));
        assert_eq!(check(">= 1.0.0, < 1.4.2", "1.4.2"), Verdict::Safe);
        assert_eq!(check(">= 1.0.0, < 1.4.2", "0.9.0"), Verdict::Safe);
        assert_eq!(check("<= 2.0.0", "2.0.0"), hit(None));
        assert_eq!(check("= 3.1.0", "3.1.0"), hit(None));
        assert_eq!(check("> 1.0.0, < 2.0.0", "1.5.0"), Verdict::Unknown);
        assert_eq!(check("v1.2.3", "1.2.3"), hit(None));
        assert_eq!(check("*", "1.2.3"), Verdict::Unknown);
    }

    #[test]
    fn rejected_records_are_dropped() {
        assert!(parse(&json!({"cveMetadata":{"cveId":"CVE-1","state":"REJECTED"}})).is_none());
    }
}
