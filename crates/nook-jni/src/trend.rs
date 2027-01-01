//! 熱門頁（熱門、影片、報告、App 裡播影片、聽歌）：狀態在這裡，Kotlin 用一個入口 [`trend_do`] 說要做什麼、照回的畫。
//! 流程照桌面的 nook-desktop/src/trend.rs，規則都在 nook_core 的 trend、hot、yt。
//! 不連網的動作先改這裡和 trend.json，要送上去的記在待送（回 `"push":true`），Kotlin 再排 `flush`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use jni::objects::{JClass, JString};
use jni::sys::{jbyteArray, jstring};
use jni::JNIEnv;
use nook_core::api::{
    ApiError, Client, SyncItem, TrendList, TrendReport, TrendRow, TrendStatus, TrendTopics,
    TrendVideo, TrendVideos,
};
use nook_core::hot::{self, Saved};
use nook_core::natasha::{MediaAt, TRANSCRIPT_MAX};
use nook_core::trend::{self, Level, YtMsg};
use nook_core::{reader, yt};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, guard, now_ms, string, text, CACHE};

static HOT: Mutex<Option<Hot>> = Mutex::new(None);
/// 每次連網拿一次加一：按了再試一次，前面那次可能更晚才回來
static ASKS: AtomicU64 = AtomicU64::new(0);

fn hot() -> MutexGuard<'static, Option<Hot>> {
    HOT.lock().unwrap_or_else(|e| e.into_inner())
}

/// 書的快取資料夾旁邊的檔：trend.json（篩選、看過的、待送的，同桌面）、trend-cache.json（上次的清單）
fn file(name: &str) -> Option<PathBuf> {
    Some(CACHE.get()?.dir().parent()?.join(name))
}

/// 登出、過期：忘掉狀態，兩個檔都刪。要在金鑰拿掉之後叫：正在連網的那次回來時對不上金鑰，不會再寫回去
pub fn forget() -> Option<String> {
    let mut g = hot();
    *g = None;
    let gone = |name| file(name).map_or(Ok(()), |p| Saved::forget(&p));
    gone("trend.json")
        .and(gone(Saved::FILE))
        .err()
        .map(|e| format!("熱門的紀錄沒清掉：{e}"))
}

/// 正在 App 裡播的影片
struct Playing {
    item: TrendVideo,
    save: trend::YtSave,
    /// 使用者停著的（頁面最後回報的；App 退到背景時叫它停的不算）
    paused: bool,
    /// App 退到背景了：之後回報的「停著」是我們叫停的，等它再播才算回來
    away: bool,
    /// 頁面載好了（yt-ready），可以給它東西
    ready: bool,
    /// 預覽小圖和字幕；None 是還在問 YouTube
    extra: Option<yt::Extra>,
    /// YouTube 說這部不准嵌入
    blocked: bool,
    /// 頁面上次要開新視窗的時間：3 秒內只開一次
    outside_at: Option<i64>,
    /// 聽歌：接著播的那一串和現在第幾支；空的是只看這支
    queue: Vec<TrendVideo>,
    at: usize,
}

#[derive(Default)]
struct Hot {
    saved: Saved,
    list: TrendList,
    status: TrendStatus,
    reports: Vec<TrendReport>,
    feeds: Option<trend::Feeds>,
    l30: Option<Vec<(String, String)>>,
    topics: Option<TrendTopics>,
    videos: TrendVideos,
    favs: Vec<SyncItem>,
    /// 同步的東西拿到過：主題照同步的；沒有就照快照
    synced: bool,
    prefs: trend::Prefs,
    /// 畫淡的：這次打開熱門頁之前就看過的
    dim: Vec<String>,
    note: Option<String>,
    /// 沒存上的提示（按 ✕ 收起來）；每送完一批重寫
    sync_note: Option<String>,
    /// 其他沒做成的事（沒叫成更新、深入查沒送出去）；分開放，不然存檔一成功就被清掉
    fail_note: Option<String>,
    /// 送完要叫排程搜的（加了主題）
    want_run: Option<&'static str>,
    /// 上次叫排程更新的時間
    kicked: Option<i64>,
    /// 在這台按的深入查
    asked: Option<trend::Asked>,
    loaded_at: Option<i64>,
    /// 熱門拿成的最新那次（[`ASKS`]）；比它早問的回來就丟掉
    newest: u64,
    failed: bool,
    /// 有新的改動還沒排去送
    dirty: bool,
    video: Option<Playing>,
}

/// 連網拿的八份，和拿不到時怎麼說
const SNAPS: [(&str, &str); 8] = [
    ("list", "熱門"),
    ("status", "更新狀態"),
    ("feeds", "各站首頁的狀態"),
    ("trends", "各平台趨勢的狀態"),
    ("topics", "我的主題搜的狀態"),
    ("videos", "影片"),
    ("reports", "報告"),
    ("favs", "收藏"),
];

fn report_at(r: &TrendReport) -> Option<i64> {
    r.at.as_ref().and_then(trend::value_ms)
}

/// 收藏沒分組的那組叫「其他」
fn group_name(u: &str) -> &str {
    if u.is_empty() {
        "其他"
    } else {
        u
    }
}

fn count(s: &[hot::Section]) -> usize {
    s.iter().map(|g| g.1.len()).sum()
}

fn lines(v: Vec<(String, bool)>) -> Value {
    v.into_iter()
        .map(|(s, red)| json!({ "text": s, "red": red }))
        .collect()
}

fn chip(key: String, label: String, on: bool) -> Value {
    json!({ "key": key, "label": label, "on": on })
}

impl Hot {
    /// 上次的篩選、看過的，和離線時先看的上次那份
    fn load() -> Self {
        let mut prefs = file("trend.json")
            .map(|p| trend::Prefs::load(&p))
            .unwrap_or_default();
        // 以前一個站是一種篩選，現在站另外選
        if let Some(s) = prefs.pick.strip_prefix("site:") {
            prefs.site = s.to_owned();
            prefs.pick = "all".into();
        }
        let mut h = Hot {
            saved: file(Saved::FILE)
                .map(|p| Saved::load(&p))
                .unwrap_or_default(),
            dim: prefs.seen.clone(),
            prefs,
            ..Default::default()
        };
        h.parse();
        h
    }

    /// 快照 → 畫面用的；還沒送上去的改動蓋在同步的上面
    fn parse(&mut self) {
        let s = &self.saved;
        self.list = s.get("list").unwrap_or_default();
        self.status = s.get("status").unwrap_or_default();
        self.topics = s.get("topics");
        self.videos = s.get("videos").unwrap_or_default();
        self.reports = s.get("reports").unwrap_or_default();
        self.reports
            .sort_by_key(|r| std::cmp::Reverse(report_at(r)));
        let some = |n: &str| Some(s.raw(n)).filter(|v| !v.is_null());
        self.feeds = some("feeds").map(trend::Feeds::from_value);
        self.l30 = some("trends").map(trend::source_status);
        let favs: Option<Vec<SyncItem>> = s.get("favs");
        self.synced = favs.is_some();
        self.favs = favs.unwrap_or_default();
        for it in &self.prefs.outbox {
            trend::merge(&mut self.favs, it.clone());
        }
    }

    /// 存不進去只是下次不記得，不擋畫面。登出後不寫（檔剛刪掉）
    fn save(&self) {
        if let Some(p) = file("trend.json").filter(|_| api().is_ok()) {
            let _ = self.prefs.save(&p);
        }
    }

    fn synced_items(&self) -> Option<&[SyncItem]> {
        self.synced.then_some(self.favs.as_slice())
    }

    fn my(&self) -> Vec<String> {
        trend::my_topics(&self.list, self.topics.as_ref(), self.synced_items())
    }

    fn queries(&self) -> Vec<String> {
        trend::video_topics(&self.videos, self.synced_items())
    }

    fn running(&self, now: i64) -> bool {
        trend::is_running(&self.status, now)
    }

    /// 改一筆同步的東西：畫面先變、記進待送（存檔），Kotlin 再排去送
    fn change(&mut self, it: SyncItem) {
        trend::merge(&mut self.favs, it.clone());
        trend::merge(&mut self.prefs.outbox, it);
        self.dirty = true;
        self.save();
    }

    /// 加或拿掉一個主題、不想看的詞；加了主題，送上去後叫排程馬上搜
    fn word(&mut self, kind: &str, q: &str, on: bool) {
        let Some(it) = trend::set_word(&self.favs, kind, q, on, now_ms()) else {
            return;
        };
        let what = match kind {
            "hot_topic" => Some("topics"),
            "video_topic" => Some("videos"),
            _ => None,
        };
        if let Some(w) = what.filter(|_| on) {
            self.want_run = Some(match self.want_run {
                Some(x) if x != w => "all",
                _ => w,
            });
        }
        if !on {
            if kind == "hot_topic" && self.prefs.pick == format!("topic:{}", it.key) {
                self.prefs.pick = "all".into();
            }
            if kind == "video_topic" && self.prefs.vpick == it.key {
                self.prefs.vpick.clear();
            }
        }
        self.change(it);
    }

    /// 連網拿到的放進來；list 沒拿到就說先看哪時候的
    fn got(&mut self, n: u64, got: Vec<(&str, Result<Value, ApiError>)>, here: bool, tz: i32) {
        if n < self.newest {
            return;
        }
        if got.iter().any(|(name, r)| *name == "list" && r.is_ok()) {
            self.newest = n;
        }
        let now = now_ms();
        let (mut bad, mut list_bad) = (Vec::new(), None);
        for (name, r) in got {
            match r {
                Ok(v) => self.saved.set(name, v, now),
                // 只是少了收藏、播到哪，主題照快照，不寫錯
                Err(_) if name == "favs" => {}
                Err(e) if name == "list" => list_bad = Some(e),
                Err(e) => {
                    let what = SNAPS.iter().find(|s| s.0 == name).map_or(name, |s| s.1);
                    bad.push(format!("拿不到{what}：{e}"));
                }
            }
        }
        self.parse();
        self.loaded_at = Some(now);
        self.failed = list_bad.is_some();
        self.note = match list_bad {
            Some(e) if self.saved.at > 0 => Some(format!(
                "拿不到最新的熱門：{e}。先看 {} 存的",
                trend::stamp(self.saved.at, now, tz)
            )),
            Some(e) => Some(format!("拿不到熱門：{e}")),
            None => (!bad.is_empty()).then(|| bad.join("；")),
        };
        // 上次選的分類、主題這次沒有了就回全部
        let p = &self.prefs.pick;
        let gone = if let Some(c) = p.strip_prefix("cat:") {
            !self
                .list
                .rows
                .iter()
                .any(|r| hot::cat_of(&self.list, r) == c)
        } else if let Some(q) = p.strip_prefix("topic:") {
            !self.my().iter().any(|x| x == q)
        } else {
            false
        };
        if gone {
            self.prefs.pick = "all".into();
        }
        if !self.queries().contains(&self.prefs.vpick) {
            self.prefs.vpick.clear();
        }
        // 第一次拿到報告：全部當看過，之後新寫好的才提示
        if self.prefs.reports.is_none() && !self.saved.raw("reports").is_null() {
            self.prefs.saw_reports(&self.reports);
        }
        // 正在看熱門頁：新拿到的也算看過
        if here {
            self.prefs.mark_all(&self.list.rows);
        }
        self.save();
        self.keep();
    }

    /// 離線時先看的那份存起來；存不進去只是離線時看不到。登出後不寫（同 [`Hot::save`]）
    fn keep(&self) {
        if let Some(p) = file(Saved::FILE).filter(|_| api().is_ok()) {
            let _ = self.saved.save(&p);
        }
    }

    // ------------------------------------------------------------ 畫面

    fn view(&self, tz: i32) -> Value {
        let now = now_ms();
        let tab = match self.prefs.tab.as_str() {
            t @ ("videos" | "reports") => t,
            _ => "hot",
        };
        let mut v = match tab {
            "videos" => self.videos_view(now, tz),
            "reports" => self.reports_view(now, tz),
            _ => self.hot_view(now, tz),
        };
        let mut notices = Vec::new();
        if let Some(n) = &self.fail_note {
            notices.push(json!({ "key": "fail", "text": n }));
        }
        if let Some(n) = &self.sync_note {
            notices.push(json!({ "key": "sync", "text": n }));
        }
        let new = trend::new_reports(&self.reports, self.prefs.reports.as_deref());
        if !new.is_empty() && tab != "reports" {
            let names: Vec<&str> = new.iter().map(|r| trend::report_title(r)).collect();
            notices.push(
                json!({ "key": "reports", "text": format!("報告寫好了：{}", names.join("、")) }),
            );
        }
        let reddit = self
            .feeds
            .as_ref()
            .and_then(|f| trend::reddit_notice(f, self.prefs.reddit_told.as_deref()));
        let alert = !new.is_empty() || reddit.is_some();
        if let Some(t) = reddit {
            notices.push(json!({ "key": "reddit", "text": t }));
        }
        let sources: Vec<Value> = trend::sources(self.feeds.as_ref(), self.l30.as_deref(), now)
            .into_iter()
            .map(|s| {
                let level = match s.level {
                    Level::Ok => "ok",
                    Level::Stale => "stale",
                    Level::Bad => "bad",
                    Level::Off => "off",
                };
                json!({ "text": s.text, "why": s.why, "level": level })
            })
            .collect();
        v["tab"] = tab.into();
        v["notices"] = notices.into();
        v["sources"] = sources.into();
        v["note"] = json!(self.note);
        v["status"] = self.status_json(now, tz);
        v["badge"] = json!(trend::unseen(&self.list.rows, &self.prefs.seen));
        v["alert"] = alert.into();
        v["push"] = (self.dirty && !self.prefs.outbox.is_empty()).into();
        v["n"] =
            json!({ "videos": self.shown(&self.queries()).len(), "reports": self.reports.len() });
        v["player"] = self.player();
        v
    }

    fn status_json(&self, now: i64, tz: i32) -> Value {
        let at = self.list.at.as_deref().and_then(trend::iso_ms);
        let mut s = trend::status_line(&self.status, at, now, tz);
        // loaded_at 也記錄失敗的嘗試。沒有狀態或清單時間可用時，不推斷排程沒跑過。
        if self.saved.raw("status").is_null() && at.is_none() {
            s.text = if self.loaded_at.is_none() {
                "載入中…".into()
            } else {
                String::new()
            };
        }
        // 深入查那一行：報告分頁都寫；熱門分頁只寫這台按的（mine）
        let deep = self.deep(now).map(|(topic, run)| {
            json!({ "text": run.text(&topic), "red": !run.busy(), "mine": self.asked.is_some() })
        });
        json!({ "text": s.text, "red": s.red, "running": s.running, "deep": deep })
    }

    /// 最近一次深入查：哪一題、跑到哪
    fn deep(&self, now: i64) -> Option<(String, trend::ReportRun)> {
        trend::report_run(self.asked.as_ref(), Some(&self.status), now)
    }

    fn hot_view(&self, now: i64, tz: i32) -> Value {
        let l = &self.list;
        let my = self.my();
        let by = trend::Sort::from_key(&self.prefs.sort);
        let p = match self.prefs.pick.as_str() {
            "" => "all",
            p => p,
        };
        let of = |p: &str, site: &str| hot::pick(l, &my, p, site, by, now);
        let stars = trend::starred_cards(&self.favs, &[my.clone(), l.cats.clone()].concat());
        let n_star: usize = stars.iter().map(|g| g.1.len()).sum();
        let star = p.strip_prefix("star:");

        let mut chips = vec![chip(
            "all".into(),
            format!("全部 {}", count(&of("all", ""))),
            p == "all",
        )];
        if n_star > 0 || star.is_some() {
            chips.push(chip(
                "star:*".into(),
                format!("收藏 {n_star}"),
                star.is_some(),
            ));
        }
        for (k, name) in [("rising", "升溫"), ("new", "新進榜")] {
            let n = count(&of(k, ""));
            if n > 0 || p == k {
                chips.push(chip(k.into(), format!("{name} {n}"), p == k));
            }
        }
        let mut cats: BTreeMap<&str, usize> = BTreeMap::new();
        for r in &l.rows {
            *cats.entry(hot::cat_of(l, r)).or_default() += 1;
        }
        let order = l.cats.iter().map(String::as_str);
        for c in order.filter(|c| *c != "其他").chain(["其他"]) {
            if let Some(n) = cats.get(c) {
                let k = format!("cat:{c}");
                chips.push(chip(k.clone(), format!("{c} {n}"), p == k));
            }
        }
        let running = self.running(now);
        let notes = |q: &str| {
            let n = l.topics.get(q).map_or(0, Vec::len);
            (
                n,
                trend::topic_notes(
                    q,
                    (!self.saved.raw("list").is_null()).then_some(n),
                    self.topics.as_ref(),
                    running,
                ),
            )
        };
        let mine: Vec<Value> = my
            .iter()
            .map(|q| {
                let (n, t) = notes(q);
                let k = format!("topic:{q}");
                let mut c = chip(k.clone(), format!("{q} {n}"), p == k);
                c["q"] = json!(q);
                c["busy"] = t.iter().any(|x| x.0.starts_with("正在搜")).into();
                c
            })
            .collect();
        let site = self.prefs.site.as_str();
        let here = of(p, "");
        let sites: Vec<Value> = if star.is_some() {
            Vec::new()
        } else {
            let n = |f: &str| {
                here.iter()
                    .flat_map(|g| &g.1)
                    .filter(|r| trend::has_feed(r, f))
                    .count()
            };
            let each = trend::lists(self.feeds.as_ref())
                .feeds
                .iter()
                .filter_map(|d| {
                    let (f, n) = (d.id.as_str(), n(&d.id));
                    (n > 0 || site == f)
                        .then(|| chip(f.to_owned(), format!("{} {n}", d.name), site == f))
                });
            std::iter::once(chip(String::new(), "全部站".into(), site.is_empty()))
                .chain(each)
                .collect()
        };

        let starred: HashSet<String> = trend::keys_of(&self.favs, "fav_card").into_iter().collect();
        let deep = self.deep(now).filter(|d| d.1.busy()).map(|d| d.0);
        let card = |r: &TrendRow| self.card(r, now, tz, &starred, deep.as_deref());
        let groups: Vec<Value> = match star {
            Some(u) => stars
                .iter()
                .filter(|g| u == "*" || group_name(&g.0) == u)
                .map(|(g, xs)| json!({ "title": trend::star_group_title(g), "rows": xs.iter().map(card).collect::<Vec<_>>() }))
                .collect(),
            None => of(p, site)
                .into_iter()
                .map(|(t, xs)| json!({ "title": t, "rows": xs.into_iter().map(card).collect::<Vec<_>>() }))
                .collect(),
        };
        let topic = p.strip_prefix("topic:");
        let empty = groups.is_empty().then(|| match (star, topic) {
            (Some(_), _) => "還沒有收藏：按卡片上的 ☆".to_owned(),
            // 為什麼沒有已經寫在主題那幾行
            (_, Some(_)) if site.is_empty() => String::new(),
            _ if l.rows.is_empty() => hot::empty_why(self.saved.raw("trends")),
            _ => "這樣篩沒有東西，換一個站或分類".to_owned(),
        });
        json!({
            "chips": chips,
            "subs": subs(star, stars.iter().map(|g| (g.0.as_str(), g.1.len()))),
            "mine": mine,
            "sites": sites,
            "sorts": trend::Sort::ALL.map(|s| chip(s.key().into(), s.label().into(), s == by)),
            "notes": lines(topic.map_or(Vec::new(), |q| notes(q).1)),
            "groups": groups,
            "empty": if self.saved.raw("list").is_null() { None } else { empty },
        })
    }

    /// 一張熱門卡要畫的字；deep 是正在深入查的題目
    fn card(
        &self,
        r: &TrendRow,
        now: i64,
        tz: i32,
        starred: &HashSet<String>,
        deep: Option<&str>,
    ) -> Value {
        let url = |r: &TrendRow| trend::links(r).next().map(str::to_owned);
        let lists = trend::lists(self.feeds.as_ref());
        let (ask, visible) = trend::three_ask(r);
        json!({
            "topic": r.topic,
            "three": { "ask": ask, "visible": visible },
            "feed": r.feed,
            "color": lists.color(r.feed.as_deref()),
            "line": hot::site_line(r),
            "why": hot::why_line(r),
            "url": url(r),
            "when": trend::when_text(r, now, tz),
            "rise": trend::rise_text(r),
            "rising": trend::is_rising(r),
            "new": trend::is_new(r, self.list.since.as_deref(), now),
            "sites": trend::sites_text(r),
            "momentum": trend::momentum_text(r),
            "seen": trend::is_seen(r, &self.dim),
            "star": starred.contains(&trend::card_key(&r.topic)),
            "report": trend::report_of(&self.reports, &r.topic).map(|x| &x.name),
            // 正在查一題時，每張的「深入查」都先停用
            "deep": json!({ "busy": deep.is_some(), "this": deep.is_some() && trend::ask_topic(&r.topic).as_deref() == deep }),
            "excerpt": trend::excerpt(r),
            "full": trend::full_text(r),
            "comment": r.top_comment,
            "links": trend::links(r).map(|u| json!({ "url": u, "label": trend::short_link(u) })).collect::<Vec<_>>(),
            "also": r.also.iter().map(|a| json!({
                "topic": a.topic, "feed": a.feed, "color": lists.color(a.feed.as_deref()),
                "line": hot::site_line(a), "url": url(a),
            })).collect::<Vec<_>>(),
        })
    }

    fn shown(&self, queries: &[String]) -> Vec<&TrendVideo> {
        let (muted, starred) = (trend::muted(&self.favs), trend::starred(&self.favs));
        trend::shown_videos(&self.videos, queries, &muted, &starred)
    }

    /// 看收藏時畫的影片：選的那組或全部（`*`），照選的排列；連續播也照這個順序
    fn star_videos(&self) -> Vec<(String, Vec<TrendVideo>)> {
        let u = &self.prefs.vstar;
        let mut v = trend::starred_videos(&self.favs, &self.queries());
        v.retain(|g| u == "*" || group_name(&g.0) == u);
        let by = trend::VSort::from_key(&self.prefs.vsort);
        v.iter_mut().for_each(|g| trend::sort_starred(&mut g.1, by));
        v
    }

    fn videos_view(&self, now: i64, tz: i32) -> Value {
        let v = &self.videos;
        let snapshot = (!self.saved.raw("videos").is_null()).then_some(v);
        let queries = self.queries();
        let muted = trend::muted(&self.favs);
        let shown = self.shown(&queries);
        let stars = trend::starred_videos(&self.favs, &queries);
        let n_star: usize = stars.iter().map(|g| g.1.len()).sum();
        let (vpick, vstar) = (&self.prefs.vpick, self.prefs.vstar.as_str());
        let star = (!vstar.is_empty()).then_some(vstar);
        let by = trend::VSort::from_key(&self.prefs.vsort);
        let mut chips = vec![chip(
            "all".into(),
            format!("全部 {}", shown.len()),
            star.is_none() && vpick.is_empty(),
        )];
        if n_star > 0 || star.is_some() {
            chips.push(chip(
                "star:*".into(),
                format!("收藏 {n_star}"),
                star.is_some(),
            ));
        }
        let of = |q: &str| {
            let xs = shown.iter().copied();
            xs.filter(|x| x.query.as_deref() == Some(q))
                .collect::<Vec<_>>()
        };
        let mine: Vec<Value> = queries
            .iter()
            .map(|q| {
                let on = star.is_none() && vpick == q;
                let mut c = chip(format!("topic:{q}"), format!("{q} {}", of(q).len()), on);
                c["q"] = json!(q);
                c
            })
            .collect();
        let progress = trend::progress(&self.favs);
        let starred: HashSet<String> = trend::keys_of(&self.favs, "fav_video")
            .into_iter()
            .collect();
        let card = |x: &TrendVideo| video_card(x, &progress, &starred, tz);
        let groups: Vec<Value> = if star.is_some() {
            self.star_videos()
                .iter()
                .map(|(u, xs)| json!({ "title": trend::star_group_title(u), "rows": xs.iter().map(card).collect::<Vec<_>>() }))
                .collect()
        } else {
            let running = self.running(now);
            queries
                .iter()
                .filter(|q| vpick.is_empty() || *q == vpick)
                .map(|q| {
                    let all = of(q);
                    let xs = trend::video_order(&all, by);
                    json!({
                        "title": q,
                        "notes": lines(trend::video_notes(q, all.len(), xs.len(), snapshot, running)),
                        "rows": xs.into_iter().map(card).collect::<Vec<_>>(),
                    })
                })
                .collect()
        };
        let empty = groups.is_empty().then_some(match star {
            Some(_) => "還沒有收藏：按影片上的 ☆",
            None => "還沒有主題：在上面打一個 YouTube 搜尋，按「加主題」",
        });
        json!({
            "chips": chips,
            "subs": subs(star, stars.iter().map(|g| (g.0.as_str(), g.1.len()))),
            "mine": mine,
            "sites": [],
            "sorts": trend::VSort::ALL.map(|s| chip(s.key().into(), s.label().into(), s == by)),
            "suggest": trend::suggestions(v, &queries, &muted).iter().map(|s| json!({ "q": s.q, "why": s.why })).collect::<Vec<_>>(),
            "mutes": muted,
            "notes": lines(trend::video_error(v).map(|e| (e, true)).into_iter().collect()),
            "listen": star.is_some() && n_star > 0,
            "again": star.is_some() && self.last_queue().len() > 1,
            "groups": groups,
            "empty": if snapshot.is_none() { None } else { empty },
        })
    }

    fn reports_view(&self, now: i64, tz: i32) -> Value {
        let one = |r: &TrendReport| json!({ "name": r.name, "title": trend::report_title(r), "when": report_at(r).map(|t| trend::stamp(t, now, tz)) });
        json!({
            "reports": self.reports.iter().map(one).collect::<Vec<_>>(),
            "open": self.reports.iter().find(|r| r.name == self.prefs.report).map(one),
            "empty": (self.reports.is_empty() && !self.saved.raw("reports").is_null()).then_some("還沒有報告"),
        })
    }

    // ------------------------------------------------------------ 影片

    /// 影片頁的標題、按鈕（頁面自己的字、背光在 yt.js）
    fn player(&self) -> Value {
        let Some(v) = &self.video else {
            return Value::Null;
        };
        let note = trend::note(&self.favs, &v.item.id);
        let why = match &v.extra {
            None => Some("在拿字幕，等一下再按"),
            Some(x) if x.cap.is_empty() => Some("這支影片沒有字幕，不能整理"),
            Some(_) => None,
        };
        json!({
            "id": v.item.id,
            "title": v.title(),
            "channel": v.item.channel,
            "star": trend::starred(&self.favs).contains(&v.item.id),
            "glow": trend::panel_on(&self.favs, "glow"),
            "blocked": v.blocked,
            "note": note,
            "notes_open": trend::notes_open(&self.favs),
            "notes_label": if note.is_some() { "重寫重點" } else { "整理重點" },
            "notes_why": why,
            "url": trend::watch_url(&v.item.id, Some(v.save.last() as f64)),
            "at": v.at,
            "vol": self.prefs.vol.unwrap_or(100),
            "queue": v.queue.iter().map(|x| json!({ "id": x.id, "title": x.title.as_deref().unwrap_or(&x.id) })).collect::<Vec<_>>(),
        })
    }

    /// 開始播一支：前一支的位置先記；resume 是從上次看到的地方開始（聽歌換首從頭）。回要載的頁面
    fn play(&mut self, x: TrendVideo, queue: Vec<TrendVideo>, at: usize, resume: bool) -> Value {
        self.close_video();
        if trend::video_id_ok(&x.id) {
            for it in trend::play_changes(&self.favs, &x, now_ms()) {
                self.change(it);
            }
        }
        let last = trend::progress(&self.favs).get(&x.id).copied();
        let start = trend::start_at(last.filter(|_| resume));
        self.show(x, queue, at, start, true)
    }

    /// 載這一支的頁面；auto 是一載好就播
    fn show(
        &mut self,
        x: TrendVideo,
        queue: Vec<TrendVideo>,
        at: usize,
        start: i64,
        auto: bool,
    ) -> Value {
        let Some(url) = trend::embed_url(&x.id, start, auto, trend::YT_APP_ORIGIN) else {
            return fail("影片 id 不對");
        };
        let html = include_str!("../../../web/yt.html")
            .replace("{{csp}}", trend::YT_CSP_APP)
            .replace("{{src}}", &url.replace('&', "&amp;"))
            .replace("{{id}}", &x.id)
            .replace("{{scripts}}", "");
        self.video = Some(Playing {
            item: x,
            save: trend::YtSave::new(start, now_ms()),
            paused: !auto,
            away: false,
            ready: false,
            extra: None,
            blocked: false,
            outside_at: None,
            queue,
            at,
        });
        self.keep_queue();
        json!({ "html": html, "id": self.video.as_ref().map(|v| &v.item.id) })
    }

    /// 影片接回來，不多記一筆播放紀錄。畫面重建（換深淺色、字大小）：從同一秒，停著的不自己播；
    /// `cold` 是 App 關掉再開：照上次離開時存的那支，一律停著
    fn reopen(&mut self, cold: bool) -> Value {
        self.keep_open();
        let Some(o) = self.prefs.open.clone() else {
            return json!({});
        };
        let auto = !cold && self.video.as_ref().is_some_and(|v| !v.paused);
        self.close_video();
        self.show(o.item, o.queue, o.at, o.at_s, auto)
    }

    /// 開著的影片和看到第幾秒記進檔裡（App 隨時可能被收掉）；沒開著就不動
    fn keep_open(&mut self) {
        let Some(v) = &self.video else { return };
        self.prefs.open = Some(trend::OpenVideo {
            item: v.item.clone(),
            at_s: v.save.last(),
            queue: v.queue.clone(),
            at: v.at,
        });
        self.save();
    }

    /// 聽歌的上一首（-1）、下一首（1）、跳到第幾首；沒有了是 None
    fn step(&mut self, to: impl Fn(usize) -> Option<usize>) -> Option<Value> {
        let v = self.video.as_ref()?;
        let at = to(v.at)?;
        let x = v.queue.get(at)?.clone();
        let queue = v.queue.clone();
        Some(self.play(x, queue, at, false))
    }

    /// 記住播放清單和聽到哪一首（下次「接著上次聽」）
    fn keep_queue(&mut self) {
        let Some(v) = self.video.as_ref().filter(|v| !v.queue.is_empty()) else {
            return;
        };
        self.prefs.listen = v.queue.iter().map(|x| x.id.clone()).collect();
        self.prefs.listen_at = v.item.id.clone();
        self.save();
    }

    /// 上次的播放清單裡還在收藏的
    fn last_queue(&self) -> Vec<TrendVideo> {
        let starred = trend::starred_videos(&self.favs, &[]);
        let all = starred.iter().flat_map(|g| &g.1);
        let all: HashMap<&str, &TrendVideo> = all.map(|x| (x.id.as_str(), x)).collect();
        let ids = self.prefs.listen.iter();
        ids.filter_map(|id| all.get(id.as_str()).map(|x| (*x).clone()))
            .collect()
    }

    /// 播放清單第 from 首搬到第 to 首；to 是 None 就拿掉（拿掉正在播的就播接上來的那首，只剩一首時不拿）
    fn edit_queue(&mut self, from: usize, to: Option<usize>) -> Value {
        let Some(v) = self.video.as_mut().filter(|v| from < v.queue.len()) else {
            return json!({});
        };
        match to {
            Some(to) => {
                let x = v.queue.remove(from);
                v.queue.insert(to.min(v.queue.len()), x);
            }
            None if v.queue.len() < 2 => return json!({}),
            None => {
                v.queue.remove(from);
                if from == v.at {
                    let (queue, at) = (v.queue.clone(), from.min(v.queue.len() - 1));
                    return self.play(queue[at].clone(), queue, at, false);
                }
            }
        }
        let at = v.queue.iter().position(|x| x.id == v.item.id);
        v.at = at.unwrap_or(0);
        self.keep_queue();
        json!({ "player": self.player() })
    }

    /// 關掉影片：最後的位置寫回 progress
    fn close_video(&mut self) {
        let now = now_ms();
        if let Some(mut v) = self.video.take() {
            if let Some(t) = v.save.close(now) {
                self.change(trend::progress_change(&v.item.id, t, now));
            }
        }
    }

    /// 給頁面的一次：標題、頻道、背光、字卡，字幕拿到了也給
    fn give(&self) -> Option<String> {
        let v = self.video.as_ref().filter(|v| v.ready)?;
        let s = |x: &Option<String>| x.clone().unwrap_or_default();
        let mut d = json!({
            "title": v.title(), "channel": s(&v.item.channel), "views": s(&v.item.views),
            "published": s(&v.item.published),
            "glow": trend::panel_on(&self.favs, "glow"), "card": trend::panel_on(&self.favs, "card"),
        });
        if let (Some(x), Some(o)) = (v.extra.as_ref(), d.as_object_mut()) {
            if let Value::Object(x) = json!(x) {
                o.extend(x);
            }
        }
        if let Some(n) = self.prefs.vol {
            d["vol"] = n.into();
        }
        Some(format!("window.nookSet && window.nookSet({d})"))
    }

    /// 影片頁送來的（照白名單）。回 `{"eval","next":要載的下一支,"player","loud":現在有沒有在出聲}`
    fn yt_msg(&mut self, body: &str) -> Value {
        let now = now_ms();
        let mut out = json!({});
        let mine = self.video.as_ref().map(|v| v.item.id.clone());
        let (Some(m), Some(v)) = (trend::parse_yt_msg(body), self.video.as_mut()) else {
            return out;
        };
        match m {
            YtMsg::Progress { id, t, paused } if Some(&id) == mine.as_ref() => {
                if !paused {
                    v.away = false;
                }
                if !v.away {
                    v.paused = paused;
                }
                out["loud"] = json!(!paused);
                if let Some(t) = v.save.feed(t, paused, now) {
                    self.change(trend::progress_change(&id, t, now));
                }
            }
            YtMsg::Progress { .. } => {}
            // 聽歌：播完接下一首
            YtMsg::Ended(id) => {
                if Some(&id) == mine.as_ref() {
                    if let Some(n) = self.step(|at| Some(at + 1)) {
                        out["next"] = n;
                    }
                }
            }
            YtMsg::Ready => {
                v.ready = true;
                out["eval"] = json!(self.give());
            }
            YtMsg::Card(on) => {
                let it = trend::set_panel(&self.favs, "card", on, now);
                self.change(it);
            }
            YtMsg::Error(code) => {
                // 聽歌：放不出來的跳過
                if let Some(n) = self.step(|at| Some(at + 1)) {
                    out["next"] = n;
                    out["toast"] = "這首放不出來，跳下一首".into();
                } else if let Some(v) = self.video.as_mut() {
                    v.blocked = trend::yt_not_embeddable(code);
                }
            }
        }
        out
    }

    fn find_video(&self, id: &str) -> Option<TrendVideo> {
        let starred = trend::starred_videos(&self.favs, &[]);
        let all = self.videos.items.iter();
        let mut all = all.chain(starred.iter().flat_map(|g| &g.1));
        all.find(|x| x.id == id).cloned()
    }
}

impl Playing {
    fn title(&self) -> &str {
        self.item.title.as_deref().unwrap_or(&self.item.id)
    }
}

/// 看收藏、分了不只一組：全部收藏、各組
fn subs<'a>(
    star: Option<&str>,
    groups: impl ExactSizeIterator<Item = (&'a str, usize)>,
) -> Vec<Value> {
    let Some(u) = star.filter(|_| groups.len() > 1) else {
        return Vec::new();
    };
    let each = groups.map(|(g, n)| {
        let g = group_name(g);
        chip(format!("star:{g}"), format!("{g} {n}"), u == g)
    });
    std::iter::once(chip("star:*".into(), "全部收藏".into(), u == "*"))
        .chain(each)
        .collect()
}

fn video_card(
    x: &TrendVideo,
    progress: &HashMap<String, f64>,
    starred: &HashSet<String>,
    tz: i32,
) -> Value {
    json!({
        "id": x.id,
        "ok": trend::video_id_ok(&x.id),
        "title": x.title.as_deref().unwrap_or(&x.id),
        "meta": trend::video_meta(x),
        "found": trend::video_found(x, progress.get(&x.id).copied(), tz),
        "star": starred.contains(&x.id),
    })
}

// ---------------------------------------------------------------- 連網的

/// 連網回來：還是同一個金鑰才給 f 改狀態（登出、換人就丟掉，回 None）
fn with_same<T>(api: &Arc<Client>, f: impl FnOnce(&mut Hot) -> T) -> Option<T> {
    let mut g = hot();
    let same = crate::api().is_ok_and(|a| Arc::ptr_eq(&a, api));
    same.then(|| f(g.get_or_insert_with(Hot::load)))
}

/// 八份同時拿，再把待送的送掉
fn load(here: bool, tz: i32) -> Result<(), ApiError> {
    let api = api()?;
    let n = ASKS.fetch_add(1, Ordering::Relaxed) + 1;
    let got: Vec<(&str, Result<Value, ApiError>)> = std::thread::scope(|s| {
        let a = &api;
        let hs = SNAPS.map(|(n, _)| (n, s.spawn(move || hot::fetch(a, n))));
        hs.into_iter()
            .map(|(n, h)| {
                let dead = |_| Err(ApiError::Network("讀取的執行緒當掉了".into()));
                (n, h.join().unwrap_or_else(dead))
            })
            .collect()
    });
    // 收藏拿不到（金鑰沒有 sync 權限）不算過期
    if got
        .iter()
        .any(|(n, r)| *n != "favs" && matches!(r, Err(ApiError::Unauthorized)))
    {
        return Err(ApiError::Unauthorized);
    }
    with_same(&api, |h| h.got(n, got, here, tz));
    flush()
}

/// 把待送的送完，再叫排程搜剛加的主題
fn flush() -> Result<(), ApiError> {
    let api = api()?;
    loop {
        let items = with_same(&api, |h| {
            h.dirty = false;
            h.prefs.outbox.clone()
        })
        .unwrap_or_default();
        if items.is_empty() {
            break;
        }
        let got = api.sync_push(&items);
        if matches!(got.failed, Some(ApiError::Unauthorized)) {
            return Err(ApiError::Unauthorized);
        }
        let more = with_same(&api, |h| {
            // 送的途中又改了同一筆（at 不同）的不拿掉，下一批送
            h.prefs
                .outbox
                .retain(|x| !got.sent.contains(x) && !got.refused.iter().any(|(y, _)| y == x));
            h.save();
            if !got.sent.is_empty() {
                h.saved.sent(&got.sent);
                h.keep();
            }
            let left = h.prefs.outbox.len();
            h.sync_note = match (&got.failed, got.refused.first()) {
                (Some(_), _) if left == 0 => None, // 另一次已經送掉了
                (Some(e), _) => Some(format!("還有 {left} 筆改動沒存上，下次重新整理再送：{e}")),
                // 舊金鑰沒有寫收藏的權限
                (None, Some((_, ApiError::Http(403)))) => Some(
                    "這台的登入不能存收藏和主題，改的沒存上：到設定按登出，再重新連結一次".into(),
                ),
                (None, Some((_, e))) => Some(format!(
                    "{} 筆改動伺服器不收，沒存上（重新整理會回到原本的樣子）：{e}",
                    got.refused.len()
                )),
                (None, None) => None,
            };
            got.failed.is_none() && left > 0
        });
        if got.failed.is_some() {
            return Ok(());
        }
        if more != Some(true) {
            break;
        }
    }
    match with_same(&api, |h| h.want_run.take()).flatten() {
        Some(w) => run(w),
        None => Ok(()),
    }
}

/// 叫家裡 Mac 的排程現在跑
fn run(what: &str) -> Result<(), ApiError> {
    let api = api()?;
    with_same(&api, |h| {
        // 再叫一次：收掉上次的「沒叫成更新」，別的事沒做成的留著
        h.fail_note.take_if(|n| n.starts_with(trend::RUN_FAIL));
    });
    let got = api.trend_run(what);
    if matches!(got, Err(ApiError::Unauthorized)) {
        return Err(ApiError::Unauthorized);
    }
    with_same(&api, |h| match got {
        Ok(()) => {
            h.kicked = Some(now_ms());
            h.note = Some("已請家裡的 Mac 更新：一兩分鐘內上面會寫「更新中」".into());
        }
        Err(e) => h.fail_note = Some(format!("{}：{e}", trend::RUN_FAIL)),
    });
    Ok(())
}

/// 「深入查」一題：家裡的 Mac 查完寫成報告
fn ask(topic: &str) -> Result<(), ApiError> {
    let Some(topic) = trend::ask_topic(topic) else {
        return Ok(());
    };
    let api = api()?;
    // 先記再送，畫面馬上是「等接手」；已經有一題在查就不送
    let before = with_same(&api, |h| {
        let now = now_ms();
        if h.deep(now).is_some_and(|d| d.1.busy()) {
            return None;
        }
        h.fail_note = None;
        let a = trend::Asked::new(topic.clone(), Some(&h.status), now);
        Some((a.clone(), h.asked.replace(a)))
    });
    let Some(Some((mine, before))) = before else {
        return Ok(());
    };
    let got = api.trend_report_run(&topic);
    if matches!(got, Err(ApiError::Unauthorized)) {
        return Err(ApiError::Unauthorized);
    }
    if let Err(e) = got {
        with_same(&api, |h| {
            if h.asked.as_ref() == Some(&mine) {
                h.asked = before;
            }
            h.fail_note = Some(format!("「{topic}」沒送出去：{}", trend::report_error(&e)));
        });
    }
    Ok(())
}

/// 問 YouTube 要這支的預覽小圖和字幕；拿不到就沒有字幕、背光用縮圖，影片照播
fn extra(id: &str) -> Value {
    let got = yt::extra(id).unwrap_or_default();
    let mut g = hot();
    let Some(h) = g.as_mut() else {
        return json!({});
    };
    let Some(v) = h.video.as_mut().filter(|v| v.item.id == id) else {
        return json!({});
    };
    v.extra = Some(got);
    json!({ "eval": h.give(), "player": h.player() })
}

/// 開著的影片的片名（「在聊：…」用）；開著的不是 id 是 None
pub(crate) fn title_of(id: &str) -> Option<String> {
    let g = hot();
    let v = g.as_ref()?.video.as_ref()?;
    (v.item.id == id).then(|| v.title().to_owned())
}

/// 正在看的影片給 Natasha：播到哪、那一段字幕（notes 時是整份）；片名、頻道另外帶（後端沒有這支的資料）
pub fn video_at(notes: bool) -> Option<(MediaAt, Vec<String>)> {
    let g = hot();
    let v = g.as_ref()?.video.as_ref()?;
    let t = v.save.last();
    let cap = v.extra.as_ref().map_or(&[][..], |x| &x.cap);
    let near = yt::near(cap, t);
    let about = [
        Some(format!("YouTube 影片，播到第 {} 分 {} 秒", t / 60, t % 60)),
        Some(format!("片名：{}", v.title())),
        v.item.channel.as_ref().map(|c| format!("頻道：{c}")),
        near.is_none().then(|| "這一段沒有字幕".to_string()),
    ]
    .into_iter()
    .flatten()
    // 一段最多 100 字（Seeing::fit 也會截）
    .map(|s| s.chars().take(100).collect())
    .collect();
    let media = MediaAt {
        id: v.item.id.clone(),
        position_ms: Some(t * 1000),
        selection: near.filter(|_| !notes),
        transcript: notes.then(|| yt::transcript(cap, TRANSCRIPT_MAX).0),
    };
    Some((media, about))
}

// ---------------------------------------------------------------- 入口

/// 熱門頁的動作：`{"op",…,"tz"}`。大多回整頁要畫的（欄位見 `Hot::view`），錯誤是 `{"error","login"}`。
/// 會連網的（load、flush、run、ask、extra）不要在 UI 執行緒叫；其他的不連網
pub fn trend_do(o: &Value) -> Value {
    let s = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let on = |k: &str| o.get(k).and_then(Value::as_bool).unwrap_or(false);
    let tz = o.get("tz").and_then(Value::as_i64).unwrap_or(0) as i32;
    let net = match s("op") {
        "load" => Some(load(on("here"), tz)),
        "flush" => Some(flush()),
        "run" => Some(run("all")),
        "ask" => Some(ask(s("topic"))),
        "extra" => return extra(s("id")),
        _ => None,
    };
    if let Some(Err(e)) = net {
        return api_err(e);
    }
    let mut g = hot();
    let h = g.get_or_insert_with(Hot::load);
    let now = now_ms();
    match s("op") {
        "load" | "flush" | "run" | "ask" | "view" => {}
        // 打開熱門頁：之前看過的畫淡，現在清單上的全部記成看過（側欄的數字歸零）
        "opened" => {
            h.dim = h.prefs.seen.clone();
            h.prefs.mark_all(&h.list.rows);
            h.save();
        }
        // 該不該重拿；順便給現在的狀態行（「5 分前」會變舊）
        "due" => {
            let wait = if h.failed {
                30_000
            } else if h.running(now)
                || h.kicked.is_some_and(|k| now - k < trend::EVERY)
                || h.deep(now).is_some_and(|d| d.1.busy())
            {
                60_000
            } else {
                trend::EVERY
            };
            let due = !matches!(h.loaded_at, Some(t) if now - t < wait);
            return json!({ "due": due, "status": h.status_json(now, tz) });
        }
        "tab" => {
            h.prefs.tab = s("tab").into();
            if s("tab") == "reports" {
                h.prefs.saw_reports(&h.reports);
            }
            h.save();
        }
        "pick" => {
            let k = s("key");
            if h.prefs.tab == "videos" {
                h.prefs.vpick = k.strip_prefix("topic:").unwrap_or("").into();
                h.prefs.vstar = k.strip_prefix("star:").unwrap_or("").into();
            } else {
                h.prefs.pick = k.into();
            }
            h.save();
        }
        "site" => {
            h.prefs.site = s("key").into();
            h.save();
        }
        "sort" => {
            if h.prefs.tab == "videos" {
                h.prefs.vsort = s("key").into();
            } else {
                h.prefs.sort = s("key").into();
            }
            h.save();
        }
        "seen" => {
            h.prefs.mark_seen(s("topic"));
            h.dim.push(s("topic").into());
            h.save();
        }
        "star" => {
            let starred = trend::starred_cards(&h.favs, &[]);
            let all = h.list.rows.iter().chain(h.list.topics.values().flatten());
            let mut all = all.chain(starred.iter().flat_map(|g| &g.1));
            if let Some(r) = all.find(|r| r.topic == s("topic")) {
                let it = trend::star_card(&h.favs, r, now);
                h.change(it);
            }
        }
        "star_video" => {
            if let Some(x) = h.find_video(s("id")) {
                let it = trend::star_video(&h.favs, &x, now);
                h.change(it);
            }
        }
        "word" => {
            let kind = match (on("mute"), h.prefs.tab.as_str()) {
                (true, _) => "muted_topic",
                (false, "videos") => "video_topic",
                _ => "hot_topic",
            };
            h.word(kind, s("q"), on("on"));
        }
        // 收起一個提示，記成提示過
        "done" => {
            match s("key") {
                "sync" => h.sync_note = None,
                "fail" => h.fail_note = None,
                "reports" => h.prefs.saw_reports(&h.reports),
                "reddit" => {
                    let f = h.feeds.as_ref();
                    h.prefs.reddit_told = f.and_then(|f| f.reddit_blocked()).map(Into::into);
                }
                _ => {}
            }
            h.save();
        }
        // 記住開著哪份報告（空的是回清單）
        "report" => {
            h.prefs.report = s("name").into();
            if !s("name").is_empty() {
                h.prefs.tab = "reports".into();
                h.prefs.saw_reports(&h.reports);
            }
            h.save();
        }
        // 播一支；listen 是把看著的收藏當播放清單，從這支（或第一支）開始連續播；
        // again 是接著上次的播放清單、那一首、那一秒
        "play" => {
            let mut queue = Vec::new();
            let again = on("again");
            let last = h.prefs.listen_at.clone();
            let id = if again { &last } else { s("id") };
            if again {
                queue = h.last_queue();
            } else if on("listen") {
                queue = h.star_videos().into_iter().flat_map(|g| g.1).collect();
                queue.retain(|x| trend::video_id_ok(&x.id));
            }
            let at = queue.iter().position(|x| x.id == id).unwrap_or(0);
            let resume = again || queue.is_empty();
            let x = queue.get(at).cloned().or_else(|| h.find_video(id));
            return match x {
                Some(x) => h.play(x, queue, at, resume),
                None => fail("找不到這支影片"),
            };
        }
        "step" => {
            let to = o.get("to").and_then(Value::as_i64).unwrap_or(1);
            let abs = on("abs");
            // 上一首：已經聽了 5 秒以上就回這首的開頭（同手機版）
            let heard = h.video.as_ref().map_or(0, |v| v.save.last());
            let to = if !abs && to < 0 && heard > 5 { 0 } else { to };
            return h
                .step(|at| usize::try_from(if abs { to } else { at as i64 + to }).ok())
                .unwrap_or_else(|| json!({}));
        }
        "reopen" => return h.reopen(on("cold")),
        // 播放清單換順序；沒有 to 是拿掉
        "queue" => {
            let n = |k: &str| o.get(k).and_then(Value::as_u64).map(|n| n as usize);
            return n("from").map_or_else(|| json!({}), |from| h.edit_queue(from, n("to")));
        }
        "vol" => {
            let n = o.get("to").and_then(Value::as_u64).unwrap_or(100);
            h.prefs.vol = Some(n.min(100) as u8);
            h.save();
            return json!({ "eval": h.give(), "player": h.player() });
        }
        "ytmsg" => {
            let mut out = h.yt_msg(s("body"));
            out["player"] = h.player();
            out["push"] = h.dirty.into();
            return out;
        }
        // 影片頁要開新視窗：3 秒內只開一次，開的是 App 自己的網址
        "newwindow" => {
            let Some(v) = h.video.as_mut() else {
                return json!({});
            };
            if v.outside_at.is_some_and(|t| now.saturating_sub(t) < 3_000) {
                return json!({});
            }
            v.outside_at = Some(now);
            return json!({ "url": trend::watch_url(&v.item.id, Some(v.save.last() as f64)) });
        }
        "close" => {
            h.close_video();
            h.prefs.open = None;
            h.save();
        }
        // App 退到背景：位置先記
        "pause" => {
            if let Some((id, Some(t))) = h
                .video
                .as_mut()
                .map(|v| (v.item.id.clone(), v.save.close(now)))
            {
                h.change(trend::progress_change(&id, t, now));
            }
            if let Some(v) = h.video.as_mut() {
                v.away = true;
            }
            h.keep_open();
        }
        // 背光、重點展開（跟面板同一筆設定）；背光馬上給頁面，影片不重載
        "panel" => {
            let name = s("name");
            if matches!(name, "glow" | "notesOpen") {
                let it = trend::set_panel(&h.favs, name, on("on"), now);
                h.change(it);
            }
            return json!({ "eval": h.give(), "player": h.player(), "push": h.dirty });
        }
        // 「整理重點」問的話；字幕由 [`video_at`] 帶
        "notes_ask" => {
            let Some(v) = h.video.as_ref() else {
                return fail("沒有在看影片");
            };
            let cap = v.extra.as_ref().map_or(&[][..], |x| &x.cap);
            if cap.is_empty() {
                return fail("這支影片沒有字幕，不能整理");
            }
            let (_, cut) = yt::transcript(cap, TRANSCRIPT_MAX);
            return json!({ "id": v.item.id, "ask": trend::notes_ask(v.title(), cut) });
        }
        // 她寫好的重點：是一份重點才存，順手展開
        "note_save" => {
            let note = trend::notes_in(s("text")).filter(|_| trend::video_id_ok(s("id")));
            if let Some(t) = note {
                h.change(trend::set_note(s("id"), t, now));
                if !trend::notes_open(&h.favs) {
                    let it = trend::set_panel(&h.favs, "notesOpen", true, now);
                    h.change(it);
                }
            }
            return json!({ "saved": note.is_some(), "player": h.player(), "push": h.dirty });
        }
        op => return fail(format!("不認得的動作：{op}")),
    }
    h.view(tz)
}

/// 一份報告：`{"html","csp"}`；Kotlin 用關掉 JS 的 WebView、回應 header 帶 csp 顯示
pub fn trend_report(name: &str) -> Value {
    match api().and_then(|a| a.trend_report(name)) {
        Ok(html) => json!({ "html": html, "csp": reader::REPORT_CSP }),
        Err(e) => api_err(e),
    }
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_trendDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    op: JString<'l>,
) -> jstring {
    call(env, |env| {
        let o = serde_json::from_str(&string(env, &op)?).unwrap_or(Value::Null);
        Ok(text(trend_do(&o)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_trendReport<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    name: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(trend_report(&string(env, &name)?))))
}

/// 影片縮圖（跟 i.ytimg.com 拿，不帶金鑰）；拿不到是 null
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_ytThumb<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: JString<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let id = string(env, &id)?;
        match api().and_then(|a| a.yt_thumb(&id)) {
            Ok(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            Err(_) => Ok(std::ptr::null_mut()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn missing_snapshots_are_not_empty_results() {
        let mut h = Hot::default();
        assert_eq!(h.view(0)["status"]["text"], "載入中…");
        h.loaded_at = Some(1);
        h.note = Some("中途斷線".into());
        for tab in ["hot", "videos", "reports"] {
            h.prefs.tab = tab.into();
            let v = h.view(0);
            assert_eq!(v["note"], "中途斷線");
            assert_eq!(v["status"]["text"], "");
            assert!(v["empty"].is_null(), "{tab}: {v}");
        }
        h.saved.set("reports", json!([]), 1);
        h.parse();
        assert_eq!(h.view(0)["empty"], "還沒有報告");
        h.prefs.tab = "hot".into();
        assert!(h.view(0)["empty"].is_null());
        h.saved.set("list", json!({"rows": []}), 2);
        h.parse();
        assert!(h.view(0)["empty"].as_str().unwrap().contains("還沒有熱門"));
    }

    #[test]
    fn topic_status_without_list_is_not_an_empty_search() {
        let mut h = Hot::default();
        h.saved.set("topics", json!({"queries": ["Rust"]}), 1);
        h.parse();
        h.prefs.pick = "topic:Rust".into();
        assert_eq!(h.view(0)["notes"][0]["text"], "主題資料尚未載入");
        h.saved.set("list", json!({"rows": []}), 2);
        h.parse();
        assert_eq!(
            h.view(0)["notes"][0]["text"],
            "還沒有結果：下一輪搜（約一小時一次）"
        );
    }

    const VID: &str = "abcdefghijk";
    const VID2: &str = "ABCDEFGHIJK";

    /// 假後端：照路徑回，連線順序不管；PUT 同步的回 `put` 這個狀態碼。回（網址, 收到的請求）
    fn backend(put: u16) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let vid = |id: &str, t: &str| json!({"id": id, "title": t, "channel": "頻道", "query": "Rust", "lists": {"rel": 1}});
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                if r.read_line(&mut first).unwrap_or(0) == 0 {
                    continue;
                }
                let (mut len, mut chunked) = (0usize, false);
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    let low = line.to_ascii_lowercase();
                    if let Some(v) = low.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    chunked |= low.starts_with("transfer-encoding: chunked");
                    if line == "\r\n" {
                        break;
                    }
                }
                if chunked {
                    let mut size = String::new();
                    r.read_line(&mut size).unwrap();
                    len = usize::from_str_radix(size.trim(), 16).unwrap();
                }
                let mut b = vec![0; len];
                r.read_exact(&mut b).unwrap();
                let path = first.split(' ').nth(1).unwrap().to_owned();
                let body = match path.rsplit('/').next().unwrap() {
                    "list" => json!({"cats": ["AI"], "rows": [
                        {"topic": "T", "cat": "AI", "feed": "HN", "line": "HN 1k 分", "evidence_urls": ["http://x", "https://a"], "rise": {"by": 50, "from": 10, "hours": 1}, "also": [{"topic": "T2", "feed": "PTT"}]},
                        {"topic": "U", "cat": "沒列的", "feed": "PTT"}], "topics": {"Rust": [{"topic": "V", "feed": "HN", "q": "Rust"}]}}),
                    "status" => json!({"finished": 1765767600, "ok": false, "error": "PTT 擋了"}),
                    "videos" => json!({"queries": ["Rust"], "items": [vid(VID, "甲"), vid(VID2, "乙")]}),
                    "topics" => json!({"queries": ["Rust"], "errors": {"reddit": "被擋"}}),
                    "reports" => json!([{"name": "a.html", "topic": "T", "at": 1765767600}]),
                    "items" => json!({"items": [
                        {"kind": "hot_topic", "key": "Rust", "at": 1}, {"kind": "video_topic", "key": "Rust", "at": 1},
                        {"kind": "fav_video", "key": VID, "at": 1, "data": vid(VID, "甲")},
                        {"kind": "fav_video", "key": VID2, "at": 2, "data": vid(VID2, "乙")}]}),
                    _ => json!({}),
                }
                .to_string();
                let code = if first.starts_with("PUT") { put } else { 200 };
                log.lock().unwrap().push(format!(
                    "{} {path} {}",
                    first.split(' ').next().unwrap(),
                    String::from_utf8_lossy(&b)
                ));
                write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (base, seen)
    }

    fn act(v: Value) -> Value {
        trend_do(&v)
    }

    fn labels(v: &Value) -> Vec<&str> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x["label"].as_str().unwrap())
            .collect()
    }

    fn topics(v: &Value) -> Vec<&str> {
        let g = v["groups"].as_array().unwrap().iter();
        g.flat_map(|g| g["rows"].as_array().unwrap())
            .map(|r| r["topic"].as_str().or(r["id"].as_str()).unwrap())
            .collect()
    }

    #[test]
    fn 篩選_收藏_離線_登出() {
        let _g = crate::test_global();
        let dir = crate::test_cache();
        let (base, seen) = backend(200);
        crate::set_token(&base, None).unwrap();
        assert_eq!(act(json!({"op": "load"}))["login"], true);
        assert!(!dir.join("trend.json").exists(), "沒登入不寫檔");
        crate::set_token(&base, Some("k".into())).unwrap();

        let v = act(json!({"op": "load", "tz": 480}));
        assert_eq!(v["note"], Value::Null, "{v}");
        assert_eq!(
            (v["status"]["red"].as_bool(), &v["badge"]),
            (Some(true), &json!(2))
        );
        assert_eq!(labels(&v["chips"]), ["全部 3", "升溫 1", "AI 1", "其他 1"]);
        assert_eq!(labels(&v["mine"]), ["Rust 1"]);
        assert_eq!(topics(&v), ["V", "T", "U"], "我的主題在最前面");
        let c = &v["groups"][1]["rows"][0];
        assert_eq!(
            (&c["url"], &c["report"], &c["star"]),
            (&json!("https://a"), &json!("a.html"), &json!(false))
        );
        assert!(
            v["notices"].as_array().unwrap().is_empty(),
            "第一次拿到的報告不提示"
        );
        // 打開熱門頁：數字歸零，這次還不畫淡
        let v = act(json!({"op": "opened"}));
        assert_eq!(
            (&v["badge"], &v["groups"][1]["rows"][0]["seen"]),
            (&json!(0), &json!(false))
        );
        assert_eq!(act(json!({"op": "due"}))["due"], false);

        // 分類和站一起選；記得住
        act(json!({"op": "pick", "key": "cat:AI"}));
        let v = act(json!({"op": "site", "key": "PTT"}));
        assert_eq!(topics(&v), ["T"], "跨站的 PTT 也算");
        act(json!({"op": "pick", "key": "all"}));
        act(json!({"op": "site", "key": ""}));

        // 收藏：畫面先變，flush 才送；收藏分組看得到
        let v = act(json!({"op": "star", "topic": "V"}));
        assert_eq!(
            (&v["push"], &v["groups"][0]["rows"][0]["star"]),
            (&json!(true), &json!(true))
        );
        let v = act(json!({"op": "flush"}));
        assert_eq!(
            (&v["push"], v["notices"].as_array().unwrap().len()),
            (&json!(false), 0)
        );
        let sent = |s: &str| lock(&seen).iter().filter(|x| x.contains(s)).count();
        assert_eq!(sent("fav_card"), 1);
        // 別的事沒做成的提示：存檔成功不清掉，按 ✕ 才收
        hot().as_mut().unwrap().fail_note = Some("沒叫成更新：x".into());
        act(json!({"op": "star", "topic": "V"}));
        act(json!({"op": "star", "topic": "V"}));
        let v = act(json!({"op": "flush"}));
        assert_eq!(
            (&v["push"], &v["notices"][0]["text"]),
            (&json!(false), &json!("沒叫成更新：x"))
        );
        let v = act(json!({"op": "done", "key": "fail"}));
        assert!(v["notices"].as_array().unwrap().is_empty(), "{v}");
        // 再叫一次更新：只收「沒叫成更新」，別的事沒做成的照舊留著
        for (s, stay) in [("沒叫成更新：x", false), ("「U」沒送出去：x", true)] {
            hot().as_mut().unwrap().fail_note = Some(s.into());
            act(json!({"op": "run"}));
            let mut h = hot();
            let h = h.as_mut().unwrap();
            assert_eq!(h.fail_note.take().is_some(), stay, "{s}");
            (h.note, h.kicked) = (None, None);
        }
        let v = act(json!({"op": "pick", "key": "star:*"}));
        assert_eq!(
            (topics(&v), &v["groups"][0]["title"]),
            (vec!["V"], &json!("收藏 · Rust"))
        );
        // 加主題：送完就叫排程搜；拿掉正在看的回全部
        let v = act(json!({"op": "word", "q": " 台積電 ", "on": true}));
        assert_eq!(labels(&v["mine"]), ["Rust 1", "台積電 0"]);
        act(json!({"op": "pick", "key": "topic:台積電"}));
        hot().as_mut().unwrap().fail_note = Some("x".into());
        let v = act(json!({"op": "flush"}));
        assert_eq!(sent("trend/run?what=topics"), 1);
        assert_eq!(v["notices"][0]["key"], "fail", "自動叫的更新不清：{v}");
        let v = act(json!({"op": "done", "key": "fail"}));
        assert!(v["notices"].as_array().unwrap().is_empty(), "{v}");
        let v = act(json!({"op": "word", "q": "台積電", "on": false}));
        assert_eq!((labels(&v["mine"]).len(), topics(&v).len()), (1, 3));

        // 深入查：有報告的是看報告；送出就是等接手、每張先停用，再按一次不重送
        let v = act(json!({"op": "ask", "topic": " U\n"}));
        let deep = |v: &Value| v["status"]["deep"].clone();
        assert!(
            deep(&v)["text"].as_str().unwrap().contains("「U」送出了"),
            "{v}"
        );
        let u = &v["groups"][2]["rows"][0]["deep"];
        assert_eq!((&u["busy"], &u["this"]), (&json!(true), &json!(true)));
        act(json!({"op": "ask", "topic": "V"}));
        act(json!({"op": "ask", "topic": " "}));
        assert_eq!(sent("trend/run?what=report"), 1);

        // 連不上：清單照舊、說是什麼時候的；重開也看得到
        assert!(dir.join(Saved::FILE).exists());
        *hot() = None;
        crate::set_token("http://127.0.0.1:9", Some("k".into())).unwrap();
        let v = act(json!({"op": "view"}));
        assert_eq!(topics(&v).len(), 3, "還沒連網先畫上次的");
        let v = act(json!({"op": "load"}));
        assert!(
            v["note"].as_str().unwrap().contains("先看"),
            "{}",
            v["note"]
        );
        assert_eq!(topics(&v).len(), 3);
        // 深入查沒送出去：回到沒按過，寫出原因
        let v = act(json!({"op": "ask", "topic": "U"}));
        assert!(deep(&v).is_null(), "{v}");
        assert!(v["notices"][0]["text"]
            .as_str()
            .unwrap()
            .contains("「U」沒送出去"));
        // 沒叫成更新：寫在不會被存檔清掉的那格
        let v = act(json!({"op": "run"}));
        assert_eq!(v["notices"][0]["key"], "fail", "{v}");
        assert!(v["notices"][0]["text"]
            .as_str()
            .unwrap()
            .contains("沒叫成更新"));
        // 過期、登出：兩個檔都刪
        crate::set_token(&base, None).unwrap();
        assert!(!dir.join("trend.json").exists() && !dir.join(Saved::FILE).exists());
    }

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap()
    }

    #[test]
    fn 影片_進度_連續播_不能存的提示() {
        let _g = crate::test_global();
        crate::test_cache();
        let (base, _) = backend(403);
        crate::set_token(&base, Some("k".into())).unwrap();
        act(json!({"op": "load"}));
        let v = act(json!({"op": "tab", "tab": "videos"}));
        assert_eq!(labels(&v["chips"]), ["全部 2", "收藏 2"]);
        assert_eq!(topics(&v).len(), 2);

        let p = act(json!({"op": "play", "id": VID}));
        let html = p["html"].as_str().unwrap();
        assert!(html.contains(&format!("/embed/{VID}?enablejsapi=1&amp;")) && !html.contains("{{"));
        let msg = |v: Value| act(json!({"op": "ytmsg", "body": v.to_string()}));
        let r = msg(json!({"kind": "yt-ready"}));
        assert!(r["eval"].as_str().unwrap().contains("甲"), "{r}");
        // 不是這支的進度丟掉；暫停馬上記
        msg(json!({"kind": "yt-progress", "id": VID2, "t": 90, "paused": true}));
        msg(json!({"kind": "yt-progress", "id": VID, "t": 65, "paused": true}));
        let at = trend::progress(&hot().as_ref().unwrap().favs);
        assert_eq!((at.get(VID), at.get(VID2)), (Some(&65.), None));
        let seen =
            crate::natasha::seeing(&json!({"screen": "trend", "tab": "videos", "video": true}));
        let m = seen.media.unwrap();
        assert_eq!((m.id.as_str(), m.position_ms), (VID, Some(65_000)));
        assert!(seen.visible.iter().any(|x| x == "片名：甲"));
        assert!(
            act(json!({"op": "notes_ask"}))["error"].is_string(),
            "還沒有字幕"
        );
        assert_eq!(
            act(json!({"op": "note_save", "id": VID, "text": "隨便回"}))["saved"],
            false
        );
        let r = act(json!({"op": "note_save", "id": VID, "text": "一句\n• 重點"}));
        assert_eq!(
            (&r["saved"], &r["player"]["notes_open"]),
            (&json!(true), &json!(true))
        );
        // 畫面重建：從同一秒接回來；停著的不自己播，在播的接著播
        let html = act(json!({"op": "reopen"}))["html"].clone();
        let html = html.as_str().unwrap();
        assert!(html.contains("start=65&amp;") && html.contains("autoplay=0"));
        msg(json!({"kind": "yt-progress", "id": VID, "t": 80, "paused": false}));
        let html = act(json!({"op": "reopen"}))["html"].clone();
        let html = html.as_str().unwrap();
        assert!(html.contains("start=80&amp;") && html.contains("autoplay=1"));
        // 退到背景時換：頁面被叫停才回報停著，回來照樣接著播；自己先停的不播
        let auto = |yes: u8| {
            let html = act(json!({"op": "reopen"}))["html"].clone();
            assert!(html.as_str().unwrap().contains(&format!("autoplay={yes}")));
        };
        act(json!({"op": "pause"}));
        msg(json!({"kind": "yt-progress", "id": VID, "t": 80, "paused": true}));
        auto(1);
        msg(json!({"kind": "yt-progress", "id": VID, "t": 80, "paused": true}));
        act(json!({"op": "pause"}));
        auto(0);
        // 最後回報的那一秒，不是上次寫進紀錄的
        msg(json!({"kind": "yt-progress", "id": VID, "t": 81, "paused": false}));
        msg(json!({"kind": "yt-progress", "id": VID, "t": 83, "paused": false}));
        let html = act(json!({"op": "reopen"}))["html"].clone();
        assert!(html.as_str().unwrap().contains("start=83&amp;"));
        // App 關掉再開：照檔裡記的那支、那一秒，停著；按 × 關掉的不接
        act(json!({"op": "pause"}));
        let count = || {
            let g = hot();
            let favs = &g.as_ref().unwrap().favs;
            favs.iter().filter(|x| x.kind == "history").count()
        };
        let plays = count();
        *hot() = None;
        let r = act(json!({"op": "reopen", "cold": true}));
        let html = r["html"].as_str().unwrap();
        assert_eq!(r["id"], VID);
        assert!(html.contains("start=83&amp;") && html.contains("autoplay=0"));
        act(json!({"op": "load"}));
        assert_eq!(count(), plays);
        // 接回來就算停著：之後重建也不自己播；在播時關掉再開一樣停著
        auto(0);
        msg(json!({"kind": "yt-progress", "id": VID, "t": 83, "paused": false}));
        let r = act(json!({"op": "reopen", "cold": true}));
        assert!(r["html"].as_str().unwrap().contains("autoplay=0"));
        act(json!({"op": "close"}));
        assert_eq!(act(json!({"op": "reopen", "cold": true})), json!({}));
        act(json!({"op": "play", "id": VID}));

        // 只看一支：播完不接
        let end = |id: &str| msg(json!({"kind": "yt-ended", "id": id}));
        assert!(end(VID)["next"].is_null());

        // 聽歌：收藏當播放清單（新收藏的在前），播完接下一首、從頭播；放不出來也跳過；最後一首停
        act(json!({"op": "pick", "key": "star:*"}));
        let p = act(json!({"op": "play", "listen": true}));
        let (a, b) = (VID, VID2);
        let first = p["id"].as_str().unwrap().to_owned();
        let other = if first == a { b } else { a };
        let r = end(&first);
        assert_eq!(
            (&r["next"]["id"], &r["player"]["at"]),
            (&json!(other), &json!(1))
        );
        assert!(r["next"]["html"].as_str().unwrap().contains("start=0&amp;"));
        // 剛換首、還沒回報進度畫面就重建：從頭，不是那首以前聽到的地方
        let fresh = || {
            let html = act(json!({"op": "reopen"}))["html"].clone();
            assert!(html.as_str().unwrap().contains("start=0&amp;"), "{html}");
        };
        fresh();
        assert_eq!(act(json!({"op": "step", "to": -1}))["id"], json!(first));
        fresh();
        let r = msg(json!({"kind": "yt-error", "code": 150}));
        assert_eq!(r["next"]["id"], json!(other));
        assert!(end(other)["next"].is_null());
        let r = msg(json!({"kind": "yt-error", "code": 150}));
        assert_eq!(r["player"]["blocked"], true);

        // 換順序：正在播的不換頁，跟著到新的位置；音量給頁面、下一支也給
        let ids = |p: &Value| {
            let q = p["player"]["queue"].as_array().unwrap().iter();
            q.map(|x| x["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let r = act(json!({"op": "queue", "from": 1, "to": 0}));
        assert_eq!(ids(&r), [other, &first]);
        assert_eq!((&r["player"]["at"], r.get("html")), (&json!(0), None));
        msg(json!({"kind": "yt-ready"}));
        let r = act(json!({"op": "vol", "to": 300}));
        assert!(r["eval"].as_str().unwrap().contains(r#""vol":100"#), "{r}");
        // 關掉再「接著上次聽」：同一串、同一首、同一秒
        msg(json!({"kind": "yt-progress", "id": other, "t": 70, "paused": true}));
        let v = act(json!({"op": "close"}));
        assert_eq!(v["again"], true, "{v}");
        let r = act(json!({"op": "play", "again": true}));
        assert_eq!(r["id"], json!(other));
        assert!(r["html"].as_str().unwrap().contains("start=70&amp;"));
        assert_eq!(ids(&act(json!({"op": "view"}))), [other, &first]);
        // 拿掉：正在播的換成接上來的那首；剩一首就不拿；亂給的不動
        assert_eq!(act(json!({"op": "queue", "from": 9})), json!({}));
        assert_eq!(act(json!({"op": "queue", "from": 0}))["id"], json!(first));
        assert_eq!(act(json!({"op": "queue", "from": 0})), json!({}));
        // 關掉；403 的不留在待送，提示要重新連結
        assert!(act(json!({"op": "close"}))["player"].is_null());
        let v = act(json!({"op": "flush"}));
        assert!(
            v["notices"][0]["text"]
                .as_str()
                .unwrap()
                .contains("重新連結"),
            "{}",
            v["notices"]
        );
        assert!(hot().as_ref().unwrap().prefs.outbox.is_empty());
        crate::set_token(&base, None).unwrap();
    }
}
