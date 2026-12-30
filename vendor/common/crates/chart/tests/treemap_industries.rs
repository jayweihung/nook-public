//! App 產業排行 treemap（示意 13e）：藍色深淺、前 14 大＋「其他」灰格、字放不下就少寫。資料在這裡造，預期值手算。
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;
use common_chart::treemap::{IndustryTile, Treemap, TreemapItem, TreemapStyle};

/// 20 個產業，成交量 20..1；指標＝成交量（第 3 大沒有指標）
fn tiles() -> Vec<IndustryTile> {
    (1..=20)
        .rev()
        .map(|v| IndustryTile {
            name: format!("I{v}"),
            volume: v as f64,
            metric: (v != 18).then_some(v as f64),
        })
        .collect()
}

#[test]
fn top_14_blue_scale_and_other() {
    let t = Treemap::industries(
        true,
        1920.0,
        1080.0,
        &tiles(),
        "ROE",
        "%",
        2,
        Some("ROE 9.1%"),
    );
    assert_eq!(t.items.len(), 15);
    assert_eq!(t.other, Some(14));
    let other = &t.items[14];
    assert_eq!(other.label, "其他 6 個產業");
    assert_eq!(other.value, 21.0);
    assert_eq!(other.text, "ROE 9.1%");
    // 畫面上 13 個有指標：7,8,…,17,19,20 → p5 = 7 + 0.6×1 = 7.6，p95：位置 11.4 → 19 + 0.4×1 = 19.4
    let lg = t.legend.as_ref().unwrap();
    assert_eq!((lg.lo.as_str(), lg.hi.as_str()), ("ROE 7.60%", "19.40%"));
    let by = |name: &str| t.items.iter().find(|i| i.label == name).unwrap();
    assert_eq!(by("I20").color, "#6f93d8", "超過 p95 夾到最藍");
    assert_eq!(by("I7").color, "#222b3a", "低於 p5 夾到最淡");
    assert_eq!(by("I20").text, "ROE 20.00%");
    assert_eq!(by("I18").color, other.color, "沒有指標畫灰");
    assert_eq!(by("I18").text, "");
    // 點「其他」那格回它的索引
    let tile = t.layout().into_iter().find(|x| x.index == 14).unwrap();
    assert_eq!(
        t.hit((tile.x0 + tile.x1) / 2.0, (tile.y0 + tile.y1) / 2.0),
        Some(14)
    );
}

#[test]
fn one_extra_industry_not_merged() {
    let t = Treemap::industries(false, 800.0, 600.0, &tiles()[..15], "EPS", "", 1, None);
    assert_eq!(t.items.len(), 15);
    assert_eq!(t.other, None);
}

#[test]
fn mid_value_is_half_way() {
    let ts: Vec<IndustryTile> = [(3.0, 0.0), (2.0, 10.0), (1.0, 5.0)]
        .map(|(volume, m)| IndustryTile {
            name: format!("{m}"),
            volume,
            metric: Some(m),
        })
        .into();
    // p5 = 0.5、p95 = 9.5，5 在正中間：(0x22+0x6f)/2 = 0x48.5 → 0x49，(0x2b+0x93)/2 = 0x5f，(0x3a+0xd8)/2 = 0x89
    let t = Treemap::industries(true, 400.0, 300.0, &ts, "ROE", "%", 0, None);
    assert_eq!(t.items[2].color, "#495f89");
}

fn texts(t: &Treemap) -> Vec<String> {
    t.render(&FixedWidthMeasurer)
        .into_iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn app(items: &[(&str, f64)]) -> Treemap {
    Treemap {
        width: 400.0,
        height: 200.0,
        items: items
            .iter()
            .map(|&(label, value)| TreemapItem {
                label: label.into(),
                value,
                color: "#222b3a".into(),
                text: "ROE 18.9%".into(),
            })
            .collect(),
        style: TreemapStyle::App,
        legend: None,
        other: None,
    }
}

#[test]
fn narrow_tile_name_only_tiny_tile_nothing() {
    // 名字 2 字 × 6.6 + 左右各 6 = 25.2 放得下；指標 9 字 × 6 + 12 = 66 放不下
    let t = app(&[("大格", 9.0), ("窄窄", 1.0)]);
    let narrow = t.layout().into_iter().find(|x| x.index == 1).unwrap();
    let w = narrow.x1 - narrow.x0;
    assert!(w > 25.2 && w < 66.0, "{w}");
    assert_eq!(texts(&t), ["大格", "ROE 18.9%", "窄窄"]);
    // 2% 的格子連名字都放不下
    assert_eq!(
        texts(&app(&[("大格", 99.0), ("小小", 1.0)])),
        ["大格", "ROE 18.9%"]
    );
}

/// 後端給前 14 大＋合好的其他（screener group_by=industry）：不自己併、不自己加總
#[test]
fn backend_merged_other() {
    use common_chart::treemap::OtherIndustries;
    let top: Vec<IndustryTile> = tiles().into_iter().take(14).collect();
    let other = OtherIndustries {
        count: 37,
        volume: 123.0,
        metric: Some(9.14),
    };
    let t = Treemap::industries_with_other(true, 1920.0, 1080.0, &top, Some(&other), "ROE", "%", 1);
    assert_eq!(t.items.len(), 15);
    assert_eq!(t.other, Some(14));
    let o = &t.items[14];
    assert_eq!(
        (o.label.as_str(), o.value, o.text.as_str()),
        ("其他 37 個產業", 123.0, "ROE 9.1%")
    );
    // 色階、其他格跟 industries 一樣（同一批 14 格）
    let same = Treemap::industries(true, 1920.0, 1080.0, &tiles(), "ROE", "%", 1, None);
    assert_eq!(t.legend, same.legend);
    assert_eq!(o.color, same.items[14].color);
    // 沒有其他：只畫 14 格
    let t = Treemap::industries_with_other(true, 1920.0, 1080.0, &top, None, "ROE", "%", 1);
    assert_eq!((t.items.len(), t.other), (14, None));
}

/// 淺色配色：最淺格、灰格的字是深色（不是固定白字）
#[test]
fn light_palette_pale_cells_get_dark_text() {
    let t = Treemap::industries(false, 1920.0, 1080.0, &tiles(), "ROE", "%", 2, None);
    let pale = t.items.iter().find(|i| i.label == "I7").unwrap();
    let gray = t.items.iter().find(|i| i.label == "I18").unwrap();
    assert_eq!(
        (pale.color.as_str(), gray.color.as_str()),
        ("#dce6f5", "#d4d7dc")
    );
    let prims = t.render(&FixedWidthMeasurer);
    for label in ["I7", "I18"] {
        let color = prims.iter().find_map(|p| match p {
            Prim::Text { text, color, .. } if text == label => Some(color.as_str()),
            _ => None,
        });
        assert_eq!(color, Some("black"), "{label}");
    }
}
