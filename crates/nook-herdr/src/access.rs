//! 使用者親手加的來源資料夾，讓開在 Wiki 資料夾的 Claude 讀得到、不必停下來問（#921）：
//! Wiki 資料夾的 `.claude/settings.local.json` 放一條只准讀的 `Read(//那個資料夾/**)`。
//! 只有使用者在畫面上選了才叫 [`allow`]，不照 `sources.md` 自己補：那個檔編纂寫得到，被來源裡的字騙了就能多放一個。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

const NO: &str = "Natasha 讀這個資料夾時會停下來問你";

/// 固定擋的，選好或打開 Wiki 資料夾時就寫（[`prepare`]）、收回時留著：金鑰、密碼檔不讀；
/// 開在這裡的角色也不能改自己的設定（來源裡的字騙它改了，下次開的就照那份跑）
const DENY: [&str; 13] = [
    "Read(//**/.env*)",
    "Read(//**/*.pem)",
    "Read(//**/*.key)",
    "Read(//**/*.pfx)",
    "Read(//**/*.p12)",
    "Read(//**/id_rsa*)",
    "Read(//**/id_ed25519*)",
    "Read(~/.ssh/**)",
    "Read(~/.aws/**)",
    "Read(~/.claude/.credentials.json)",
    "Edit(/.claude/**)",
    "Edit(/CLAUDE.md)",
    "Edit(/CLAUDE.local.md)",
];

/// 在這裡開的格用哪種權限模式。Claude 的自動模式不看 allow，沒放行的資料夾也直接讀，收回就沒有用；
/// acceptEdits 寫 Wiki 不用問，讀沒放行的、收回的會停下來問（12/22 在 Mac 實測）。開格時才讀這個值，
/// 已經開著的要重開。使用者自己設過的（這份或同資料夾的 settings.json）不動；
/// "auto" 寫在專案設定裡 Claude 不認，當成沒設
const MODE: &str = "defaultMode";

fn set(mode: Option<&Value>) -> bool {
    mode.is_some_and(|m| m != "auto")
}

/// 選好、建立、打開 Wiki 資料夾時就叫：固定擋的和權限模式先寫好，一個資料夾都不放行。
/// 真的寫了是 true：之前就開在這裡的格要重開才照新的
pub fn prepare(wiki: &Path) -> Result<bool, String> {
    let shared = shared(wiki);
    edit(wiki, |p| guard(p, shared))
        .map_err(|e| format!("{e}，在這個 Wiki 資料夾開的角色讀別的檔可能不會先問你"))
}

/// 放行這個資料夾。已經有就不動
pub fn allow(wiki: &Path, dir: &str) -> Result<(), String> {
    let r = rule(dir).map_err(|e| format!("{e}，{NO}"))?;
    let shared = shared(wiki);
    edit(wiki, |p| Some(add(p, "allow", &r)? | guard(p, shared)?))
        .map(|_| ())
        .map_err(|e| format!("{e}，{NO}"))
}

/// 同資料夾的 settings.json 設過權限模式
fn shared(wiki: &Path) -> bool {
    load(&file(wiki).with_file_name("settings.json")).is_ok_and(|v| set(v["permissions"].get(MODE)))
}

fn guard(p: &mut Map<String, Value>, shared: bool) -> Option<bool> {
    let mut new = false;
    for d in DENY {
        new |= add(p, "deny", d)?;
    }
    if !shared && !set(p.get(MODE)) {
        p.insert(MODE.into(), json!("acceptEdits"));
        new = true;
    }
    Some(new)
}

/// 停用、移除一個來源時收回它。收不回、或別條放行也包含它，就說還讀得到
pub fn shut(wiki: &Path, dir: &str) -> Result<(), String> {
    let Ok(r) = rule(dir) else {
        return Ok(()); // 這種路徑本來就放行不了
    };
    load(&file(wiki)).map_err(|e| format!("{e}，本機角色可能還讀得到這個資料夾"))?;
    revoke(wiki, &r)?;
    match granted(wiki).iter().find(|g| g.covers(&r)) {
        Some(g) => Err(format!(
            "「{}」也放行著，包含這個資料夾，本機角色還讀得到它",
            g.dir
        )),
        None => Ok(()),
    }
}

/// 收回一條（[`granted`] 給的規則）
pub fn revoke(wiki: &Path, rule: &str) -> Result<(), String> {
    if !granted(wiki).iter().any(|g| g.rule == rule) {
        return Ok(());
    }
    edit(wiki, |p| {
        let mut gone = false;
        for key in ["allow", MORE] {
            if let Some(a) = p.get_mut(key).and_then(Value::as_array_mut) {
                let n = a.len();
                a.retain(|x| x != rule);
                gone |= a.len() != n;
            }
        }
        Some(gone)
    })
    .map(|_| ())
    .map_err(|e| format!("{e}，本機角色還讀得到它"))
}

/// 設定檔裡另一種放行：整個資料夾都能讀寫。Nook 不寫它，有人寫了要看得到
const MORE: &str = "additionalDirectories";

/// 設定檔裡真的放行的一條。`dir` 給人看：拆得出資料夾就是那個路徑，拆不出的（`Read(//**)`、`Read`）是原字
#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    pub rule: String,
    pub dir: String,
}

impl Grant {
    /// 清單裡的這個路徑就是它
    pub fn is(&self, dir: &str) -> bool {
        rule(dir).is_ok_and(|r| r == self.rule)
    }

    /// 這條放行也蓋到 `r`（[`rule`] 的寫法）：上一層的資料夾、整台電腦
    fn covers(&self, r: &str) -> bool {
        let own = rule(&self.rule).unwrap_or_else(|_| self.rule.clone());
        let case = |s: &str| {
            if cfg!(any(windows, target_os = "macos")) {
                s.to_lowercase()
            } else {
                s.to_owned()
            }
        };
        own.trim() == "Read"
            || (own.strip_suffix("**)"))
                .is_some_and(|top| top.starts_with("Read(//") && case(r).starts_with(&case(top)))
    }
}

/// 照設定檔裡的規則列，不照 `sources.md`：編纂改了清單的路徑也看得到真的放行了什麼；
/// 比一個資料夾更寬的也列。整個檔讀不懂就是沒有
pub fn granted(wiki: &Path) -> Vec<Grant> {
    let Ok(v) = load(&file(wiki)) else {
        return Vec::new();
    };
    let list = |key: &str| {
        let a = v["permissions"][key].as_array();
        (a.into_iter().flatten())
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let read = (list("allow").into_iter())
        .filter(|r| r.trim() == "Read" || r.trim_start().starts_with("Read("))
        .map(|rule| Grant {
            dir: folder(&rule).unwrap_or_else(|| rule.clone()),
            rule,
        });
    let more = list(MORE).into_iter().map(|rule| Grant {
        dir: format!("{rule}（讀得到、也改得到）"),
        rule,
    });
    read.chain(more).collect()
}

/// `Read(//Users/x/calc/**)` → `/Users/x/calc`；不是這種寫法是 None
fn folder(rule: &str) -> Option<String> {
    let d = rule.strip_prefix("Read(/")?.strip_suffix("/**)")?;
    if !d.starts_with('/') || d.contains(['*', '?']) {
        return None;
    }
    let b = d.as_bytes();
    let drive = b.len() > 2 && b[1].is_ascii_alphabetic() && b[2] == b'/';
    Some(if cfg!(windows) && drive {
        format!("{}:{}", d[1..2].to_ascii_uppercase(), &d[2..])
    } else {
        d.to_owned()
    })
}

fn file(wiki: &Path) -> PathBuf {
    wiki.join(".claude").join("settings.local.json")
}

/// `/Users/x/calc` → `Read(//Users/x/calc/**)`；`C:/src/calc` → `Read(//c/src/calc/**)`
fn rule(dir: &str) -> Result<String, &'static str> {
    let b = dir.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    // 反斜線只有 Windows 的路徑能換；別的系統那是檔名裡的字
    let d = if drive || dir.starts_with(r"\\") {
        dir.replace('\\', "/")
    } else {
        dir.to_owned()
    };
    if d.starts_with("//") {
        return Err("網路上的資料夾 Claude 每次都會問，請先複製到這台電腦再加");
    }
    let d = d.trim_end_matches('/');
    let odd = |c: char| c.is_control() || "\\*?[]{}()!#\"".contains(c);
    if d.contains(odd) || d.split('/').any(|p| p == ".." || p == ".") {
        return Err("資料夾的路徑有特別的字，沒辦法只放行它");
    }
    let path = if drive && d.len() > 3 && d[2..].starts_with('/') {
        format!("/{}{}", d[..1].to_ascii_lowercase(), &d[2..])
    } else if !drive && d.len() > 1 && d.starts_with('/') {
        d.to_owned()
    } else {
        return Err("這不是一個資料夾的完整路徑");
    };
    Ok(format!("Read(/{path}/**)"))
}

/// 清單沒有就加；那一格不是清單是 None
fn add(p: &mut Map<String, Value>, key: &str, rule: &str) -> Option<bool> {
    let a = p.entry(key).or_insert(json!([])).as_array_mut()?;
    let new = !a.iter().any(|x| x == rule);
    if new {
        a.push(json!(rule));
    }
    Some(new)
}

const ODD: &str = "看不懂 .claude/settings.local.json，沒有動它";

fn load(p: &Path) -> Result<Value, String> {
    match fs::read_to_string(p) {
        Ok(s) if s.trim().is_empty() => Ok(json!({})),
        Ok(s) => serde_json::from_str(s.trim_start_matches('\u{feff}')).map_err(|_| ODD.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("讀不到 .claude/settings.local.json：{e}")),
    }
}

/// 只動 permissions，別的設定留著；有寫是 true。檔壞了、是捷徑就不寫
fn edit(
    wiki: &Path,
    f: impl FnOnce(&mut Map<String, Value>) -> Option<bool>,
) -> Result<bool, String> {
    let p = file(wiki);
    let dir = wiki.join(".claude");
    for x in [&dir, &p] {
        if fs::symlink_metadata(x).is_ok_and(|m| m.is_symlink()) {
            return Err(".claude 是捷徑，沒有寫設定".into());
        }
    }
    let mut v = load(&p)?;
    let perms = (v.as_object_mut())
        .and_then(|o| o.entry("permissions").or_insert(json!({})).as_object_mut())
        .ok_or(ODD)?;
    if !f(perms).ok_or(ODD)? {
        return Ok(false);
    }
    // 先寫旁邊再換上；上次剩的先拿掉再新建，那個位置若是捷徑不會跟著寫過去
    let tmp = dir.join(".settings.nook.part");
    let s = serde_json::to_string_pretty(&v).unwrap_or_default() + "\n";
    let _ = fs::remove_file(&tmp);
    fs::create_dir_all(&dir)
        .and_then(|()| fs::File::create_new(&tmp))
        .and_then(|mut f| f.write_all(s.as_bytes()))
        .and_then(|()| fs::rename(&tmp, &p))
        .map(|()| true)
        .map_err(|e| format!("寫不了 .claude/settings.local.json：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("nook-access-{}-{name}", uuid::Uuid::new_v4()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn 規則_兩種系統_不放行的() {
        let r = |s| rule(s).ok();
        assert_eq!(r("/u/x/calc").as_deref(), Some("Read(//u/x/calc/**)"));
        assert_eq!(r("C:/src/calc/").as_deref(), Some("Read(//c/src/calc/**)"));
        assert_eq!(r(r"D:\原始 碼").as_deref(), Some("Read(//d/原始 碼/**)"));
        for bad in [
            "/",
            "C:/",
            "C:",
            "//host/a",
            r"\\host\a",
            "a/b",
            "",
            "/a/*",
            "/a/[b]",
            "/a/../b",
            "/a (1)",
            "/a/{b}",
        ] {
            assert_eq!(r(bad), None, "{bad}");
        }
    }

    #[test]
    fn 加了再收回_別的設定留著_壞檔不動() {
        let w = tmp("edit");
        revoke(&w, "Read(//u/a/**)").unwrap();
        assert!(!w.join(".claude").exists());
        fs::create_dir(w.join(".claude")).unwrap();
        fs::write(
            file(&w),
            r#"{"model":"opus","permissions":{"deny":["Read(x)"],"allow":["Grep"]}}"#,
        )
        .unwrap();
        for d in ["/u/a", "/u/a", "C:/b"] {
            allow(&w, d).unwrap();
        }
        let get = || load(&file(&w)).unwrap()["permissions"].clone();
        assert_eq!(
            get()["allow"],
            json!(["Grep", "Read(//u/a/**)", "Read(//c/b/**)"])
        );
        let g = granted(&w);
        assert_eq!(g.len(), 2);
        assert!(g[0].dir == "/u/a" && g[0].is("/u/a/") && !g[0].is("/u"));
        assert!(g[1].is(r"C:\b"));
        revoke(&w, &g[0].rule).unwrap();
        assert_eq!(get()["allow"], json!(["Grep", "Read(//c/b/**)"]));
        // 擋的留著，不重複
        assert_eq!(get()["deny"].as_array().unwrap().len(), 1 + DENY.len());
        assert_eq!(load(&file(&w)).unwrap()["model"], "opus");
        // 自動模式會讓放行、收回都沒有用；使用者自己設過的留著
        assert_eq!(get()["defaultMode"], "acceptEdits");
        fs::write(file(&w), r#"{"permissions":{"defaultMode":"default"}}"#).unwrap();
        allow(&w, "/u/a").unwrap();
        assert_eq!(get()["defaultMode"], "default");
        fs::write(file(&w), r#"{"permissions":{"defaultMode":"auto"}}"#).unwrap();
        allow(&w, "/u/a").unwrap();
        assert_eq!(get()["defaultMode"], "acceptEdits");
        // 同資料夾的 settings.json 設過：這份不蓋過它
        let shared = w.join(".claude/settings.json");
        fs::write(&shared, r#"{"permissions":{"defaultMode":"plan"}}"#).unwrap();
        fs::write(file(&w), "{}").unwrap();
        allow(&w, "/u/a").unwrap();
        assert_eq!(get().get("defaultMode"), None);
        fs::remove_file(&shared).unwrap();
        for bad in [
            "{",
            "[]",
            r#"{"permissions":[]}"#,
            r#"{"permissions":{"allow":1}}"#,
        ] {
            fs::write(file(&w), bad).unwrap();
            assert!(allow(&w, "/u/a").is_err(), "{bad}");
            assert_eq!(fs::read_to_string(file(&w)).unwrap(), bad);
        }
        fs::remove_dir_all(&w).unwrap();
    }

    #[test]
    fn 打開_wiki_資料夾就先擋好_不放行任何資料夾() {
        let w = tmp("prepare");
        let get = || load(&file(&w)).unwrap()["permissions"].clone();
        assert_eq!(prepare(&w), Ok(true));
        assert_eq!(get()["deny"], json!(DENY));
        assert_eq!(get()["defaultMode"], "acceptEdits");
        assert!(get().get("allow").is_none() && granted(&w).is_empty());
        // 再打開一次不用再寫，也就不用叫人重開
        assert_eq!(prepare(&w), Ok(false));
        // 使用者自己設過的模式、放行、禁止都留著
        let mine = r#"{"permissions":{"defaultMode":"plan","allow":["Grep"],"deny":["Read(x)"]}}"#;
        fs::write(file(&w), mine).unwrap();
        assert_eq!(prepare(&w), Ok(true));
        assert_eq!(get()["defaultMode"], "plan");
        assert_eq!(get()["allow"], json!(["Grep"]));
        assert_eq!(get()["deny"].as_array().unwrap().len(), 1 + DENY.len());
        let shared = w.join(".claude/settings.json");
        fs::write(&shared, r#"{"permissions":{"defaultMode":"default"}}"#).unwrap();
        fs::write(file(&w), "{}").unwrap();
        assert_eq!(prepare(&w), Ok(true));
        assert_eq!(get().get("defaultMode"), None);
        fs::write(file(&w), "{").unwrap();
        assert!(prepare(&w).is_err());
        assert_eq!(fs::read_to_string(file(&w)).unwrap(), "{");
        fs::remove_dir_all(&w).unwrap();
    }

    #[test]
    fn 停用就收回_還讀得到要說() {
        let w = tmp("shut");
        shut(&w, "/u/a").unwrap();
        assert!(!w.join(".claude").exists());
        for d in ["/u/a", "/u/ab", "/v"] {
            allow(&w, d).unwrap();
        }
        // 名字開頭一樣的不算包含
        shut(&w, "/u/a").unwrap();
        assert!(!granted(&w).iter().any(|g| g.is("/u/a")));
        assert_eq!(granted(&w).len(), 2);
        // 上一層也放行著：收了自己那條還是讀得到
        allow(&w, "/v/sub").unwrap();
        let e = shut(&w, "/v/sub").unwrap_err();
        assert!(e.contains("「/v」") && e.contains("還讀得到"), "{e}");
        assert!(!granted(&w).iter().any(|g| g.is("/v/sub")));
        for wide in [
            r#"{"allow":["Read"]}"#,
            r#"{"allow":["Read(//**)"]}"#,
            r#"{"additionalDirectories":["/u"]}"#,
        ] {
            fs::write(file(&w), format!(r#"{{"permissions":{wide}}}"#)).unwrap();
            assert!(shut(&w, "/u/a").is_err(), "{wide}");
        }
        fs::write(file(&w), "{").unwrap();
        assert!(shut(&w, "/u/a").is_err());
        fs::remove_dir_all(&w).unwrap();
    }

    #[test]
    fn 更寬的放行也列得出來_收得掉() {
        let w = tmp("wide");
        fs::create_dir(w.join(".claude")).unwrap();
        let wide = [
            "Read(//**)",
            "Read",
            "Read(**)",
            "Read(~/**)",
            "Read(~/Documents/**)",
            "Read(//u/a/*)",
        ];
        let v = json!({"permissions": {"allow": wide, "additionalDirectories": ["/u/b"]}});
        fs::write(file(&w), v.to_string()).unwrap();
        allow(&w, "/u/a").unwrap();
        let g = granted(&w);
        assert_eq!(g.len(), wide.len() + 2);
        for (g, r) in g.iter().zip(wide) {
            assert!(g.rule == r && g.dir == r, "{g:?}");
        }
        // 只有那一條算是清單裡的來源
        assert_eq!(g.iter().filter(|g| g.is("/u/a")).count(), 1);
        assert!(!g.iter().any(|g| g.is("/u/b")));
        for g in &g {
            revoke(&w, &g.rule).unwrap();
        }
        assert!(granted(&w).is_empty());
        fs::remove_dir_all(&w).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn 捷徑不寫() {
        let w = tmp("link");
        let out = tmp("link-out");
        std::os::unix::fs::symlink(&out, w.join(".claude")).unwrap();
        assert!(allow(&w, "/u/a").is_err());
        assert!(prepare(&w).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        fs::remove_dir_all(&w).unwrap();
        fs::remove_dir_all(&out).unwrap();
    }
}
