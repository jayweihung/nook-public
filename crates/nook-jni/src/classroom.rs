//! 教室（#553，同桌面 classroom.rs）：名冊、主題線、課程地圖都在 nook_core::classroom，這裡組成 Kotlin 直接畫的樣子。
//! 不留狀態（畫面上的那份在 Kotlin，登出時丟掉）。顏色寫外觀色票的名字。

use std::collections::HashMap;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jfloat, jint, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{ApiError, Client};
use nook_core::classroom::{
    approve_warning, chapter_state, draft_note, drafted_text, map_of, pick_failure, picked_text,
    rebuilt_text, sent_failure, sent_lines, written_text, Active, ChapterState, Course, Detail,
    DraftKey, MineRow, Near, Pending, Rebuild, Roster, SectionRow, Seg, Syllabus, Track, Write,
    APPROVE_ALL_ASK, FOCUS_HINT, LABEL_W, LEVEL_H, NODE_H, NOTE_HINT, NOTE_MAX, PAD_Y, PICKS,
    REBUILD_ASK, REBUILD_HELD, REBUILD_LABEL, REDO_SEND, WRITE_LABEL,
};
use nook_core::game::{self, GameData, Member};
use nook_core::items::{role_name, Item, Need, Talk};
use nook_core::skip_test::{self, Test, JUMP_LABEL, SUBMIT_LABEL, TEST_LABEL};
use nook_core::tutor_books::{
    self, book_failure, Act, Book, Books, Gaps, Resolve, Stage, Suggested, Tone, ALTS_HEAD,
    GAP_HINT, SEARCH_ALL_HINT, STUCK_HEAD, STUCK_HELP, UNSKIP_LABEL,
};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, opt_string, string, text};

/// 403＝這把金鑰沒有教室的權限（後端 #5929 只開給站長的 library:read）
fn err(e: ApiError) -> Value {
    match e {
        ApiError::Http(403) => fail("這把金鑰沒有教室的權限（教室只給站長的帳號看）"),
        e => api_err(e),
    }
}

/// 色帶上一段的顏色；「內容太淺」是主色淡一半
fn seg_tone(s: Seg) -> &'static str {
    match s {
        Seg::Passed => "ok",
        Seg::Ready => "accent",
        Seg::Thin => "accent/2",
        // 兩種「卡在 wiki」要分得開：沒對到（要處理）用警示色，有書還沒進 wiki 用灰
        Seg::Unlinked => "warn",
        Seg::Book => "muted",
        Seg::None => "line",
    }
}

fn next_text(t: &Track) -> Option<String> {
    (t.next.as_ref()).map(|n| format!("下一節：{} {}", n.no, n.title))
}

fn passed(t: &Track) -> String {
    format!("過關 {}／{} 節", t.passed, t.total)
}

fn frac(t: &Track) -> f32 {
    t.passed as f32 / t.total.max(1) as f32
}

/// 一條主題線：要寫的每一行 `[字, 顏色]`
fn track_json(t: &Track) -> Value {
    let mut lines: Vec<(String, &str)> = vec![(t.status_text.clone(), "fg")];
    lines.extend(next_text(t).map(|s| (s, "fg")));
    if let Some(s) = &t.step_text {
        let pct = t.pct.map(|p| format!(" · {p:.0}%")).unwrap_or_default();
        lines.push((format!("{s}{pct}"), "muted"));
    }
    lines.extend(t.needs_text.clone().map(|s| (s, "warn")));
    lines.extend((t.todo_line.as_ref()).map(|l| {
        (
            l.text.clone(),
            if l.tone == "you" { "warn" } else { "muted" },
        )
    }));
    lines.extend(t.updated_text.clone().map(|s| (s, "accent")));
    lines.retain(|(s, _)| !s.is_empty());
    json!({
        "title": t.title, "level": t.level, "n": passed(t), "frac": frac(t), "lines": lines,
    })
}

/// 整頁：`{"mine":[{id,who,track,due,next,n,frac}],"colleges":[{name,tutors:[{id,name,has,draft}]}],"tutors":{id:{name,wait,tracks}},"first","drafts"}`。
/// drafts 是「N 科課綱等你核可」（不到兩科是 null）；
/// first 是一開始選的老師：進行中的第一位，沒有就第一位有課的
fn page(r: &Roster, courses: &HashMap<String, Course>, mine: &[MineRow]) -> Value {
    let name = |id: &str| (r.tutors.get(id)).map_or(id.to_owned(), |t| t.topic.clone());
    let colleges: Vec<Value> = (r.colleges.iter())
        .map(|c| {
            let ids = c.order.iter().filter(|id| r.tutors.contains_key(*id));
            let tutors: Vec<Value> = ids
                .map(|id| json!({"id": id, "name": name(id), "has": courses.contains_key(id), "draft": r.tutors[id.as_str()].draft}))
                .collect();
            json!({"name": c.name, "tutors": tutors})
        })
        .collect();
    let tutors: HashMap<&String, Value> = (courses.iter())
        .map(|(id, c)| {
            let tracks: Vec<Value> = c.tracks.iter().map(track_json).collect();
            (id, json!({"wait": c.teacher_wait, "tracks": tracks}))
        })
        .collect();
    let first = (mine.first().map(|m| m.tutor.as_str()))
        .or_else(|| r.ordered().into_iter().find(|t| courses.contains_key(*t)));
    // 進行中的那條線：下一節、過關幾節照課綱的；課綱換掉了就只有名字
    let mine: Vec<Value> = (mine.iter())
        .map(|m| {
            let t =
                (courses.get(&m.tutor)).and_then(|c| c.tracks.iter().find(|t| t.title == m.track));
            let mut v =
                json!({"id": m.tutor, "who": name(&m.tutor), "track": m.track, "due": m.due});
            if let Some(t) = t {
                v["next"] = json!(next_text(t).unwrap_or_else(|| t.status_text.clone()));
                v["n"] = json!(passed(t));
                v["frac"] = json!(frac(t));
            }
            v
        })
        .collect();
    json!({
        "mine": mine, "drafts": r.drafts_line(),
        "colleges": colleges, "tutors": tutors, "first": first,
    })
}

/// 想學的：`[{"topic","said","status","tone","links":[{"kind","ref","label"}]}]`；App 裡開不了的連結不給
fn needs(r: &Roster, l: &[Item<Need>]) -> Vec<Value> {
    (l.iter())
        .map(|n| {
            let links: Vec<Value> = (n.data.links.iter())
                .filter_map(|l| {
                    let label = match l.kind.as_str() {
                        "course" => r.tutors.get(&l.at)?.topic.clone(),
                        _ => l.label()?,
                    };
                    Some(json!({"kind": l.kind, "ref": l.at, "label": label}))
                })
                .collect();
            // 他自己說的那句優先，沒有才寫目的
            let said = (n.quote.as_ref().filter(|q| !q.is_empty()))
                .map_or(n.data.purpose.clone(), |q| format!("「{q}」"));
            let tone = match n.status() {
                "完成" => "ok",
                "進行中" => "accent",
                _ => "line",
            };
            json!({"topic": n.data.topic, "said": said, "status": n.status(), "tone": tone, "links": links})
        })
        .collect()
}

/// 討論結論：`[{"id","topic","meta","text","more":[[字, 顏色]]}]`；more 是點開才寫的
fn talks(l: &[Item<Talk>]) -> Vec<Value> {
    (l.iter())
        .map(|k| {
            let d = &k.data;
            let meta = [Some(d.date.clone()).filter(|s| !s.is_empty()), k.checked()];
            let meta: Vec<_> = meta.into_iter().flatten().collect();
            let views = (d.dissent.iter()).map(|x| {
                (
                    format!("{}有不同意見：{}", role_name(&x.role), x.view),
                    "warn",
                )
            });
            let open = (d.open.iter()).map(|x| (format!("還沒有答案：{x}"), "muted"));
            json!({
                "id": k.id, "topic": d.topic, "meta": meta.join(" · "), "text": d.conclusion,
                "more": views.chain(open).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// 一章現在怎樣的小圓點
fn state_tone(s: ChapterState) -> &'static str {
    match s {
        ChapterState::Done => "ok",
        ChapterState::Open => "accent",
        ChapterState::Waiting => "line",
    }
}

/// 攤開一節底下的（同電腦版 section_more）：
/// `{"thin":{line,needs,start:{id,label,said},refill:{label,said}},"rebuild":{held}|{label,help,ask},"stuck":{id,head,tried,help,keys:[[動作,字]]},"gap":{head,book,text,altsHead,alts}}`；
/// 沒有的是 null。said 是送成之後那一句（後端沒回時用它）
fn section_more(s: &SectionRow, g: Option<&Gaps>) -> (bool, Value) {
    // 缺口帳是老師上次核對時記的：已經有教材的節不再列書
    let lack = matches!(s.seg, Seg::None | Seg::Book | Seg::Unlinked);
    let gap = g.and_then(|g| g.book_for(&s.key)).filter(|_| lack);
    let stuck = g.and_then(|g| g.stuck_for(&s.key));
    let thin = s.thin.as_ref().map(|t| {
        json!({
            "line": t.line, "needs": t.needs,
            "start": t.start.as_ref().map(|(id, label, said)| json!({"id": id, "label": label, "said": said})),
            "refill": t.refill.as_ref().map(|(label, said)| json!({"label": label, "said": said})),
        })
    });
    let rebuild = s.rebuild.map(|r| match r {
        Rebuild::Held => json!({"held": REBUILD_HELD}),
        Rebuild::Go { started, .. } => {
            json!({"label": REBUILD_LABEL, "help": r.help(), "ask": started.then_some(REBUILD_ASK)})
        }
    });
    let stuck = stuck.map(|x| {
        let keys = [
            Resolve::Own,
            Resolve::Book(String::new(), String::new()),
            Resolve::Drop,
        ]
        .map(|r| [r.name(), r.label()]);
        json!({
            "id": x.id, "head": STUCK_HEAD, "help": STUCK_HELP, "keys": keys,
            "tried": (!x.tried.is_empty()).then(|| format!("試過：{}", x.tried.join("、"))),
        })
    });
    let gap = gap.map(|b| {
        json!({
            "head": b.head(), "book": b.book.as_ref().map(book_json), "text": b.text(),
            "altsHead": ALTS_HEAD, "alts": b.alts.iter().map(book_json).collect::<Vec<_>>(),
        })
    });
    let open = s.opens() || gap.is_some() || stuck.is_some();
    (
        open,
        json!({"thin": thin, "rebuild": rebuild, "stuck": stuck, "gap": gap}),
    )
}

/// 點開一章攤開的說明：`{"place","title","intro","focus","sections":[{key,text,tone,say,next,pick,open,more,wait:{to,key,name}}],"before":[{to,name,tone,why}],"after":[…]}`；
/// open＝點得開（能選來上，或底下有 more 的東西）
fn card(d: &Detail, g: Option<&Gaps>) -> Value {
    let near = |l: &[Near]| -> Vec<Value> {
        (l.iter())
            .map(|n| json!({"to": n.node, "name": n.name, "tone": state_tone(n.state), "why": n.why.as_deref().unwrap_or(n.state.label())}))
            .collect()
    };
    let sections: Vec<Value> = (d.sections.iter())
        .map(|s| {
            let wait = (s.wait.as_ref()).map(|(to, key, name)| json!({"to": to, "key": key, "name": format!("要先上：{name}")}));
            let (open, more) = section_more(s, g);
            json!({"key": s.key, "text": s.text, "tone": seg_tone(s.seg), "say": s.label(), "next": s.next, "pick": s.pick, "open": open, "more": more, "wait": wait})
        })
        .collect();
    json!({
        "place": d.place, "title": d.title, "intro": d.intro, "sections": sections, "focus": FOCUS_HINT,
        "before": near(&d.before), "after": near(&d.after),
    })
}

/// 地圖上面缺口那一塊（同電腦版 gaps_view）：`{"line","hint","week","approve":{label,help,ids},"droppedHead","dropped":[{id,text}],"restore"}`；
/// line 是 null＝沒有缺口了，只剩拿掉的節；ids 是書單 id，逗號分開，按了原樣送回 classroomSend
fn gaps_json(g: &Gaps) -> Value {
    let (ids, covers) = g.library();
    let approve = (!ids.is_empty()).then(|| {
        let ids: Vec<_> = ids.iter().map(i64::to_string).collect();
        json!({"label": tutor_books::approve_label(ids.len()), "help": tutor_books::approve_help(covers), "ids": ids.join(",")})
    });
    json!({
        "line": g.summary_line(), "hint": GAP_HINT, "week": g.week_line(), "approve": approve,
        "droppedHead": tutor_books::dropped_head(g.dropped.len()), "restore": Resolve::Restore.label(),
        "dropped": g.dropped.iter().map(|d| json!({"id": d.id, "text": d.text()})).collect::<Vec<_>>(),
    })
}

fn draft_key(k: DraftKey) -> &'static str {
    match k {
        DraftKey::First => "first",
        DraftKey::Resume => "resume",
        DraftKey::Redo => "redo",
    }
}

/// 一位老師的課綱：現行的 [`map`]（沒有就 `{"note"}`）；有排好的草稿再加 `"draft":{"id","head","ask","notes":[字],"map"}`，id 是 null 的不能核可。
/// 再加排課綱那一列 `"bar":{"text","keys":[[first|resume|redo,字]],"resume":接著排帶的意見,"hint","max","send"}`，有缺口再加 `"gaps":`[`gaps_json`]
fn syllabus(s: &Syllabus, g: Option<&Gaps>, width: f32) -> Value {
    let mut v = match s.current() {
        Some(a) => map(a, g, width),
        None => json!({"note": s.empty_text()}),
    };
    if let Some(d) = s.draft_shown() {
        v["draft"] = json!({
            "id": d.approvable(), "head": d.headline(), "ask": approve_warning(s.current().is_some()),
            "notes": d.remarks().collect::<Vec<_>>(), "map": map(&d.outline, None, width),
        });
    }
    let keys: Vec<_> = s
        .draft_keys()
        .into_iter()
        .map(|k| [draft_key(k), k.label()])
        .collect();
    v["bar"] = json!({
        "text": s.draft_text(), "keys": keys, "resume": s.resume_note(),
        "hint": NOTE_HINT, "max": NOTE_MAX, "send": REDO_SEND,
    });
    if let Some(g) = g.filter(|g| g.shown()) {
        v["gaps"] = gaps_json(g);
    }
    // 老師的說明（為什麼先學、章介紹）寫到哪：`{"lines":[字],"ask":鈕上的字或 null,"what":why|guide}`，what 照原樣送 classroomSend
    if let Some(w) = s.teacher_words() {
        v["teacher"] = json!({"lines": w.lines, "ask": w.ask.map(|_| WRITE_LABEL), "what": w.ask.map(Write::name)});
    }
    // 已經列在節底下的書：底部書單不再列一次
    if let (Some(g), Some(a)) = (g, s.current()) {
        v["listed"] = json!(g.listed(&a.lacking()));
    }
    v
}

/// 課程地圖照 width（dp）排好：`{"w","h","nodeW","nodeH","labelW","rows":[…],"edges":[…],"nodes":[…],"legend":[[字,顏色]],"picks":[[從這裡往下,按鈕,說明]]}`；
/// 一條線是 `[4 點, 跨線, 從哪一格, 到哪一格, 點開才畫]`（說明攤開時 Kotlin 照兩頭的排往下推）
fn map(a: &Active, g: Option<&Gaps>, width: f32) -> Value {
    let m = map_of(&a.tracks, width);
    let rows: Vec<Value> = (m.rows.iter())
        .map(|r| {
            let t = &a.tracks[r.track];
            let levels: Vec<_> = (r.levels.iter().zip(&t.levels))
                .map(|((x, y), l)| (x, y - 13., &l.name))
                .collect();
            json!({"y": r.y, "h": r.h, "labelY": r.y + PAD_Y + LEVEL_H + 6., "title": t.title, "levels": levels})
        })
        .collect();
    let nodes: Vec<Value> = (m.nodes.iter().enumerate())
        .map(|(i, n)| {
            let c = &a.tracks[n.track].levels[n.level].chapters[n.chapter];
            let segs = a.segs(c);
            let state = chapter_state(&segs);
            let here = (a.target.as_ref()).is_some_and(|k| c.sections.iter().any(|s| s.key == *k));
            json!({
                "x": n.x, "y": n.y, "row": n.track, "text": format!("{} {}", n.no, c.title),
                "done": state == ChapterState::Done, "wait": state == ChapterState::Waiting,
                "say": format!("{}，{}{}", c.title, state.label(), if here { "，下一堂在這章" } else { "" }),
                "here": here, "segs": segs.iter().map(|s| seg_tone(*s)).collect::<Vec<_>>(),
                "card": a.detail(&m, i).map(|d| card(&d, g)),
            })
        })
        .collect();
    // 平常不畫的（同一條線緊接的前後章）點開才畫
    let hidden = (1..m.nodes.len()).filter_map(|i| {
        let mut l = m.links(i).into_iter();
        l.find(|e| (e.from, e.to) == (i - 1, i) && !m.edges.contains(e))
    });
    let edges: Vec<_> = (m.edges.iter().map(|e| (*e, false)))
        .chain(hidden.map(|e| (e, true)))
        .map(|(e, h)| (m.edge_curve(&e), e.cross, e.from, e.to, h))
        .collect();
    let n = Seg::counts(
        (m.nodes.iter())
            .flat_map(|n| a.segs(&a.tracks[n.track].levels[n.level].chapters[n.chapter])),
    );
    let legend = Seg::ALL.map(|s| {
        (
            s.label(),
            seg_tone(s),
            n[Seg::ALL.iter().position(|k| *k == s).unwrap_or(5)],
        )
    });
    json!({
        "w": m.w, "h": m.h, "nodeW": m.node_w, "nodeH": NODE_H, "labelW": LABEL_W,
        "rows": rows, "nodes": nodes, "edges": edges, "legend": legend, "picks": PICKS,
    })
}

/// tutor 是 null：整頁（名冊、課程、進行中三支一起拿；想學的、討論結論、建議的書另外由 [`extras`] 補，不擋整頁）；
/// 不然是那位老師的課程地圖
pub fn classroom(tutor: Option<&str>, width: f32) -> Value {
    match api() {
        Ok(a) => classroom_of(&a, tutor, width),
        Err(e) => err(e),
    }
}

pub(crate) fn classroom_of(a: &Client, tutor: Option<&str>, width: f32) -> Value {
    let got: Result<Value, ApiError> = (|| match tutor {
        // 缺口帳拿不到就不畫那幾塊，地圖照樣出來
        Some(t) => {
            let mut v = syllabus(&a.tutor_syllabus(t)?, a.tutor_gaps(t).ok().as_ref(), width);
            // 遊戲老師：地圖下面多隊伍、收集兩塊（classroomGame 拿）
            v["game"] = json!(t == game::TUTOR);
            Ok(v)
        }
        None => std::thread::scope(|s| {
            let c = s.spawn(|| a.tutor_courses());
            let m = s.spawn(|| a.tutor_courses_mine());
            let r = a.tutor_roster();
            let (c, m) = (
                c.join().expect("拿課程的執行緒"),
                m.join().expect("拿進行中的執行緒"),
            );
            Ok(page(&r?, &c?, &m?))
        }),
    })();
    got.unwrap_or_else(err)
}

/// 整頁出來之後才補的三塊：[`needs`]、[`talks`]、[`suggest`]。拿不到的那塊不放（畫面留著原本的）。
/// 建議的書那支連每位老師的最新一堂一起回，又大又慢：跟整頁一起等的話，手機會一直停在「讀取中」（#910）
pub fn extras() -> Value {
    let Ok(a) = api() else { return json!({}) };
    let (r, n, k, b) = std::thread::scope(|s| {
        let n = s.spawn(|| a.needs());
        let k = s.spawn(|| a.talks());
        let b = s.spawn(|| a.suggested_books());
        (a.tutor_roster(), n.join(), k.join(), b.join())
    });
    let mut v = json!({});
    let Ok(r) = r else { return v };
    if let Ok(Ok(n)) = n {
        v["needs"] = json!(needs(&r, &n));
    }
    if let Ok(Ok(k)) = k {
        v["talks"] = json!(talks(&k));
    }
    if let Ok(Ok(b)) = b {
        v["suggest"] = suggest(&r, &b);
    }
    v
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomExtras<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(extras())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroom<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    width: jfloat,
) -> jstring {
    call(env, |env| {
        let t = opt_string(env, &tutor)?;
        Ok(text(classroom(t.as_deref(), width)))
    })
}

/// 選一節來上（寫進帳號、排備課），再重拿整頁：`{"said", "page"}`。重拿失敗時 page 是錯誤，但課已經選好了
fn pick(tutor: &str, key: &str, from_here: bool) -> Value {
    if let Err(e) = api().and_then(|a| a.pick_section(tutor, key, from_here)) {
        return match e {
            ApiError::Unauthorized => api_err(e),
            e => fail(pick_failure(&e)),
        };
    }
    let page = classroom(None, 0.);
    let waiting = page["tutors"][tutor]["wait"].is_string();
    json!({"said": picked_text(from_here, waiting), "page": page})
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomPick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    key: JString<'l>,
    from_here: jboolean,
) -> jstring {
    call(env, |env| {
        let (t, k) = (string(env, &tutor)?, string(env, &key)?);
        Ok(text(pick(&t, &k, from_here != 0)))
    })
}

/// 站長核可他看的那一份草稿，再重拿整頁：`{"said","ok","page"}`；地圖由 Kotlin 再拿一次
fn approve(tutor: &str, draft: i64) -> Value {
    match api().and_then(|a| a.approve_syllabus(tutor, draft)) {
        Ok(r) => json!({"said": r.said, "ok": r.ok, "page": classroom(None, 0.)}),
        Err(e) => api_err(e),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomApprove<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    draft: jlong,
) -> jstring {
    call(env, |env| {
        let t = string(env, &tutor)?;
        Ok(text(approve(&t, draft)))
    })
}

/// 「全部核可」的名單：`{"list":[{tutor,name,id,note}],"ask"}`；id 是 null 的不能核可，note 寫原因
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomDrafts<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| {
        let got = api().and_then(|a| a.pending_drafts());
        Ok(text(got.map_or_else(
            err,
            |l| json!({"list": l, "ask": APPROVE_ALL_ASK}),
        )))
    })
}

/// 老師建議、還沒找檔的書：`{"head","hint","list":[Suggested＋who]}`；不到兩本是 null
fn suggest(r: &Roster, l: &[Suggested]) -> Value {
    let Some(head) = tutor_books::suggested_line(l) else {
        return Value::Null;
    };
    let who = |b: &Suggested| (r.tutors.get(&b.tutor)).map_or(b.tutor.clone(), |t| t.topic.clone());
    let list: Vec<_> = (l.iter())
        .map(|b| json!({"id": b.id, "tutor": b.tutor, "title": b.title, "who": who(b)}))
        .collect();
    json!({"head": head, "hint": SEARCH_ALL_HINT, "list": list})
}

/// 一本一本開始找檔（list 是 suggest 給的），再重拿整頁：`{"lines":[[字, 顏色]],"page"}`
fn search_all(list: &str) -> Value {
    let Ok(l) = serde_json::from_str::<Vec<Suggested>>(list) else {
        return fail("名單讀不懂，請重新整理再按一次");
    };
    match api() {
        Ok(a) => json!({"lines": tones(a.search_all(&l)), "page": classroom(None, 0.)}),
        Err(e) => api_err(e),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomSearchAll<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    list: JString<'l>,
) -> jstring {
    call(env, |env| {
        let l = string(env, &list)?;
        Ok(text(search_all(&l)))
    })
}

/// 送完的每一行配顏色
fn tones(l: Vec<(String, bool)>) -> Vec<(String, &'static str)> {
    (l.into_iter())
        .map(|(s, ok)| (s, if ok { "ok" } else { "warn" }))
        .collect()
}

/// 一科一科核可（list 是 classroomDrafts 給的、站長沒取消的那幾列），再重拿整頁：`{"lines":[[字, 顏色]],"page"}`
fn approve_all(list: &str) -> Value {
    let Ok(l) = serde_json::from_str::<Vec<Pending>>(list) else {
        return fail("名單讀不懂，請再按一次「全部核可」");
    };
    match api().and_then(|a| a.approve_all(&l)) {
        Ok(got) => json!({"lines": tones(sent_lines(&got)), "page": classroom(None, 0.)}),
        Err(e) => api_err(e),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomApproveAll<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    list: JString<'l>,
) -> jstring {
    call(env, |env| {
        let l = string(env, &list)?;
        Ok(text(approve_all(&l)))
    })
}

/// 教室裡其他會寫進帳號的鈕（同電腦版 class_send）：`{"said"}`（null＝用鈕自己帶的那一句），沒成功 `{"error"}`。
/// what：draft（text＝意見，可空）、refill、rebuild（key＝節；waiting＝老師停著）、start（id＝整理那一件）、
/// own、drop、restore、book（id＝缺口單；text、author＝書名作者）、approve（text＝書單 id，逗號分開）、
/// why、guide（請老師寫為什麼先學、章介紹）
fn send(
    tutor: &str,
    what: &str,
    key: &str,
    id: i64,
    text: &str,
    author: &str,
    waiting: bool,
) -> Value {
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let resolve =
        |r: Resolve| (a.resolve_gap(tutor, id, &r)).map(|_| Some(r.done_text().to_owned()));
    let got = match what {
        "draft" => (a.draft_syllabus(tutor, draft_note(text).as_deref()))
            .map(|resumed| Some(drafted_text(resumed).to_owned())),
        "refill" => a.refill_section(tutor, key).map(|_| None),
        "rebuild" => (a.rebuild_section(tutor, key)).map(|_| Some(rebuilt_text(waiting))),
        "start" => a.answer_suggestion(id, true).map(|_| None),
        "own" => resolve(Resolve::Own),
        "drop" => resolve(Resolve::Drop),
        "restore" => resolve(Resolve::Restore),
        "book" => match tutor_books::resolve_words(text, author) {
            Some(r) => resolve(r),
            None => return fail("書名不能空白"),
        },
        "why" | "guide" => {
            let w = if what == "why" {
                Write::Why
            } else {
                Write::Guide
            };
            (a.ask_teacher_write(tutor, w)).map(|q| Some(written_text(q).to_owned()))
        }
        "approve" => {
            let ids: Vec<i64> = text
                .split(',')
                .filter_map(|x| x.trim().parse().ok())
                .collect();
            (a.approve_gap_books(tutor, &ids)).map(|n| Some(tutor_books::approved_text(n)))
        }
        _ => return fail(format!("不認得的動作：{what}")),
    };
    match got {
        // 送成了：整頁（主題線的進度）也重拿；拿不到 page 是錯誤，Kotlin 留著舊的
        Ok(said) => json!({"said": said, "page": classroom(None, 0.)}),
        Err(ApiError::Unauthorized) => api_err(ApiError::Unauthorized),
        Err(e) => fail(sent_failure(&e)),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomSend<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    what: JString<'l>,
    key: JString<'l>,
    id: jlong,
    text_: JString<'l>,
    author: JString<'l>,
    waiting: jboolean,
) -> jstring {
    call(env, |env| {
        let (t, w, k) = (
            string(env, &tutor)?,
            string(env, &what)?,
            string(env, &key)?,
        );
        let (x, au) = (string(env, &text_)?, string(env, &author)?);
        Ok(text(send(&t, &w, &k, id, &x, &au, waiting != 0)))
    })
}

/// 一次跳級小考：`{"id","text","wait":還在出題,"phase","questions":[{"q","choices","answer","picked","verdict","ok"}],
/// "start":[建議從哪一節的 key, 鈕上的字] 或 null,"submit","again","jump"}`
fn test_json(t: &Test) -> Value {
    let qs: Vec<Value> = (t.questions.iter().enumerate())
        .map(|(i, q)| {
            let sec = (q.section.as_ref()).map_or(String::new(), |s| format!("（{}）", s.name()));
            json!({
                "q": format!("{}. {}{sec}", i + 1, q.q), "choices": q.choices, "answer": q.answer,
                "picked": q.picked, "verdict": q.verdict(), "ok": q.answer == q.picked,
            })
        })
        .collect();
    let start = (t.result.as_ref().and_then(|r| r.start.as_ref()))
        .map(|s| (s.key.clone(), format!("從 {} 開始", s.name())));
    json!({
        "id": t.id, "text": t.text(), "wait": t.waiting(), "phase": t.phase, "questions": qs,
        "poll_max": skip_test::POLL_MAX, "poll_stopped": skip_test::POLL_STOPPED,
        "start": start, "submit": SUBMIT_LABEL, "again": "再考一次", "jump": JUMP_LABEL,
    })
}

/// 跳級小考（同電腦版 from_here、skip_send）。what：
/// plan（key＝按「從這一節開始往下」的那一節）：會跳 2 節以上又考得到 → `{"plan":那一句,"test","jump"}`；
/// 不用考、問不到 → 直接照 [`pick`] 跳，回的一樣是 `{"said","page"}`；
/// start（key）、poll（id）、submit（id、picks＝每題選第幾個，逗號分開）→ [`test_json`]，交完卷（done）再加重拿的整頁 page
fn skip(tutor: &str, what: &str, key: &str, id: i64, picks: &str) -> Value {
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let got = match what {
        "plan" => {
            return match a.skip_plan(tutor, key) {
                Ok(p) if p.offer => {
                    json!({"plan": p.text(), "test": TEST_LABEL, "jump": JUMP_LABEL})
                }
                Err(ApiError::Unauthorized) => api_err(ApiError::Unauthorized),
                _ => pick(tutor, key, true),
            }
        }
        "start" => (a.start_skip_test(tutor, key)).and_then(|id| a.settle_skip_test(tutor, id)),
        "poll" => a.settle_skip_test(tutor, id),
        "submit" => {
            let p: Vec<usize> = (picks.split(',').filter_map(|x| x.trim().parse().ok())).collect();
            a.submit_skip_test(tutor, id, &p)
        }
        _ => return fail(format!("不認得的動作：{what}")),
    };
    match got {
        Ok(t) => {
            let mut v = test_json(&t);
            // 過關的節要變色：主題線和地圖重拿
            if t.phase == "done" {
                v["page"] = classroom(None, 0.);
            }
            v
        }
        Err(ApiError::Unauthorized) => api_err(ApiError::Unauthorized),
        Err(e) => fail(skip_test::failure(&e)),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomSkip<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    what: JString<'l>,
    key: JString<'l>,
    id: jlong,
    picks: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (t, w, k) = (
            string(env, &tutor)?,
            string(env, &what)?,
            string(env, &key)?,
        );
        let p = string(env, &picks)?;
        Ok(text(skip(&t, &w, &k, id, &p)))
    })
}

/// 遊戲老師的隊伍、收集（同電腦版 game_view）：`{"ready","note":表還沒好那一句,"head","help","save","noSub",
/// "rows":畫面上那四列 [{who,job,sub}],"who":[[每列可以選的人]],"ok":有人能存,"jobs":[名字],
/// "boss":照這四列算 {"head","weak":[[弱點,打得到]],"fix":[字]} 或 {"note"},
/// "items":[{"name","info","has","near"}],"collected":[名字],"near":一開始只看這附近,"nearLabel","collect","empty":[這附近沒有,全部沒有],
/// "data":後端那份原樣（改列時帶回 classroomGameRows）}`
fn game_json(d: &GameData, rows: &[Member]) -> Value {
    let party = game::party(rows);
    let boss = match d.boss(&party) {
        Ok(b) => json!({"head": b.head, "weak": b.weak, "fix": b.fix}),
        Err(w) => json!({"note": w}),
    };
    let near: Vec<&str> = (d.shown_items(true).iter())
        .map(|i| i.name.as_str())
        .collect();
    let items: Vec<Value> = (d.items.iter())
        .map(|i| json!({"name": i.name, "info": i.info(), "has": d.has(&i.name), "near": near.contains(&i.name.as_str())}))
        .collect();
    let who: Vec<_> = (0..rows.len()).map(|i| d.who_options(rows, i)).collect();
    json!({
        "ready": d.ready(), "note": d.not_ready_text(), "head": game::PARTY_HEAD, "help": game::PARTY_HELP,
        "save": game::SAVE_LABEL, "noSub": game::NO_SUB, "rows": rows, "who": who, "ok": !party.is_empty(), "jobs": d.job_names(), "data": d,
        "boss": boss, "items": items, "collected": d.progress.collected, "near": d.near_default(),
        "nearLabel": game::NEAR_LABEL, "collect": d.collect_head(),
        "empty": [GameData::empty_items_text(true), GameData::empty_items_text(false)],
    })
}

/// 兩個都 null：拿遊戲資料；party（四列的 JSON）或 collected（名字的 JSON 陣列）給了就先存那個再重拿，
/// 存了隊伍再加 `"said"`。沒成 `{"error"}`
fn game_page(party: Option<&str>, collected: Option<&str>) -> Value {
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    if party.is_some() || collected.is_some() {
        let p = match party.map(serde_json::from_str::<Vec<Member>>).transpose() {
            Ok(p) => p.map(|r| game::party(&r)),
            Err(_) => return fail("隊伍的格式不對"),
        };
        let c = match collected
            .map(serde_json::from_str::<Vec<String>>)
            .transpose()
        {
            Ok(c) => c,
            Err(_) => return fail("收集的格式不對"),
        };
        match a.save_game(game::GAME, p.as_deref(), c.as_deref()) {
            Err(ApiError::Unauthorized) => return api_err(ApiError::Unauthorized),
            Err(e) => return fail(sent_failure(&e)),
            Ok(_) => {}
        }
    }
    match a.tutor_game(game::GAME) {
        Ok(d) => {
            let mut v = game_json(&d, &d.rows());
            if party.is_some() {
                v["said"] = json!(game::SAVED);
            }
            v
        }
        Err(e) => err(e),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomGame<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    party: JString<'l>,
    collected: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (p, c) = (opt_string(env, &party)?, opt_string(env, &collected)?);
        Ok(text(game_page(p.as_deref(), c.as_deref())))
    })
}

/// 改了一列（不連網，UI 執行緒可叫）：data 是 game_json 的 data，rows 是畫面上那四列；
/// who 不是 null 就把第 i 列換成這個人（還沒選主職業就帶他的起始職業）。回重算的 [`game_json`]
fn game_rows(data: &str, rows: &str, i: i32, who: Option<&str>) -> Value {
    let (Ok(d), Ok(mut r)) = (
        serde_json::from_str::<GameData>(data),
        serde_json::from_str::<Vec<Member>>(rows),
    ) else {
        return fail("隊伍的格式不對");
    };
    if let (Some(w), Some(m)) = (who, usize::try_from(i).ok().and_then(|i| r.get_mut(i))) {
        d.set_who(m, w.to_owned());
    }
    game_json(&d, &r)
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomGameRows<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    data: JString<'l>,
    rows: JString<'l>,
    i: jint,
    who: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (d, r) = (string(env, &data)?, string(env, &rows)?);
        let w = opt_string(env, &who)?;
        Ok(text(game_rows(&d, &r, i, w.as_deref())))
    })
}

fn tone_name(t: Tone) -> &'static str {
    match t {
        Tone::Todo | Tone::Bad => "warn",
        Tone::Busy => "accent",
        Tone::Ok => "muted",
        Tone::Hold => "fg",
    }
}

/// 一本：`{id,title,meta,exact,reason,lines,tone,blocked,cands:[{title,detail,why}],open,keys:[{act,label,quiet}]}`；
/// open＝檔一直攤開（等挑檔），不然要按 act 是 "pick" 的那顆才攤開
fn book_json(b: &Book) -> Value {
    let cands: Vec<Value> = (0..b.candidates.len())
        .filter_map(|i| {
            let (title, detail) = b.candidate_text(i)?;
            Some(json!({"title": title, "detail": detail, "why": b.candidates[i].why}))
        })
        .collect();
    let keys: Vec<Value> = (b.keys().iter())
        .map(|k| json!({"act": k.act.map_or("pick", Act::name), "label": k.label, "quiet": k.quiet()}))
        .collect();
    let by = [b.author.clone().unwrap_or_default(), b.meta()];
    json!({
        "id": b.id, "title": b.title, "meta": by.iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · "),
        "exact": b.exact_line(), "reason": b.reason, "lines": b.lines(), "tone": tone_name(b.tone()),
        "blocked": b.blocked, "cands": cands, "open": b.candidates_always(), "keys": keys,
        // 找不到檔：可以改書名、作者再找（預先填原本的）
        "words": (b.stage == Stage::Empty).then(|| json!({"title": b.title, "author": b.author.clone().unwrap_or_default()})),
    })
}

/// 一位老師的書單：`{"sub","subTone","active":[book_json],"recent":[字],"skipped":[{id,text}],"skippedHead","unskip","busy":{動作:送出中那一句}}`；
/// 什麼都沒有是 `{}`（不畫這一段）
fn books_json(s: &Books) -> Value {
    if s.is_empty() {
        return json!({});
    }
    let busy: serde_json::Map<String, Value> = [
        Act::Approve,
        Act::Skip,
        Act::Unskip,
        Act::Search,
        Act::Choose(0),
        Act::Retry,
    ]
    .map(|a| (a.name().to_owned(), json!(a.busy_text())))
    .into_iter()
    .collect();
    let sub = s.summary();
    json!({
        "sub": sub.as_ref().map(|x| &x.0), "subTone": if sub.is_some_and(|x| x.1) { "warn" } else { "muted" },
        "active": s.active().map(book_json).collect::<Vec<_>>(),
        "recent": s.recent().map(Book::text).collect::<Vec<_>>(),
        "skipped": s.skipped.iter().map(|k| json!({"id": k.id, "text": k.text()})).collect::<Vec<_>>(),
        "skippedHead": s.skipped_head(), "unskip": UNSKIP_LABEL, "busy": busy,
    })
}

/// 那位老師想加的書：`{"books": books_json}`
fn tutor_books(tutor: &str) -> Value {
    match api().and_then(|a| a.tutor_books(tutor)) {
        Ok(s) => json!({"books": books_json(&s)}),
        Err(e) => err(e),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomBooks<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
) -> jstring {
    call(env, |env| {
        let t = string(env, &tutor)?;
        Ok(text(tutor_books(&t)))
    })
}

/// 對一本書送一個動作，再重拿書單：`{"books"}`，沒成功多 `"error"`（原因）。書的動作被擋不登出（後端還不收這把金鑰時也一樣）
/// words：改了書名、作者再找（只配 search）
fn book(tutor: &str, id: i64, act: &str, index: usize, words: Option<(String, String)>) -> Value {
    let Some(act) = Act::parse(act, index) else {
        return fail(format!("不認得的動作：{act}"));
    };
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let mut v = json!({});
    let sent = match &words {
        Some((t, au)) => a.book_search(id, t, au),
        None => a.book_act(id, act),
    };
    if let Err(e) = sent {
        v["error"] = json!(book_failure(act, &e));
    }
    // 重拿不到就留著畫面上那份
    if let Ok(s) = a.tutor_books(tutor) {
        v["books"] = books_json(&s);
    }
    v
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomBook<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    id: jlong,
    act: JString<'l>,
    index: jint,
) -> jstring {
    call(env, |env| {
        let (t, a) = (string(env, &tutor)?, string(env, &act)?);
        Ok(text(book(&t, id, &a, index.max(0) as usize, None)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_classroomBookSearch<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    id: jlong,
    title: JString<'l>,
    author: JString<'l>,
) -> jstring {
    call(env, |env| {
        let t = string(env, &tutor)?;
        let w = tutor_books::search_words(&string(env, &title)?, &string(env, &author)?);
        Ok(text(match w {
            Some(w) => book(&t, id, "search", 0, Some(w)),
            None => fail("書名不能空白"),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 整頁_第一位是進行中的_沒課綱的標出來_空句子不畫() {
        let r = serde_json::from_value(json!({
            "tutors": {"ko": {"topic": "韓文", "emoji": "🇰🇷"}, "en": {"topic": "英文"}},
            "colleges": [{"id": "l", "name": "語言", "order": ["en", "ko", "沒這位"]}]
        }))
        .unwrap();
        let c = serde_json::from_value(json!({"ko": {"tracks": [{
            "title": "發音", "passed": 1, "total": 4, "status_text": "可以上課", "needs_text": "",
            "next": {"key": "a", "title": "母音", "no": "1.2"}, "at": "二",
            "chapters": [{"title": "一", "n": 2, "done": 2}, {"title": "二", "n": 2, "done": 1}, {"title": "三", "n": 0, "done": 0}]
        }]}}))
        .unwrap();
        let p = page(&r, &c, &[]);
        assert_eq!(p["first"], "ko"); // 沒有進行中的：第一位有課的，不是排第一的英文
        let t = &p["colleges"][0]["tutors"];
        assert_eq!((&t[0]["has"], &t[1]["has"]), (&json!(false), &json!(true)));
        assert_eq!(t.as_array().unwrap().len(), 2);
        let k = &p["tutors"]["ko"]["tracks"][0];
        assert_eq!(
            k["lines"],
            json!([["可以上課", "fg"], ["下一節：1.2 母音", "fg"]])
        );
        let m = [serde_json::from_value(json!({"tutor": "en", "track": "x"})).unwrap()];
        let p = page(&r, &c, &m);
        assert_eq!(
            (&p["first"], &p["mine"][0]["n"]),
            (&json!("en"), &json!(null))
        );
        let m =
            [serde_json::from_value(json!({"tutor": "ko", "track": "發音", "due": 3})).unwrap()];
        let k = &page(&r, &c, &m)["mine"][0];
        assert_eq!(
            (&k["next"], &k["n"], &k["frac"]),
            (
                &json!("下一節：1.2 母音"),
                &json!("過關 1／4 節"),
                &json!(0.25)
            )
        );
    }

    #[test]
    fn 想學的和討論_開不了的連結不給_老師寫科目() {
        let r =
            serde_json::from_value(json!({"tutors": {"ko": {"topic": "韓文"}}, "colleges": []}))
                .unwrap();
        let n: Vec<Item<Need>> = serde_json::from_value(json!([{
            "id": 1, "status": "進行中", "quote": "我想學韓文",
            "data": {"topic": "韓文點餐", "purpose": "去首爾", "links": [
                {"kind": "course", "ref": "ko"}, {"kind": "course", "ref": "沒這位"},
                {"kind": "book", "ref": "9"}, {"kind": "wiki", "ref": "語言/韓文"}]}}]))
        .unwrap();
        let n = &needs(&r, &n)[0];
        assert_eq!(
            (&n["said"], &n["tone"]),
            (&json!("「我想學韓文」"), &json!("accent"))
        );
        assert_eq!(
            n["links"],
            json!([{"kind": "course", "ref": "ko", "label": "韓文"}, {"kind": "wiki", "ref": "語言/韓文", "label": "韓文"}])
        );
        let k: Vec<Item<Talk>> = serde_json::from_value(json!([{
            "id": 5, "check": "role", "verified_by": "teacher-fin",
            "data": {"topic": "毛利率", "conclusion": "先看價格", "date": "2026-12-17",
                "dissent": [{"role": "fact-checker", "view": "樣本太少"}], "open": ["匯率"]}}]))
        .unwrap();
        let k = &talks(&k)[0];
        assert_eq!(k["meta"], "2026-12-17 · 老師核過（自報）");
        assert_eq!(
            k["more"],
            json!([
                ["查核員有不同意見：樣本太少", "warn"],
                ["還沒有答案：匯率", "muted"]
            ])
        );
    }

    #[test]
    fn 地圖_下一堂那章標出來_沒課綱寫原因() {
        let s = serde_json::from_value(
            json!({"active": {"target": "b", "tracks": [{"title": "發音", "levels": [
            {"name": "入門", "chapters": [
                {"title": "一", "sections": [{"key": "a", "title": "a", "pages": ["p"]}]},
                {"title": "二", "sections": [{"key": "b", "title": "b"}]}]}]}]}}),
        )
        .unwrap();
        let m = syllabus(&s, None, 400.);
        assert_eq!(m["nodes"][0]["here"], false);
        assert_eq!(m["nodes"][1]["here"], true);
        assert_eq!(m["nodes"][0]["segs"], json!(["accent"]));
        assert_eq!(m["nodes"][1]["say"], "二，教材還沒到，下一堂在這章");
        assert_eq!(m["rows"][0]["levels"][0][2], "入門");
        // 緊接的兩章平常不畫線，點開才畫，只給一次
        let e = m["edges"].as_array().unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(
            e[0].as_array().unwrap()[1..],
            json!([false, 0, 1, true]).as_array().unwrap()[..]
        );
        let c = &m["nodes"][0]["card"];
        assert_eq!(
            (&c["after"][0]["to"], &c["after"][0]["name"]),
            (&json!(1), &json!("發音 · 二"))
        );
        let none = |v| syllabus(&serde_json::from_value(v).unwrap(), None, 400.)["note"].clone();
        assert_eq!(none(json!({})), "還沒有核可的課綱");
        assert_eq!(
            none(json!({"building": true, "draft": {"progress": "排到第 2 條線"}})),
            "排到第 2 條線"
        );
        // 還沒有現行的也看得到草稿；檢查沒過的沒有 id，畫面就不給核可
        let of = |status: &str| {
            let v = json!({"draft": {"id": 7, "status": status, "problems": ["缺一頁"], "outline":
                {"tracks": [{"title": "發音", "levels": [{"name": "入門", "chapters": [{"title": "一"}]}]}]}}});
            syllabus(&serde_json::from_value(v).unwrap(), None, 400.)
        };
        let m = of("ready");
        assert_eq!(
            (&m["note"], &m["draft"]["id"]),
            (&json!("還沒有核可的課綱"), &json!(7))
        );
        assert_eq!(m["draft"]["map"]["nodes"].as_array().unwrap().len(), 1);
        let m = of("needs_redo");
        assert_eq!(
            (&m["draft"]["id"], &m["draft"]["notes"]),
            (&json!(null), &json!(["缺一頁"]))
        );
    }

    #[test]
    fn 排課綱那一列_缺口_節底下的鈕() {
        let s: Syllabus = serde_json::from_value(json!({"active": {"tracks": [{"title": "法式", "levels": [
            {"name": "入門", "chapters": [{"title": "醬汁", "sections": [
                {"key": "a", "title": "白醬", "pages": ["p"]}, {"key": "b", "title": "荷蘭醬"}]}]}]}]},
            "draft": {"status": "stopped", "note": "多一點"}}))
        .unwrap();
        let g: Gaps = serde_json::from_value(json!({"sections": {"gap": 1}, "summary": {"gap": 1},
            "stuck": [{"id": 9, "section": "b", "no": "1.2", "title": "荷蘭醬", "track": "法式"}],
            "dropped": [{"id": 3, "section": "x", "no": "2.1", "title": "x", "track": "法式"}]}))
        .unwrap();
        let v = syllabus(&s, Some(&g), 400.);
        assert_eq!(
            v["bar"]["keys"],
            json!([["resume", "接著排"], ["redo", "請老師重排…"]])
        );
        assert_eq!(v["bar"]["resume"], "多一點");
        assert_eq!(v["gaps"]["line"], "1 節還沒有教材");
        assert_eq!(v["gaps"]["dropped"][0]["id"], 3);
        let sec = &v["nodes"][0]["card"]["sections"];
        // 找不到教材的那一節點得開，底下是三選一；有教材的那一節沒東西
        assert_eq!(
            (&sec[1]["open"], &sec[1]["more"]["stuck"]["id"]),
            (&json!(true), &json!(9))
        );
        assert_eq!(
            sec[1]["more"]["stuck"]["keys"][1],
            json!(["book", "我指定一本書"])
        );
        assert_eq!(
            sec[0]["more"],
            json!({"thin": null, "rebuild": null, "stuck": null, "gap": null})
        );
    }

    #[test]
    fn 書單_給_kotlin_的樣子() {
        let s = Books::from_class(
            &json!({
            "books": [{"id": 3, "tutor": "cook", "title": "第三冊", "stage":"done", "todo":false},
                      {"id": 1, "tutor": "cook", "title": "OFC", "author": "McGee", "kind": "new", "stage": "failed", "todo": true,
                        "shelf_matches":[{"document_id":42,"title":"OFC 第二版","stage":"done"}],
                        "candidates": [{"title": "a", "format": "pdf", "source":"zlib"}], "chosen": 0, "error": "逾時"}],
            "skipped_books": [{"id": 2, "tutor": "cook", "title": "b", "kind": "new"}]}),
            "cook",
        );
        let v = books_json(&s);
        let b = &v["active"][0];
        assert_eq!(
            (&b["meta"], &b["tone"], &b["open"]),
            (
                &json!("McGee · 有同名館藏 · Z-Library"),
                &json!("warn"),
                &json!(false)
            )
        );
        assert_eq!(
            b["keys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k["act"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["retry", "pick", "skip"]
        );
        assert_eq!(b["lines"][0], "下載失敗：逾時");
        assert_eq!(b["lines"][2], "《OFC 第二版》 · 館藏 42 · 已進 Wiki");
        assert_eq!(b["cands"].as_array().unwrap().len(), 1);
        assert_eq!(b["cands"][0]["detail"], "Z-Library · PDF · 上次試的");
        assert_eq!(
            (&v["skipped"][0]["id"], &v["busy"]["choose"]),
            (&json!(2), &json!("送出下載中…"))
        );
        assert_eq!(v["recent"][0], "第三冊 · 整理完成 · 已進 wiki");
        assert_eq!(books_json(&Books::default()), json!({}));
    }

    #[test]
    fn 跳級小考和遊戲_給_kotlin_的樣子() {
        let r = |no: &str| json!({"key": format!("k{no}"), "no": no, "title": "節"});
        let t: Test = serde_json::from_value(json!({
            "id": 7, "phase": "done", "tested": [r("1-1")],
            "questions": [{"section": r("1-1"), "q": "鹽何時下？", "choices": ["先", "後"], "answer": 1, "picked": 0, "why": "會出水"}],
            "result": {"passed": [], "failed": [r("1-1")], "start": r("1-1")}}))
        .unwrap();
        let v = test_json(&t);
        assert_eq!(v["questions"][0]["q"], "1. 鹽何時下？（1-1 節）");
        assert_eq!(v["questions"][0]["verdict"], "錯，正解是「後」：會出水");
        assert_eq!(
            (&v["wait"], &v["start"]),
            (&json!(false), &json!(["k1-1", "從 1-1 節 開始"]))
        );

        let d: GameData = serde_json::from_value(json!({
            "chars": [{"name": "歐休特", "job": "學者"}, {"name": "卡斯提", "job": "劍士"}],
            "jobs": [{"name": "學者", "weapons": ["杖"], "elements": ["火"]}, {"name": "劍士", "weapons": ["劍"]}],
            "bosses": [{"name": "白狼", "section": "雪原", "weak": ["劍", "火"]}],
            "items": [{"name": "火焰石", "section": "雪原"}, {"name": "銀劍", "section": "第二章"}],
            "progress": {"party": [{"who": "歐休特", "job": "學者"}], "collected": ["銀劍"]},
            "here": ["雪原"]}))
        .unwrap();
        let g = game_json(&d, &d.rows());
        assert_eq!(g["rows"].as_array().unwrap().len(), game::PARTY);
        assert_eq!(
            (&g["who"][0], &g["who"][1], &g["ok"]),
            (
                &json!(["歐休特", "卡斯提"]),
                &json!(["卡斯提"]),
                &json!(true)
            )
        );
        assert_eq!(g["boss"]["weak"], json!([["劍", false], ["火", true]]));
        assert_eq!(
            (&g["items"][0]["near"], &g["items"][1]["has"], &g["collect"]),
            (&json!(true), &json!(true), &json!("收集 1／2"))
        );
        // 改第 2 列：換人帶起始職業，頭目照沒存的四列重算（劍打得到了）
        let v = game_rows(
            &g["data"].to_string(),
            &g["rows"].to_string(),
            1,
            Some("卡斯提"),
        );
        assert_eq!(
            (&v["rows"][1]["job"], &v["who"][0]),
            (&json!("劍士"), &json!(["歐休特"]))
        );
        assert_eq!(v["boss"]["weak"], json!([["劍", true], ["火", true]]));
        assert!(game_rows("{", "[]", 0, None)["error"].is_string());
    }
}
