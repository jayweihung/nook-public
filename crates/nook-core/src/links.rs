//! 連結（#679）：home 的 agent 要連你的帳號時，後端掛一筆「連結請求」，站長在網站 `/links/{id}` 用 Passkey 核准。
//! Nook 只做兩件事：上方提示條（有待核准＋「去核准」開網站那頁；快到期＋「去續期」），設定頁列連著的、看紀錄；中止也開網站 `/links` 按
//! （資安審查 #6086 de8f664：核准、拒絕、中止只收網站登入，Nook 金鑰只讀）。
//! 資安（#679）：提示條只寫伺服器給的機器名，不放 scope 細節、不放能直接同意的鈕；核准網址只開本站的；
//! Nook 不做 Passkey、不送核准。API 欄位後端還在對，型別都在這支，改名只改這裡。

use serde::Deserialize;

use crate::api::{ApiError, Client, Result};

/// 有待核准的時候多久重讀一次（沒有就不讀）
pub const POLL_SECS: u64 = 30;
pub const GO_LABEL: &str = "去核准";
pub const GO_HELP: &str = "在瀏覽器打開網站的核准頁，用 Passkey 確認";
pub const RENEW_LABEL: &str = "去續期";
pub const RENEW_HELP: &str = "在瀏覽器打開網站的連結頁，用一次 Passkey 把這台的連結都續 30 天";
/// 連結到期前幾天開始提醒續期（資安審查 #679：不放寬期限，到期前提醒一次續完）
pub const RENEW_DAYS: i64 = 3;
pub const GROUP: &str = "連結";
pub const LOG_LABEL: &str = "看紀錄";
pub const LOG_HIDE: &str = "收起紀錄";
pub const LOG_LOADING: &str = "讀紀錄中…";
pub const ENROLL_LABEL: &str = "允許新機器登記";
pub const ENROLL_HELP: &str = "只有你剛要在 home 跑登記時才開；開了 10 分鐘內只能登記一台";

/// 網站的連結頁：「允許新機器登記」和中止都開這頁按（Passkey 在那頁，Nook 不送登記、中止 API）；組好再過一次 [`on_site`]
pub fn enroll_url(site: &str) -> Option<String> {
    let url = format!("{}/links", site.trim_end_matches('/'));
    on_site(&url, site).map(str::to_owned)
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Scope {
    #[serde(default)]
    pub scope: String,
    /// 伺服器寫死的說明句
    #[serde(default)]
    pub text: String,
    /// 碰到錢、能寫入的：標紅
    #[serde(default)]
    pub danger: bool,
}

/// `GET /auth/links` 的一筆
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Link {
    pub id: String,
    /// pending、active、denied、revoked、expired
    #[serde(default)]
    pub status: String,
    /// link（一條連結）或 machine（一台機器的登記）；舊版回應沒有，當 link
    #[serde(default)]
    pub kind: String,
    /// 伺服器的機器登記表給的名字
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub scopes: Vec<Scope>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub approved_at: Option<String>,
    #[serde(default)]
    pub last_used_at: Option<String>,
    #[serde(default)]
    pub approve_url: Option<String>,
    /// 屬於哪台機器（機器那筆是自己）；一次核准、一次續期都照它分組
    #[serde(default)]
    pub machine_id: Option<String>,
    /// refresh 到這時候失效（還沒發 token、已中止是 null）
    #[serde(default)]
    pub renew_by: Option<String>,
    /// 網站上續期那頁；沒給就開連結頁
    #[serde(default)]
    pub renew_url: Option<String>,
}

impl Link {
    /// 一台機器的登記（不是一條連結）
    pub fn is_machine(&self) -> bool {
        self.kind == "machine"
    }

    /// 設定頁一行一個權限：後端同一層的幾個 scope 常是同一句字，同字只列一次（有一個危險就標危險）
    pub fn scope_lines(&self) -> Vec<Scope> {
        let mut out: Vec<Scope> = Vec::new();
        for sc in &self.scopes {
            match out.iter_mut().find(|o| o.text == sc.text) {
                Some(o) => o.danger |= sc.danger,
                None => out.push(sc.clone()),
            }
        }
        out
    }

    /// 設定頁那顆鈕：機器那筆是整台停用（後端撤掉那台所有連結）
    pub fn revoke_label(&self) -> &'static str {
        if self.is_machine() {
            "停用這台機器"
        } else {
            "中止"
        }
    }

    /// 鈕旁邊（滑上去、讀螢幕）那句
    pub fn revoke_help(&self) -> &'static str {
        if self.is_machine() {
            "開網站的連結頁停用：這台的所有連結都會中止"
        } else {
            "開網站的連結頁中止：這台機器之後就不能再用這條連結"
        }
    }

    /// 設定頁那一列的小字：核准、上次用的時間（台北）
    pub fn times(&self) -> String {
        let at = |s: &Option<String>| s.as_deref().and_then(tpe_md_hm);
        let used = at(&self.last_used_at).map_or("還沒用過".into(), |t| format!("上次用 {t}"));
        match at(&self.approved_at) {
            Some(t) => format!("{t} 核准 · {used}"),
            None => used,
        }
    }
}

/// 設定頁的一列：一台機器和它的連結。連結一多，一條一列會把別的設定擠到很下面
#[derive(Debug, Clone, Default)]
pub struct Host {
    pub name: String,
    pub links: Vec<Link>,
}

impl Host {
    /// 照機器的名字分，順序照後端給的
    pub fn group(links: &[Link]) -> Vec<Host> {
        let mut out: Vec<Host> = Vec::new();
        for l in links {
            match out.iter_mut().find(|h| h.name == l.machine) {
                Some(h) => h.links.push(l.clone()),
                None => out.push(Host {
                    name: l.machine.clone(),
                    links: vec![l.clone()],
                }),
            }
        }
        out
    }

    /// 名字下面那行：`3 條連結 · 上次用 12/25 10:03`；機器登記本身不算一條
    pub fn summary(&self) -> String {
        let n = self.links.iter().filter(|l| !l.is_machine()).count();
        let what = match n {
            0 => "只登記了機器，沒有連結".into(),
            n => format!("{n} 條連結"),
        };
        let last = (self.links.iter())
            .filter_map(|l| l.last_used_at.as_deref())
            .filter_map(|s| Some((crate::trend::iso_ms(s)?, s)))
            .max_by_key(|(ms, _)| *ms)
            .and_then(|(_, s)| tpe_md_hm(s));
        match last {
            Some(t) => format!("{what} · 上次用 {t}"),
            None => format!("{what} · 還沒用過"),
        }
    }
}

/// `GET …/{id}/log` 的一筆
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Event {
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub ip: Option<String>,
}

impl Event {
    /// 紀錄的一行：`12/19 07:05 核准 · 1.2.3.4`；認不得的事件照原字
    pub fn text(&self) -> String {
        let what = match self.event.as_str() {
            "created" => "建立",
            "approved" => "核准",
            "issued" => "發出",
            "refreshed" => "續期",
            "reuse_revoked" => "重用被撤銷",
            "denied" => "拒絕",
            "revoked" => "中止",
            e => e,
        };
        let at = self.at.as_deref().and_then(tpe_md_hm);
        let ip = self.ip.as_deref().filter(|s| !s.is_empty());
        [at.as_deref(), Some(what), ip]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// 提示條：一句話＋鈕要開的網址（已經核過是本站）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub text: String,
    pub url: String,
    /// 鈕上的字和說明：去核准或去續期
    pub go: &'static str,
    pub help: &'static str,
    /// 待核准才每 [`POLL_SECS`] 重讀；續期提醒幾天都在，開 App、回前景讀就夠
    pub poll: bool,
}

impl Pending {
    /// 先看待核准（沒過期、網址是本站的；機器那筆排前面，網站那頁連同它排隊的連結一次核准），
    /// 沒有再看 [`RENEW_DAYS`] 天內到期的；都沒有回 None（不畫、不輪詢）
    pub fn of(links: &[Link], site: &str, now_ms: i64) -> Option<Pending> {
        Self::approve(links, site, now_ms).or_else(|| Self::renew(links, site, now_ms))
    }

    fn approve(links: &[Link], site: &str, now_ms: i64) -> Option<Pending> {
        let mut ok: Vec<(&Link, &str)> = links
            .iter()
            .filter(|l| l.status == "pending")
            // 認不得的時間不當過期：照伺服器的 status
            .filter(|l| {
                (l.expires_at.as_deref().and_then(crate::trend::iso_ms)).is_none_or(|t| t > now_ms)
            })
            .filter_map(|l| Some((l, on_site(l.approve_url.as_deref()?, site)?)))
            .collect();
        ok.sort_by_key(|(l, _)| !l.is_machine());
        let (first, url) = ok.first()?;
        let machine: String = first.machine.trim().chars().take(40).collect();
        // 待登記的機器還沒取名（後端給「新機器」），接上去會變「新機器要登記：新機器」（審查 9d35396）
        let who = if machine.is_empty() || first.is_machine() {
            String::new()
        } else {
            format!("：{machine}")
        };
        let with = |l: &Link| first.machine_id.is_some() && l.machine_id == first.machine_id;
        let queued = ok
            .iter()
            .filter(|(l, _)| !l.is_machine() && with(l))
            .count();
        // 機器已核准、同一台的連結一起排：網站那頁照 group 一次核准（#6091）
        let same = queued; // 第一筆是連結時，它自己也在 queued 裡
        let more = if first.is_machine() && queued > 0 {
            format!("（連同 {queued} 筆連結，一次核准）")
        } else if !first.is_machine() && same > 1 {
            match ok.len() - same {
                0 => "（一次核准）".into(),
                rest => format!("（一次核准；另有 {rest} 筆）"),
            }
        } else if ok.len() > 1 {
            format!("（共 {} 筆）", ok.len())
        } else {
            String::new()
        };
        let what = if first.is_machine() {
            "有一台新機器要登記".into()
        } else if same > 1 {
            format!("有 {same} 筆連結待你核准")
        } else {
            "有一筆連結待你核准".into()
        };
        Some(Pending {
            text: format!("{what}{who}{more}"),
            url: (*url).to_owned(),
            go: GO_LABEL,
            help: GO_HELP,
            poll: true,
        })
    }

    fn renew(links: &[Link], site: &str, now_ms: i64) -> Option<Pending> {
        const DAY: i64 = 86_400_000;
        let due = |l: &&Link| {
            let t = crate::trend::iso_ms(l.renew_by.as_deref()?)?;
            (t > now_ms && t <= now_ms + RENEW_DAYS * DAY).then_some(t)
        };
        let (first, by) = links
            .iter()
            .filter(|l| l.status == "active")
            .filter_map(|l| Some((l, due(&l)?)))
            .min_by_key(|(_, t)| *t)?;
        let url = match first.renew_url.as_deref() {
            Some(u) => on_site(u, site)?.to_owned(),
            None => enroll_url(site)?,
        };
        let n = links
            .iter()
            .filter(|l| l.status == "active" && l.machine_id == first.machine_id)
            .filter(|l| due(l).is_some())
            .count();
        let machine: String = first.machine.trim().chars().take(40).collect();
        let days = (by - now_ms + DAY - 1) / DAY;
        let whose = if machine.is_empty() {
            String::new()
        } else {
            format!("{machine} 的 ")
        };
        Some(Pending {
            text: format!("{whose}{n} 筆連結 {days} 天內到期，按一次全部續 30 天"),
            url,
            go: RENEW_LABEL,
            help: RENEW_HELP,
            poll: false,
        })
    }
}

/// 只收 `<site>/…`：別的網域、`<site>.evil.com`、http 降級、夾空白或控制字元的都不開
pub fn on_site<'a>(url: &'a str, site: &str) -> Option<&'a str> {
    let site = site.trim_end_matches('/');
    let rest = url.strip_prefix(site)?.strip_prefix('/')?;
    let clean = !site.is_empty()
        && !rest.starts_with('/')
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\');
    clean.then_some(url)
}

/// 展開紀錄那幾行
pub fn log_lines(r: Result<Vec<Event>>) -> Vec<String> {
    match r {
        Ok(v) if v.is_empty() => vec!["還沒有紀錄".into()],
        Ok(v) => v.iter().map(Event::text).collect(),
        Err(e) => vec![format!("讀不到紀錄：{e}")],
    }
}

/// 設定頁讀不到連著的
pub fn list_failure(e: &ApiError) -> String {
    format!("讀不到連結：{e}")
}

/// UTC ISO（也收 +08:00、小數）→ 台北的 `M/D HH:MM`
pub(crate) fn tpe_md_hm(iso: &str) -> Option<String> {
    let m = crate::trend::iso_ms(iso)? / 60_000 + 8 * 60;
    let (_, mo, d) = crate::trend::civil(m.div_euclid(1440));
    let hm = m.rem_euclid(1440);
    Some(format!("{mo}/{d} {:02}:{:02}", hm / 60, hm % 60))
}

/// id 是伺服器給的 uuid，還是只准放進網址的字，免得拼出別的路徑
pub(crate) fn safe_id(id: &str) -> Result<()> {
    let ok = !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
    if ok {
        Ok(())
    } else {
        Err(ApiError::Http(400))
    }
}

/// 後端還沒上這支（404）是 None：畫面整塊不畫
fn or_none(r: Result<Vec<Link>>) -> Result<Option<Vec<Link>>> {
    match r {
        Err(ApiError::Http(404)) => Ok(None),
        r => r.map(Some),
    }
}

impl Client {
    /// 提示條要畫的那筆；後端沒有這支、沒有待核准的都是 None
    pub fn pending_link(&self, now_ms: i64) -> Result<Option<Pending>> {
        let Some(pending) =
            or_none(self.get_json("/api/v1/auth/links", &[("status", "pending".into())]))?
        else {
            return Ok(None);
        };
        if let Some(p) = Pending::of(&pending, self.site(), now_ms) {
            return Ok(Some(p));
        }
        // 沒有待核准的才看要不要續期：後端照 status 篩，續期要另外拿連著的；拿不到就不提醒
        let active = self.active_links().ok().flatten().unwrap_or_default();
        Ok(Pending::of(&active, self.site(), now_ms))
    }

    /// 連著的（設定頁）；後端沒有這支是 None（整組連「允許新機器登記」都不畫），沒有連著的是空的
    pub fn active_links(&self) -> Result<Option<Vec<Link>>> {
        let all = or_none(self.get_json("/api/v1/auth/links", &[("status", "active".into())]))?;
        Ok(all.map(|v| v.into_iter().filter(|l| l.status == "active").collect()))
    }

    /// 一條連結的紀錄（設定頁展開看）
    pub fn link_log(&self, id: &str) -> Result<Vec<Event>> {
        safe_id(id)?;
        self.get_json(&format!("/api/v1/auth/links/{id}/log"), &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SITE: &str = "https://www.quarktech.org";

    fn links(v: serde_json::Value) -> Vec<Link> {
        serde_json::from_value(v).unwrap()
    }

    // mutation：只比網域前綴 → .evil.com 會開；不擋 http → 降級；不擋 // → 變成別的主機
    #[test]
    fn 核准網址只開本站() {
        let ok = "https://www.quarktech.org/links/lk_1";
        assert_eq!(on_site(ok, SITE), Some(ok));
        assert_eq!(on_site(ok, "https://www.quarktech.org/"), Some(ok));
        for bad in [
            "https://evil.com/links/lk_1",
            "https://www.quarktech.org.evil.com/",
            "https://www.quarktech.org.evil.com/links/lk_1",
            "https://www.quarktech.org@evil.com/",
            "https://www.quarktech.org:8443/links/lk_1",
            "http://www.quarktech.org/links/lk_1",
            "https://www.quarktech.org//evil.com/x",
            "https://www.quarktech.org/\\evil.com",
            "https://www.quarktech.org/links/lk_1\n",
            "https://www.quarktech.org",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(on_site(bad, SITE), None, "{bad}");
        }
        assert_eq!(on_site("/links/x", ""), None);
    }

    // mutation：不看 status → 連著的也跳提示條；不看過期 → 過期的一直輪詢；網址不核 → 開到外站
    #[test]
    fn 提示條_只放待核准的機器名_過期和外站的不算() {
        let now = crate::trend::iso_ms("2026-12-19T05:00:00Z").unwrap();
        let v = links(json!([
            {"id": "lk_a", "status": "active", "machine": "old", "approve_url": "https://www.quarktech.org/links/lk_a"},
            {"id": "lk_b", "status": "pending", "machine": "late", "expires_at": "2026-12-19T04:59:00Z",
             "approve_url": "https://www.quarktech.org/links/lk_b"},
            {"id": "lk_c", "status": "pending", "machine": "evil", "approve_url": "https://evil.com/links/lk_c"},
            {"id": "lk_d", "status": "pending", "machine": " home ", "expires_at": "2026-12-19T13:10:00+08:00",
             "scopes": [{"scope": "holdings:read", "text": "看持股", "danger": true}],
             "approve_url": "https://www.quarktech.org/links/lk_d"}
        ]));
        let p = Pending::of(&v, SITE, now).unwrap();
        // scope 的字不上提示條
        assert_eq!(p.text, "有一筆連結待你核准：home");
        assert_eq!(p.url, "https://www.quarktech.org/links/lk_d");
        let two = [v[3].clone(), v[3].clone()];
        assert_eq!(
            Pending::of(&two, SITE, now).unwrap().text,
            "有一筆連結待你核准：home（共 2 筆）"
        );
        // 同一台（machine_id 一樣）的算一組，網站一次核准；別台的另計
        let mut four = vec![v[3].clone(); 4];
        four.iter_mut()
            .for_each(|l| l.machine_id = Some("m1".into()));
        four[3].machine_id = Some("m2".into());
        assert_eq!(
            Pending::of(&four, SITE, now).unwrap().text,
            "有 3 筆連結待你核准：home（一次核准；另有 1 筆）"
        );
        assert_eq!(
            Pending::of(&four[..3], SITE, now).unwrap().text,
            "有 3 筆連結待你核准：home（一次核准）"
        );
        assert_eq!(Pending::of(&v[..3], SITE, now), None);
        assert_eq!(Pending::of(&[], SITE, now), None);
    }

    // mutation：不看 kind → 機器登記寫成連結、鈕叫「中止」看不出會撤整台；沒有 kind 不當 link → 舊版回應壞掉
    #[test]
    fn 機器登記_提示條和停用鈕() {
        let v = links(json!([
            {"id": "m1", "status": "pending", "kind": "machine", "machine": "新機器", "fingerprint": "SHA256:abc",
             "scopes": [{"scope": "machine:register", "text": "新機器要登記（金鑰指紋 SHA256:abc）", "danger": true}],
             "approve_url": "https://www.quarktech.org/links/m1"},
            {"id": "l1", "status": "active", "machine": "home"}
        ]));
        let p = Pending::of(&v, SITE, 0).unwrap();
        // 指紋、scope 不上提示條
        assert_eq!(p.text, "有一台新機器要登記");
        assert_eq!(p.url, "https://www.quarktech.org/links/m1");
        assert_eq!(
            (v[0].revoke_label(), v[0].revoke_help()),
            ("停用這台機器", "開網站的連結頁停用：這台的所有連結都會中止")
        );
        assert!(!v[1].is_machine());
        assert_eq!(v[1].revoke_label(), "中止");
        // 同一層的幾個 scope 同一句字：只列一次，有一個危險就標危險（站長 12/19 截圖同句列三次）
        let l = links(json!([{"id": "w", "scopes": [
            {"scope": "library:write", "text": "寫書庫"},
            {"scope": "classroom:write", "text": "寫書庫", "danger": true},
            {"scope": "books:read", "text": "讀全文"}
        ]}]));
        assert_eq!(
            l[0].scope_lines()
                .into_iter()
                .map(|s| (s.text, s.danger))
                .collect::<Vec<_>>(),
            [("寫書庫".to_string(), true), ("讀全文".to_string(), false)]
        );
    }

    // mutation：機器不排前面 → 開到單筆連結那頁（後端 409）；續期也輪詢 → 三天每 30 秒打一次
    #[test]
    fn 一次核准機器和排隊的連結_快到期提醒續期() {
        let v = links(json!([
            {"id": "l1", "status": "pending", "machine": "home", "machine_id": "m1",
             "approve_url": "https://www.quarktech.org/links/l1"},
            {"id": "m1", "status": "pending", "kind": "machine", "machine": "新機器", "machine_id": "m1",
             "approve_url": "https://www.quarktech.org/links/m1"},
            {"id": "l2", "status": "pending", "machine": "home", "machine_id": "m1",
             "approve_url": "https://www.quarktech.org/links/l2"}
        ]));
        let p = Pending::of(&v, SITE, 0).unwrap();
        assert_eq!(p.text, "有一台新機器要登記（連同 2 筆連結，一次核准）");
        assert_eq!(p.url, "https://www.quarktech.org/links/m1");
        assert_eq!((p.go, p.poll), (GO_LABEL, true));

        let now = crate::trend::iso_ms("2026-12-19T05:00:00Z").unwrap();
        let v = links(json!([
            {"id": "a", "status": "active", "machine": "home", "machine_id": "m1",
             "renew_by": "2026-12-21T04:00:00Z", "renew_url": "https://www.quarktech.org/links/renew/m1"},
            {"id": "b", "status": "active", "machine": "home", "machine_id": "m1", "renew_by": "2026-12-21T06:00:00Z"},
            {"id": "c", "status": "active", "machine": "home", "machine_id": "m1", "renew_by": "2027-01-10T00:00:00Z"},
            {"id": "d", "status": "active", "machine": "home", "machine_id": "m1", "renew_by": "2026-12-19T04:00:00Z"},
            {"id": "e", "status": "revoked", "machine": "home", "machine_id": "m1", "renew_by": "2026-12-20T00:00:00Z"}
        ]));
        let p = Pending::of(&v, SITE, now).unwrap();
        // 已到期（d）、中止的（e）、還早的（c）不算
        assert_eq!(p.text, "home 的 2 筆連結 2 天內到期，按一次全部續 30 天");
        assert_eq!(p.url, "https://www.quarktech.org/links/renew/m1");
        assert_eq!((p.go, p.poll), (RENEW_LABEL, false));
        // 外站的續期網址不開；沒給就開連結頁
        let mut w = v.clone();
        w[0].renew_url = Some("https://evil.com/links/renew/m1".into());
        assert_eq!(Pending::of(&w, SITE, now), None);
        w[0].renew_url = None;
        assert_eq!(
            Pending::of(&w, SITE, now).unwrap().url,
            "https://www.quarktech.org/links"
        );
        assert_eq!(Pending::of(&v[2..], SITE, now), None);
    }

    #[test]
    fn 允許登記的網址() {
        let u = "https://www.quarktech.org/links";
        assert_eq!(enroll_url(SITE).as_deref(), Some(u));
        assert_eq!(enroll_url("https://www.quarktech.org/").as_deref(), Some(u));
        assert_eq!(enroll_url(""), None);
    }

    #[test]
    fn 設定頁一台機器一列() {
        let l = |machine: &str, kind: &str, used: Option<&str>| Link {
            machine: machine.into(),
            kind: kind.into(),
            last_used_at: used.map(Into::into),
            ..Default::default()
        };
        let hosts = Host::group(&[
            l("home", "link", Some("2026-12-25T01:00:00Z")),
            l("mac", "machine", None),
            l("home", "link", Some("2026-12-25T02:03:00+00:00")),
            l("home", "machine", None),
            l("air", "link", None),
        ]);
        let got: Vec<_> = (hosts.iter())
            .map(|h| (h.name.as_str(), h.links.len(), h.summary()))
            .collect();
        assert_eq!(
            got,
            [
                ("home", 3, "2 條連結 · 上次用 12/25 10:03".to_owned()),
                ("mac", 1, "只登記了機器，沒有連結 · 還沒用過".into()),
                ("air", 1, "1 條連結 · 還沒用過".into()),
            ]
        );
    }

    #[test]
    fn 設定頁的時間() {
        let mut l = Link::default();
        assert_eq!(l.times(), "還沒用過");
        l.approved_at = Some("2026-12-18T23:05:00+00:00".into());
        l.last_used_at = Some("2026-12-31T16:00:00.123Z".into());
        assert_eq!(l.times(), "12/19 07:05 核准 · 上次用 1/1 00:00");
    }

    #[test]
    fn 紀錄一行() {
        let e: Vec<Event> = serde_json::from_value(json!([
            {"at": "2026-12-19T05:00:00Z", "event": "reuse_revoked", "ip": "1.2.3.4"},
            {"at": null, "event": "new_kind", "ip": ""}
        ]))
        .unwrap();
        assert_eq!(e[0].text(), "12/19 13:00 · 重用被撤銷 · 1.2.3.4");
        assert_eq!(e[1].text(), "new_kind");
    }
}
