"""假後端的單字庫那一塊（#1276，fake_backend.py 用）：查字、我的單字、單字複習，照後端規格回；資料全寫死、只在記憶體。
環境變數 FAKE_WORDS：some（預設，存過 5 個字、4 張到期）、empty（還沒存過）、many（60 個字、30 張到期）、old（這些全部 404，像還沒更新的後端）。
FAKE_DICT=<秒>：第一次有人查才載字典，載這麼久；那之前意思是空的、字表的 zh 是 null（跟後端第一次上線一樣）。
壞的情況用 `POST /fake/next` 排：{"method":"POST","path":"/knowledge/words/mine","do":"drop|slow|500|404|409|422|lost","secs":3,"times":1}
drop：不回就斷線（沒做）；lost：做了、回的路上斷線（App 要重送、不能算兩次）；slow：等 secs 秒再照常回。"""
import datetime, hashlib, io, json, math, os, re, struct, threading, time, wave

LOCK = threading.RLock()
TZ = datetime.timezone(datetime.timedelta(hours=8))
MODE = os.environ.get("FAKE_WORDS", "some")
# 平常不出聲，免得測試吵到人；要聽才給 FAKE_TONE=1
LOUD = 5000 if os.environ.get("FAKE_TONE") == "1" else 0
LOADING = float(os.environ.get("FAKE_DICT") or 0)
ASKED = []  # 第一次查的時間
FAULTS = []
STEPS = [2, 11, 46, 163]


def senses(*rows):
    return [{"id": "s%d" % (i + 1), "pos": p, "zh": z.split("、"), "en": None, "from": "dict", **({"weak": True} if p == "phrase" else {})}
            for i, (p, z) in enumerate(rows)]


def ready():
    return not LOADING or bool(ASKED) and time.time() - ASKED[0] >= LOADING


def pro(*rows):
    """專業領域的意思，後端說得出是哪個領域：(領域, 意思)；照這集排好了，可能在一般的前面"""
    return [{"id": "p%d" % i, "pos": None, "field": f, "zh": z.split("、"), "en": None, "from": "dict", "weak": True} for i, (f, z) in enumerate(rows)]


def field(*zh):
    """專業領域的意思：前面帶標記、沒有詞性、排後面"""
    return [{"id": "f%d" % i, "pos": None, "zh": [z], "en": None, "from": "dict", "weak": True} for i, z in enumerate(zh)]


# 原形 → (詞性, 等級, 音標, 意思, 會長成的樣子)
DICT = {
    "time": ("n", "a1", "taɪm", senses(("noun", "時間、次數")), ["time", "times"]),
    "thrilled": ("adj", "b2", "θrɪld", senses(("adj", "非常興奮的、極為激動的")), ["thrilled"]),
    "build": ("v", "a1", "bɪld", senses(("v", "建造、打造"), ("n", "體格、身材")), ["build", "builds", "built", "building"]),
    "tiny": ("adj", "a2", "ˈtaɪni", senses(("adj", "很小的、微小的")), ["tiny", "tinier", "tiniest"]),
    "scratch": ("n", "b2", "skrætʃ", senses(("v", "抓、刮"), ("n", "抓痕、刮傷")), ["scratch", "scratches", "scratched", "scratching"]),
    "from scratch": ("phrase", "", None, senses(("phrase", "從頭、從零開始")), ["from scratch"]),
    "turn": ("v", "a1", "tɜːn", senses(("v", "轉、變成"), ("n", "轉彎、輪到的次序")), ["turn", "turns", "turned", "turning"]),
    "turn into": ("phrase", "", None, senses(("phrase", "變成、把……變成")), ["turn into", "turns into", "turned into", "turning into"]),
    "text": ("n", "a1", "tekst", senses(("n", "文字、正文"), ("v", "傳簡訊")), ["text", "texts", "texted", "texting"]),
    "number": ("n", "a1", "ˈnʌmbə", senses(("n", "數字、號碼"), ("v", "編號、共計")), ["number", "numbers", "numbered", "numbering"]),
    "attention": ("n", "a2", "əˈtenʃn", senses(("n", "注意、注意力"), ("n", "照料、關心")), ["attention"]),
    "let": ("v", "a1", "let", senses(("v", "讓、允許")), ["let", "lets", "letting"]),
    "look": ("v", "a1", "lʊk", senses(("v", "看、注視"), ("n", "外表、臉色")), ["look", "looks", "looked", "looking"]),
    "look back": ("phrase", "", None, senses(("phrase", "回頭看、回顧")), ["look back", "looks back", "looked back", "looking back"]),
    "look at": ("phrase", "", None, senses(("phrase", "看著、考慮")), ["look at", "looks at", "looked at", "looking at"]),
    "whole": ("adj", "a2", "həʊl", senses(("adj", "整個的、全部的"), ("n", "整體")), ["whole"]),
    "trick": ("n", "b1", "trɪk", senses(("n", "訣竅、把戲"), ("v", "欺騙")), ["trick", "tricks", "tricked", "tricking"]),
    "stack": ("v", "b2", "stæk", senses(("verb", "堆疊、疊起來"), ("noun", "一疊、堆疊")) + field("[計] 堆疊", "[醫] 疊片"), ["stack", "stacks", "stacked", "stacking"]),
    "block": ("n", "b1", "blɒk", senses(("n", "塊、街區"), ("v", "阻擋、封鎖")), ["block", "blocks", "blocked", "blocking"]),
    "train": ("v", "a1", "treɪn", pro(("電腦", "訓練（用資料調整模型）")) + senses(("n", "火車"), ("v", "訓練、培訓")), ["train", "trains", "trained", "training"]),
    "predict": ("v", "b1", "prɪˈdɪkt", senses(("v", "預測、預言")), ["predict", "predicts", "predicted", "predicting"]),
    "character": ("n", "a2", "ˈkærəktə", senses(("n", "性格、特質"), ("n", "角色、人物"), ("n", "字、字元")), ["character", "characters"]),
    "loss": ("n", "b1", "lɒs", senses(("n", "損失、喪失"), ("n", "虧損")) + pro(("電腦", "損失函數"), ("經濟", "虧損額")), ["loss", "losses"]),
    "curve": ("n", "b2", "kɜːv", senses(("n", "曲線、彎道"), ("v", "彎曲")), ["curve", "curves", "curved", "curving"]),
    "reluctant": ("adj", "b2", "rɪˈlʌktənt", senses(("adj", "不情願的、勉強的")), ["reluctant"]),
    "reluctance": ("n", "c1", "rɪˈlʌktəns", senses(("n", "不情願、勉強")), ["reluctance"]),
    "habit": ("n", "a2", "ˈhæbɪt", senses(("n", "習慣")), ["habit", "habits"]),
    "figure out": ("phrase", "", None, senses(("phrase", "弄清楚、想出")), ["figure out", "figures out", "figured out", "figuring out"]),
}
FORMS = {f: w for w, d in DICT.items() for f in d[4]}
EXTRA = "abandon ability able about above abroad absence absolute absorb abstract academic accept access accident accompany account accurate achieve acid acquire across act action active actual adapt add address adjust admire admit adopt adult advance advantage adventure advice affair affect afford afraid after again age agency agree ahead aim air alarm album alive allow almost alone along already also alter always amaze among amount analysis ancient anger angle animal announce annual another answer anxious apart apology appeal appear apple apply approach".split()


def dict_rows():
    rows = [{"word": w, "part_of_speech": {"adj": "adjective", "v": "verb", "n": "noun"}[d[0]], "cefr_level": d[1],
             "source": "oxford-5000", "zh": d[3][0]["zh"][0], "ipa": d[2]} for w, d in DICT.items() if d[0] != "phrase"]
    rows += [{"word": w, "part_of_speech": "noun" if i % 3 else "verb", "cefr_level": ["a1", "a2", "b1", "b2", "c1"][i % 5],
              "source": "olp-en-cefrj" if i % 2 else "oxford-5000", "zh": None, "ipa": None} for i, w in enumerate(EXTRA)]
    return sorted(rows, key=lambda r: r["word"])


ROWS = dict_rows()


def now():
    return datetime.datetime.now(TZ)


def day(n):
    d = now().replace(hour=0, minute=0, second=0, microsecond=0) + datetime.timedelta(days=n)
    return d.isoformat()


def parse(s):
    return datetime.datetime.fromisoformat(s.replace("Z", "+00:00"))


class Bad(Exception):
    def __init__(self, code, why):
        super().__init__(why)
        self.code, self.why = code, why


def song(url):
    return {"id": 1, "url": url, "language": "en", "words": ["loss", "curve", "predict", "stack"], "ai": True,
            "credit": {"text": "ACE Music", "url": "https://acemusic.ai"},
            "lines": [{"en": e, "zh": z} for e, z in [
                ("I follow the curve as it bends to the ground", "我跟著曲線，一路彎到底"),
                ("Every small loss makes a softer sound", "每一次小小的損失，聲音都更輕"),
                ("Stack up the days and I start to see", "把日子一天天疊起來，我開始看見"),
                ("I can predict what tomorrow will be", "我猜得到明天的樣子"),
                ("Oh, the curve, the curve, it is turning for me", "喔，那條曲線，正為我轉彎"),
                ("Oh, the loss, the loss, I will let it be", "喔，那些損失，就讓它去吧")]]}


class Words:
    def __init__(self, cues, title):
        self.cues, self.title = cues, title
        self.items, self.next = [], 57
        self.saves, self.cancelled = {}, set()
        self.grades, self.undone = {}, set()
        self.taken = {}  # 拿掉的整張卡：client_id → (排第幾, 那張)
        self.reviewed = 0
        if MODE in ("some", "many"):
            self.seed()

    def seed(self):
        def add(word, start, zh=None, **kw):
            cue = next(c for c in self.cues if c[0] == start)
            hit = next(f for f in sorted(DICT.get(word, (0, 0, 0, 0, [word]))[4], key=len, reverse=True) if f in cue[2].lower())
            at = cue[2].lower().index(hit)
            i = self.make(word, zh, [])
            self.add_line(i, {"kind": "media", "video_id": "v1", "start_ms": start, "end_ms": start + cue[1], "text": cue[2],
                              "zh": self.zh(start), "range": [at, at + len(hit)]})
            i.update(kw)
            return i
        add("predict", 22500, state="learning", interval_days=2, due=day(0), zh_picked=True)
        add("look back", 8500, state="learning", interval_days=11, due=day(0), zh_picked=True)
        add("curve", 27000, state="known", interval_days=46, due=day(-1), zh_picked=True)
        add("tokenizer", 4000, state="learning", interval_days=2, due=day(0), lapses=9)
        add("loss", 27000, state="learning", interval_days=11, due=day(5), _ids=["s1", "p0"], zh="損失、喪失；損失函數", zh_from="dict", zh_picked=True)
        add("stack", 17500, state="learning", interval_days=11, due=day(8), zh_picked=True)
        # 單字歌：loss、curve 同一首，stack 的檔壞了
        for i in self.items:
            if i["word"] in ("loss", "curve", "stack"):
                i["song"] = song("/static/v1.wav?song=1" if i["word"] != "stack" else "/static/none.mp3")
        if MODE == "many":
            for n, w in enumerate(EXTRA[:55]):
                i = self.make(w, "意思 %d" % (n + 1), [])
                i.update(state="learning", interval_days=2, due=day(0 if n < 26 else n))

    def zh(self, start):
        return ZH.get(start)

    def make(self, word, zh, ids):
        d = DICT.get(word, ("", "", None, [], [word]))
        i = {"id": self.next, "key": "word:%d" % self.next, "word": word, "ipa": d[2], "pos": d[0], "cefr_level": d[1], "zh": "",
             "zh_from": None, "zh_picked": False, "senses": d[3], "forms": d[4], "state": "new", "due": None, "interval_days": None,
             "lapses": 0, "saved_at": now().isoformat(timespec="seconds"), "lines": [], "examples": [], "_own": None, "_ids": []}
        self.next += 1
        self.items.insert(0, i)
        self.mean(i, zh, ids)
        return i

    def mean(self, i, zh=None, ids=None):
        if zh is not None:
            i["_own"] = zh or None
        if ids:
            i["_ids"] = ids
            i["_own"] = None if zh is None else i["_own"]
        pick = [s for s in i["senses"] if s["id"] in i["_ids"]]
        if i["_own"]:
            i["zh"], i["zh_from"], i["zh_picked"] = i["_own"], "user", True
        elif pick or i["senses"]:
            i["zh"] = "；".join("、".join(s["zh"]) for s in (pick or i["senses"][:1]))
            i["zh_from"], i["zh_picked"] = "dict", bool(pick)
        else:
            i["zh"], i["zh_from"], i["zh_picked"] = "", None, False

    def add_line(self, i, l):
        if l["kind"] != "media":
            # Natasha 講的、單字庫例句裡的：沒有時間，同一句話不存兩次
            if any(x["text"] == l["text"] for x in i["lines"]):
                return False
            i["lines"].append({"id": 300 + sum(len(x["lines"]) for x in self.items), "kind": l["kind"], "video_id": l.get("video_id"),
                               "title": None, "start_ms": None, "end_ms": None, "text": l["text"], "zh": l.get("zh"),
                               "range": l.get("range"), "audio_url": None})
            return True
        for x in i["lines"]:
            if (x["video_id"], x["start_ms"]) == (l["video_id"], l["start_ms"]):
                return False
        i["lines"].append({"id": 300 + sum(len(x["lines"]) for x in self.items), "kind": l["kind"], "video_id": l["video_id"],
                           "title": self.title if l["video_id"] == "v1" else None, "start_ms": l["start_ms"], "end_ms": l["end_ms"],
                           "text": l["text"], "zh": l.get("zh") or self.zh(l["start_ms"]), "range": l.get("range"),
                           "audio_url": "/static/v1.wav?exp=1&sig=x" if l["video_id"] == "v1" else None})
        return True

    @staticmethod
    def show(i, lines=None):
        out = {k: v for k, v in i.items() if not k.startswith("_")}
        out["lines"] = out["lines"][:lines] if lines else list(out["lines"])
        return out

    def by_id(self, n):
        i = next((i for i in self.items if i["id"] == n), None)
        if i is None:
            raise Bad(404, "沒有這個字")
        return i

    # ---- 查字 ----

    def look(self, text, sentence, video, start):
        text = " ".join(text.replace("’", "'").split())
        if not text or len(text) > 80 or len(text.split()) > 6 or not any(c.isascii() and c.isalpha() for c in text):
            raise Bad(422, "text 要 1–80 字元、最多 6 個英文字")
        low, out = text.lower(), []
        ASKED or ASKED.append(time.time())

        def row(word, pos=None):
            d = DICT.get(word)
            mine = next((i for i in self.items if i["word"].lower() == word.lower()), None)
            out.append({
                "word": word, "part_of_speech": (d or [""])[0], "cefr_level": (d or ["", ""])[1], "source": "oxford-5000" if d else "",
                "ipa": d[2] if d else None, "senses": d[3] if d and ready() else [], "forms": d[4] if d else [word], "range": pos,
                "mine": mine and {"id": mine["id"], "state": mine["state"], "due": mine["due"], "has_line": any(
                    (l["video_id"], l["start_ms"]) == (video, start) for l in mine["lines"])}})

        s = (sentence or "").lower()
        hit = re.search(r"(?<!\w)" + re.escape(low) + r"(?!\w)", s)
        at = list(hit.span()) if hit else None
        if low in DICT or low not in FORMS:
            row(low if low in DICT else low, at)
        if low in FORMS and FORMS[low] != low:
            row(FORMS[low], at)
        for f, w in FORMS.items():
            if " " in f and f in s and low in f.split() and w not in [o["word"] for o in out]:
                row(w, [s.index(f), s.index(f) + len(f)])
        return out[:5]

    # ---- 我的單字 ----

    def today(self):
        due = [i for i in self.items if i["state"] in ("learning", "known") and parse(i["due"]) <= now()]
        new = [i for i in self.items if i["state"] == "new"]
        room = max(0, 40 - len(due) - self.reviewed)
        n = min(len(new), 10, room)
        d = min(len(due), max(0, 40 - self.reviewed))
        due.sort(key=lambda i: i["due"])
        return due[:d] + new[:n], {"due": d, "new": n, "left": d + n, "later": len(due) + len(new) - d - n}

    def list(self):
        return {"today": self.today()[1], "items": [self.show(i) for i in self.items]}

    def save(self, b):
        cid, word = b.get("client_id"), " ".join((b.get("word") or "").split())
        if not cid or not word:
            raise Bad(422, "word 要填")
        if len(word) > 80 or len(word.split()) > 6:
            raise Bad(422, "word 太長")
        if len(b.get("zh") or "") > 200:
            raise Bad(422, "zh 太長")
        l = b.get("line")
        if l and len(l.get("text") or "") > 500:
            raise Bad(422, "line 太長")
        if l and l.get("zh") == "":
            raise Bad(422, "line.zh 是空的")
        if l and l["kind"] == "media" and not 0 <= l["end_ms"] - l["start_ms"] <= 20000:
            raise Bad(422, "line 太長")
        if l and l["kind"] != "media" and (l["kind"] not in ("natasha", "note") or "start_ms" in l or "end_ms" in l):
            raise Bad(422, "這種 line 不收 start_ms、end_ms")
        if cid in self.cancelled:
            return {"result": "cancelled", "item": None}
        if cid in self.saves:
            r, n, _ = self.saves[cid]
            i = next((i for i in self.items if i["id"] == n), None)
            return {"result": r, "item": i and self.show(i)}
        i = next((i for i in self.items if i["word"].lower() == word.lower()), None)
        r = "same" if i else "added"
        if not i:
            i = self.make(word, b.get("zh"), b.get("sense_ids") or [])
        elif b.get("zh") or b.get("sense_ids"):
            self.mean(i, b.get("zh"), b.get("sense_ids"))
        line = bool(l) and self.add_line(i, l)
        if line and r == "same":
            r = "line_added"
        self.saves[cid] = (r, i["id"], i["lines"][-1]["id"] if line else None)
        return {"result": r, "item": self.show(i)}

    def unsave(self, cid):
        if cid in self.taken:
            at, i = self.taken.pop(cid)
            if not any(x["word"].lower() == i["word"].lower() for x in self.items):
                self.items.insert(at, i)
            self.cancelled.add(cid)
            return {}
        if cid not in self.saves:
            self.cancelled.add(cid)
            return {}
        r, n, line = self.saves[cid]
        if r == "added":
            self.items = [i for i in self.items if i["id"] != n]
        elif r == "line_added":
            for i in self.items:
                if i["id"] == n:
                    i["lines"] = [l for l in i["lines"] if l["id"] != line]
        return {}

    def edit(self, n, b):
        i = self.by_id(n)
        if len(b.get("zh") or "") > 200:
            raise Bad(422, "zh 太長")
        self.mean(i, b.get("zh"), b.get("sense_ids"))
        return self.show(i)

    def delete(self, n, cid):
        at = next((k for k, i in enumerate(self.items) if i["id"] == n), None)
        # 先收到「復原」才收到「拿掉」：不拿
        if at is not None and not (cid and cid in self.cancelled):
            i = self.items.pop(at)
            if cid:
                self.taken[cid] = (at, i)
        return {}

    # ---- 複習 ----

    def deck(self, more):
        rows, t = self.today()
        if more:
            have = {i["id"] for i in rows}
            rest = [i for i in self.items if i["id"] not in have and i["state"] != "retired"]
            rows = rows + sorted(rest, key=lambda i: i["due"] or "")[:more]
        cards = []
        for i in rows:
            d = i["interval_days"] or 0
            up = next((s for s in STEPS if s > d), 163)
            cards.append({"key": i["key"], "kind": "word", "heading": i["word"], "claims": [i["zh"]] if i["zh"] else [],
                          "is_new": i["state"] == "new", "page": "", "ask": "meaning" if d < 7 else "cloze" if d < 21 else "listen",
                          "next": {"again": 1, "hard": math.ceil(up * 0.7), "good": up}, "word": self.show(i, 3)})
        return {"pool": len(self.items), "reviewed_total": self.reviewed, "today": t, "cards": cards}

    def grade(self, b):
        key, g, cid = b.get("key") or "", b.get("grade"), b.get("client_id")
        i = next((i for i in self.items if i["key"] == key), None)
        if i is None:
            raise Bad(404, "沒有這張卡")
        if g == "undo":
            if cid not in self.grades:
                self.undone.add(cid)
                return {"prev_due": None, "due": i["due"], "interval_days": i["interval_days"], "applied": False}
            if i.get("_last") != cid:
                raise Bad(409, "不是最後一次")
            i.update(self.grades[cid][1], _last=None)
            self.reviewed = max(0, self.reviewed - 1)
            return {"prev_due": None, "due": i["due"], "interval_days": i["interval_days"], "applied": True}
        if cid in self.grades:
            return self.grades[cid][0]
        if cid in self.undone:
            return {"prev_due": i["due"], "due": i["due"], "interval_days": i["interval_days"], "applied": False}
        was = {k: i[k] for k in ("state", "due", "interval_days", "lapses")}
        if g == "retire":
            i.update(state="retired", due=None)
        elif g == "unretire":
            i.update(state="learning" if b.get("prev_due") else "new", due=b.get("prev_due"))
        elif g in ("again", "hard", "good"):
            d = i["interval_days"] or 0
            up = next((s for s in STEPS if s > d), 163)
            n = {"again": 1, "hard": math.ceil(up * 0.7), "good": up}[g]
            i.update(interval_days=n, due=day(n), lapses=i["lapses"] + (g == "again"), state="known" if n >= 21 else "learning")
            self.reviewed += 1
        else:
            raise Bad(422, "grade 不對")
        r = {"prev_due": was["due"], "due": i["due"], "interval_days": i["interval_days"], "applied": True}
        if cid:
            self.grades[cid] = (r, was)
            i["_last"] = cid
        return r

    # ---- 接到 HTTP ----

    def handle(self, h, method, path, q, body):
        """收得下就回 True"""
        if path == "/fake/next" and method == "POST":
            FAULTS.append(dict({"times": 1, "secs": 3}, **body))
            h.send(200, {"left": len(FAULTS)})
            return True
        mine = path.startswith("/knowledge/words") or path == "/knowledge/coach/lesson_page"
        review = path == "/knowledge/wiki/review" and (method == "POST" or q.get("words"))
        sound = path == "/static/v1.wav" and any(f["path"] == path for f in FAULTS)
        if not (mine or review or sound) or MODE == "old":
            return False
        f = next((f for f in FAULTS if f["path"] == path and f.get("method", method) == method), None)
        if f:
            f["times"] -= 1
            if f["times"] <= 0:
                FAULTS.remove(f)
            if f["do"] == "drop":
                h.close_connection = True
                h.connection.close()
                return True
            if f["do"] == "slow":
                time.sleep(f["secs"])
            elif f["do"] != "lost":
                h.send(int(f["do"]), {"detail": "假後端排的 %s" % f["do"]})
                return True
        if sound:
            return False
        try:
            with LOCK:
                r = self.route(method, path, q, body)
        except Bad as e:
            h.send(e.code, {"detail": e.why})
            return True
        if f and f["do"] == "lost":
            h.close_connection = True
            h.connection.close()
            return True
        if path == "/knowledge/words" and r is not None and "text" not in q:
            # 字表很大：帶 ETag，沒變回 304
            raw = json.dumps(r, ensure_ascii=False).encode()
            tag = '"%s"' % hashlib.sha256(raw).hexdigest()[:16]
            same = h.headers.get("If-None-Match") == tag
            h.send_response(304 if same else 200)
            h.send_header("ETag", tag)
            h.send_header("Content-Type", "application/json")
            h.send_header("Content-Length", "0" if same else str(len(raw)))
            h.end_headers()
            same or h.wfile.write(raw)
            return True
        h.send(404, {"detail": "fake backend"}) if r is None else h.send(200, r)
        return True

    def route(self, method, path, q, body):
        one = lambda k: q.get(k, [None])[0]
        if path == "/knowledge/words" and method == "GET":
            if one("text") is None:
                keep = ("word", "part_of_speech", "cefr_level", "source") + (("zh", "ipa") if one("fields") == "zh" else ())
                return [{k: r[k] if k != "zh" or ready() else None for k in keep} for r in ROWS]
            return self.look(one("text"), one("sentence"), one("video_id"), int(one("start_ms") or -1))
        if path == "/knowledge/words/mine":
            if method == "GET":
                return self.list()
            if method == "POST":
                return self.save(body)
            if method == "DELETE" and one("client_id"):
                return self.unsave(one("client_id"))
        if path.startswith("/knowledge/words/mine/") and path.rsplit("/", 1)[1].isdigit():
            n = int(path.rsplit("/", 1)[1])
            if method == "PATCH":
                return self.edit(n, body)
            if method == "DELETE":
                return self.delete(n, one("client_id"))
        if path == "/knowledge/coach/lesson_page":
            return LESSON if one("video_id") == "v1" else {"path": None}
        if path == "/knowledge/wiki/review":
            if method == "POST":
                return self.grade(body)
            if one("words") == "only":
                return self.deck(int(one("more") or 0))
            return {"cards": [], "pool": 0, "words_left": self.today()[1]["left"]}
        return None


ZH = {0: "今天我們要從零開始做一個小小的 GPT。", 4000: "首先需要一個把文字變成數字的 tokenizer。",
      8500: "注意力讓每個 token 都能回頭看前面的 token。", 13500: "真的，訣竅就這樣而已。",
      17500: "接著把幾個這種區塊疊起來。", 22500: "再訓練它預測下一個字元。", 27000: "來看看損失曲線。"}


# v1 的聽力教材：詞彙旁邊有「＋」，一個已經在單字庫、一個還沒有、一個沒有例句
LESSON = {"path": "ai/podcast/v1", "title": "從零做 GPT", "summary": "從零做一個小小的 GPT。", "vocab": [
    {"word": "stack", "pos": "v.", "zh": "疊起來", "example": {"en": "Then we stack a few of these blocks on top of each other.", "zh": "接著把幾個這種區塊疊起來。", "start": 17.5, "end": 22.5}},
    {"word": "scratch", "pos": "n.", "zh": "從頭開始", "example": {"en": "So today we're building a tiny GPT from scratch.", "zh": "今天我們要從零開始做一個小小的 GPT。", "start": 0, "end": 4}},
    {"word": "block", "pos": "n.", "zh": "區塊"}]}


def tone(cues):
    """v1 的聲音：每句一個音高，中間停一下。8 kHz 單聲道"""
    out, rate = bytearray(), 8000
    for n, c in enumerate(cues):
        total = c[1] * rate // 1000
        for k in range(total):
            on = k < total - rate // 4
            v = int(LOUD * math.sin(2 * math.pi * (260 + 60 * n) * k / rate)) if on else 0
            out += struct.pack("<h", v)
    f = io.BytesIO()
    with wave.open(f, "wb") as w:
        w.setnchannels(1), w.setsampwidth(2), w.setframerate(rate), w.writeframes(bytes(out))
    return f.getvalue()


def send_audio(h, raw):
    """`<audio>` 跳播要 Range"""
    r = h.headers.get("Range") or ""
    a, b, code = 0, len(raw) - 1, 200
    if r.startswith("bytes="):
        x, y = (r[6:].split(",")[0].split("-") + [""])[:2]
        a, code = int(x or 0), 206
        b = min(int(y), b) if y else b
    h.send_response(code)
    h.send_header("Content-Type", "audio/wav")
    h.send_header("Accept-Ranges", "bytes")
    if code == 206:
        h.send_header("Content-Range", "bytes %d-%d/%d" % (a, b, len(raw)))
    h.send_header("Content-Length", str(b - a + 1))
    h.end_headers()
    try:
        h.wfile.write(raw[a:b + 1])
    except (BrokenPipeError, ConnectionResetError):
        pass
