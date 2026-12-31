//! 開著使用者自己電腦上的檔、看「這台電腦」的 Wiki 時，Natasha 欄不連後端（#921）：公司的檔名、內容、問的話不能出去。
//! 電腦版編不進 Linux 的測試機，這裡看原始碼：連後端只能從 `natasha_api` 拿，那裡先看 `natasha_kept`。

const SRC: &str = include_str!("../../nook-desktop/src/natasha.rs");
const SIM: &str = include_str!("../../nook-desktop/src/chip/sim.rs");

#[test]
fn 連後端只從_natasha_api_拿() {
    let direct: Vec<&str> = (SRC.lines().map(str::trim))
        .filter(|l| l.contains("self.api") && !l.starts_with("//"))
        .collect();
    // natasha_api 自己那行、只問「登入了沒」的，和一直聊只比「還是同一次登入」的
    assert_eq!(
        direct
            .iter()
            .filter(|l| l.contains("self.api.clone()"))
            .count(),
        1,
        "{direct:?}"
    );
    for l in &direct {
        assert!(
            *l == "None => self.api.clone(),"
                || l.contains("self.api.is_none()")
                || *l == "let same = (self.api.as_ref()).is_some_and(|a| Arc::ptr_eq(a, &c.api));",
            "這行繞過 natasha_api：{l}"
        );
    }
    let gate = &SRC[SRC.find("fn natasha_api(").unwrap()..];
    let gate = &gate[..gate.find("\n    }\n").unwrap()];
    assert!(gate.contains("match self.natasha_kept()") && gate.contains("Some(_) => None"));
    // 念稿、人物也只在 natasha_open 裡拿到 api
    for made in ["voice::speaker(", "Stage::start("] {
        assert!(SRC.contains(made));
    }
}

/// 整欄先擋再開：`natasha_body` 看過 `natasha_kept` 才叫 `natasha_open`
#[test]
fn 欄位先看是不是本機檔_才拿對話串() {
    let body = &SRC[SRC.find("fn natasha_body(").unwrap()..];
    let (kept, open) = (
        body.find("self.natasha_kept()").unwrap(),
        body.find("self.natasha_open(cx)").unwrap(),
    );
    assert!(kept < open);
}

/// 不知道從哪來的檔當本機檔；看的是有沒有對到設計，不是比「本機檔」這三個字
#[test]
fn 對不到設計的檔算本機檔() {
    let f = &SIM[SIM.find("fn chip_local(").unwrap()..];
    let f = &f[..f.find("\n    }\n").unwrap()];
    assert!(f.contains("self.chip_design(p).is_none()"), "{f}");
    assert!(!SRC.contains("LOCAL_DESIGN"));
}

/// 公司版不能附圖（#1073）：按鈕、貼上都要關
#[test]
fn 公司版沒有附圖() {
    let part = |from: &str, to: &str| {
        let f = &SRC[SRC.find(from).unwrap()..];
        f[..f.find(to).unwrap()].to_owned()
    };
    assert!(part(".when(!cfg!(nook_public), |d| {", "natasha_pick(cx)").contains("natasha-attach"));
    let paste = part(".on_paste(", "natasha_attach(");
    assert!(paste.contains("if cfg!(nook_public) ||") && paste.contains("return false"));
    // 選檔視窗、收圖都只有上面那兩個地方叫
    assert_eq!(SRC.matches("natasha_pick(").count(), 2);
    assert_eq!(SRC.matches("natasha_attach(").count(), 3);
}

/// 本機 Wiki 先擋，也沒有放行鈕（`Kept::Wiki` 不帶檔名）
#[test]
fn 看本機_wiki_時整欄不連後端() {
    let f = &SRC[SRC.find("fn natasha_kept(").unwrap()..];
    let f = &f[..f.find("\n    }\n").unwrap()];
    let (wiki, file) = (
        f.find("return Some(Kept::Wiki)").unwrap(),
        f.find("self.chip_local()").unwrap(),
    );
    assert!(f.contains("if self.on_local()") && wiki < file, "{f}");
}

/// 看著家裡的設計時開本機檔失敗（副檔名不收、壞檔、太大）：檔名只寫在 `chip.note`，那行不給她
#[test]
fn 本機檔開失敗的檔名不送() {
    let f = &SIM[SIM.find("fn sim_tell(").unwrap()..];
    let f = &f[..f.find("\n    }\n").unwrap()];
    let code: Vec<&str> = (f.lines().map(str::trim))
        .filter(|l| !l.starts_with("//"))
        .collect();
    assert!(
        !code
            .iter()
            .any(|l| l.contains("c.note") || l.contains("chip.note")),
        "{f}"
    );
    let at = &SIM[SIM.find("fn chip_at(").unwrap()..];
    assert!(!at[..at.find("\n    }\n").unwrap()].contains("chip.note"));
}

/// 她還在寫時切到本機的東西：每次連線（問寫到哪、收尾）前都再看一次，念稿排著的也停
#[test]
fn 她在寫時切到本機就停著等() {
    let part = |name: &str| {
        let f = &SRC[SRC.find(name).unwrap()..];
        &f[..f.find("\n    }\n").unwrap()]
    };
    let turn = part("fn natasha_turn(");
    let (kept, api) = (
        turn.find("self.natasha_kept()").unwrap(),
        turn.find("self.natasha_api()").unwrap(),
    );
    assert!(kept < api, "{turn}");
    let follow = part("fn natasha_follow(");
    // api 只能從每輪的 Turn::Go 來；一輪只連一次，收尾那次也先問過
    assert!(!follow.contains("natasha_api()"), "{follow}");
    let gate = follow.find("r.natasha_turn(job)").unwrap();
    for call in ["a.live(job, was.as_deref())", "a.finish(job)"] {
        assert_eq!(follow.matches(call).count(), 1);
        assert!(gate < follow.find(call).unwrap());
    }
    assert!(
        follow.contains("Some(l) => a.finish(job)")
            && follow.contains("None => a.live(job, was.as_deref())")
    );
    let tick = part("fn natasha_tick(");
    assert!(tick.contains("kept && s.speaking()") && tick.contains("s.stop()"));
    // 已經拿到的最後一段也不交給念稿：先看是不是本機，再切句子
    let speak = part("fn natasha_speak(");
    let (kept, feed) = (
        speak.find("self.natasha_kept().is_some()").unwrap(),
        speak.find("feed_at(").unwrap(),
    );
    assert!(kept < feed, "{speak}");
}

/// 手寫板（#1300）只在記憶體：登出、換帳號整個丟掉；板上的東西不寫檔、不進紀錄
#[test]
fn 登出時手寫板清掉_也不寫到別的地方() {
    const MAIN: &str = include_str!("../../nook-desktop/src/main.rs");
    const INK: &str = include_str!("../../nook-desktop/src/ink.rs");
    let f = &MAIN[MAIN.find("fn drop_account(").unwrap()..];
    let f = &f[..f.find("\n    }\n").unwrap()];
    assert!(f.contains("self.ink = ink::Inks::default();"), "{f}");
    for no in ["fs::", "println!", "log::", "trace", "settings"] {
        assert!(!INK.contains(no), "{no}");
    }
}

/// 手機也一樣：登出、過期、換帳號都丟掉，畫面上開著的也收起來
#[test]
fn 手機登出時手寫板清掉() {
    const LIB: &str = include_str!("../../nook-jni/src/lib.rs");
    const TALK: &str = include_str!("../../nook-jni/src/natasha.rs");
    const APP: &str =
        include_str!("../../../android/app/src/main/java/org/quarktech/nook/NookActivity.kt");
    fn part<'a>(s: &'a str, from: &str, to: &str) -> &'a str {
        let s = &s[s.find(from).unwrap_or_else(|| panic!("找不到 {from}"))..];
        &s[..s.find(to).unwrap()]
    }
    assert!(part(TALK, "pub fn forget()", "\n}\n").contains("common_pad_jni::forget();"));
    assert!(part(LIB, "pub fn sign_out()", "\n}\n").contains("natasha::forget();"));
    let set = part(LIB, "pub fn set_token(", "\n}\n");
    assert!(part(set, "None => {", "None\n").contains("natasha::forget();"));
    assert!(part(set, "if !same {", "\n    }\n").contains("common_pad_jni::forget();"));
    assert!(part(APP, "private fun natReset()", "\n    }\n").contains("boards.reset();"));
}

/// 手機送手寫板跟打字一樣（#1501）：按過「結束」、念稿關著時不開麥克風。當成按鈕（"button"）就會開
#[test]
fn 手機送板子算打字() {
    const PHONE: &str =
        include_str!("../../../android/app/src/main/java/org/quarktech/nook/NookActivity.kt");
    const LESSON: &str =
        include_str!("../../../android/app/src/main/java/org/quarktech/nook/Lesson.kt");
    let one = |src: &'static str, f: &str| {
        let s = &src[src.find(f).unwrap_or_else(|| panic!("沒有 {f}"))..];
        &s[..s.find("\n    }\n").unwrap()]
    };
    assert!(PHONE.contains("if (who) teacher.askTyped() else natSend()"));
    let send = one(PHONE, "private fun natSend()");
    assert!(send.contains(r#"natTell(said, "type")"#) && send.contains(r#"boards.fresh("")"#));
    let ask = one(LESSON, "internal fun askTyped()");
    assert!(ask.contains("say(q, false)") && ask.contains("boards.fresh(padKey)"));
    assert!(LESSON.contains(r#"fun say(q: String, spoken: Boolean, by: String = "type""#));
}
