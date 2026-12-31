"""Nook 截圖用的假後端（scripts/shots.sh 開它，#692）：書架 4 本、Wiki 6 頁、影音 3 集、晶片 counter 一筆跑完（帶波形）一筆失敗。
資料全寫死，不連網、不讀別的檔。沒列的路徑一律 404，絕不回 401（App 看到 401 會清掉存的金鑰）。
用法：python3 -I tests/fake_backend.py <port> [紀錄檔]；只聽 127.0.0.1。port 給 0 自己挑空的，第一行印出挑到的埠。
給了紀錄檔，收到的每筆請求（方法、網址、標頭、內文）寫一行 JSON：看本機的資料夾名、檔名、搜尋字有沒有送出來（#921）。"""
import http.server, hashlib, json, os, sys, threading, time, urllib.parse

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I 不會把這個資料夾放進來
import fake_words  # 單字庫（#1276）

BOOKS = [
    {"id": 1, "filename": "deep.pdf", "display_name": "深度學習入門", "file_type": "pdf", "author": "齋藤康毅",
     "progress": {"percentage": 42, "updated_at": "2026-12-19T22:00:00Z"}},
    {"id": 2, "filename": "rust.epub", "display_name": "The Rust Programming Language", "file_type": "epub", "author": "Steve Klabnik"},
    {"id": 3, "filename": "cmos.pdf", "display_name": "CMOS VLSI Design", "file_type": "pdf", "author": "Neil Weste",
     "progress": {"percentage": 10, "updated_at": "2026-12-18T20:00:00Z"}},
    {"id": 4, "filename": "wave.pdf", "display_name": "數位訊號處理", "file_type": "pdf", "author": "Oppenheim"},
]
PAGES = [("index", "首頁"), ("ai/深度學習", "深度學習"), ("ai/反向傳播", "反向傳播"),
         ("晶片/verilog", "Verilog 入門"), ("晶片/波形", "怎麼看波形"), ("投資/均線", "均線與趨勢")]
MEDIA = [
    {"id": 1, "video_id": "v1", "title": "從零做 GPT", "source": "yt", "source_name": "頻道 A"},
    {"id": 2, "video_id": "v2", "title": "晶片戰爭 第 3 集", "source": "pod", "source_name": "節目 B"},
    {"id": 3, "video_id": "v3", "title": "訪談 #400", "source": "pod", "source_name": "節目 C"},
]

# 第一集的字幕和問過 Natasha 的地方（#1211）：第三句問了兩次（中間問過別句），第六句問了一次還沒回
CUES = [[0, 4000, "So today we're building a tiny GPT from scratch.", False],
        [4000, 4500, "First we need a tokenizer that turns text into numbers.", False],
        [8500, 5000, "Attention lets every token look back at the tokens before it.", False],
        [13500, 4000, "That's the whole trick, really.", False],
        [17500, 5000, "Then we stack a few of these blocks on top of each other.", False],
        [22500, 4500, "And train it to predict the next character.", False],
        [27000, 4000, "Let's look at the loss curve.", False]]
WORDS = fake_words.Words(CUES, "從零做 GPT")
MEDIA[0]["audio_url"] = "/static/v1.wav?exp=1&sig=x"
WAV = []
MARKS = [
    {"id": 41, "at": "2026-12-25T16:19:00Z", "said": "attention 是怎麼往回看的？", "reply": 42,
     "answer": "每個字算一個**查詢**，跟前面每個字的**鍵**比像不像，越像的那個字的**值**拿越多。"
               "只往回看，是因為訓練時要猜下一個字，不能偷看答案。", "position_ms": 9000,
     "selection": "Attention lets every token look back at the tokens before it."},
    {"id": 43, "at": "2026-12-25T16:22:00Z", "said": "tokenizer 一定要用字元嗎？", "reply": 44,
     "answer": "不一定。這集用字元是因為最簡單；GPT-2 用 BPE，把常一起出現的字母合成一塊。", "position_ms": 5000,
     "selection": "First we need a tokenizer that turns text into numbers."},
    {"id": 45, "at": "2026-12-27T13:05:00Z", "said": "再講一次，為什麼不能看後面的字？", "reply": 46,
     "answer": "想像考試時答案卷就放在旁邊：模型會直接抄，學不到怎麼猜。所以把後面的字**遮起來**，"
               "每個位置只看得到自己和前面。", "position_ms": 11000,
     "selection": "Attention lets every token look back at the tokens before it."},
    {"id": 47, "at": "2026-12-27T13:10:00Z", "said": "為什麼是猜下一個字元？", "reply": None, "position_ms": 23000,
     "selection": "And train it to predict the next character."},
]

def _chat_v1():
    out = []
    for m in MARKS:
        out.append({"id": m["id"], "from": "me", "body": m["said"], "at": m["at"]})
        if m["reply"]:
            out.append({"id": m["reply"], "from": "manager.chief", "body": m["answer"], "at": m["at"]})
            out.append({"id": m["reply"] + 100, "from": "me", "body": "好，那下一段呢？", "at": m["at"]})
            out.append({"id": m["reply"] + 101, "from": "manager.chief", "body": "下一段在講怎麼把字變成向量，" * 6,
                        "at": m["at"]})
    return out


CHAT_V1 = _chat_v1()

COUNTER = """// 4 位元計數器：每個時脈加一，rst 拉高歸零
module counter (
    input  wire       clk,
    input  wire       rst,
    output reg  [3:0] q
);
    always @(posedge clk) begin
        if (rst) q <= 4'd0;
        else     q <= q + 4'd1;
    end
endmodule
"""
TB = """`timescale 1ns/1ps
module counter_tb;
  reg clk = 0, rst = 1;
  wire [3:0] q;
  counter dut(.clk(clk), .rst(rst), .q(q));
  always #5 clk = ~clk;
  initial begin
    $dumpfile("wave.vcd"); $dumpvars(0, counter_tb);
    #12 rst = 0;
    #200 $finish;
  end
endmodule
"""
FILES = [{"path": "rtl/counter.v", "size": len(COUNTER), "text": COUNTER},
         {"path": "tb/counter_tb.v", "size": len(TB), "text": TB}]
NOTE = {"story": "像碼表：每聽到一聲滴答（時脈）就加一，按重設（rst）歸零。",
        "look_at": "先看 rst：它拉高的那段 q 一直是 0。rst 放下後，clk 每往上跳一次，q 就加 1，數到 F 再回 0。",
        "concepts": [{"term": "上升邊", "text": "clk 從 0 跳到 1 的那一瞬間，always @(posedge clk) 只在這時動。"},
                     {"term": "溢位", "text": "4 位元最多數到 15，再加一就回到 0。"}]}
WORKER = {"online": True, "busy": False, "reason": ""}


def vcd():
    """counter_tb 跑 212ns 的波形：clk 每 5ns 翻一次、rst 到 12ns、q 在 clk 上升邊加一"""
    out = ["$timescale 1ns $end", "$scope module counter_tb $end",
           "$var reg 1 ! clk $end", "$var reg 1 \" rst $end", "$var wire 4 # q [3:0] $end",
           "$upscope $end", "$enddefinitions $end", "#0", "0!", "1\"", "b0 #"]
    q, rst = 0, 1
    for t in range(5, 213, 5):
        clk = (t // 5) % 2
        out.append("#%d" % t)
        if t > 12 and rst:
            rst = 0
            out.append("0\"")
        out.append("%d!" % clk)
        if clk and not rst:
            q = (q + 1) % 16
            out.append("b{:b} #".format(q))
    return ("\n".join(out) + "\n").encode()


VCD = vcd()
OK = "a0000000-0000-0000-0000-000000000001"
BAD = "b0000000-0000-0000-0000-000000000002"
RUNS = {
    OK: {"id": OK, "design": "counter", "flow": "icarus", "status": "done", "exit_code": 0,
         "created_at": "2026-12-20T02:41:00Z",
         "artifacts": [{"name": "wave.vcd", "size": len(VCD), "sha256": hashlib.sha256(VCD).hexdigest()}],
         "log": "iverilog -g2012 -o sim rtl/counter.v tb/counter_tb.v\nvvp sim\nVCD info: dumpfile wave.vcd opened for output.\ndone.\n"},
    BAD: {"id": BAD, "design": "counter", "flow": "icarus", "status": "failed", "exit_code": 2,
          "created_at": "2026-12-20T02:30:00Z", "artifacts": [],
          "log": "iverilog -g2012 -o sim rtl/counter.v tb/counter_tb.v\nrtl/counter.v:10: syntax error\n1 error(s) during elaboration.\n"},
}


def run_view(rid, since=None, with_log=True):
    r = {k: v for k, v in RUNS[rid].items() if k != "log"}
    if with_log:
        log = RUNS[rid]["log"]
        r["log_len"] = len(log)
        if since is not None:
            r["log_reset"] = since > len(log)
            log = log if r["log_reset"] else log[since:]
        r["log_tail"] = log
    return r


def design(full):
    fs = FILES if full else [{k: v for k, v in f.items() if k != "text"} for f in FILES]
    return {"name": "counter", "files": fs, "sha": "fake", **NOTE}


def wiki_page(slug):
    t = dict(PAGES).get(slug)
    if t is None:
        return None
    return {"slug": slug, "title": t, "markdown": "這是截圖用假後端的「%s」頁。\n" % t, "frontmatter": {},
            "headings": [], "links": [], "backlinks": [], "targets": {}, "titles": {}, "audio": {}}


# 上課（料理老師 cook 一堂）和舉手問老師（#643）：送出後照經過的秒數走 排隊 → 翻書 → 邊寫 → 答完
LESSON = {"lesson": {"id": 42, "title": "火候入門", "content": {
    "v": 2, "title": "火候入門", "goal": {"objective": "分得出大火、中火、小火各用在哪", "skills": ["火候"]},
    "points": [{"no": 1, "seg": 1, "skill": "火候", "text": "大火快炒、小火慢燉",
                "what": "火力大小決定鍋子多快變熱", "why": "食材外熟內生、或煮太久變柴，都是火候沒抓好",
                "example": "炒青菜用大火三十秒；燉牛肉用小火兩小時", "pitfall": "以為火越大越快熟，其實外面焦了裡面還生",
                "source": "料理/火候"}]}}}
ANSWER = "大火讓鍋面瞬間到兩百度以上，青菜表面的水一下就蒸發，葉子還脆；中小火會讓菜出水，泡在水裡變軟爛。"
ASKS, LOCK = [], threading.Lock()


def ask_view(a):
    if a.get("into"):
        return {"phase": "merged", "into": a["into"]}
    t = time.time() - a["t"]
    if t < 2:
        return {"phase": "queued", "ahead": 1}
    if t < 4:
        return {"phase": "thinking", "doing": "在翻《料理之道》"}
    if t < 7:
        return {"phase": "writing", "partial": ANSWER[: int(len(ANSWER) * (t - 4) / 3)]}
    return {"phase": "done", "answer": ANSWER, "questions": ["那燉湯為什麼要小火？", "中火什麼時候用？"]}


def ask_row(a):
    v = ask_view(a)
    return {"id": a["id"], "slide_key": a["key"], "question": a["q"], "answer": v.get("answer"), "error": None,
            "quote": None, "questions": v.get("questions", [])}


WANTED = [
    {"id": 91, "tutor": "cook", "title": "On Food and Cooking: The Science and Lore of the Kitchen", "author": "Harold McGee",
     "kind": "new", "origin": "syllabus", "unit_no": 3, "stage": "failed", "todo": True, "error": "對方回了 404",
     "reason": "講蛋白質遇熱怎麼變，第 3 單元的實驗都拿它對答案。",
     "candidates": [{"title": "On Food and Cooking (2004)", "host": "archive.org"}], "chosen": 0},
    {"id": 92, "tutor": "cook", "title": "Ratio", "author": "Michael Ruhlman", "kind": "new", "stage": "pending", "todo": True,
     "reason": "用比例記麵團和醬汁，補第 5 單元。"},
    {"id": 93, "tutor": "cook", "title": "Kitchen Chemistry", "kind": "resource", "origin": "syllabus", "stage": "choose", "todo": True,
     "candidates": [{"title": "Kitchen Chemistry 講義", "host": "mit.edu"}, {"title": "Lecture 2", "host": "mit.edu"}]},
    {"id": 94, "tutor": "cook", "title": "鹽油酸熱", "author": "Samin Nosrat", "kind": "library", "stage": "done", "todo": False},
]


class H(http.server.BaseHTTPRequestHandler):
    record = None

    def log_message(self, *a):
        pass

    def parse_request(self):
        ok = super().parse_request()
        if ok:
            n = int(self.headers.get("Content-Length") or 0)
            self.body = self.rfile.read(n) if n else b""
            if H.record:
                row = {"at": time.strftime("%H:%M:%S"), "method": self.command, "path": urllib.parse.unquote(self.path),
                       "headers": dict(self.headers), "body": self.body.decode("utf-8", "replace")}
                with LOCK:
                    H.record.write(json.dumps(row, ensure_ascii=False) + "\n")
                    H.record.flush()
        return ok

    def send(self, code, obj=None, raw=None, ctype="application/json"):
        b = raw if raw is not None else json.dumps(obj, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        u = urllib.parse.urlparse(self.path)
        p = urllib.parse.unquote(u.path)
        q = urllib.parse.parse_qs(u.query)
        if WORDS.handle(self, "GET", p, q, {}):
            return
        if p == "/static/v1.wav":
            with LOCK:
                WAV or WAV.append(fake_words.tone(CUES))
            return fake_words.send_audio(self, WAV[0])
        if p == "/knowledge/documents":
            return self.send(200, BOOKS)
        if p == "/knowledge/wiki/tree":
            return self.send(200, {"pages": [{"slug": s, "title": t} for s, t in PAGES]})
        if p == "/knowledge/wiki/page" or p.startswith("/knowledge/wiki/page/"):
            pg = wiki_page(p[len("/knowledge/wiki/page/"):].strip("/"))
            return self.send(200, pg) if pg else self.send(404, {"detail": "no page"})
        if p == "/knowledge/wiki/search":
            w = q.get("q", [""])[0]
            return self.send(200, {"results": [{"path": s + ".md", "slug": s, "title": t, "snippet": "…" + w + "…"}
                                               for s, t in PAGES if s != "index"]})
        if p == "/knowledge/video_assets":
            vid = q.get("video_id", [""])[0]
            if vid and "cues_zh" in q.get("fields", [""])[0].split(","):
                return self.send(200, [dict(m, cues_zh=[[c[0], c[1], fake_words.ZH[c[0]], c[3]] for c in CUES]
                                            if m["video_id"] == "v1" else []) for m in MEDIA if m["video_id"] == vid])
            if vid and "cues" in q.get("fields", [""])[0].split(","):
                return self.send(200, [dict(m, cues=CUES if m["video_id"] == "v1" else [])
                                       for m in MEDIA if m["video_id"] == vid])
            return self.send(200, MEDIA)
        # 這幾支給空的就好（沒播過、沒讀過、沒有到期的卡、還沒跟 Natasha 說過話），免得畫面上掛「伺服器回 404」
        if p in ("/knowledge/video_assets/playback", "/knowledge/wiki/history", "/knowledge/wiki/review"):
            return self.send(200, {})
        # 教室：只有 cook 一位老師（手機要從這裡點「上課」才進得了課）
        if p == "/knowledge/agents/tutor/roster":
            return self.send(200, {"tutors": {"cook": {"topic": "料理", "college": "life"}},
                                   "colleges": [{"id": "life", "name": "生活", "order": ["cook"]}]})
        # 老師想加的書（教室找書清單）：下載失敗、等批准、挑檔案、標成不用的各一本
        if p == "/knowledge/agents" and q.get("view", [""])[0] == "class":
            return self.send(200, {"books": WANTED, "skipped_books": [
                {"id": 95, "tutor": "cook", "title": "Modernist Cuisine at Home", "author": "Nathan Myhrvold"}]})
        if p == "/knowledge/agents/tutor/courses":
            return self.send(200, {"cook": {}})
        if p == "/knowledge/agents/tutor/courses/mine":
            return self.send(200, [])
        if p == "/knowledge/agents/chief":
            if "marks" in q.get("fields", [""])[0].split(","):
                return self.send(200, {"marks": MARKS if q.get("media", [""])[0] == "v1" else []})
            # 影片 v1 那串：字幕記號的問答（id 跟 MARKS 一樣），中間夾別的話（「到對話裡看前後」用）
            if q.get("topic", [""])[0] == "media:v1":
                return self.send(200, {"chat": CHAT_V1})
            return self.send(200, {"chat": []})
        if p == "/api/v1/eda/examples":
            return self.send(200, {"examples": [{"id": "counter", "title": "4 位元計數器", "level": "入門", **NOTE,
                                                 "files": [], "open": "", "design": "counter"}]})
        if p == "/api/v1/eda/designs":
            return self.send(200, {"designs": [design(False)], "worker": WORKER})
        if p == "/api/v1/eda/designs/counter":
            return self.send(200, design(True))
        if p == "/api/v1/eda/runs":
            return self.send(200, {"runs": [run_view(r, with_log=False) for r in RUNS], "worker": WORKER})
        if p == "/api/v1/eda/runs/%s/artifacts/wave.vcd" % OK:
            return self.send(200, raw=VCD, ctype="text/plain")
        for rid in RUNS:
            if p == "/api/v1/eda/runs/" + rid:
                s = q.get("since")
                return self.send(200, run_view(rid, int(s[0]) if s else None))
        if p == "/knowledge/agents/tutor/cook/lesson":
            return self.send(200, LESSON)
        if p == "/knowledge/agents/tutor/cook/progress":
            return self.send(200, {"progress": None})
        if p == "/knowledge/agents/tutor/cook/asks":
            key = q.get("slide_key", [""])[0]
            with LOCK:
                if key and not any(a["key"] == key for a in ASKS):
                    # 每張先放一題「上次在網頁問過的」（早就答完）
                    ASKS.append({"id": len(ASKS) + 1, "key": key, "q": "上次問的：大火會不會一下就焦？", "t": 0})
                rows = [ask_row(a) for a in reversed(ASKS) if a["key"] == key]
            return self.send(200, {"asks": rows})
        if p.startswith("/knowledge/agents/tutor/cook/asks/"):
            return self.ask_status(p)
        return self.send(404, {"detail": "fake backend"})

    def ask_status(self, p):
        try:
            n = int(p.split("/asks/")[1].split("/")[0])
        except ValueError:
            return self.send(404, {"detail": "fake backend"})
        with LOCK:
            a = next((a for a in ASKS if a["id"] == n), None)
        return self.send(200, ask_view(a)) if a else self.send(404, {"detail": "no ask"})

    def do_POST(self):
        u = urllib.parse.urlparse(self.path)
        p = urllib.parse.unquote(u.path)
        body = json.loads(self.body or b"{}")
        if WORDS.handle(self, self.command, p, urllib.parse.parse_qs(u.query), body):
            return
        if p == "/knowledge/agents/tutor/cook/ask":
            if not body.get("slide_key") or not body.get("slide_text") or not body.get("question"):
                return self.send(422, {"detail": "缺欄位"})
            with LOCK:
                a = {"id": len(ASKS) + 1, "key": body["slide_key"], "q": body["question"], "t": time.time()}
                if (body.get("follow") or {}).get("merge"):
                    # 還沒寫出字的跟這句一起答（#1474）
                    for b in ASKS:
                        if b["key"] == a["key"] and time.time() - b["t"] < 4 and not b.get("into"):
                            b["into"] = a["id"]
                ASKS.append(a)
            print("ASK", a["id"], a["q"], json.dumps(body.get("follow"), ensure_ascii=False), file=sys.stderr, flush=True)
            return self.send(202, {"id": a["id"], "error": None})
        if p == "/knowledge/agents/tutor/cook/asks/settle":
            return self.send(200, {"settled": 0})
        if p.startswith("/knowledge/agents/tutor/cook/asks/") and p.endswith("/settle"):
            return self.ask_status(p)
        return self.send(404, {"detail": "fake backend"})

    do_PUT = do_DELETE = do_PATCH = do_POST


if __name__ == "__main__":
    if len(sys.argv) > 2:
        H.record = open(sys.argv[2], "a", encoding="utf-8")
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H)
    print(srv.server_address[1], flush=True)
    srv.serve_forever()
