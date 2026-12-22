//! 「這台電腦」的 Wiki 和館藏的本機資料夾不連後端（#921）：公司的頁名、路徑、搜尋的字不能出去。
//! 電腦版編不進 Linux 的測試機，這裡看原始碼；實際送了什麼另外用假後端看。

const LOCAL: &str = include_str!("../../nook-desktop/src/local_wiki.rs");
const ASK: &str = include_str!("../../nook-desktop/src/local_natasha.rs");
const SRC: &str = include_str!("../../nook-desktop/src/local_src.rs");
const PALETTE: &str = include_str!("../../nook-desktop/src/palette.rs");
const MAIN: &str = include_str!("../../nook-desktop/src/main.rs");
const WIKI: &str = include_str!("../../nook-desktop/src/wiki.rs");
const READ: &str = include_str!("../../nook-desktop/src/wiki/read.rs");

/// 從 `fn <name>(` 到那個函式結束
fn body<'a>(src: &'a str, name: &str) -> &'a str {
    let f = &src[src
        .find(&format!("fn {name}("))
        .unwrap_or_else(|| panic!("沒有 {name}"))..];
    &f[..f.find("\n    }\n").unwrap()]
}

#[test]
fn 本機畫面手上沒有連後端的東西() {
    let all = (LOCAL.lines())
        .chain(ASK.lines())
        .chain(SRC.lines())
        .map(str::trim);
    for l in all.filter(|l| !l.starts_with("//")) {
        // 只問「登入了沒」的那句可以
        let l = l.replace("self.api.is_none()", "");
        for bad in [
            "self.api",
            "nook_core::api",
            "Client",
            "Seeing",
            "serde",
            "println!",
            "process::",
            "std::net",
        ] {
            assert!(!l.contains(bad), "本機畫面用了 {bad}：{l}");
        }
    }
    // 外面的連結只有按了「開」才開
    assert_eq!(LOCAL.matches("open_url").count(), 1);
    // 交給系統開的只有 PDF，而且只有這一處
    assert_eq!(LOCAL.matches("open_with_system").count(), 1);
    assert!(body(LOCAL, "open_src").contains("if s.pdf()"));
    assert!(!ASK.contains("open_with_system") && !SRC.contains("open_with_system"));
    assert!(!body(LOCAL, "link").contains("open_url"));
    // 回答裡的連結也走那條；她的回答裡外站的圖不拿
    assert!(!ASK.contains("open_url") && ASK.contains("w.link(&url, cx)"));
    assert!(ASK.contains("imgs: &Default::default()"));
}

/// 公司版不能「仍然要問」：那幾段整段不編進去
#[test]
fn 接著別台還要問的只有一般版有() {
    let src = ASK.replace("\r\n", "\n");
    let gate = "#[cfg(not(nook_public))]\n";
    for l in [
        "    anyway: Option<PathBuf>",
        "            anyway: None",
        "        return self.anyway.is_some()",
        "        if self.linked {",
    ] {
        let at = src.find(l).unwrap_or_else(|| panic!("沒有 {l}"));
        assert!(src[..at].trim_end_matches(' ').ends_with(gate), "{l}");
    }
    assert!(body(ASK, "anyway").contains("#[cfg(nook_public)]\n        return false;"));
    // 寫著那句和設定 anyway 的都在 `if self.linked` 那段裡
    let gated = &src[src.find("        if self.linked {").unwrap()..];
    let gated = &gated[..gated.find("\n        }\n").unwrap()];
    for s in ["家裡的機器看得到這一格的畫面和回答", "me.anyway = "] {
        assert_eq!(src.matches(s).count(), 1);
        assert!(gated.contains(s));
    }
}

#[test]
fn 家裡那邊看不到本機的頁() {
    // 網頁位置給 Natasha 用、閱讀進度、⌘K 的搜尋：切在本機時都不往後端送
    assert!(body(WIKI, "wiki_slug").contains("self.wiki_local()"));
    assert!(body(READ, "wiki_tick").contains("!self.wiki_local()"));
    assert!(PALETTE.contains("!self.on_local()"));
}

#[test]
fn 離開本機就清掉選的字和搜尋() {
    let p = body(LOCAL, "local_moved");
    assert!(p.contains("TextSelection::clear(window, cx)") && p.contains("v.leave()"));
    // 家裡那邊讀選的字（wiki_bar）之前就清
    let (moved, bar) = (
        MAIN.find("self.local_moved(").unwrap(),
        MAIN.find("self.wiki_bar(").unwrap(),
    );
    assert!(moved < bar);
    let l = body(LOCAL, "leave");
    assert!(
        l.contains("self.query = None")
            && l.contains("self.hits = None")
            && l.contains("self.src = None")
    );
    // 開家裡的頁一定切回家裡，不會把家裡的頁疊在本機上
    assert!(body(WIKI, "open_wiki").contains("self.local_off()"));
}

/// 放行只有一條路：使用者在選資料夾的視窗選了它。清單（sources.md）編纂寫得到，不能照清單的路徑放行
#[test]
fn 停用收回_再整理不放行_打開就先擋好() {
    assert_eq!(LOCAL.matches("access::allow(").count(), 1);
    assert!(body(LOCAL, "pick_source").contains("access::allow("));
    let row = body(LOCAL, "source_row");
    // 停用、移除都收回
    assert_eq!(row.matches("access::shut(").count(), 2);
    // 選好、建立（place）和打開記過的（new）都先寫限制
    assert!(body(LOCAL, "guard").contains("access::prepare("));
    for f in ["new", "place"] {
        assert!(body(LOCAL, f).contains(".guard();"), "{f}");
    }
}
