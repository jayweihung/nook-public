//! 晶片頁開著的內容寫成字，跟著一句話送給 Natasha（#838，站長 12/21：「晶片的內容他要能夠看到 不然怎麼討論」）。
//! 波形、電路圖、版圖是 App 這邊解的，本機開的檔後端也讀不到，所以送畫面上這份，不是叫後端照檔名再讀一次。
//! 放不下 [`CHIP_TEXT_MAX`] 就留畫面上那一段附近的，開頭寫明留了哪裡。

use std::ops::Range;

use crate::eda::Example;
use crate::gds::Layout;
use crate::natasha::CHIP_TEXT_MAX;
use crate::sch::SchView;
use crate::wave::{fmt_time, Radix, SigId, Val, Wave};

/// 一條訊號最多寫幾次變化
const EDGES: usize = 40;
/// 最多寫幾條勾著的訊號
const SIGS: usize = 60;
/// 訊號清單、cell 清單這種目錄最多幾個字，留位子給後面的
const LIST_MAX: usize = 6_000;
/// 波形照幾個像素寬去併太密的變化（跟畫面差不多寬，看到的跟他看到的一樣）
const WAVE_PX: u32 = 1_200;

/// 範例說明（「說明」分頁那張卡：在做什麼、看哪裡、名詞）放在內容前面；都沒寫就原樣
pub fn with_note(x: Option<&Example>, text: Option<String>) -> Option<String> {
    let Some(x) = x else { return text };
    let mut out = String::new();
    for (k, v) in [("", &x.story), ("看哪裡：", &x.look_at)] {
        if !v.trim().is_empty() {
            out.push_str(&format!("{k}{}\n", v.trim()));
        }
    }
    for c in &x.concepts {
        out.push_str(&format!("{}：{}\n", c.term, c.text));
    }
    if out.is_empty() {
        return text;
    }
    Some(format!(
        "這個設計的說明：\n{out}\n{}",
        text.unwrap_or_default()
    ))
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

/// 原始碼：每行標行號。`seen` 是畫面上看得到的行（從 0 起），整個檔放不下時從那裡往兩邊留
pub fn source<S: AsRef<str>>(lines: &[S], seen: Option<Range<usize>>) -> String {
    let n = lines.len();
    let seen = seen
        .map(|r| r.start.min(n)..r.end.min(n))
        .filter(|r| !r.is_empty());
    let row = |i: usize| format!("{}: {}\n", i + 1, lines[i].as_ref());
    let cost = |i: usize| row(i).chars().count();
    // 留 200 字給開頭那行
    let mut room = CHIP_TEXT_MAX - 200;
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

/// 波形：有哪些模組和訊號、勾著的訊號在畫面這段時間怎麼變、游標那一刻的值
pub fn wave(
    w: &mut Wave,
    picked: &[SigId],
    radix: &[Radix],
    win: (u64, u64),
    cursor: Option<u64>,
) -> Result<String, String> {
    let scale = w.scale();
    let t = |x: u64| fmt_time(scale, x);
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
    out.push_str("\n檔裡的模組和訊號：");
    let all = w.tree().iter().map(|m| {
        let s: Vec<&str> = m.signals.iter().map(|s| s.name.as_str()).collect();
        format!("{}（{}）", m.path, s.join(" "))
    });
    out.push_str(&list(all, LIST_MAX));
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
        if !push(&mut out, &mut n, &s, CHIP_TEXT_MAX - 100) {
            out.push_str("（後面的訊號放不下）\n");
            return Ok(out);
        }
    }
    if picked.len() > few.len() {
        out.push_str(&format!("（還勾了 {} 條沒列）\n", picked.len() - few.len()));
    }
    Ok(out)
}

/// 電路圖：每個元件的符號、參數、每支腳接到哪個網路。`net` 是點著的網路
pub fn schematic(v: &SchView, net: Option<usize>) -> String {
    let name = |k: usize| (v.nets[k].name.clone()).unwrap_or_else(|| format!("網路{}", k + 1));
    let mut on = std::collections::HashMap::new();
    for (k, n) in v.nets.iter().enumerate() {
        n.pins.iter().for_each(|p| {
            on.insert(*p, k);
        });
    }
    let mut out = format!(
        "電路圖：{} 個元件、{} 個網路\n",
        v.instances.len(),
        v.nets.len()
    );
    if let Some(k) = net.filter(|&k| k < v.nets.len()) {
        out.push_str(&format!("他點著的網路：{}\n", name(k)));
    }
    let mut n = out.chars().count();
    for (i, x) in v.instances.iter().enumerate() {
        let mut s = format!("{} {}", x.name, x.symbol);
        if let Some(l) = &x.label {
            s.push_str(&format!(" 標籤 {l}"));
        }
        for (k, p) in &x.params {
            s.push_str(&format!(" {k}={p}"));
        }
        let pins: Vec<String> = (x.pins.iter().enumerate())
            .map(|(k, p)| match on.get(&(i, k)) {
                Some(&net) => format!("{}→{}", p.name, name(net)),
                None => format!("{} 沒接", p.name),
            })
            .collect();
        if !pins.is_empty() {
            s.push_str(&format!("；腳：{}", pins.join("、")));
        }
        s.push('\n');
        if !push(&mut out, &mut n, &s, CHIP_TEXT_MAX - 100) {
            out.push_str(&format!(
                "（還有 {} 個元件放不下）\n",
                v.instances.len() - i
            ));
            break;
        }
    }
    out
}

/// 版圖：尺寸、用到的結構（標準元件）各幾個、圖層各幾個多邊形、圖上的字。`layer` 給圖層名字
pub fn layout(l: &Layout, layer: impl Fn(i16, i16) -> Option<String>) -> String {
    let mut out = format!("版圖，頂層結構：{}\n", list(l.tops.iter().cloned(), 1_000));
    if let Some(b) = l.bounds() {
        let (w, h) = (b.width() * l.db_in_user, b.height() * l.db_in_user);
        out.push_str(&format!("大小 {w:.3} × {h:.3} {}\n", l.unit()));
    }
    let used = l.used();
    if !used.is_empty() {
        let used = used.into_iter().map(|(n, k)| format!("{n}×{k}"));
        out.push_str(&format!("用到的結構和個數：{}\n", list(used, LIST_MAX)));
    }
    let layers = l.layers().iter().map(|i| {
        let n = layer(i.layer, i.datatype);
        let n = n.unwrap_or_else(|| format!("{}/{}", i.layer, i.datatype));
        format!("{n} {} 個多邊形", i.polygons)
    });
    out.push_str(&format!("圖層：{}\n", list(layers, LIST_MAX)));
    let labels = l.labels();
    if !labels.is_empty() {
        out.push_str(&format!(
            "圖上標的字（接腳、線名）：{}\n",
            list(labels.into_iter(), LIST_MAX)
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
        let s = source(&["module a;", "endmodule"], Some(1..9));
        assert_eq!(
            s,
            "共 2 行，畫面上看到第 2–2 行\n1: module a;\n2: endmodule\n"
        );
        assert_eq!(source(&["x"], None), "共 1 行\n1: x\n");
        assert_eq!(source::<&str>(&[], Some(0..3)), "共 0 行\n");
    }

    #[test]
    fn 原始碼太長_留畫面附近_不超過上限() {
        let lines: Vec<String> = (0..5_000)
            .map(|i| format!("assign w{i} = 中文{i};"))
            .collect();
        let s = source(&lines, Some(3_000..3_040));
        assert!(s.chars().count() <= CHIP_TEXT_MAX);
        assert!(s.starts_with("共 5000 行，畫面上看到第 3001–3040 行；檔太長，下面只有第 "));
        for i in [3_000, 3_039] {
            assert!(s.contains(&format!("\n{}: assign w{i} ", i + 1)));
        }
        assert!(!s.contains("\n1: "));
        // 沒有畫面位置：從頭留；在檔尾：留到最後一行
        assert!(source(&lines, None).contains("\n1: "));
        assert!(source(&lines, Some(4_990..5_000)).contains("\n5000: "));
        // 一行就超過：不送半行，也不會卡住
        assert!(source(&["字".repeat(CHIP_TEXT_MAX)], None).starts_with("共 1 行；"));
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
        let s = wave(&mut w, &ids, &[Radix::Hex, Radix::Dec], (0, 20), Some(6)).unwrap();
        let _ = std::fs::remove_file(&p);
        assert!(s.contains("游標在 6 ns"), "{s}");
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
        let s = schematic(&v, Some(0));
        assert!(s.contains("他點著的網路：VOUT"), "{s}");
        assert!(
            s.contains("R3 res.sym value=10k；腳：P→VOUT、M 沒接"),
            "{s}"
        );
        // 索引過期不會壞
        assert!(!schematic(&v, Some(9)).contains("點著"));
    }

    #[test]
    fn 範例說明放在內容前面_沒寫的原樣() {
        let x: Example = serde_json::from_value(serde_json::json!({
            "story": "像停車場計數", "look_at": " ", "concepts": [{"term": "溢位", "text": "回到 0"}]
        }))
        .unwrap();
        assert_eq!(
            with_note(Some(&x), Some("內容".into())).as_deref(),
            Some("這個設計的說明：\n像停車場計數\n溢位：回到 0\n\n內容")
        );
        assert!(with_note(Some(&x), None).is_some());
        let none = Example::default();
        assert_eq!(
            with_note(Some(&none), Some("內容".into())).as_deref(),
            Some("內容")
        );
        assert_eq!(with_note(None, None), None);
    }
}
