use std::fs;
use std::path::PathBuf;

use nook_local::origin::{Origins, Spot};
use nook_local::sources::{self, Kind, State};
use nook_local::Vault;

/// 每個測試自己的暫存資料夾，用完刪
struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("nook-local-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn put(&self, rel: &str, s: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sample(name: &str) -> (Tmp, Vault) {
    let t = Tmp::new(name);
    t.put("wiki/index.md", "# 公司 Wiki\n\n先看 [[calc]]。\n");
    t.put("wiki/sources.md", "x");
    t.put(
        "wiki/calc/index.md",
        "\u{feff}---\r\ntitle: 計算機總覽\r\ntags: [計算機, \"解析\", 計算機]\r\nsource_refs:\r\n  - path: src/eval.c\r\n    lines: 120-188\r\n    commit: 1a2b3c4\r\n  - README.md\r\nupdated: 2026-01-31\r\n---\r\n\r\n# 計算機總覽\r\n\r\n怎麼算見 [[calc/Eval#步驟|算式]]、[[eval]]、[[沒有這頁]]。\r\n",
    );
    t.put(
        "wiki/calc/eval.md",
        "# 算一條式子\n\n從 `main` 走到 eval_expr。\n\n```\n[[index]]\n```\n",
    );
    t.put("wiki/.obsidian/x.md", "# 不看");
    t.put("wiki/.env", "SECRET=1");
    let v = Vault::open(&t.0.join("wiki")).unwrap();
    (t, v)
}

#[test]
fn 掃頁_標題_連結_反向連結() {
    let (_t, v) = sample("scan");
    let i = v.scan(None);
    let slugs: Vec<&str> = i.pages.keys().map(String::as_str).collect();
    assert_eq!(slugs, ["", "calc", "calc/eval"]);
    let p = v.page(&i, "calc").unwrap();
    assert_eq!(p.title, "計算機總覽");
    assert_eq!(p.front.tags, ["計算機", "解析"]);
    assert_eq!(p.front.updated, "2026-01-31");
    let refs: Vec<String> = p.front.refs.iter().map(|r| r.label()).collect();
    assert_eq!(refs, ["src/eval.c:120-188 @1a2b3c4", "README.md"]);
    assert!(p.markdown.starts_with("怎麼算見"), "{}", p.markdown);
    assert!(!p.markdown.contains('\r'));
    assert_eq!(p.targets["calc/Eval"].as_deref(), Some("calc/eval"));
    assert_eq!(p.targets["eval"].as_deref(), Some("calc/eval"));
    assert_eq!(p.targets["沒有這頁"], None);
    assert_eq!(p.backlinks, [(String::new(), "公司 Wiki".to_owned())]);
    // 程式碼區塊裡的 [[index]] 不算連結
    assert_eq!(v.page(&i, "").unwrap().backlinks, []);
    assert!(v.page(&i, "../x").is_err());
}

#[test]
fn 沒變的頁不重讀_改過的會更新() {
    let (t, v) = sample("again");
    let a = v.scan(None);
    assert_eq!(v.scan(Some(&a)), a);
    t.put("wiki/calc/eval.md", "# 換了一個長一點的標題\n");
    let b = v.scan(Some(&a));
    assert_eq!(b.pages["calc/eval"].title, "換了一個長一點的標題");
    fs::remove_file(t.0.join("wiki/calc/eval.md")).unwrap();
    assert!(!v.scan(Some(&b)).pages.contains_key("calc/eval"));
}

#[test]
fn 同名的頁和資料夾都打得開() {
    let t = Tmp::new("both");
    t.put("a/index.md", "# 夾\n");
    t.put("a.md", "# 頁\n");
    let v = Vault::open(&t.0).unwrap();
    let i = v.scan(None);
    assert_eq!(v.page(&i, "a").unwrap().title, "夾");
    assert_eq!(v.page(&i, "a.md").unwrap().title, "頁");
}

#[test]
fn 搜尋_每個字都要有_標題排前面() {
    let (_t, v) = sample("find");
    let i = v.scan(None);
    let hit = |q: &str| -> Vec<String> { v.search(&i, q).into_iter().map(|f| f.slug).collect() };
    assert_eq!(hit("EVAL_EXPR main"), ["calc/eval"]);
    assert_eq!(hit("算"), ["calc", "calc/eval"]);
    assert!(hit("eval_expr 沒有").is_empty());
    assert!(hit("  ").is_empty());
    // 大小寫轉換會變長的字也不能切壞
    assert!(hit("İ").is_empty());
}

#[test]
fn 讀圖_不能跳出資料夾也不讀隱藏檔() {
    let (t, v) = sample("img");
    t.put("wiki/calc/a.png", "png");
    t.put("out.png", "外面");
    assert_eq!(v.image("calc/a.png").unwrap(), b"png");
    let abs = t.0.join("out.png");
    for bad in [
        "../out.png",
        "calc/../../out.png",
        ".env",
        "",
        abs.to_str().unwrap(),
    ] {
        assert!(v.image(bad).is_err(), "{bad}");
    }
}

#[cfg(unix)]
#[test]
fn 連結不跟出去() {
    use std::os::unix::fs::symlink;
    let (t, v) = sample("link");
    t.put("secret/key.md", "# 外面的\n");
    symlink(t.0.join("secret"), t.0.join("wiki/leak")).unwrap();
    symlink(t.0.join("secret/key.md"), t.0.join("wiki/one.md")).unwrap();
    let i = v.scan(None);
    assert!(i.pages.keys().all(|k| !k.contains("leak") && k != "one"));
    assert!(v.image("leak/key.md").is_err());
    assert!(v.image("one.md").is_err());
}

/// 寫來源清單的暫存檔位置被放了捷徑：換掉它，不寫到捷徑指的檔
#[cfg(unix)]
#[test]
fn 暫存檔是捷徑也不跟() {
    let (t, v) = sample("part");
    t.put("keep.txt", "原本的字");
    t.put("code/calc/a.c", "int a;\n");
    let part = t.0.join("wiki/.sources.md.part");
    std::os::unix::fs::symlink(t.0.join("keep.txt"), &part).unwrap();
    sources::add(&v, Kind::Code, &t.0.join("code/calc"), None).unwrap();
    assert_eq!(
        fs::read_to_string(t.0.join("keep.txt")).unwrap(),
        "原本的字"
    );
    assert_eq!(sources::load(&v).unwrap().len(), 1);
}

#[test]
fn 會同步的資料夾不建() {
    let t = Tmp::new("sync");
    for d in ["OneDrive - 公司/wiki", "Dropbox/wiki", "Mobile Documents/x"] {
        let e = Vault::create(&t.0.join(d)).unwrap_err();
        assert!(e.contains("傳到網路"), "{e}");
        assert!(!t.0.join(d).exists());
    }
    Vault::create(&t.0.join("wiki")).unwrap();
}

#[test]
fn 來源清單_加_停用_移除_別人寫的字留著() {
    let t = Tmp::new("src");
    t.put("code/calc/main.c", "");
    t.put("code/規格/calc/a.pdf", "");
    let v = Vault::create(&t.0.join("wiki")).unwrap();
    assert_eq!(sources::load(&v).unwrap(), []);
    let a = sources::add(&v, Kind::Code, &t.0.join("code/calc"), None).unwrap();
    assert_eq!((a.name.as_str(), a.state), ("calc", State::Waiting));
    let b = sources::add(&v, Kind::Doc, &t.0.join("code/規格/calc"), None).unwrap();
    assert_eq!(b.name, "calc-2");
    let e = sources::add(&v, Kind::Doc, &t.0.join("code/calc"), None).unwrap_err();
    assert!(e.contains("加過了"), "{e}");

    // 編纂改了版本、狀態、備註，又在表的後面寫字
    let p = t.0.join("wiki/sources.md");
    let s = fs::read_to_string(&p).unwrap();
    let s = s.replacen("|  | 等整理 |  |", "| 1a2b3c4 | 整理中 | 已寫 3 頁 |", 1);
    fs::write(
        &p,
        format!("{s}\n備忘：還沒讀 tests/\n").replace('\n', "\r\n"),
    )
    .unwrap();
    let l = sources::load(&v).unwrap();
    assert_eq!(
        (l[0].state, l[0].note.as_str()),
        (State::Running, "已寫 3 頁")
    );

    sources::set_state(&v, "calc", State::Off).unwrap();
    let l = sources::load(&v).unwrap();
    assert_eq!((l[0].state, l[0].rev.as_str()), (State::Off, "1a2b3c4"));
    t.put("code/third/x", "");
    sources::add(&v, Kind::Code, &t.0.join("code/third"), None).unwrap();
    sources::remove(&v, "calc-2").unwrap();
    let names: Vec<String> = sources::load(&v)
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["calc", "third"]);
    let s = fs::read_to_string(&p).unwrap();
    assert!(s.trim_end().ends_with("備忘：還沒讀 tests/"), "{s}");
    assert!(sources::remove(&v, "沒有").is_err());
    // 移除只動清單，來源還在
    assert!(t.0.join("code/規格/calc/a.pdf").exists());
}

#[test]
fn 來源不能是家目錄_整顆硬碟_或_wiki_自己() {
    let t = Tmp::new("wide");
    t.put("home/proj/a", "");
    let v = Vault::create(&t.0.join("home/wiki")).unwrap();
    let home = t.0.join("home");
    for bad in [
        home.clone(),
        t.0.clone(),
        PathBuf::from("/"),
        t.0.join("home/wiki"),
    ] {
        assert!(
            sources::add(&v, Kind::Code, &bad, Some(&home)).is_err(),
            "{bad:?}"
        );
    }
    sources::add(&v, Kind::Code, &home.join("proj"), Some(&home)).unwrap();
}

#[test]
fn 沒有表的清單自己開一張() {
    let (t, v) = sample("notable");
    t.put("code/x/a", "");
    sources::add(&v, Kind::Code, &t.0.join("code/x"), None).unwrap();
    let s = fs::read_to_string(t.0.join("wiki/sources.md")).unwrap();
    assert!(s.starts_with("x\n\n| 名稱 |"), "{s}");
    assert_eq!(sources::load(&v).unwrap().len(), 1);
}

#[test]
fn 檔案行號_找得到檔才變連結_只在清單的資料夾裡() {
    let t = Tmp::new("origin");
    t.put("src/calc/src/eval.c", "int a;\n\tint b;\u{202e}\n");
    t.put("src/calc/手冊 1.pdf", "%PDF");
    t.put("src/other/src/eval.c", "x");
    t.put("src/other/only.c", "x");
    t.put("src/calc/假的.pdf", "MZ");
    t.put("src/calc/a.key", "x");
    t.put("src/calc/.env.c", "x");
    t.put("secret/key.c", "x");
    let v = Vault::create(&t.0.join("wiki")).unwrap();
    for d in ["calc", "other"] {
        sources::add(&v, Kind::Code, &t.0.join("src").join(d), None).unwrap();
    }
    let o = Origins::new(&sources::load(&v).unwrap());
    let m = |s: &str| o.mark("calc/eval", s);
    let l = "[`src/eval.c:1-2`](<src:calc/src/eval.c#1-2>)";
    assert_eq!(m("見src/eval.c:1-2。"), format!("見{l}。"));
    assert_eq!(m("（`src/eval.c:1-2`）\n"), format!("（{l}）\n"));
    assert_eq!(
        m("`手冊 1.pdf 第 3 頁`"),
        "[`手冊 1.pdf 第 3 頁`](<src:calc/手冊 1.pdf#3-3>)"
    );
    // 別的來源：只有一個有才算；寫了來源名的照寫的
    assert!(m("only.c:1").contains("src:other/only.c#1-1"));
    assert!(m("other/src/eval.c:1").contains("src:other/src/eval.c#1-1"));
    assert_eq!(o.mark("index", "src/eval.c:1"), "src/eval.c:1");
    let full = fs::canonicalize(t.0.join("src/calc/src/eval.c")).unwrap();
    // 整條路徑：照清單裡寫的開頭
    let whole = format!("`{}/src/eval.c:2`", sources::load(&v).unwrap()[0].path);
    assert!(m(&whole).contains("src:calc/src/eval.c#2-2"));
    assert!(m(r"src\eval.c:2").contains("src:calc/src/eval.c#2-2"));
    // 不動的
    for s in [
        "```c\nsrc/eval.c:1\n```\n",
        "[a](src/eval.c:1)",
        "沒有這檔 src/no.c:1",
        "../../secret/key.c:1",
        "https://a.b:80 12:30",
        "`src/eval.c`",
        "src/eval.c:0",
        "a.key:1",
        ".env.c:1",
        r"`\\\\host\\a\\b.c:1`",
        "`C:/x/b.c:1`",
        "/etc/hosts:1",
    ] {
        assert_eq!(m(s), s);
    }
    let s = o.open("src:calc/src/eval.c#2-9").unwrap();
    assert_eq!((s.file.clone(), s.from, s.to, s.pdf()), (full, 2, 9, false));
    assert_eq!(Origins::read(&s).unwrap(), ["int a;", "    int b;"]);
    let long = Spot {
        file: t.0.join("long.js"),
        ..s
    };
    fs::write(&long.file, format!("短\n{}", "字".repeat(5000))).unwrap();
    let got = Origins::read(&long).unwrap();
    assert_eq!((got[0].as_str(), got[1].chars().count()), ("短", 2001));
    assert!(got[1].ends_with('…'));
    assert!(o.open("src:calc/手冊 1.pdf#3-3").unwrap().pdf());
    assert!(!o.open("src:calc/假的.pdf#1-1").unwrap().pdf());
    for s in [
        "src:calc/../../secret/key.c#1-1",
        "src:no/a.c#1-1",
        "src:calc/src#1-1",
        "wiki:calc",
    ] {
        assert_eq!(o.open(s), None, "{s}");
    }
    assert_eq!(
        o.link("calc/eval", "src/eval.c", "").as_deref(),
        Some("src:calc/src/eval.c#1-1")
    );
    assert_eq!(o.link("calc/eval", "src/gone.c", "3"), None);
    assert!(o.has("calc/eval") && !o.has("別的"));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(t.0.join("secret/key.c"), t.0.join("src/calc/k.c")).unwrap();
        assert_eq!(o.open("src:calc/k.c#1-1"), None);
        // 指到自己裡面的也不跟；資料夾是捷徑一樣
        std::os::unix::fs::symlink(t.0.join("src/calc/src"), t.0.join("src/calc/s2")).unwrap();
        assert_eq!(o.open("src:calc/s2/eval.c#1-1"), None);
        assert_eq!(m("s2/eval.c:1"), "s2/eval.c:1");
    }
}
