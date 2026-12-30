//! 晶片頁開著的內容寫成字，跟著一句話送給 Natasha（#838，站長 12/21：「晶片的內容他要能夠看到 不然怎麼討論」）。
//! 波形、電路圖、版圖是 App 這邊解的，本機開的檔後端也讀不到，所以送畫面上這份，不是叫後端照檔名再讀一次。
//! 全部加起來放不下 [`CHIP_TEXT_MAX`] 就留畫面上那一段附近的，開頭寫明留了哪裡。

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;

use crate::eda::{log_bad, Compare, Example, LiveLog, Run, Synth, Worker};
use crate::gds::{Layout, LayoutView};
use crate::natasha::CHIP_TEXT_MAX;
use crate::sch::SchView;
use crate::spot::href;
use crate::wave::{exact_time, Radix, SigId, Val, Wave};

/// 一條訊號最多寫幾次變化
const EDGES: usize = 40;
/// 最多寫幾條勾著的訊號
const SIGS: usize = 60;
/// 訊號清單、cell 清單這種目錄最多幾個字，留位子給後面的
const LIST_MAX: usize = 6_000;
/// 波形照幾個像素寬去併太密的變化（跟畫面差不多寬，看到的跟他看到的一樣）
const WAVE_PX: u32 = 1_200;

/// 範例說明最多幾個字、模擬那塊的 log 尾段和前面的錯誤行各幾個字、一行 log 幾個字：
/// 這些放在內容前面不會被截掉，加起來也要留一大半給內容
const NOTE_MAX: usize = 5_000;
const LOG_TAIL: usize = 4_000;
const LOG_BAD: usize = 2_000;
const LOG_LINE: usize = 400;

/// 放在內容前面的：模擬那塊（[`sim`]）、缺的步驟和原因、範例說明（「說明」分頁那張卡：在做什麼、看哪裡、名詞）；
/// 都沒有就只有內容。`body` 拿到的是扣掉前面這些還能寫幾個字，內容照它截（在看的那段才不會從尾巴被切掉）。
/// `can_run` 見 [`crate::eda::Step::missing`]
pub fn with_note(
    x: Option<&Example>,
    can_run: bool,
    sim: Option<String>,
    body: impl FnOnce(usize) -> Option<String>,
) -> Option<String> {
    let mut head = sim.map(|s| s + "\n").unwrap_or_default();
    let mut out = String::new();
    if let Some(x) = x {
        // 清單上的摘要沒有檔，不知道缺哪一步
        let steps = if x.is_summary() {
            vec![]
        } else {
            x.shown_steps()
        };
        let gone: Vec<String> = (steps.iter().filter(|s| s.file.is_none()))
            .map(|s| format!("{}：{}\n", s.label, clip(&s.missing(can_run), 200)))
            .collect();
        if !gone.is_empty() {
            head.push_str(&format!(
                "這個設計還沒有的步驟，和畫面上寫的原因：\n{}\n",
                gone.concat()
            ));
        }
        for (s, n) in steps.iter().filter_map(|s| Some((s, s.note.as_deref()?))) {
            head.push_str(&format!("{}：{}\n", s.label, clip(n, 200)));
        }
        for (k, v) in [("", &x.story), ("看哪裡：", &x.look_at)] {
            if !v.trim().is_empty() {
                out.push_str(&format!("{k}{}\n", v.trim()));
            }
        }
        for c in &x.concepts {
            out.push_str(&format!("{}：{}\n", c.term, c.text));
        }
    }
    if !out.is_empty() {
        head.push_str(&format!("這個設計的說明：\n{}\n", clip(&out, NOTE_MAX)));
    }
    let text = body(CHIP_TEXT_MAX.saturating_sub(head.chars().count()));
    if head.is_empty() {
        return text;
    }
    Some(head + &text.unwrap_or_default())
}

/// 選了設計、還沒開檔：檔名欄那個（後端必填）他沒打開，寫明白，再列它有哪些檔
pub fn unopened(files: impl ExactSizeIterator<Item = String>) -> String {
    let mut out =
        "他在晶片頁選了這個設計，還沒打開任何檔（檔名欄只是填它的第一個檔，畫面上沒有內容）\n"
            .to_string();
    if files.len() > 0 {
        out.push_str(&format!("它的檔：{}\n", list(files, LIST_MAX)));
    }
    out
}

/// 晶片頁左欄模擬那塊現在寫的（只有電腦版有）
#[derive(Default)]
pub struct Sim<'a> {
    pub design: &'a str,
    pub worker: Option<&'a Worker>,
    /// 按了送出、還沒回
    pub starting: bool,
    /// 讀不到、送不出去、打不開這類寫在畫面上的話
    pub notes: Vec<&'a str>,
    /// 列出來的那幾筆，新的在前
    pub runs: &'a [Run],
    pub log: Option<Console<'a>>,
}

/// 展開的主控台
pub struct Console<'a> {
    /// 哪一筆 run
    pub id: &'a str,
    pub log: &'a LiveLog,
    /// 讀不到 log 的原因
    pub err: Option<&'a str>,
    /// Yosys 的元件統計
    pub synth: Option<&'a Synth>,
    /// SystemC 和 Verilog 比出來的
    pub compare: Option<&'a Compare>,
}

/// 模擬、合成跑到哪、成不成功、展開的 log 和合成統計；畫面上什麼都還沒有是 None
pub fn sim(s: &Sim) -> Option<String> {
    if s.runs.is_empty() && s.notes.is_empty() && !s.starting {
        return None;
    }
    let mut out = String::from("畫面左欄的模擬和合成");
    if !s.design.is_empty() {
        out.push_str(&format!("（設計 {}）", clip(s.design, 100)));
    }
    out.push('\n');
    if let Some(w) = s.worker {
        out.push_str(&format!("{}\n", clip(&w.text(), 200)));
    }
    if s.starting {
        out.push_str("正在送出一筆，還沒回\n");
    }
    for n in &s.notes {
        out.push_str(&format!("畫面上的訊息：{}\n", clip(n, LOG_LINE)));
    }
    if s.runs.is_empty() {
        return Some(out);
    }
    // 主控台開著、那一筆也列在畫面上才算看得到
    let log = (s.log.as_ref()).and_then(|c| Some((c, s.runs.iter().find(|r| r.id == c.id)?)));
    let runs = s.runs.iter().map(|r| {
        let shut = r.broken() && log.is_none_or(|(c, _)| c.id != r.id);
        let tip = if shut {
            "（log 沒展開，沒帶到）"
        } else {
            ""
        };
        format!("{}{tip}", clip(&r.line(), 200))
    });
    out.push_str(&format!("最近幾筆，新的在前：{}\n", list(runs, 1_000)));
    if let Some((c, r)) = log {
        out.push_str(&format!("展開的是這一筆：{}\n", clip(&r.line(), 200)));
        if let Some(y) = c.synth {
            let kinds = (y.kinds().into_iter())
                .map(|(code, text, n)| format!("×{n} {text} {code}").replace("  ", " "));
            out.push_str(&format!(
                "合成結果，{}：{}\n",
                clip(&y.summary(), 200),
                list(kinds.collect::<Vec<_>>().into_iter(), 1_000)
            ));
        }
        if let Some(v) = c.compare {
            out.push_str(&format!(
                "{} 和 {} 跑同一組輸入比對，{}\n",
                clip(&v.left, 40),
                clip(&v.right, 40),
                clip(&v.summary(), 300)
            ));
            // 對不上的先給，再照時間
            let mut rows: Vec<_> = v.rows.iter().collect();
            rows.sort_by_key(|r| r.bad.is_empty());
            let rows = rows.into_iter().map(|r| {
                let cells =
                    (v.head().into_iter().zip(v.cells(r)))
                        .enumerate()
                        .map(|(i, (h, (x, _)))| match i {
                            0 => format!("{x} {h}"),
                            _ => format!("{h}={x}"),
                        });
                clip(&cells.collect::<Vec<_>>().join(" "), LOG_LINE).into_owned()
            });
            out.push_str(&format!("對照表：{}\n", list(rows, 1_500)));
        }
        if let Some(e) = c.err {
            out.push_str(&format!("{}\n", clip(e, LOG_LINE)));
        }
        if !c.log.text.trim().is_empty() {
            out.push_str(&log_part(&c.log.text));
        } else if c.err.is_none() {
            out.push_str(match c.log.len {
                None => "log 還在讀\n",
                Some(_) if r.active() => "log 還沒有輸出\n",
                Some(_) => "沒有 log\n",
            });
        }
    }
    Some(out)
}

/// log 的最後一段；更前面的錯誤行另外列（帶第幾行），不會因為後面還有一大串就看不到
fn log_part(text: &str) -> String {
    let all: Vec<&str> = text.trim_end().lines().collect();
    let line = |i: usize| clip(all[i], LOG_LINE);
    let (mut from, mut room) = (all.len(), LOG_TAIL);
    while from > 0 {
        let Some(r) = room.checked_sub(line(from - 1).chars().count() + 1) else {
            break;
        };
        (room, from) = (r, from - 1);
    }
    let mut out = String::new();
    let bad: Vec<usize> = (0..from).filter(|&i| log_bad(all[i])).collect();
    if !bad.is_empty() {
        out.push_str("log 前面的錯誤行：\n");
        let mut n = 0;
        for (k, &i) in bad.iter().enumerate() {
            if !push(
                &mut out,
                &mut n,
                &format!("第 {} 行 {}\n", i + 1, line(i)),
                LOG_BAD,
            ) {
                out.push_str(&format!("（還有 {} 行錯誤沒列）\n", bad.len() - k));
                break;
            }
        }
    }
    out.push_str(&match from {
        0 => format!("log（{} 行）：\n", all.len()),
        _ => format!(
            "log 的最後 {} 行（共 {} 行）：\n",
            all.len() - from,
            all.len()
        ),
    });
    (from..all.len()).for_each(|i| {
        out.push_str(&line(i));
        out.push('\n');
    });
    out
}

/// 太長就留前面，最後一個字換成「…」
fn clip(s: &str, max: usize) -> Cow<'_, str> {
    if s.chars().nth(max).is_none() {
        return Cow::Borrowed(s);
    }
    Cow::Owned(s.chars().take(max - 1).chain(['…']).collect())
}

/// 接上去；放不下就不接、回 false
fn push(out: &mut String, n: &mut usize, s: &str, max: usize) -> bool {
    let k = s.chars().count();
    if *n + k > max {
        return false;
    }
    out.push_str(s);
    *n += k;
    true
}

/// 一串項目用「、」接起來，放不下就寫還有幾個
fn list(items: impl ExactSizeIterator<Item = String>, max: usize) -> String {
    let (mut out, mut n, total) = (String::new(), 0, items.len());
    for (i, s) in items.enumerate() {
        let s = if i == 0 { s } else { format!("、{s}") };
        if !push(&mut out, &mut n, &s, max) {
            out.push_str(&format!("…還有 {} 個", total - i));
            break;
        }
    }
    out
}

/// 原始碼：每行標行號。`seen` 是畫面上看得到的行（從 0 起），整個檔放不下 `max` 字時從那裡往兩邊留
pub fn source<S: AsRef<str>>(lines: &[S], seen: Option<Range<usize>>, max: usize) -> String {
    let n = lines.len();
    let seen = seen
        .map(|r| r.start.min(n)..r.end.min(n))
        .filter(|r| !r.is_empty());
    let row = |i: usize| format!("{}: {}\n", i + 1, lines[i].as_ref());
    let cost = |i: usize| row(i).chars().count();
    // 留 200 字給開頭那行
    let mut room = max.saturating_sub(200);
    let mid = seen.as_ref().map_or(0, |r| (r.start + r.end) / 2);
    let (mut lo, mut hi) = (mid, mid);
    loop {
        let mut grew = false;
        for down in [true, false] {
            let i = match down {
                true if hi < n => hi,
                false if lo > 0 => lo - 1,
                _ => continue,
            };
            if let Some(r) = room.checked_sub(cost(i)) {
                room = r;
                grew = true;
                if down {
                    hi += 1;
                } else {
                    lo -= 1;
                }
            }
        }
        if !grew {
            break;
        }
    }
    let mut out = format!("共 {n} 行");
    if let Some(r) = seen {
        out.push_str(&format!("，畫面上看到第 {}–{} 行", r.start + 1, r.end));
    }
    if lo > 0 || hi < n {
        out.push_str(&format!("；檔太長，下面只有第 {}–{hi} 行", lo + 1));
    }
    out.push('\n');
    (lo..hi).for_each(|i| out.push_str(&row(i)));
    out
}

/// 波形（`place` 是設計名、檔名，寫連結用）：有哪些模組和訊號、勾著的訊號在畫面這段時間怎麼變、游標那一刻的值；
/// `cursor2` 是量時間差的第二條游標
pub fn wave(
    w: &mut Wave,
    place: (&str, &str),
    picked: &[SigId],
    radix: &[Radix],
    win: (u64, u64),
    (cursor, cursor2): (Option<u64>, Option<u64>),
    max: usize,
) -> Result<String, String> {
    let scale = w.scale();
    let t = |x: u64| exact_time(scale, x);
    let (a, b) = w.range();
    let mut out = format!(
        "波形整個檔 {}–{}，畫面上是 {}–{}",
        t(a),
        t(b),
        t(win.0),
        t(win.1)
    );
    if let Some(c) = cursor {
        out.push_str(&format!("，游標在 {}", t(c)));
    }
    if let Some(c2) = cursor2 {
        out.push_str(&format!("，第二條游標在 {}", t(c2)));
        if let Some(c) = cursor {
            out.push_str(&format!("，兩條差 {}", t(c.abs_diff(c2))));
        }
    }
    // 寫法跟著內容送：舊版的 App 認不得這種連結，不會收到
    let sig = (w.tree().iter())
        .find_map(|m| Some(format!("{}.{}", m.path, m.signals.first()?.name)))
        .unwrap_or_default();
    let at = t(cursor.unwrap_or(a));
    out.push_str(&format!(
        "\n講到哪一刻、哪條訊號就附連結讓他點過去看，寫成 [{at}](chip:{}/{}#t={}&s={})：\
         t 是時間（照這裡寫的），s 是訊號（模組.訊號），可以只寫一樣",
        href(place.0),
        href(place.1),
        at.replace(' ', ""),
        href(&sig),
    ));
    out.push_str("\n檔裡的模組和訊號：");
    let all = w.tree().iter().map(|m| {
        let s: Vec<&str> = m.signals.iter().map(|s| s.name.as_str()).collect();
        format!("{}（{}）", m.path, s.join(" "))
    });
    out.push_str(&list(all, LIST_MAX.min(max / 4)));
    out.push_str("\n畫面上勾著的訊號在這段時間的值：\n");
    let few = &picked[..picked.len().min(SIGS)];
    let v = w.view(few, radix, win, WAVE_PX, cursor)?;
    let mut n = out.chars().count();
    for (k, r) in v.rows.iter().enumerate() {
        let mut s = format!("{}（{} 位元", r.name, r.width);
        if r.width > 1 {
            let rx = radix.get(k).copied().unwrap_or_default();
            s.push_str(&format!("，{}", rx.label()));
        }
        s.push('）');
        if let Some(x) = &r.value {
            s.push_str(&format!("游標值 {x}；"));
        }
        let segs: Vec<String> = (r.segs.iter().take(EDGES))
            .map(|g| match &g.v {
                Val::Dense => format!("{}–{} 變化太密", t(g.t0), t(g.t1)),
                x => format!("{} {}", t(g.t0), x.text()),
            })
            .collect();
        s.push_str(&segs.join("、"));
        if r.segs.len() > EDGES {
            s.push_str(&format!("…後面還有 {} 段", r.segs.len() - EDGES));
        }
        s.push('\n');
        if !push(&mut out, &mut n, &s, max.saturating_sub(100)) {
            out.push_str("（後面的訊號放不下）\n");
            return Ok(out);
        }
    }
    if picked.len() > few.len() {
        out.push_str(&format!("（還勾了 {} 條沒列）\n", picked.len() - few.len()));
    }
    Ok(out)
}

/// 電路圖：每個元件的符號、參數、每支腳接到哪個網路。`net`、`pick` 是點著的網路、元件。
/// 網表裡好幾個元件都叫「正反器」，所以點著的那個連接線整行再寫一次
pub fn schematic(v: &SchView, net: Option<usize>, pick: Option<usize>, max: usize) -> String {
    let name = |k: usize| (v.nets[k].name.clone()).unwrap_or_else(|| format!("網路{}", k + 1));
    let mut on = std::collections::HashMap::new();
    for (k, n) in v.nets.iter().enumerate() {
        n.pins.iter().for_each(|p| {
            on.insert(*p, k);
        });
    }
    // 標題框畫面上不畫，不要跟她說有
    let shown: Vec<usize> = (0..v.instances.len())
        .filter(|&i| !crate::sch::is_title(&v.instances[i].symbol))
        .collect();
    let mut out = format!("電路圖：{} 個元件、{} 個網路\n", v.parts(), v.nets.len());
    if !v.notes.is_empty() {
        let notes = v.notes.iter().map(|s| format!("「{s}」"));
        out.push_str(&format!("圖上寫的字：{}\n", list(notes, LIST_MAX)));
    }
    if !v.defaults.is_empty() {
        let d = v.defaults.iter().map(|(k, p)| format!("{k}={p}"));
        out.push_str(&format!("參數沒另外給時用：{}\n", list(d, LIST_MAX)));
    }
    if let Some(k) = net.filter(|&k| k < v.nets.len()) {
        out.push_str(&format!("他點著的網路：{}\n", name(k)));
    }
    let line = |i: usize| {
        let x = &v.instances[i];
        let mut s = format!("{} {}", x.name, x.symbol);
        if let Some(l) = &x.label {
            s.push_str(&format!(" 標籤 {l}"));
        }
        for (k, p) in &x.params {
            s.push_str(&format!(" {k}={p}"));
        }
        let pins: Vec<String> = (x.pins.iter().enumerate())
            .map(|(k, p)| match on.get(&(i, k)) {
                Some(&net) => match &p.note {
                    Some(b) => format!("{}→{} 的 {b}", p.name, name(net)),
                    None => format!("{}→{}", p.name, name(net)),
                },
                None => match &p.note {
                    Some(v) => format!("{} 固定接 {v}", p.name),
                    None => format!("{} 沒接", p.name),
                },
            })
            .collect();
        if !pins.is_empty() {
            s.push_str(&format!("；腳：{}", pins.join("、")));
        }
        s.push('\n');
        s
    };
    if let Some(i) = pick.filter(|&i| i < v.instances.len()) {
        // 腳很多的（記憶體）也不能把整份清單擠掉
        let s = line(i);
        let few: String = s.trim_end().chars().take(1_000).collect();
        out.push_str(&format!("他點著的元件：{few}\n"));
    }
    let mut n = out.chars().count();
    for (k, &i) in shown.iter().enumerate() {
        let s = line(i);
        if !push(&mut out, &mut n, &s, max.saturating_sub(100)) {
            out.push_str(&format!("（還有 {} 個元件放不下）\n", shown.len() - k));
            break;
        }
    }
    out
}

/// 版圖：尺寸、用到的結構（標準元件）各幾個、圖層各幾個多邊形、圖上的字。`layer` 給圖層名字，
/// `shown` 是畫面現在畫的那一塊（放大了才寫範圍和裡面標的字）
pub fn layout(
    l: &Layout,
    layer: impl Fn(i16, i16) -> Option<String>,
    shown: Option<&LayoutView>,
    max: usize,
) -> String {
    // 四張清單平分，留 1500 字給頂層名字和其他字
    let part = LIST_MAX.min(max.saturating_sub(1_500) / 4);
    let mut out = format!("版圖，頂層結構：{}\n", list(l.tops.iter().cloned(), 800));
    if let Some(b) = l.bounds() {
        let (w, h) = (b.width() * l.db_in_user, b.height() * l.db_in_user);
        out.push_str(&format!("大小 {w:.3} × {h:.3} {}\n", l.unit()));
        if let Some(v) = shown.filter(|v| {
            let w = v.window;
            w.x0 > b.x0 || w.y0 > b.y0 || w.x1 < b.x1 || w.y1 < b.y1
        }) {
            let (k, w) = (l.db_in_user, v.window);
            out.push_str(&format!(
                "他放大在看的範圍：x {:.3} 到 {:.3}、y {:.3} 到 {:.3} {}；",
                w.x0 * k,
                w.x1 * k,
                w.y0 * k,
                w.y1 * k,
                l.unit()
            ));
            let on: BTreeSet<&str> = v.texts.iter().map(|t| t.text.as_str()).collect();
            out.push_str(&match (on.is_empty(), v.crowded) {
                (false, _) => format!(
                    "這一區裡標的字：{}\n",
                    list(on.into_iter().map(str::to_owned), part)
                ),
                (true, true) => "這一區東西太多，標的字沒畫出來\n".into(),
                (true, false) => "這一區裡沒有標字\n".into(),
            });
        }
    }
    let used = l.used();
    if !used.is_empty() {
        let used = used.into_iter().map(|(n, k)| format!("{n}×{k}"));
        out.push_str(&format!("用到的結構和個數：{}\n", list(used, part)));
    }
    let layers = l.layers().iter().map(|i| {
        let n = layer(i.layer, i.datatype);
        let n = n.unwrap_or_else(|| format!("{}/{}", i.layer, i.datatype));
        format!("{n} {} 個多邊形", i.polygons)
    });
    out.push_str(&format!("圖層：{}\n", list(layers, part)));
    let labels = l.labels();
    if !labels.is_empty() {
        out.push_str(&format!(
            "圖上標的字（接腳、線名）：{}\n",
            list(labels.into_iter(), part)
        ));
    }
    if l.truncated {
        out.push_str("（檔太大，有東西沒讀進來）\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 原始碼標行號_寫畫面上看到哪() {
        let s = source(&["module a;", "endmodule"], Some(1..9), CHIP_TEXT_MAX);
        assert_eq!(
            s,
            "共 2 行，畫面上看到第 2–2 行\n1: module a;\n2: endmodule\n"
        );
        assert_eq!(source(&["x"], None, CHIP_TEXT_MAX), "共 1 行\n1: x\n");
        assert_eq!(source::<&str>(&[], Some(0..3), CHIP_TEXT_MAX), "共 0 行\n");
    }

    #[test]
    fn 原始碼太長_留畫面附近_不超過上限() {
        let lines: Vec<String> = (0..5_000)
            .map(|i| format!("assign w{i} = 中文{i};"))
            .collect();
        let s = source(&lines, Some(3_000..3_040), CHIP_TEXT_MAX);
        assert!(s.chars().count() <= CHIP_TEXT_MAX);
        assert!(s.starts_with("共 5000 行，畫面上看到第 3001–3040 行；檔太長，下面只有第 "));
        for i in [3_000, 3_039] {
            assert!(s.contains(&format!("\n{}: assign w{i} ", i + 1)));
        }
        assert!(!s.contains("\n1: "));
        // 沒有畫面位置：從頭留；在檔尾：留到最後一行
        assert!(source(&lines, None, CHIP_TEXT_MAX).contains("\n1: "));
        assert!(source(&lines, Some(4_990..5_000), CHIP_TEXT_MAX).contains("\n5000: "));
        // 一行就超過：不送半行，也不會卡住
        assert!(source(&["字".repeat(CHIP_TEXT_MAX)], None, CHIP_TEXT_MAX).starts_with("共 1 行；"));
    }

    #[test]
    fn 波形寫訊號_變化_游標值() {
        let p = std::env::temp_dir().join(format!("nook-chiptext-{}.vcd", std::process::id()));
        std::fs::write(
            &p,
            "$timescale 1ns $end\n$scope module top $end\n$var wire 1 ! clk $end\n\
             $var wire 8 \" data [7:0] $end\n$upscope $end\n$enddefinitions $end\n\
             #0\n0!\nb00000011 \"\n#5\n1!\n#10\n0!\nb11111111 \"\n#20\n",
        )
        .unwrap();
        let mut w = Wave::open(&p).unwrap();
        let ids: Vec<SigId> = w.tree()[0].signals.iter().map(|s| s.id).collect();
        let rx = [Radix::Hex, Radix::Dec];
        let mut tell = |c, c2| {
            wave(
                &mut w,
                ("計數器 (4)", "a.vcd"),
                &ids,
                &rx,
                (0, 20),
                (c, c2),
                CHIP_TEXT_MAX,
            )
            .unwrap()
        };
        let s = tell(Some(6), None);
        let two = tell(Some(6), Some(15));
        let one = tell(None, Some(15));
        let _ = std::fs::remove_file(&p);
        // 教她的那個連結：照著點真的回到游標那一刻、那條訊號
        let link = s
            .split("](")
            .nth(1)
            .and_then(|x| x.split(')').next())
            .unwrap();
        let Some(crate::spot::Spot::Chip { design, file, at }) = crate::spot::parse(link) else {
            panic!("{link}");
        };
        assert_eq!((design.as_str(), file.as_str()), ("計數器 (4)", "a.vcd"));
        let Some(crate::spot::InChip::Wave(at)) = at else {
            panic!("{link}");
        };
        let got = at.find(w.tree(), w.scale(), w.range());
        assert_eq!(got, (Some(6), Some(ids[0]), None));
        assert!(s.contains("，游標在 6 ns\n"), "{s}");
        // 第二條游標和兩條差多久
        assert!(
            two.contains("，游標在 6 ns，第二條游標在 15 ns，兩條差 9 ns\n"),
            "{two}"
        );
        assert!(one.contains("20 ns，第二條游標在 15 ns\n"), "{one}");
        assert!(s.contains("top（clk data"), "{s}");
        assert!(
            s.contains("clk（1 位元）游標值 1；0 ns 0、5 ns 1、10 ns 0"),
            "{s}"
        );
        assert!(s.contains("8 位元，10 進位）游標值 3；"), "{s}");
        assert!(s.contains("10 ns 255"), "{s}");
    }

    #[test]
    fn 電路圖寫元件_參數_接線() {
        const RES: &str = "B 5 -2.5 -32.5 2.5 -27.5 {name=P dir=inout}\n\
                           B 5 -2.5 27.5 2.5 32.5 {name=M dir=inout}\n";
        let v = SchView::parse(
            "N 100 -130 100 -200 {lab=VOUT}\nC {res.sym} 100 -100 0 0 {name=R3 value=10k}\n",
            |n| (n == "res.sym").then(|| RES.to_string()),
        )
        .unwrap();
        let s = schematic(&v, Some(0), None, CHIP_TEXT_MAX);
        assert!(s.contains("他點著的網路：VOUT"), "{s}");
        assert!(
            s.contains("R3 res.sym value=10k；腳：P→VOUT、M 沒接"),
            "{s}"
        );
        // 作者寫在圖上的字、尺寸的預設值都帶；畫面上不畫的標題框、「@name」不帶
        let v2 = SchView::parse(
            "K {type=subcircuit template=\"name=X1 WP=45u\"}\nT {@name} 0 0 0 0 0.2 0.2 {}\n\
             T {R1 量電流用} 0 0 0 0 0.2 0.2 {}\nC {title.sym} 0 0 0 0 {name=l5}\n\
             C {res.sym} 100 -100 0 0 {name=R1 value=10}\n",
            |n| (n == "res.sym").then(|| RES.to_string()),
        )
        .unwrap();
        let s2 = schematic(&v2, None, None, CHIP_TEXT_MAX);
        assert_eq!(
            s2,
            "電路圖：1 個元件、0 個網路\n圖上寫的字：「R1 量電流用」\n\
             參數沒另外給時用：WP=45u\nR1 res.sym value=10；腳：P 沒接、M 沒接\n"
        );
        // 索引過期不會壞
        assert!(!schematic(&v, Some(9), Some(9), CHIP_TEXT_MAX).contains("點著"));
        // 點著元件：那個元件連接線寫在最前面
        assert!(!s.contains("點著的元件"), "{s}");
        let s = schematic(&v, None, Some(0), CHIP_TEXT_MAX);
        assert!(
            s.contains("他點著的元件：R3 res.sym value=10k；腳：P→VOUT、M 沒接\nR3 "),
            "{s}"
        );
        // 替他問的那句：先看線、再看元件，跟下面那行字同一個順序
        let ask = |net, pick| v.ask(net, pick).unwrap_or_default();
        assert!(ask(Some(0), Some(0)).contains("這條線 VOUT："));
        assert!(ask(None, Some(0)).contains("「R3」在這個電路裡"));
        assert_eq!((v.ask(None, None), v.ask(Some(9), Some(9))), (None, None));
    }

    #[test]
    fn 範例說明放在內容前面_沒寫的原樣() {
        let x: Example = serde_json::from_value(serde_json::json!({
            "story": "像停車場計數", "look_at": " ", "concepts": [{"term": "溢位", "text": "回到 0"}]
        }))
        .unwrap();
        assert_eq!(
            with_note(Some(&x), true, None, body).as_deref(),
            Some("這個設計的說明：\n像停車場計數\n溢位：回到 0\n\n內容")
        );
        assert!(with_note(Some(&x), true, None, |_| None).is_some());
        let none = Example::default();
        assert_eq!(
            with_note(Some(&none), true, None, body).as_deref(),
            Some("內容")
        );
        assert_eq!(with_note(None, true, None, |_| None), None);
    }

    fn body(_: usize) -> Option<String> {
        Some("內容".into())
    }

    #[test]
    fn 缺的步驟寫原因_手機叫人去電腦版() {
        let x: Example = serde_json::from_value(serde_json::json!({
            "design": "a", "files": [{"name": "a.v"}],
            "steps": {
                "rtl": {"state": "ok", "files": ["a.v"]},
                "circuit": {"state": "ok", "run": "yosys"},
                "layout": {"state": "skip", "reason": "類比電路不做版圖"}
            }
        }))
        .unwrap();
        assert_eq!(
            with_note(Some(&x), true, None, body).unwrap(),
            "這個設計還沒有的步驟，和畫面上寫的原因：\n\
             波形：按跑模擬產生\n\
             電路圖：還沒有檔，按這一步用 Yosys 合成出來\n版圖：類比電路不做版圖\n\n內容"
        );
        let phone = with_note(Some(&x), false, None, body).unwrap();
        assert!(phone.contains("波形：在電腦版按跑模擬產生\n"), "{phone}");
        assert!(
            phone.contains("電路圖：還沒有檔，按這一步用 Yosys 合成出來\n"),
            "{phone}"
        );
    }

    #[test]
    fn 說明很長_在看的最後幾行也不會被截掉() {
        let x: Example = serde_json::from_value(serde_json::json!({
            "story": "說".repeat(9_000), "files": [{"name": "a.v"}]
        }))
        .unwrap();
        let lines: Vec<String> = (0..5_000).map(|i| format!("assign w{i} = 1;")).collect();
        let s = with_note(Some(&x), true, Some("模擬".into()), |max| {
            Some(source(&lines, Some(4_960..5_000), max))
        })
        .unwrap();
        assert!(s.chars().count() <= CHIP_TEXT_MAX);
        for i in 4_960..5_000 {
            assert!(s.contains(&format!("\n{}: assign w{i} = 1;\n", i + 1)));
        }
        // 別的內容也照剩下的字數截
        let v = SchView::parse(
            &(0..3_000)
                .map(|i| format!("C {{res.sym}} {i} 0 0 0 {{name=R{i} value=10k}}\n"))
                .collect::<String>(),
            |_| None,
        )
        .unwrap();
        assert!(schematic(&v, None, None, 9_000).chars().count() <= 9_000);
    }

    fn run_of(id: &str, flow: &str, status: &str) -> Run {
        Run {
            id: id.into(),
            flow: flow.into(),
            status: status.into(),
            ..Default::default()
        }
    }

    #[test]
    fn 模擬失敗_錯誤行一定在裡面_放最前面不會被截() {
        // 錯誤在很前面，後面接一大串，還有一行特別長
        let mut log = String::from("compiling\nrtl/a.v:12: syntax error\n");
        (0..3_000).for_each(|i| log.push_str(&format!("step {i} ok\n")));
        log.push_str(&"長".repeat(9_000));
        log.push_str("\nvvp: 結束\n");
        let log = LiveLog {
            text: log,
            len: Some(1),
        };
        let runs = [
            run_of("2", "icarus", "failed"),
            run_of("1", "verilator", "failed"),
        ];
        let s = sim(&Sim {
            design: "alu",
            notes: vec!["讀不到設計"],
            runs: &runs,
            log: Some(Console {
                id: "2",
                log: &log,
                err: None,
                synth: None,
                compare: None,
            }),
            ..Default::default()
        })
        .unwrap();
        for want in [
            "（設計 alu）\n畫面上的訊息：讀不到設計\n",
            "：Icarus · 失敗、Verilator · 失敗（log 沒展開，沒帶到）\n",
            "展開的是這一筆：Icarus · 失敗\nlog 前面的錯誤行：\n第 2 行 rtl/a.v:12: syntax error\n",
            "（共 3004 行）：\n",
            "step 2999 ok\n",
            "…\nvvp: 結束\n",
        ] {
            assert!(s.contains(want), "{want}：{s}");
        }
        assert!(!s.contains("step 9 ok"));
        // 前面放得下、後面還留一大半給內容，整份不超過上限
        let all = with_note(None, true, Some(s.clone()), |max| {
            assert!(max > CHIP_TEXT_MAX / 2, "{max}");
            Some("字".repeat(max))
        })
        .unwrap();
        assert!(all.starts_with(&s));
        assert_eq!(all.chars().count(), CHIP_TEXT_MAX);
        // 錯誤多到列不完：先列前面的，寫還有幾行
        let many = "error: x\n".repeat(5_000);
        let s = log_part(&many);
        assert!(s.contains("第 1 行 error: x\n"), "{s}");
        assert!(s.contains("行錯誤沒列）\n"), "{s}");
        assert!(s.chars().count() < LOG_TAIL + LOG_BAD + 200);
    }

    #[test]
    fn 合成統計_還在跑_沒東西() {
        let y: Synth = serde_json::from_value(serde_json::json!({
            "top": "alu", "cells": 5, "wires": 9, "wire_bits": 34, "by_type": {"$add": 1, "$adff": 4, "sub": 2}
        }))
        .unwrap();
        let mut log = LiveLog::default();
        let mut runs = [run_of("1", "yosys", "done")];
        let tell = |runs: &[Run], log: &LiveLog, y| {
            sim(&Sim {
                runs,
                log: Some(Console {
                    id: "1",
                    log,
                    err: None,
                    synth: y,
                    compare: None,
                }),
                ..Default::default()
            })
            .unwrap()
        };
        log.text = "Yosys 0.40\n".into();
        let s = tell(&runs, &log, Some(&y));
        assert!(
            s.contains("合成結果，頂層 alu：5 個元件、9 條線（34 位元）：×4 正反器，非同步重置 $adff、×2 sub、×1 加法器 $add\n"),
            "{s}"
        );
        assert!(s.ends_with("log（1 行）：\nYosys 0.40\n"), "{s}");
        runs[0].status = "running".into();
        log = LiveLog::default();
        assert!(tell(&runs, &log, None).ends_with("log 還在讀\n"));
        log.len = Some(0);
        assert!(tell(&runs, &log, None).ends_with("log 還沒有輸出\n"));
        // 比對兩邊：結論和表都給，對不上的排前面
        let v: Compare = serde_json::from_value(serde_json::json!({
            "ok": false, "left": "SystemC", "right": "Verilog", "unit": "ns", "total": 2, "bad": 1, "first_bad": 10,
            "signals": [{"name": "a"}, {"name": "y"}],
            "rows": [{"t": 5, "left": ["0", "1"], "right": ["0", "1"]},
                     {"t": 10, "left": ["1", "0"], "right": ["1", "1"], "bad": [1]}]
        }))
        .unwrap();
        let s = sim(&Sim {
            runs: &runs,
            log: Some(Console {
                id: "1",
                log: &log,
                err: None,
                synth: None,
                compare: Some(&v),
            }),
            ..Default::default()
        })
        .unwrap();
        assert!(
            s.contains("比對，兩邊不一樣：2 段有 1 段對不上，從 10 ns 的 y 開始\n對照表：10 ns a=1 y=0≠1、5 ns a=0 y=1\n"),
            "{s}"
        );
        // 畫面上沒有模擬的東西就不寫
        assert_eq!(sim(&Sim::default()), None);
        let s = unopened(["a.v".to_string(), "b.gds".into()].into_iter());
        assert!(s.contains("還沒打開任何檔") && s.ends_with("它的檔：a.v、b.gds\n"));
        assert!(!unopened(std::iter::empty()).contains("它的檔"));
    }
}
