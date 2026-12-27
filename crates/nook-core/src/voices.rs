//! Natasha 的口音和語調（#1259）、她和每位老師念多快（#1294）：能選哪些、上次選的都由後端給（`chief?fields=voice`），電腦、手機、QuarkTech 同一份。
//!
//! App 只挑清單裡有的；沒清單（舊的後端、念稿還沒做好）就不出選單，照原本的聲音。
//! 選的跟著她下一句念稿記到帳號（`remember`），不另外打一支。老師的聲音只跟著快慢變。

use serde::{Deserialize, Serialize};
use std::sync::MutexGuard;
use std::time::Instant;

use crate::api::{lenient, Client};

/// 照原本的聲音、照平常的語調
const DEFAULT: &str = "default";
const PLAIN: &str = "plain";
/// 照平常的快慢
const EVEN: &str = "1";

/// 選了、她沒在念的時候，用新的聲音念這句給他聽（中英都有：口音和語調兩種都聽得出來）
pub const SAMPLE: &str =
    "Hi, this is how I'll sound from now on. Shall we keep going? 接下來我就用這個聲音跟你聊。";

/// 她的念稿送來時小聲了三成（跟老師一樣大聲，#1294）：嘴巴、抬眉照音量動的乘回來，出聲的不乘
pub const MOUTH: f32 = 1.4;

/// 排的時候還沒拿到清單（剛開 App 就按講解）：[`Client::tts_as`] 念之前先問上次選的，不要第一句先用原本的聲音
pub(crate) const HERS: &str = "natasha";

/// 記到帳號但不用出聲時念的：越短越好
const QUIET: &str = "Hi.";

/// 選的那一種：口音、語調、快慢的 id
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Pick {
    pub accent: String,
    pub tone: String,
    pub speed: String,
}

impl Default for Pick {
    fn default() -> Self {
        Pick {
            accent: DEFAULT.into(),
            tone: PLAIN.into(),
            speed: EVEN.into(),
        }
    }
}

/// 排著的一句要用的聲音：選的那種，和是第幾次選的。
/// 寫成字是 `natasha/us/gentle/0.9/3`，老師是 `tutor/ko/0.9/3`：喇叭念過的照這個分開存，所以每選一次就重新要一次聲音。不然換回剛試過的，
/// 放的是存著的，後端收不到最後選的，那時退回原本聲音的那句也會一直當成選的放。老師的 id 沒有斜線
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Voiced {
    /// 哪位老師；None 是 Natasha
    pub(crate) who: Option<String>,
    pick: Pick,
    turn: u32,
}

impl Voiced {
    pub(crate) fn parse(s: &str) -> Option<Voiced> {
        let p: Vec<&str> = s.split('/').collect();
        let (who, accent, tone, speed, turn) = match p[..] {
            ["natasha", accent, tone, speed, turn] => (None, accent, tone, speed, turn),
            ["tutor", who, speed, turn] => (Some(who.into()), DEFAULT, PLAIN, speed, turn),
            _ => return None,
        };
        Some(Voiced {
            who,
            pick: Pick {
                accent: accent.into(),
                tone: tone.into(),
                speed: speed.into(),
            },
            turn: turn.parse().ok()?,
        })
    }

    fn key(&self) -> String {
        let (p, turn) = (&self.pick, self.turn);
        match &self.who {
            Some(w) => format!("tutor/{w}/{}/{turn}", p.speed),
            None => format!("natasha/{}/{}/{}/{turn}", p.accent, p.tone, p.speed),
        }
    }
}

/// 清單的一格
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Item {
    pub id: String,
    pub label: String,
}

/// 後端給的 `voice`
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Voices {
    #[serde(default, deserialize_with = "lenient")]
    pub accents: Vec<Item>,
    #[serde(default, deserialize_with = "lenient")]
    pub tones: Vec<Item>,
    #[serde(default, deserialize_with = "lenient")]
    pub speeds: Vec<Item>,
    #[serde(default)]
    pub picked: Pick,
}

impl Voices {
    /// 有得選才出選單
    fn any(&self) -> bool {
        [&self.accents, &self.tones, &self.speeds]
            .iter()
            .any(|l| l.len() > 1)
    }

    /// 清單裡沒有的換回預設
    fn fit(&self, p: Pick) -> Pick {
        let fit = |l: &[Item], id: String, d: String| match l.iter().any(|i| i.id == id) {
            true => id,
            false => d,
        };
        let d = Pick::default();
        Pick {
            accent: fit(&self.accents, p.accent, d.accent),
            tone: fit(&self.tones, p.tone, d.tone),
            speed: fit(&self.speeds, p.speed, d.speed),
        }
    }

    /// 選了哪種聲音；都是平常的是空的
    fn sound(&self) -> Vec<String> {
        let (d, p) = (Pick::default(), &self.picked);
        [
            (p.accent != d.accent).then(|| name(&self.accents, &p.accent)),
            (p.tone != d.tone).then(|| name(&self.tones, &p.tone)),
        ]
        .into_iter()
        .flatten()
        .flatten()
        .collect()
    }

    /// 選單鈕上的字：跟平常一樣的不寫；都是平常的就寫「原本的聲音」
    pub fn label(&self) -> String {
        let mut words = self.sound();
        if self.picked.speed != EVEN {
            words.extend(name(&self.speeds, &self.picked.speed));
        }
        if words.is_empty() {
            "原本的聲音".into()
        } else {
            words.join("・")
        }
    }

    /// 老師那邊的鈕：只選得到快慢。沒得選是 None
    pub fn pace(&self) -> Option<String> {
        let now = name(&self.speeds, &self.picked.speed)?;
        (self.speeds.len() > 1).then(|| format!("語速：{now}"))
    }
}

fn name(l: &[Item], id: &str) -> Option<String> {
    l.iter().find(|i| i.id == id).map(|i| i.label.clone())
}

/// [`Client`] 帶著的那份
#[derive(Default)]
pub(crate) struct Voice {
    /// 後端給過的（問過、沒有的是空的）
    got: Option<Voices>,
    /// 第幾次選
    turn: u32,
    /// 選了、後端還沒記下來
    unsaved: bool,
    /// 剛剛那句後端退回原本的聲音念
    fell: bool,
    /// 上次念得出來是什麼時候
    pub(crate) woke: Option<Instant>,
}

impl Voice {
    /// 剛念過：念稿醒著，平常不到 1 秒就有聲音（睡著的要等它醒，最久 40 秒）
    pub(crate) fn awake(&self) -> bool {
        self.woke.is_some_and(|t| t.elapsed().as_secs() < 60)
    }

    /// 拿對話時順便帶回來的；這邊剛選、還沒記到後端的不蓋掉
    pub(crate) fn load(&mut self, v: Option<Voices>) {
        let mut v = v.unwrap_or_default();
        let p = if self.unsaved {
            self.picked()
        } else {
            std::mem::take(&mut v.picked)
        };
        v.picked = v.fit(p);
        self.got = Some(v);
    }

    pub(crate) fn picked(&self) -> Pick {
        (self.got.as_ref()).map_or_else(Pick::default, |v| v.picked.clone())
    }

    fn said(&self) -> Voiced {
        Voiced {
            who: None,
            pick: self.picked(),
            turn: self.turn,
        }
    }

    /// 照 `s` 念的那句要多帶什麼；回這句是不是順便請後端記下來。老師的只帶快慢，不記
    pub(crate) fn ask(&self, s: &Voiced, body: &mut serde_json::Value) -> bool {
        let (p, d) = (&s.pick, Pick::default());
        let keep = self.unsaved && *s == self.said();
        if keep || s.who.is_none() && (&p.accent, &p.tone) != (&d.accent, &d.tone) {
            body["accent"] = p.accent.as_str().into();
            body["tone"] = p.tone.as_str().into();
        }
        // 舊的後端沒有清單，不認得這一項
        let some = (self.got.as_ref()).is_some_and(|v| !v.speeds.is_empty());
        if keep && some || p.speed != d.speed {
            body["speed"] = p.speed.as_str().into();
        }
        if keep {
            body["remember"] = true.into();
        }
        keep
    }

    /// 那句念得出來：記下來了沒、是不是退回原本的聲音（念的途中又換了一種就不算）
    pub(crate) fn answered(&mut self, s: &Voiced, kept: bool, fell: bool) {
        if *s == self.said() {
            self.unsaved &= !kept;
            self.fell = fell;
        }
    }
}

impl Client {
    pub(crate) fn voice(&self) -> MutexGuard<'_, Voice> {
        self.voice.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 還沒開過她就要念（點單字）：先問一次上次選的。問不到照原本的聲音，不再問
    pub(crate) fn her_pick(&self) -> Voiced {
        if self.voice().got.is_none() {
            #[derive(Deserialize)]
            struct Only {
                #[serde(default, deserialize_with = "crate::api::lenient_one")]
                voice: Option<Voices>,
            }
            let q = [("fields", "voice".to_owned())];
            let got = self.get_json::<Only>("/knowledge/agents/chief", &q);
            self.voice().load(got.ok().and_then(|o| o.voice));
        }
        self.voice().said()
    }

    /// 老師念的那句：照現在選的快慢
    pub(crate) fn taught(&self, tutor: &str) -> Voiced {
        Voiced {
            who: Some(tutor.into()),
            ..self.her_pick()
        }
    }

    /// 老師的聲音，給 [`Client::tts_as`] 當 `tutor`：念過的照快慢分開存。還不知道選了什麼就先給老師的 id
    pub fn tutor_voice(&self, tutor: &str) -> String {
        let v = self.voice();
        let who = Some(tutor.to_owned());
        let said = v.got.is_some().then(|| Voiced { who, ..v.said() }.key());
        said.unwrap_or_else(|| tutor.into())
    }

    /// 選單要的：清單和現在選的；沒得選是 None
    pub fn voices(&self) -> Option<Voices> {
        self.voice().got.clone().filter(Voices::any)
    }

    /// 他選了一種（清單裡沒有的不收）：下一句開始用，順便記到帳號。跟現在一樣回 false
    pub fn pick_voice(&self, p: Pick) -> bool {
        let mut v = self.voice();
        let Some(got) = v.got.as_mut() else {
            return false;
        };
        if got.fit(p.clone()) != p || got.picked == p {
            return false;
        }
        got.picked = p;
        v.turn += 1;
        (v.unsaved, v.fell) = (true, false);
        true
    }

    /// 選了但這時不出聲（他正在講、她在想）：請後端先記下來，聲音丟掉。記過了就不送；沒記成的下一句再帶
    pub fn keep_voice(&self) {
        let s = Some(self.voice()).filter(|v| v.unsaved).map(|v| v.said());
        if let Some(s) = s {
            let _ = self.tts_as(Some(&s.key()), QUIET);
        }
    }

    /// 現在選的，給 [`Client::tts_as`] 當 `tutor`：排著的句子照排的時候選的念
    pub fn her_voice(&self) -> String {
        let v = self.voice();
        if v.got.is_none() {
            return HERS.into();
        }
        v.said().key()
    }

    /// 選的那種剛剛念不出來、後端用原本的聲音念了：畫面說一聲
    pub fn voice_fell(&self) -> Option<String> {
        let v = self.voice();
        let got = v.got.as_ref().filter(|_| v.fell)?;
        // 只選了快慢的話不會有另一種聲音
        let what = Some(got.sound().join("・")).filter(|s| !s.is_empty());
        let what = what.unwrap_or_else(|| "原本的聲音".into());
        Some(format!("「{what}」現在念不出來，先用原本的聲音"))
    }
}

#[cfg(test)]
mod tests {

    use super::Pick;
    use crate::api::tests::{client, reply, serve_many};

    const LIST: &str = r#""accents":[{"id":"default","label":"原本"},{"id":"us","label":"美式"},{"id":"uk","label":"英式"}],
        "tones":[{"id":"plain","label":"平常"},{"id":"gentle","label":"溫柔"}]"#;

    const SPEEDS: &str = r#""speeds":[{"id":"0.8","label":"慢"},{"id":"0.9","label":"稍慢"},{"id":"1","label":"平常"},{"id":"1.15","label":"稍快"}]"#;

    fn pick(accent: &str, tone: &str) -> Pick {
        Pick {
            accent: accent.into(),
            tone: tone.into(),
            ..Pick::default()
        }
    }

    const DEF: &str = r#"{"accent":"default","tone":"plain"}"#;

    fn chief(picked: &str) -> Vec<u8> {
        let b = format!(r#"{{"chat":[],"voice":{{{LIST},"picked":{picked}}}}}"#);
        reply("200 OK", "", b.as_bytes())
    }
    fn pcm(more: &str) -> Vec<u8> {
        let h = format!("Content-Type: audio/L16\r\n{more}");
        reply("200 OK", &h, &[1, 0])
    }
    fn body(head: &str) -> serde_json::Value {
        serde_json::from_str(head.rsplit("\r\n").next().unwrap()).unwrap()
    }

    #[test]
    fn 照上次選的念_換了記到帳號_念不出來說一聲() {
        let (base, h) = serve_many(vec![
            chief(r#"{"accent":"us","tone":"plain"}"#),
            pcm(""),
            pcm("X-Voice-Fallback: 1\r\n"),
            pcm(""),
            pcm(""),
            pcm(""),
        ]);
        let c = client(&base);
        assert!(c.voices().is_none(), "還沒拿到清單不出選單");
        assert!(!c.pick_voice(pick("uk", "plain")));
        c.chat(None).unwrap();
        assert_eq!(c.voices().unwrap().label(), "美式");
        let old = c.her_voice();
        c.tts_as(Some(&old), "a").unwrap();
        assert!(!c.pick_voice(pick("fr", "plain")), "清單沒有的不收");
        assert!(!c.pick_voice(pick("us", "plain")), "沒換");
        assert!(c.pick_voice(pick("uk", "gentle")));
        c.tts_as(Some(&c.her_voice()), "b").unwrap();
        assert_eq!(
            c.voice_fell().as_deref(),
            Some("「英式・溫柔」現在念不出來，先用原本的聲音")
        );
        c.tts("c").unwrap();
        assert_eq!(c.voice_fell(), None);
        // 換之前排的那句照排的時候的念，不會把新選的當成記好了
        assert!(c.pick_voice(pick("default", "plain")));
        c.tts_as(Some(&old), "d").unwrap();
        c.tts("e").unwrap();
        let b: Vec<_> = h.join().unwrap().iter().skip(1).map(|h| body(h)).collect();
        let got = |i: usize| {
            let s = |k: &str| b[i][k].as_str().unwrap_or("-").to_owned();
            (s("accent"), s("tone"), b[i]["remember"] == true)
        };
        let want = |a: &str, t: &str, r| (a.to_owned(), t.to_owned(), r);
        assert_eq!(got(0), want("us", "plain", false));
        assert_eq!(got(1), want("uk", "gentle", true));
        assert_eq!(got(2), want("uk", "gentle", false), "記過就不再送");
        assert_eq!(got(3), want("us", "plain", false));
        assert_eq!(got(4), want("default", "plain", true), "換回原本也要記");
        assert!(b.iter().all(|b| b.get("voice").is_none()));
        assert!(b.iter().all(|b| b.get("speed").is_none()), "沒給清單的不帶");
    }

    /// 喇叭把念過的照這個字存：換回剛試過的也要是新的字，後端才收得到最後選的
    #[test]
    fn 換回剛試過的_也會再跟後端要一次_不出聲的也記得到() {
        let (base, h) = serve_many(vec![chief(DEF), pcm(""), pcm(""), pcm("")]);
        let c = client(&base);
        c.chat(None).unwrap();
        assert!(c.pick_voice(pick("us", "plain")));
        let us = c.her_voice();
        c.tts_as(Some(&us), "a").unwrap();
        assert!(c.pick_voice(pick("uk", "plain")));
        let uk = c.her_voice();
        c.keep_voice();
        c.keep_voice();
        assert!(c.pick_voice(pick("us", "plain")));
        assert_ne!(c.her_voice(), us, "一樣的話喇叭放存著的，沒去要");
        // 第一次選美式時排的那句晚到：不會當成這次的記好了
        assert!(c.voice().unsaved);
        c.tts_as(Some(&c.her_voice()), "a").unwrap();
        assert!(!c.voice().unsaved);
        let b: Vec<_> = h.join().unwrap().iter().skip(1).map(|h| body(h)).collect();
        let got: Vec<_> = (b.iter())
            .map(|b| (b["accent"].as_str().unwrap(), b["remember"] == true))
            .collect();
        assert_eq!(got, [("us", true), ("uk", true), ("us", true)], "{uk}");
    }

    #[test]
    fn 沒開過她就點單字_先問上次選的_老師不受影響() {
        let (base, h) = serve_many(vec![
            chief(r#"{"accent":"uk","tone":"沒這種"}"#),
            pcm(""),
            pcm(""),
        ]);
        let c = client(&base);
        c.tts("gold").unwrap();
        c.tts_as(Some("ko"), "x").unwrap();
        let heads = h.join().unwrap();
        assert!(heads[0].contains("/chief?fields=voice "), "{}", heads[0]);
        assert_eq!(body(&heads[1])["accent"], "uk");
        assert_eq!(body(&heads[1])["tone"], "plain", "不認得的照平常");
        assert_eq!(body(&heads[2])["voice"], "tutor.ko");
        assert!(body(&heads[2]).get("accent").is_none());
    }

    /// #1306：剛開 App 就問，第一句排的時候還沒拿到清單
    // mutation：her_voice 沒清單時照給預設的 → 第一句沒帶口音
    #[test]
    fn 還沒拿到清單就要念_第一句也是選的那種() {
        let us = r#"{"accent":"us","tone":"gentle"}"#;
        let (base, h) = serve_many(vec![chief(us), pcm(""), pcm("")]);
        let c = client(&base);
        let first = c.her_voice();
        c.tts_as(Some(&first), "a").unwrap();
        c.tts_as(Some(&c.her_voice()), "b").unwrap();
        let heads = h.join().unwrap();
        assert!(heads[0].contains("/chief?fields=voice "), "{}", heads[0]);
        for b in heads[1..].iter().map(|h| body(h)) {
            assert_eq!((&b["accent"], &b["tone"]), (&"us".into(), &"gentle".into()));
            assert!(b.get("voice").is_none(), "是她，不是老師：{b}");
        }
    }

    /// 快慢（#1294）：她和老師同一個；老師只帶快慢、不記，記的那次由她帶
    // mutation：ask 不帶 speed、老師也帶 remember、key 少了快慢 → 各有一行不對
    #[test]
    fn 語速她和老師一起變_記到帳號_念過的分開存() {
        let b = format!(
            r#"{{"voice":{{{LIST},{SPEEDS},"picked":{{"accent":"us","tone":"plain","speed":"0.9"}}}}}}"#
        );
        let mut all = vec![reply("200 OK", "", b.as_bytes())];
        all.extend((0..6).map(|_| pcm("")));
        let (base, h) = serve_many(all);
        let c = client(&base);
        assert_eq!(c.tutor_voice("ko"), "ko", "還沒問過上次選的");
        c.tts_as(Some("ko"), "a").unwrap();
        let v = c.voices().unwrap();
        assert_eq!(v.label(), "美式・稍慢");
        assert_eq!(v.pace().as_deref(), Some("語速：稍慢"));
        let was = c.tutor_voice("ko");
        let to = |speed: &str| Pick {
            speed: speed.into(),
            ..pick("us", "plain")
        };
        assert!(!c.pick_voice(to("3")), "清單沒有的不收");
        assert!(c.pick_voice(to("1.15")));
        assert_ne!(c.tutor_voice("ko"), was, "一樣的話放的是存著的，聽不出有變");
        c.tts_as(Some(&c.tutor_voice("ko")), "b").unwrap();
        c.keep_voice();
        c.keep_voice();
        c.tts("c").unwrap();
        assert!(c.pick_voice(to("1")));
        c.tts_as(Some(&c.tutor_voice("ko")), "d").unwrap();
        c.keep_voice();
        assert_eq!(c.voices().unwrap().label(), "美式");
        let b: Vec<_> = h.join().unwrap().iter().skip(1).map(|h| body(h)).collect();
        let got: Vec<_> = (b.iter())
            .map(|b| {
                let s = |k: &str| b[k].as_str().unwrap_or("-").to_owned();
                (s("voice"), s("accent"), s("speed"), b["remember"] == true)
            })
            .collect();
        let want = [
            ("tutor.ko", "-", "0.9", false),
            ("tutor.ko", "-", "1.15", false),
            ("-", "us", "1.15", true),
            ("-", "us", "1.15", false),
            ("tutor.ko", "-", "-", false),
            ("-", "us", "1", true),
        ];
        let want = want.map(|(v, a, s, r)| (v.to_owned(), a.to_owned(), s.to_owned(), r));
        assert_eq!(got, want);
    }

    #[test]
    fn 後端沒給或給壞的_不出選單_照原本的念() {
        for v in [
            r#"{}"#,
            r#"{"voice":7}"#,
            r#"{"voice":{"accents":[],"tones":[]}}"#,
        ] {
            let (base, h) = serve_many(vec![reply("200 OK", "", v.as_bytes()), pcm("")]);
            let c = client(&base);
            c.chat(None).unwrap();
            assert!(c.voices().is_none());
            c.tts("a").unwrap();
            let b = body(&h.join().unwrap()[1]);
            assert!(
                b.get("accent").is_none() && b.get("remember").is_none(),
                "{b}"
            );
        }
    }
}
