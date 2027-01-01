package org.quarktech.nook;

/**
 * nook-jni（Rust，crates/nook-jni/src/lib.rs）。資料、白名單、快取都在 Rust，Kotlin 不自己打 HTTP。
 * 回傳是 JSON 字串（錯誤 {"error":…}，要重新登入的多 "login":true）或 null。
 * 會連網的（books、cover、openBook、message、flush、closeBook、loginExchange）不要在 UI 執行緒叫；
 * openBook、message、flush、closeBook 在同一條背景執行緒照順序叫。
 */
public final class NativeNook {
    static { System.loadLibrary("nook_jni"); }
    private NativeNook() {}

    /** 連結（#679）提示條：{"text","url","go","help"}，url 已核過是本站；沒有待核准（或後端沒有這支）是 {}。會連網 */
    public static native String linkPending();
    /** 設定頁「連結」：{"group","rows":[{"id","machine","scopes":[{"text","danger"}],"times","revoke","revokeHelp","note"}]（note：機器那筆會撤整台，null 是一般連結）,"error","enroll":{"label","help","url"}|null,"page","log","hide","loading"}，
     *  後端沒有這支是 {}；enroll 是「允許新機器登記」、page 是中止要開的網站連結頁（url 都已核過是本站；Nook 金鑰只讀）。會連網 */
    public static native String links();
    /** 一條的紀錄：{"lines":[…]}。會連網 */
    public static native String linkLog(String id);
    /** 館藏「原始碼」「網站」分頁（#765、#769）：kind 是 repo 或 site；{"help","rows":[{…,"pages":[{"slug","label"}]}],"empty",…}
     *  或 {"hidden"}（不是站長）或 {"error"}（讀不到）。會連網 */
    public static native String wikiSources(String kind);
    /** 在 kind 那個分頁登記一個來源（貼的網址或建議鈕的網址）：{"ok","note"}；ok=false 是網址看不懂或不是這個分頁那種、沒送出。會連網 */
    public static native String wikiSourceAdd(String url, String kind);
    /** 停用／打開：{"note"}。會連網 */
    public static native String wikiSourceSet(long id, boolean on);
    /** 移除：{"note"}。會連網 */
    public static native String wikiSourceDelete(long id);

    /** 教室（#553）：tutor 是 null 拿整頁，不然是那位老師的課程地圖，照 width（dp）排好。會連網 */
    public static native String classroom(String tutor, float width);
    /** 整頁出來之後才補的（classroom(null) 不等它，這支比較慢）：{"needs","talks","suggest"}，拿不到的那個沒有。會連網 */
    public static native String classroomExtras();

    /** 選一節來上（寫進帳號、後端排備課）：fromHere＝這條線從這一節往下，不然只上這一次。
     *  {"said": 選好之後那一句, "page": 重拿的整頁（同 classroom(null)）}，沒選成是 {"error"}。會連網 */
    public static native String classroomPick(String tutor, String key, boolean fromHere);
    /** 站長核可課綱草稿（draft 是他看的那一份）：{"said","ok","page"}，連不上是 {"error"}。會連網 */
    public static native String classroomApprove(String tutor, long draft);
    /** 「全部核可」的名單：{"list":[{tutor,name,id,note}],"ask"}（id 是 null 的不能核可，note 寫原因），拿不到是 {"error"}。會連網 */
    public static native String classroomDrafts();
    /** 一科一科核可（list 是上面那幾列的 JSON，一科沒成功不擋別科）：{"lines":[[字,顏色]],"page"}，連不上是 {"error"}。會連網 */
    public static native String classroomApproveAll(String list);
    /** 老師建議的書一本一本開始找檔、不下載（list 是整頁的 suggest.list）：{"lines":[[字,顏色]],"page"}，連不上是 {"error"}。會連網 */
    public static native String classroomSearchAll(String list);
    /** 那位老師想加的書：{"books":{…}}（什麼都沒有是 {"books":{}}），拿不到是 {"error"}。會連網 */
    public static native String classroomBooks(String tutor);
    /** 對一本書送一個動作（act：approve、skip、unskip、search、choose、retry；index 是 choose 挑第幾個檔，其他給 -1），再重拿書單：
     *  {"books"}，沒成功多 "error"（原因，照原話給站長看；不會要求重新登入）。會連網 */
    public static native String classroomBook(String tutor, long id, String act, int index);
    /** 找不到檔：改書名、作者再找（書名空白回 {"error"}），回的跟 classroomBook 一樣。會連網 */
    public static native String classroomBookSearch(String tutor, long id, String title, String author);
    /** 教室裡其他會寫進帳號的鈕（what：draft 請老師排／接著排／重排，text 是意見；refill、rebuild 用 key＝節，waiting＝老師停著；
     *  start 用 id＝整理那一件；own、drop、restore、book 用 id＝缺口單，book 的 text、author 是書名作者；approve 的 text 是書單 id，逗號分開；why、guide 請老師寫為什麼先學、章介紹）：
     *  {"said": 送成之後那一句，null 就用鈕自己帶的}，沒成功 {"error"}。會連網 */
    public static native String classroomSend(String tutor, String what, String key, long id, String text, String author, boolean waiting);
    /** 跳級小考（what：plan 用 key＝按「從這一節開始往下」的那一節，要問就回 {"plan","test","jump"}，不用問就直接跳、回的跟 classroomPick 一樣；
     *  start 用 key、poll 用 id、submit 用 id 和 picks＝每題選第幾個（逗號分開）→ {"id","text","wait","phase","questions","start","submit","again","jump"}，
     *  交完卷再多 "page"＝重拿的整頁），沒成功 {"error"}。會連網 */
    public static native String classroomSkip(String tutor, String what, String key, long id, String picks);
    /** 遊戲老師的隊伍、收集：兩個都 null 是拿；party（四列 JSON）或 collected（名字 JSON 陣列）給了先存再拿。回的樣子見 nook-jni classroom.rs game_json，
     *  存了隊伍多 "said"；沒成功 {"error"}。會連網 */
    public static native String classroomGame(String party, String collected);
    /** 隊伍改了一列（不連網，UI 執行緒可叫）：data 是 classroomGame 回的 data，rows 是畫面上那四列；who 不是 null 就把第 i 列換成這個人 →
     *  重算的整份（每列可選的人、頭目照這四列算），格式跟 classroomGame 一樣；格式不對 {"error"} */
    public static native String classroomGameRows(String data, String rows, int i, String who);

    /** 外觀（不連網，UI 執行緒可叫）：path 是存的檔，set 是要改的一項（mode:dark、theme:rose-pine、text:large、reopen:true、last:2、voice:false、figure:off）或 null，night 是系統現在深色 →
     *  {"reopen","last","voice","figure","mode","text","scale","dark","key","keys":[深色選的,淺色選的],"c":{色票},"js":閱讀器換色,"themes":[{"key","name","t"}],"error"} */
    public static native String look(String path, String set, boolean night);
    /** 書的快取放這個資料夾；錯誤訊息或 null */
    public static native String init(String dir);
    /** 換金鑰（null 是登出）；錯誤訊息或 null */
    public static native String setToken(String site, String token);
    /** {"url","verifier","state"} */
    public static native String loginStart(String site, String client, String device);
    /** {"key":"qtk_…"} 或 {"error"} */
    public static native String loginExchange(String site, String code, String verifier);
    /** 上次存的那份，不連網（page：books、domains、media、classroom〔arg 是老師，null 是整頁〕、vocab）；樣子同拿新的那支，沒存過 {"error"} */
    public static native String last(String page, String arg, float width);
    /** 連網拿書架（分類另外用 shelfDomains；catchUp：先補送沒送成的讀到哪，只在 net 那條用）：{"books":[{"id","title","author","kind","percent","done","wiki":徽章的字,"page":wiki 頁}],"resume":[…],"total","sorts":[{key,label}],"poll":過幾毫秒再拿一次（0 不用）} */
    public static native String books(boolean catchUp);
    /** 書架篩選列的分類（連網）：{"domains":{"top":[{id,name,count,subs}],"levels":[{key,label,count}],"natures":[…],"total"}|null} */
    public static native String shelfDomains();
    /** 在上次 books() 拿到的書上搜尋、篩選、排序（不連網，UI 執行緒可叫）：{"books":[…],"resume":[…],"total"}；
     *  domain、sub ≤ 0 是不篩，level、nature 空或 null 是不篩，sort 是 books() 的 sorts 的 key */
    public static native String shelfPick(String query, long domain, long sub, String level, String nature, String read, String sort);
    /** 圖書館：連網照搜尋、篩選、排序拿第一頁（參數同 shelfPick，sort 是 sorts 的 key，第一個是預設）：
     *  {"groups":[{"name","books":[{"id","title","kind":開不了是 null,"sub","score","shelf","cover"}]}],"left":還有幾本沒拿,"domains":同 shelfDomains()，拿到才有,"sorts"} */
    public static native String library(String query, long domain, long sub, String level, String nature, String sort);
    /** 圖書館的分類（連網），回同 library()：篩選列、分組的名字這時才有 */
    public static native String libraryDomains();
    /** 照上次 library() 的搜尋、篩選、排序拿下一頁接在後面（連網），回同 library()（前面拿過的也在） */
    public static native String libraryMore();
    /** 有書在排進 Wiki（library() 回的 poll 大於 0）：只重拿那幾頁的 Wiki 狀態（連網），回同 library() */
    public static native String libraryPoll();
    /** 圖書館立即找書（連網）。start 只在本人點擊時為 true，round 用畫面上次看到的值。 */
    public static native String libraryCuration(boolean start, long round);
    /** 圖書館的一本加入書架（連網）：{} 或 {"error"} */
    public static native String libraryAdd(long id);
    /** 封面（PNG、JPEG、WebP、GIF）；沒有是 null */
    public static native byte[] cover(long id);
    /** 先把書檔抓到這支手機（有了就馬上回）：{} 或 {"error"}；會跑很久，不要放在 openBook 那條執行緒 */
    public static native String fetchBook(long id, String kind);
    /** 書檔進度 {line, stalled}；尚未收到資料時是 null（不連網） */
    public static native String fetchProgress(long id);
    /** 下載（快取沒有的話）、拿位置和劃線：{"url":閱讀器網址}；from 是我的劃線那筆的 location（null 從上次位置開） */
    public static native String openBook(long id, String kind, String from);
    /** 我的劃線：{"items":[{"book","title","kind","location","text","note","rgb","page"}],"more"} */
    public static native String mine(long offset);
    /** 我的劃線搜尋和篩顏色（不連網）：items 是 mine 拿過的陣列，rgb 空字串是不篩 → {"items","colors":[{"rgb","label"}]} */
    public static native String minePick(String items, String query, String rgb);
    /** 熱門頁（熱門、影片、報告、播影片、聽歌）的動作：{"op",…,"tz"} → 整頁要畫的，欄位見 nook-jni trend.rs 的 view；{"error","login"}。
     *  op 是 load、flush、run、extra 的會連網，其他不連網（UI 執行緒可叫）。回的 "push" 是 true 就排一次 flush */
    public static native String trendDo(String op);
    /** 影片縮圖（會連網）；沒有是 null */
    public static native byte[] ytThumb(String id);
    /** 設定頁「下載的書」（讀檔，不連網）：{"n","size","error"}；clear 先清掉，開著的那本留著 */
    public static native String savedBooks(boolean clear);
    /** 設定頁的新版（#538）：me 是裝的 versionCode；JSON 見 nook-jni app_latest */
    public static native String appLatest(long me);

    /** 這版改了什麼（#758）：seen 上次打開的 versionCode（沒記過傳 -1），history 是設定頁的改動紀錄；{"versions":[{"name","date","items"}]} */
    public static native String whatsNew(long seen, boolean usedBefore, long me, boolean history);
    /** 一份報告：{"html","csp"}（顯示時關掉 JS、header 帶 csp） */
    public static native String trendReport(String name);
    /** Wiki 一頁（空的是首頁）：{"slug","title","html","csp","strip","pre"}（html 是內文，顯示時關掉 JS、header 帶 csp；strip 是這頁屬於哪本書、下一頁、原書，pre 是書首頁的先修，沒有是 null）；anchor 是要停在哪一節（空的是最上面），有就多一個 jump */
    public static native String wikiPage(String slug, String anchor);
    /** 長按連結先看一眼：{"title","meta","text"}（meta 沒有是 null，text 開頭那段純文字）或 {"error"}。會連網，不換頁 */
    public static native String wikiPeek(String slug);
    /** 第一次進 Wiki：接回上次讀到的頁（別台讀的也接，不見了開首頁），同 wikiPage，多 "jump":"sN" 是上次那段。會連網 */
    public static native String wikiStart();
    /** 每 5 秒：捲到哪、整頁多高（CSS px）、最近 3 分鐘動過、看得到這頁、剛接回還沒動。存讀到哪、送閱讀時間；{} 或 {"login"}。會連網 */
    public static native String wikiTick(String slug, float scroll, float height, boolean active, boolean seen, boolean hold);
    /** 先不提醒："next" 這本書的下一頁、"pre" 這頁的先修；回 {"strip","pre"}（同 wikiPage 裡的），不連網 */
    public static native String wikiQuiet(String what);
    /** 原書：捲到哪、整頁多高（CSS px）。{"book":{id,kind,title},"from":頁碼|null}、{"media","title"} 或 {"error"}。書摘頁第一次會連網拿原書目錄 */
    public static native String wikiSource(float scroll, float height);
    /** 「請 Natasha 講解」：捲到哪、整頁多高（CSS px）、選的字（沒選給空字串）。{"ask","text"}（text 放 natashaSay 的 here.selection）或 {}（沒開頁），不連網 */
    public static native String wikiExplain(float scroll, float height, String sel);
    /** Wiki 搜尋：{"hits":[{"slug","label","snippet"}]} */
    public static native String wikiSearch(String q);
    /** Wiki 的 audio: 連結：拿檔解碼切段，{"rate"}，接著 wikiAudioRead 讀 s16le 單聲道；{"error","login"}。逐句的小檔多 "wave":[0–1…]、"secs"（聲波圖）。會連網 */
    public static native String wikiAudio(String link);
    /** 剛才那段從 at（0–1）再讀一次：{"rate"} 或 {"error"}，不連網 */
    public static native String wikiAudioSeek(float at);
    /** 讀進 buf，回幾個 byte；0 是播完 */
    public static native int wikiAudioRead(byte[] buf);
    /** Wiki 書目：{"books":[{"title","pages":[{"slug","name"}]}]} */
    public static native String wikiBooks();
    /** 每日複習卡（連網，每次打開重拿今天的）：{"card":{key,kind:chapter|word|highlight,book,heading,new,claims,ask,note,color,sound,retire,open:{label,page}|{label,book:{id,kind,title},from}|{label,error}},"left","empty":{title,hint},"retired":"已移出…","grades":[{id,label}],"retire","note"} 或 {"error","login"} */
    public static native String wikiReview();
    /** 評第一張：again、hard、good、retire（連網）；回同 wikiReview */
    public static native String wikiGrade(String grade);
    /** 復原剛才的「不再出」（連網）；回同 wikiReview */
    public static native String wikiUndo();
    /** 閱讀紀錄（連網，每次打開重拿）：{"head":"連續 N 天 · 近 7 天 …","shelf":[{"label","rows":[{"book","title","sub","pct","want":bool|null 不用標,"done","next":{"slug","label"}|null}]}],"map":[{"domain","levels":[{"label","books":[{"book","title","started","pre":[book],"post":[book],"note"}]}]}],"days":[{"day","time"|null,"part":0–100}],"log":[{"slug","label","day","time"}]} 或 {"error","login"} */
    public static native String wikiLog();
    /** 一本標 want 想讀、done 讀完，空的是取消（連網）；回同 wikiLog */
    public static native String wikiMark(String book, String mark);
    /** 搜尋／跳到（同桌面 ⌘K）：extra 是 Kotlin 有的各頁和影音 [{kind:page|media,title,note,key}]（影音的 key 是那集的 id），Rust 補書架和已拿到的 Wiki 頁、照 nook_core::find 排；
     *  回 {rows:[{kind:page|media|book|wiki|search,title,note,key,book?}]}，沒打字是繼續讀和各頁，打字最後一列是「在 Wiki 全文搜」 */
    public static native String find(String query, String extra);
    /** 整站的分類樹（連網，第一次約 1MB；拿過就不再連網）：{"page"} 或 {"error"}。page 同 wikiPage，開著的那頁要重畫（麵包屑、標籤、圖）才有 */
    public static native String wikiTree();
    /** 樹現在看得到的列（不連網，UI 執行緒可叫）：{"rows":[{"slug","title","page":能開,"folder","open","depth"}]}，還沒拿到樹 rows 是 null；toggle 是要收合、展開的資料夾，"" 不動 */
    public static native String wikiTreeRows(String toggle);
    /** 頁裡的站內圖，path 是網址 /wiki/img/ 後面那段；帶金鑰拿（不要在 UI 執行緒叫），拿不到是 null */
    public static native byte[] wikiImage(String path);
    /** 頁面的一則訊息：{"eval"}、{"later"}、{"saved"}、{"wiki":頁}、{"full":"toggle"|"leave"}、{"export":true}、{}、錯誤；丟掉的是 null */
    public static native String message(String body);
    /** 開著這本的劃線匯出成 Markdown（不連網）：{"name":"書名-筆記.md","md"} 或 {"error"}；now 是印在最後的當地時間 */
    public static native String notesExport(String title, String now);
    /** 下載原檔存到 App 的暫存檔 path（Kotlin 再抄到使用者選的位置）：{} 或 {"error"} */
    public static native String saveBook(long id, String path);
    /** 書架的「整理到 Wiki」（#769）：{"status"}（pending 排隊、unassigned 沒有對應的學院）或 {"error","login"}。會連網 */
    public static native String bookIngest(long id);
    /** 送出還沒送的位置；錯誤或 null */
    public static native String flush();
    /** 回書架（先送位置）；錯誤或 null */
    public static native String closeBook();
    /** 從 from（出處、劃線）開的書，畫面重建後要從哪裡開；翻過、記下了是 null（照平常接回去）。不連網 */
    public static native String bookFrom(String from);
    /** 按登出：送位置、關書、叫後端撤金鑰、清書、拿掉金鑰；錯誤或 null（Keystore 的金鑰由呼叫端刪） */
    public static native String signOut();
    /** /book/ 後面那段 → {"status","csp","mime","file","start","count","range"} */
    public static native String book(String rest, String range);
    /** appassets 的 / 後面那段 → {"file","mime","csp"}；表外的 null */
    public static native String asset(String path);
    /** 影音清單：{"items":[{"id","title","sub","frac","source","category","date","badge","page","web","can","label","dur","thumb"}],"resume":第幾筆|null,"busy","suggest":[{"id","name"}],"sources":[{"key","label","n"}],"cats":{來源:[分類]}} */
    public static native String mediaList();
    /** 影音封面：mediaList 的 thumb（會連網，外站、不帶金鑰）；拿不到、不是圖是 null */
    public static native byte[] mediaThumb(String url);
    /** 整理進 wiki：what 是 start／cancel（id 是建議的編號）、ingest（id 是 video_id）。錯誤或 null（會連網） */
    public static native String mediaWiki(String what, String id);

    /** 整理進 Wiki 的名單：{"line","running","waiting","finished":[{"id","name","sub","pct","bad","page"}],"poll"}（會連網）；取消用 mediaWiki("unqueue", id) */
    public static native String wikiQueue(boolean video);
    /** 開一集（前一集忘掉）：{"id","title","source","url","web","start","dur","subs","cues":[[開始 ms,長度 ms,文字,廣告,中譯|null,[[字從哪,到哪,幾時念 ms,第幾個重點詞|-1]]]],"terms":[[重點詞,詞性,中文]]|null,"paged":整理進 wiki 了,"page":這集自己的 wiki 頁|null,"study":聽力教材|null（格式看 nook-jni media.rs 的 study）} */
    public static native String mediaOpen(String videoId);
    /** 正在播的那集第 i 個詞的單字圖，等比放進 w×h 像素的 PNG；沒有、畫不出來是 null（不連網，但要一點時間） */
    public static native byte[] mediaFigure(int i, int w, int h);
    /** 正在播的那集（mediaOpen 回的那份）；沒有是 null */
    public static native String mediaNow();
    /** 正在播的那集問過 Natasha 的句子（會連網）：{"vid","on":[[第幾句,[{"id","when","head","said","answer"|null,"replied"}]]]}，每句舊的在前；拿不到是 {"vid":null,"on":[]} */
    public static native String mediaAsked();
    /** 音檔網址過期時重拿：{"url"} */
    public static native String mediaUrl();
    /** 播放器報位置（ms）；到時間或剛停下就存。錯誤或 null（會連網） */
    public static native String mediaTick(long ms, long durMs, boolean playing);
    /** 不播了：ms ≥ 0 先存位置；ms < 0 只忘掉。錯誤或 null（會連網） */
    public static native String mediaStop(long ms, long durMs);
    /** 正在念第幾句，-1 是沒人講話（不連網，UI 執行緒可叫） */
    public static native int mediaCue(long ms);
    /** 上一句／下一句（forward）的開頭 ms；沒有逐字稿 -1（不連網） */
    public static native long mediaStep(long ms, boolean forward);
    /** 重聽這句：正在念那句的開頭 ms；沒有 -1（不連網） */
    public static native long mediaReplay(long ms);
    /** 循環到尾巴要跳回哪（ms），-1 不用跳（不連網） */
    public static native long mediaBack(long ms);
    /** 跟讀開關：每句念完自動停（聽寫時傳 false；不連網） */
    public static native void mediaShadow(boolean on);
    /** 播放器跳了位置（任何 seek）：跟讀重算，跳過句尾不算念完（不連網） */
    public static native void mediaSeeked();
    /** 播放中每 50ms 報位置：跟讀開著、剛念完一句回 true 要暫停（不連網） */
    public static native boolean mediaShadowStop(long ms);
    /** 循環鈕：key 是 l、a、b、off → {"cue","a","ab","text"}（不連網） */
    public static native String mediaLoop(String key, long ms);
    /** 點了第 i 句：單句循環中就改循環這句（不連網） */
    public static native void mediaPick(int i);
    /** 聽寫的第 i 句，-1 是從頭：{"i","hint","next":下一句|null}（不連網，下面三個也是） */
    public static native String mediaDict(int i);
    /** 聽寫對答案：[[正確句子的字,對不對]] */
    public static native String mediaDictDiff(int i, String input);
    /** 填空每句挖哪幾段：[[[從哪,到哪]]]；level 是 easy／medium／hard */
    public static native String mediaCloze(String level);
    /** 填空答對沒（大小寫、標點不算） */
    public static native boolean mediaClozeOk(String answer, String word);
    /** 上傳一本書：JSON 格式寫在 nook-jni 的 upload.rs。選檔只給檔名和大小；start 才給 fd（detachFd 的，Rust 關），都不等網路 */
    public static native String uploadPick(String file, long size);

    public static native String uploadStart(String name, int fd);

    public static native String uploadLook();

    public static native String uploadStop(boolean keep);

    /** 書庫找書：都是 JSON 字串，格式寫在 nook-jni 的 anna.rs；都會連網，別在主執行緒叫 */
    public static native String annaSearch(String q);

    public static native String annaPoll(String job, long secs);

    public static native String annaImport(String raw);

    public static native String annaProgress(String task, long sinceOkMs);

    /** 空字串讀取下次搜尋的來源，anna 或 zlib 才寫入。 */
    public static native String bookSource(String change);
    public static native String annaQuota(String source);

    public static native byte[] annaCover(String url);

    /** 播客來源：{"items":[{"id","name","on","limit","ads","line","bad"}],"foot","web"}（會連網，下面那個也是） */
    public static native String podcasts();
    /** 改一個來源：what 是 on（n 是 1／0）、limit（n 集）→ {} 或 {"error","login"} */
    public static native String podcastDo(long id, String what, long n);
    /** 單字庫：{"words":[[字,詞性,等級,來源的名字,中文|null]],"sources":[[來源,來源的名字]]}（會連網） */
    public static native String vocab();
    /** 影音「統計」（會連網）：{"days":[{"day","seconds","label","time"}],"since"}，舊到新、最後一筆是今天；{"error","login"} */
    public static native String mediaDaily();

    /**
     * 統計的圖畫成 PNG：days 是 mediaDaily 的 days 整串 JSON，year 是年曆、不是就是近 30 天長條；
     * w、h 是 dp，dpr 是螢幕密度；picked 是選的那天（空字串是今天）；colors 是 {bg, fg, muted, line, accent}。
     * 畫不出來是 null。畫圖要一點時間，不要在 UI 執行緒叫。
     */
    public static native byte[] statsPng(String days, boolean year, double w, double h, double dpr, String picked, int[] colors);

    /** 圖上 (x, y)（dp）是哪一天；沒點到是空字串 */
    public static native String statsHit(String days, boolean year, double w, double h, double x, double y);
    /** 單字庫篩過留下第幾個字；source null 是全部（不連網） */
    public static native int[] vocabPick(String query, String source);
    /** 聽力測驗的題目（會連網），回測驗現在的樣子，欄位見 nook-jni study.rs 的 quiz_view */
    public static native String quizLoad();
    /** 測驗的動作：start、answer（選第 i 個）、next、see（只看現在到哪）（不連網），回的同 quizLoad */
    public static native String quizDo(String what, int i);
    /** 這題的音檔：{"rate"}，接著 wikiAudioRead 讀（會連網） */
    public static native String quizAudio();
    /** 上課：進教室、備課中重拿、去下一堂（會連網）。回現在的樣子，欄位見 nook-jni lesson.rs 的 view；{"error","login"} */
    public static native String lessonLoad(String tutor);
    /** 這一堂現在的樣子（不連網）；沒在上課是 null */
    public static native String lessonView();
    /** go 第 i 張、pick 選第 i 個、grade 自評 0–2、reveal 翻開、sure 1／0、line 下一句（不連網），回的同 lessonView */
    public static native String lessonDo(String what, int i);
    /** 送還沒送的作答，all 時連進度（會連網，下面兩個也是）：{} 或 {"error","login"} */
    public static native String lessonSync(boolean all);
    /** 翻到最後一張：記上完、判過關 */
    public static native String lessonFinish();
    /** 離開教室：還沒送的送完就收掉 */
    public static native String lessonClose();
    /** 舉手問老師（#643，會連網）：換了張就讀這張問過的、lessonAsk 排著的輪到了就送出、正在盯的到時間就問進度。
     *  回的同 lessonView（hand、handIn 欄位），多了這次要念的 handSay、handFirst、handFeels、handSpots、handAsk；{"error","login"} */
    public static native String lessonHand();
    /** 問老師一句（不連網，接著叫 lessonHand 送）：回的同 lessonView，多了 cut（打斷了哪一題，拿去叫 lessonInterrupt；沒有是 null）；
     *  沒字、沒板書是 null。老師念到、寫到一半就打斷，還沒開口的跟這句一起答。
     *  on、end：正在念第 on 題的第 end 個 byte；沒在念 on 是 -1，end 是寫到一半的看到哪（開著念稿是 0） */
    public static native String lessonAsk(String question, boolean spoken, long on, int end, long ink);
    /** 換他說（不連網）：老師寫到一半的停在那裡，還沒開口的先不動；參數和回的同 lessonAsk */
    public static native String lessonCut(long on, int end);
    /** 課為了一句問話停著時一直問（不連網）：held 課本來在講、為了問話才停；told 答完也念完了；quiet 沒人說話、人還在教室。
     *  回 0 還不用、1 正在數那幾秒、2 現在自己接著講（只回一次）。now 是只會往前的毫秒 */
    public static native int lessonGoOn(long now, boolean held, boolean told, boolean quiet);
    /** 跟後端說打斷了哪一題（會連網） */
    public static native void lessonInterrupt(long id);
    /** 過了 ms：老師寫到一半的字再長出來一點：{"hand":同 lessonView,"go":還要再叫}；換了張、下課了是 null。不連網 */
    public static native String lessonHandStep(long ms);
    /** 晶片頁（#757、#854）範例清單，重拿（會連網，chipExFind、chipExPage 也是）：
     *  {rev,old,q,source,wave,waves,total,sources:[{id,label,count}],route,path:[同 items，多 {no,goal,labs:{say,done,next,again}}],sections:[{level,count,open,loading,more,items:[{id,title,story,meta,has,wave}]}],note}；{"error","login"}。
     *  wave 是只看有波形的、waves 是有波形的個數（照搜尋、來源算）；items 的 wave 是這個有沒有波形。
     *  old 是還有更新前的；rev 比手上小的是晚到的舊樣子，丟掉 */
    public static native String chipExamples();
    /** 照順序學每個做到哪（連網），回的同 chipExamples；清單正在換的時候是 {"error"}，下次拿清單就有 */
    public static native String chipMine();
    /** 搜尋、換來源（source 空的是全部）、開關只看有波形的；回的同 chipExamples */
    public static native String chipExFind(String q, String source, boolean wave);
    /** 按一級的標題：開或收，不連網；多一個 load，true 要接著叫 chipExPage */
    public static native String chipExLevel(String level);
    /** 開著的這一課的「從原理推」「實際接」（key 是 view 的 leaves 裡的）：{"html","csp"}，沒有是 null。會排數學式，放背景叫 */
    public static native String chipLeaf(String key);
    /** 那一頁開了（key）、收了（空字）：問 Natasha 時她知道他停在哪 */
    public static native void chipLeafOn(String key);
    /** 照順序學換一條（key 是清單 tracks 裡的），不連網；回的同 chipExLevel */
    public static native String chipExTrack(String key);
    /** 一級的「再載入」：標成在拿，不連網；同樣看 load */
    public static native String chipExMore(String level);

    /** 拿一級的下一頁（連網）：chipExLevel、chipExMore 回 load:true 時接著叫 */
    public static native String chipExPage(String level);
    /** 下載範例 id（還沒拿過完整內容先拿）、開第 file 個檔（-1 是範例說先開的、-2 是 Yosys 合成出的電路圖，
     *  沒跑過就送去跑、等跑完，最多兩分鐘；會連網、讀檔）。回的同 chipView；下載時又點了別的是 {"stale":true} */
    public static native String chipOpen(String id, int file);
    /** 同上，照設計名和檔名開；time、sig 是波形要指到的時間和訊號（null 是沒說） */
    public static native String chipOpenAt(String design, String file, String time, String sig);
    /** 開範例 id 的動手題（會連網、讀檔）：lab 是指定哪一題，null 是從上次那題接。回的同 chipView，drill 是
     *  {ex,place,covered,curve（看的是曲線，畫面在 sweep）,words:{cover,peek,open,look,ask} 那幾個鈕的字,lab（同 journeyView 的 labs，多 code）,
     *  settled,look,ask,source 參考資料網址,wiki:{slug,title},prev:{at,lab,here},next}；
     *  here 是不用另外打開檔，用 chipDo("lab-go") 換題就好。答題用 journeyAnswer，答完叫 chipDo("lab-look") */
    public static native String chipLabs(String id, String lab);
    /** 「今天再考」：同 chipLabs，從到期的那題開始、之前答的不算 */
    public static native String chipAgain(String id);
    /** 晶片頁現在的樣子（不連網）：kind 是 none、wave、src、sch、later，欄位見 nook-jni chip.rs 的 view_of；
     *  sch 多 info（下面那一行），點到的元件有原始碼再多 src:{design,file,line}（三個值給 chipOpenAt 開到那一行），
     *  還能往下走多 go（鈕上的字）；合成的圖有 crumbs（路徑，最後一個是現在這層）、layer（整層畫不下時的說明，不然 null）、points（可以挑幾個點往回看） */
    public static native String chipView();
    /** 波形的操作（不連網）：zoom（a=x、b=倍數）、pan（a=往右拖）、full、tap（a=x、b=y）、scroll（a=列）、toggle（a=訊號 id）、radix（選起來那條換下一種進位，沒選就全部；鈕上的字是 wave.radix）、
     *  edge（a=1 往後、0 往前）、close；會亮的板子：board-edge（同 edge）、board-play（a=1 是剛按播放；沒有下一步回的多 stop:true）、
     *  board-first、board-tap（a=x、b=y）；動手題：lab-go（a=第幾題）、lab-peek（先看波形）、lab-off、lab-look（停到那一刻）；
     *  自己撥開關：play-on、play-off（回原來的波形）、play-run、play-more（多跑幾拍）、play-stop（不等了）、play-clear、play-remove（a=第幾次）；
     *  改數值馬上看：sweep-on、sweep-off、sweep-set（a=第幾個旋鈕、b=第幾格）、sweep-pick（a=量測第幾列，再按一次看整段）、sweep-all、sweep-reset。座標是 CSS 像素（dp）。
     *  電路圖（kind 是 sch）：zoom-at（a=x、b=y，兩指中心）接 zoom（a=倍率，>1 拉近）、pan（a=dx、b=dy）、full、
     *  tap（a=x、b=y：先看 8dp 內的導線，再看元件，點空白取消）、close；合成的圖一層一層看：sch-go（點著的那塊走進去）、sch-crumb（a=回到路徑第幾站）、
     *  sch-from（a=從第幾個點往回看）、sch-points（多回 list:[{label,register}]，一層可能有幾千個，要挑才拿）。回的同 chipView */
    public static native String chipDo(String what, double a, double b);
    /** 自己撥開關：送出去、看跑到哪的一步（會連網、會等一下）：chipView 的 play.busy 是 true 就一直叫。回的同 chipView；沒有要做的是 {"stale":true} */
    public static native String chipPlay();
    /** 自己寫 Verilog（#1194）：送出去、看跑到哪的一步（會連網、會等一下）：chipView 的 write.busy 是 true 就一直叫。
     *  回的同 chipView；沒有要做的是 {"stale":true} */
    public static native String chipWrite();
    /** 自己寫：框裡的字換了（存在這台；問 Natasha 的那一次才帶）。回 moved（「重來」能不能按）、stale（結果是改之前的）、say */
    public static native String chipWriteCode(String code);
    /** 自己寫：下載標準答案、你的、比對疊在一起的波形，換成開著的檔（會連網）。回的同 chipView；{"error"} */
    public static native String chipWriteWave();
    /** 波形畫進 w×h（dp）、dpr 倍的 PNG；沒開波形是 null（不連網，但要一點時間） */
    public static native byte[] chipWave(double w, double h, double dpr);
    /** 電路圖畫進 w×h（dp）、dpr 倍的 PNG，第一次整張放進去；沒開電路圖是 null（不連網，但要一點時間） */
    public static native byte[] chipSch(double w, double h, double dpr);
    /** 改數值的曲線畫進 w×h（dp）、dpr 倍的 PNG；沒開著、這個組合沒有算是 null（不連網，但要一點時間） */
    public static native byte[] chipSweep(double w, double h, double dpr);
    /** 改數值上面那張電路圖（不動的部分）；沒有是 null */
    public static native byte[] chipCircuit(double w, double h, double dpr);
    /** 疊在上面的這一刻：先過 dt 秒，seek（0–1）在範圍內就跳過去；回 JSON，沒有是 "null" */
    public static native String chipCircuitFrame(double dt, double seek, double w, double h);
    /** 會亮的板子畫成 w 寬（dp）、dpr 倍的 PNG，多高看圖；這個檔接不出板子是 null（不連網，但要一點時間） */
    public static native byte[] chipBoard(double w, double dpr, double maxH);
    /** LLM 頁（模型設計台）現在的樣子（不連網、很快）：{starts:[{name,note,size}],start,line,
     *  knobs:[{name,group,why,kind（slide、pick、menu、switch）,options,at,hint,was（改過才有）}],norm,bad:{why,fix}|null,
     *  total:{value,note},parts:[{name,share,value,percent,formula,sub}],groups:[{name,facts:[{key,name,value,note,formula,sub,versus}]}],
     *  changes,gain,cost,honest,ask}。設定不行（bad）時數字是上一份可以用的 */
    public static native String llmView();
    /** 動一下，回的同 llmView：begin（a=第幾個起點）、set（a=第幾個旋鈕、b=第幾格）、fix（照建議改）、reset（回到起點）、new（登出，全部重來） */
    public static native String llmDo(String what, int a, int b);
    /** 跑自己的模型（不連網、很快）：{info:{files,settings:[{name,plain,value}],params,vocab,memory:[{name,plain,value}],most,start}|null,
     *  talk:{running,count,want,prompt,made,how,speed:{rate,each}|null,read,kv,end,error,last,steps:[{i,pos,token,p,share,top:[{token,p,share,bar,picked}],took}]|null}|null,busy} */
    public static native String llmOwnView();
    /** 讀選的檔（會讀一陣子，背景執行緒叫）：files 是 [{name,fd,size}]，fd 用 detachFd() 交出來、Rust 關；回的同 llmOwnView 或 {"error"}（白話的原因，原本的模型留著） */
    public static native String llmOwnOpen(String files);
    /** 寫 n 個字（一直算到寫完、寫滿或停，背景執行緒叫）；temp 是溫度 ×100。回的同 llmOwnView 或 {"error"} */
    public static native String llmOwnGo(String prompt, int n, int temp);
    /** stop（停）、close（丟掉模型）、step（a=第幾步：{i,pos,from,token,p,before,after,how,layers,heads,took}）、
     *  look（a=第幾步、b=第幾層、c=第幾頭，負的是平均：{cells:[{t,w,bar}],top:[{t,at,p}],say}）；沒有的是 null */
    public static native String llmOwnDo(String what, int a, int b, int c);
    /** 送去訓練（不連網、很快）：{tone（calm、busy、good、bad）,say,busy,stopping,cancel（取消鈕的字）,send（能不能送）,
     *  why_not,hint,facts:[[名字,數字]],usable（能拿來寫字）,unusable（不能的原因）,ticking（每秒重畫）} */
    public static native String llmTrain();
    /** send（送設計台現在這份）、stop（取消）；回的同 llmTrain，接著叫 llmTrainStep */
    public static native String llmTrainDo(String what);
    /** 送出去、讀進度、取消的一步（會先等一下再連網，背景執行緒叫）：回的同 llmTrain；沒有要做的是 {"stale":true}；{"error","login"} */
    public static native String llmTrainStep();
    /** 拿來寫字（連網、下載，背景執行緒叫）：三個檔下載核過交給跑模型，回的同 llmOwnView 或 {"error"} */
    public static native String llmTrainUse();
    /** 學習路（會連網）：ex 是 counter-4bit（一顆晶片的旅程，#1148）或 llm-from-scratch（LLM 學習路，#1195），兩條各記各的；
     *  journeyView、journeyDo、journeyMark、journeyAnswer、journeyAsk 也帶 ex；journeyFlow、journeyPicture 只有晶片那條。回的同 journeyView；{"error","login"} */
    public static native String journeyLoad(String ex);
    /** 這條學習路現在的樣子（不連網）；後端還沒有這塊是 {}：
     *  {open,at,progress,today:{line,title,one},stations:[{label,done}],due:[{at,label}],own:{ex,lab,label},next,st:{title,one,goal,myth,note,break:{do,see,fix},
     *  game:{kind,head,how,now,moved,step,all},labs:[{id,kind,q,code,unit,hint,options:[{text,mark}],told:{ok,head,why}}],read:[{slug,title}],missing,flow,look}}。
     *  look 只有 LLM 那條有：設計台這站要看的那塊 {kind 是 params、flops、kv,bad,total,parts（params）,flops（flops）,facts（kv）}，欄位同 llmView；
     *  own、game、flow 只有晶片那條有。
     *  flow 是後段流程（nook_core::flow::View，這一站沒有是 null）：{how,clocks:[{value,label,on}],utils:[同],can,sending,busy:{line,steps:[{name,state 是 done、now、todo}],stopping},
     *  bad,again,now,was,stopped,tip,here,rows:[{name,now,was,diff}],notes,pic 是 path、clock、jam,shapes:[{label}],stale 該讀一輪,every 有在跑時隔幾秒再讀,layout 拿好的版圖標題} */
    public static native String journeyView(String ex);
    /** 不連網：open（a＝第幾站，-1 是今天接著的那站；接著叫 journeyMark。LLM 那條順便把設計台擺成那站的起點）、close；
     *  晶片那條還有 tap（a、b＝棋盤上的座標，w＝棋盤多寬，dp）、place-new、maze（a＝第幾步）；
     *  後段流程：clock、util（a＝轉到多少）、run、stop（接著叫 journeyFlow 同一個字）、again（再讀一次，接著叫 journeyFlow("read")）。回的同 journeyView */
    public static native String journeyDo(String ex, String what, double a, double b, double w);
    /** 後端記下看到開著的這一站（會連網）；回的同 journeyView，{"error","login"} */
    public static native String journeyMark(String ex);
    /** 後段流程（會連網）：read 讀一輪、run 送跑、stop 取消、shape 拿第 i 份版圖（接著 journeyPicture("layout")）。回的同 journeyView，沒讀到、沒送成寫在 flow.bad；登入過期、版圖打不開是 {"error","login"} */
    public static native String journeyFlow(String what, int i);
    /** 答一題（會連網）：fill 是填的字，null 就是選第 pick 個。回的同 journeyView；沒送成、填的不是數字是 {"error","login"} */
    public static native String journeyAnswer(String ex, String lab, int pick, String fill);
    /** 「跟 Natasha 討論今天的」問的那句；她看得到什麼由 Rust 補 */
    public static native String journeyAsk(String ex);
    /** 動手的圖：kind 是 place、maze，後段流程的 path、clock、jam、layout（拿好的那份版圖），w 寬（dp）、dpr 倍的 PNG，多高看圖；沒有是 null（不連網，但要一點時間） */
    public static native byte[] journeyPicture(String kind, double w, double dpr);
    /** LLM 全圖（#1195，會連網）：拿全圖。回的同 mapView；登入過期是 {"error","login"} */
    public static native String mapLoad();
    /** 晶片全圖（#1452，會連網）：拿全圖。回的同 chipMapView；登入過期是 {"error","login"} */
    public static native String chipMapLoad();
    /** 晶片全圖現在的樣子（不連網）：{map_at,map_error,map}，跟 mapView 的那三個一樣；軌多 branch（選一條走），步多 gate（過關作品，同一課的樣子） */
    public static native String chipMapView();
    /** 點了全圖的一課（不連網）：{go（example、station、llm、wiki，不會開的是空的）,station（十二站的第幾站，站還沒讀到是 null）,after:{key,title}（這課的下一課，沒有是 null）} */
    public static native String chipMapGo(String key);
    /** 實驗桌（#1452，會連網）：拿零件表。回的同 labView；登入過期是 {"error","login"} */
    public static native String labLoad();
    /** 把桌上的送去算（會連網）。回的同 labView；太多次是 {"busy":true}，等一下再叫 */
    public static native String labRun();
    /** 實驗桌現在的樣子（不連網）：{at（同 map_at，gone 是後端還沒有）,error,on（開著）,course（從課來的，自己的桌子是 null）:{key,title,bad（這版擺不出來）},desk（零件表還沒拿到是 null）:{rev（變了才要 labRun）,tasks:[{say,done}],hint,warn,retry,undo,clear,
     *  tray:[{kind,title,held}],info:{id,title,knobs（同 mapView 的 math.parts，滑桿多 fine：兩邊有 −＋）,lines:[{label,value,tone}],warns:[],about,swap,remove}}} */
    public static native String labView();
    /** 動桌子（不連網）：open、lesson（開著的課擺好的那張）、again（回到這課的起點）、close、back（先放下手上的）、take（拿 key 那種零件）、tap（點在 w 寬的圖上，dp）、set（撥 key 到第 x 格）、swap、remove、undo、clear。回的同 labView */
    public static native String labDo(String what, String key, double w, double x, double y);
    /** 整張桌子（PNG，w 是 dp，高照圖）；沒有是 null。不要在 UI 執行緒叫 */
    public static native byte[] labPng(double w, double dpr);

    /** 示波器的大波形圖（同一塊右欄的寬）；桌上沒有、還沒算好是 null */
    public static native byte[] labScopePng(double w, double dpr);
    /** 我的晶片現在的樣子（不連網）：{at（同 map_at，gone 是後端還沒有）,error,on（開著這頁）,in（開著一顆，chip 是 null 就是還在讀）,bad（上一步沒成的原因）,
     *  next:{beat,ms}（隔 ms 叫 mineStep(beat)，null 是沒事）,chips:[{id,name,line}],from:[{key,name}],full,
     *  chip:{name,top,clock,code,limit（最多幾行）,saved（存檔的那句）,marks:[第幾行],faults:[字],ports:[[名字,方向,寬度]]（還沒跑過是 null）,ports_old,clash（別台也改過）,
     *  tabs:[{key（code、sim、synth、layout）,name,on,mark,tone}],stage（寫程式時是 null）:{key,about,say,tone,busy,can,why,again（跑過）,errors:[字],log:[字],
     *  old（結果是改之前的；沒結果是 null）,pins:[名字],wide:[超過 8 位元的名字],beats:[{at（第幾拍）,sets:[{i（unpoke 要的）,say}]}],few（先列幾拍）,oops,knobs:[{what,name,all:[{label,value,on}]}],open（打開結果的鈕）,
     *  parts:[{key,title,rows（同 flow 的 rows）,pic（path、clock、jam）,notes,gds（看版圖的鈕）,shape（版圖開在這裡）}]}}} */
    public static native String mineView();
    /** 做到了該做的時候（會連網）：送、拿、存。回的同 mineView；登入過期是 {"error","login"} */
    public static native String mineStep(long beat);
    /** 動這一頁（不連網）：open、back（先離開那顆）、new（key 是從哪個範例，空的是空白）、enter、drop（key 是哪顆）、again、theirs／ours（兩邊都改過留哪份）、
     *  name、top、clock、code（key 是整份字）、clock_ns、util（a 是值）、poke（key 是「第幾拍 哪支腳 值」，值照他打的，可以是 0x1F）、unpoke（第 a 個）、tab、run、stop（key 是哪一段）。回的同 mineView */
    public static native String mineDo(String what, String key, double a);
    /** 打開結果（會連網）：key 是 sim、synth 開成一個檔，回的同 chipView；是 parts 的 key 時把版圖放在那一站，回的同 mineView。沒成是 {"error"} */
    public static native String mineOpen(String key);
    /** 圖（PNG，w 是 dp，高照圖）：path、clock、jam、layout；沒有是 null。不要在 UI 執行緒叫 */
    public static native byte[] minePng(String kind, double w, double dpr);
    /** LLM 全圖現在的樣子（不連網）：{map_at（idle、wait、gone 是後端沒有全圖、fail、done）,map_error,
     *  map:{title,one,progress,head,next,now,again,due:[{lab,lesson,label}],rails:[{key,title,one,progress,steps:[{key,title,one,ready,count,needs,
     *  lessons:[{key,title,done,ready,now}]}]}],credits:[{line,url}]},open（開著的課 key）,title,lesson_at,lesson_error,stale（回全圖要再拿一次）,ask,chip（這課在晶片全圖上）,leaf（停在「從原理推」那頁）,
     *  lesson:{key,no,title,needs,problem,build:{kind（desk、bpe、attn、math、bench 是實驗桌、none）,tasks（bench 才有）:[{say,done}],say,look（同 journeyView 的 st.look）,bpe:{text,at,last,line,words:[[{t,new}]]},
     *  math:{guess,steps:[說明],formula:[[[字,是不是下標]…]一行一個],parts（App 還不會畫這種是 null）:[{knobs:[{t:slide,key,label,lo,step,last,at,text}、{t:pick,key,label,options,at}、{t:press,key,label}],
     *  lines:[{label,value,tone（plain、good、bad）}]}]}},
     *  derive（「從原理推」的標題，沒寫是 null；整頁用 mapLeaf 拿）,real:{name（這一步的名字）,title,cols,rows,note,link},keep,labs（同 journeyView 的 st.labs，用 journeyAnswer("llm-from-scratch", …) 答）,terms:[{term,one}],read:[{slug,title}],credits,prev:{key,title},next:{key,title}}} */
    public static native String mapView();
    /** 拿 mapDo("open") 開的那課（會連網），順便記下看到這課。回的同 mapView；登入過期是 {"error","login"} */
    public static native String mapLesson();
    /** 不連網：open（key 那課，接著叫 mapLesson）、close（回全圖）、redo（key 那題今天再考）、bpe（a＝第幾步）、reset-desk（設計台回這課的起點）、
     *  answered（答了一題，回全圖時再拿一次）、leaf（key 是 derive 停在「從原理推」、空字是收起來）。回的同 mapView */
    public static native String mapDo(String what, String key, int a);
    /** 「請 Natasha 講這課」問的那句；沒開課是 null */
    public static native String mapAsk();
    /** 開著的課的「從原理推」（mapView 的 lesson.derive 是標題），排成網頁：同 chipLeaf */
    public static native String mapLeaf();
    /** 數學課的互動（#1210，不連網）：tap、down、drag、up（手指在第 part 張圖、圖寬 w、位置 x,y，都是 dp）、set（撥 key 到 x：滑桿的值、選第幾個、按鈕不看）、
     *  reset（回到一開始）。回 {grab（down 抓到東西，頁面不要跟著捲）,parts（同 mapView 的 math.parts）} */
    public static native String mathDo(String what, String key, int part, double w, double x, double y);
    /** 數學課第 part 張圖（PNG，w 是 dp，高照圖）；colors＝[bg,fg,muted,line,accent,紅,藍]。沒有是 null。不要在 UI 執行緒叫 */
    public static native byte[] mathPng(int part, double w, double dpr, int[] colors);

    /** 設計台「瓶頸」的屋頂線圖：w 寬、240 高（dp），dpr 倍；colors 同 mathPng */
    public static native byte[] roofPng(double w, double dpr, int[] colors);
    /** LLM 程式練習（#1210，會連網）：拿題目和進度。回的同 codeView；登入過期是 {"error","login"} */
    public static native String codeLoad();
    /** 程式練習現在的樣子（不連網）：{board:{summary,worker（排隊的機器不在線是一句，在線是 null）,problems:[{id,title,mark（new、tried、again、passed）}]},error,
     *  open（開著的那題，沒有是 null）:{id,title,task,signature,examples:[{call,want}],tests,connects,limits,code,tone（calm、busy、good、bad）,say,
     *  busy（在跑的是 run 還是 submit，沒在跑是 null）,stale（結果是改之前那份）,moved（「重來」能按）,line（錯在第幾行，從 1 起）,stdout,
     *  checks:[{show,ok,explain,miss}]}} */
    public static native String codeView();
    /** 不連網：open（key 那題）、close（回全圖，寫的留著）、reset（放回起頭）、run（試跑）、submit（送出）、stop（不等了）。回的同 codeView；
     *  run、submit 之後 open.busy 不是 null 就一直叫 codeStep */
    public static native String codeDo(String what, String key);
    /** 框裡的字換了（存在這台；問 Natasha 的那一次才帶）。回 moved、stale、tone、say */
    public static native String codeEdit(String code);
    /** 送出去、看跑到哪的一步（會連網、會等一下）。回的同 codeView；沒有要做的是 {"stale":true}；登入過期是 {"error","login"} */
    public static native String codeStep();
    /** 第 n 張黑板的圖，等比放進 w×h 像素的 PNG；沒有是 null（不連網，但要一點時間） */
    public static native byte[] lessonFigure(int n, int w, int h);
    /** 第 n 張黑板那張圖的深度圖（原檔，灰階、越亮越近；會連網）；沒有是 null */
    public static native byte[] lessonDepth(int n);
    /** 領景深的下一個編號（UI 執行緒叫）：一次只留最後領的那張，先領的後到也不收 */
    public static native int deepNext();
    /** 圖和深度圖的像素（allocateDirect(w×h×4)，ARGB_8888 的 Bitmap 直接 copyPixelsToBuffer）放成第 no 張；尺寸不合、no 不是最後領的是 false。full 是縮之前多寬 */
    public static native boolean deepOpen(int no, int w, int h, int full, java.nio.ByteBuffer pic, java.nio.ByteBuffer depth);
    /** 第 no 張偏 x、y（各 -1～1）畫進 out（同尺寸 RGBA）；已經換張是 false。要幾毫秒，不要在 UI 執行緒叫 */
    public static native boolean deepDraw(int no, float x, float y, java.nio.ByteBuffer out);

    /** 領立體模型的下一個編號，規矩同 deepNext */
    public static native int propNext();
    /** 第 n 張黑板旁邊的立體模型（會連網、開 GPU）放成第 no 個，畫成一邊 side 像素的正方形；拿不到、畫不出來、no 不是最後領的是 false */
    public static native boolean propOpen(int no, int n, int side);

    /** 模型墊的底色（ARGB） */
    public static native int propPaper();

    /** 轉到 yaw（左右）、pitch（上下）弧度畫一張 RGBA 進 out（side×side×4）；已經換掉是 false */
    public static native boolean propDraw(int no, float yaw, float pitch, java.nio.ByteBuffer out);

    /** 回答裡可以轉的零件（#1497）：piece 是那則的 shapes[].piece。still 是沒人碰時那一張；抓住了才領編號、開、照角度畫 */
    public static native int shapeNext();
    public static native boolean shapeOpen(int no, String piece, int side);
    public static native boolean shapeDraw(int no, float yaw, float pitch, java.nio.ByteBuffer out);
    public static native boolean shapeStill(String piece, int side, java.nio.ByteBuffer out);

    /** 實驗桌選著的零件的立體圖（#1452）：先領編號，再開成一邊 side 像素的正方形 */
    public static native int partNext();
    public static native boolean partOpen(int no, int side);
    public static native boolean partDraw(int no, float yaw, float pitch, java.nio.ByteBuffer out);
    /** 舉手那幾題的回答裡 key 那張圖，同 natashaFigure */
    public static native byte[] lessonHandFigure(long key, int w, int h);
    /** 她的回答切成幾塊（不連網，UI 執行緒可叫）：{"blocks":[{"text","spans":[[開始,結束,"b"|"i"|"s"|"c"|"q"|"h1"…"h6"|"a"(,網址)]]} | {"code"} | {"table":[[{"text","spans"}]]}]} */
    public static native String natashaRich(String md, int from, int to, String sources, boolean live);

    /** 一段課文（不是 markdown）：寫成 $…$ 的公式標成 "m"，格式同 natashaRich 的一塊 {"text","spans"} */
    public static native String said(String s);

    /** 一條公式：前 4 個 byte 是基線以下幾像素（big-endian），後面是 PNG；排不出來是 null */
    public static native byte[] formulaPng(String tex, boolean own, float em, int color);
    public static native String spot(String url);
    /** 她以前的一則回答切成念稿的句子（[[句子,原文從哪,到哪,語氣|null]]，跟念新回答同一套切法），不連網、不動正在念的那輪；moods 是那則的 "moods" 原樣 JSON */
    public static native String natashaSentences(String body, String moods);
    /** Natasha 的口音、語調、快慢（#1259、#1294；快慢老師也一樣）：pick 空的只看現在的，「us/gentle/0.9」是換。
     *  {"label","accents":[{"id","label"}],"tones","accent","tone","new","fell":字|null,"sample"}；沒得選是 {} */
    public static native String natashaVoice(String pick);
    /** Natasha 對話串（舊的在前），topic 那一串（#870，空的是一般）：{"lines":[{"mine","body","fig":有圖,"key":拿圖用的,"what":圖說,"link":圖說點了去哪,"paint":自己有淺色底，不用墊黑板色}],"job":還在寫的那輪|null} */
    public static native String natashaChat(String topic);
    /** Natasha 那欄畫著的對話（#1317、#1473）：每個在看的東西一串，換頁就換；規則同電腦版，不連網。
     *  q：{"op":turn|name|load|merge|around|push|set|remove|unfold|spot,"topic":鍵|null,"label","lines","line","id","with","keep"}
     *  回 {"lines":整份,"older":收著幾則更早的,"topic","label","turned":換了,"put":[插在第幾則],"spot":找到了,"open":最前面多了幾則} */
    public static native String natashaThread(String q);
    /** 字幕框要找的那則不在拿回來的對話裡（#1211）：topic（空的是一般那串）那一串 id 前後那段，舊的在前：{"lines":[…]}（那則不在這串是空的）或 {"error","login"}。會連網 */
    public static native String natashaAround(String topic, long id);
    /** 談好的草稿那張卡（#1303），不連網：{"view":照著畫|null,"do","no":兩顆鈕的字,"again":幾毫秒後叫 natashaCardPoll|null,"go"}。
     *  op 空的只看；flip（id 是哪一樣）、more、read、back；make、no 是他按了（id 是 view.seen），go 是 true 就叫 natashaCardSend */
    public static native String natashaCard(String topic, String op, String id);
    /** 送他剛按的那一下：{} 或錯誤（要重新登入）；沒成的原因在卡上 */
    public static native String natashaCardSend();
    /** 再問一次做到哪：變了才有 {"lines"} */
    public static native String natashaCardPoll(String topic);
    /** 這一串還沒說過話時列的幾句 ["…"]；topic 空的是一般那串 */
    public static native String natashaStarters(String topic, String page);
    /** 這一頁（natHere 那份）歸哪一串對話，不連網：{"topic":鍵|null,"label"}（#870） */
    public static native String natashaTopic(String here);
    /** 說一句；here 是 {"screen":"library|reader|media|wiki|trend|natasha","media":{"id","ms"},"wiki","selection":Wiki 講解的那段,"tab","report","video":在看影片,"notes":帶整份字幕,"visible"}，書和影片由 Rust 補；pictures 是 natashaSendPicture 給的 id，spoken 為用講的，ink 是待送板子編號。回 {"job","inkId"}，沒帶板子時 inkId 為 null。
     *  follow 是 {"merge":她還沒開口的那句一起回,"cut":{"job":被打斷的那輪,"text":他在聽的那份字,"end":聽到第幾個 byte}} */
    public static native String natashaSay(String text, String here, long[] pictures, boolean spoken, long ink, String follow);
    /** 上傳要附的一張（PNG 或 JPEG，已經縮小、重新編過）：{"id"} 或 {"error"} */
    public static native String natashaSendPicture(byte[] image);
    /** 登出、重新連結先清板停傳，保留連線到 signOut 結束。 */
    public static native void beginBoardLogout();
    /** 手寫板同步，key 為 null 時停止。只有按下開啟才傳 start=true。 */
    public static native String boardSync(String key, boolean start);
    /** 附過的圖；過期清掉的回空的陣列，這次拿不到回 null */
    public static native byte[] natashaPicture(long id);
    /** 她回答裡的圖，key 是那則給的（會畫、會連網，拿過的留著）：svg 畫進 w×h 像素的 PNG，書和 Wiki 的原圖是原檔；
     *  沒有這張、畫不出來回空的陣列，這次拿不到回 null */
    public static native byte[] natashaFigure(long key, int w, int h);
    /** 寫到哪：{"writing","partial","mood","looking","doing","held","rev","next","say":[可以念的句子],"figure":寫到一半先交的圖（欄位同對話串那則）|null}；帶上次的 rev（會等到有新的才回），
     *  next 毫秒後再問；writing 是 false 就叫 natashaFinish */
    public static native String natashaLive(long job, String rev);
    /** 還沒有字時那一行：在做什麼、過了幾秒；doing 是 null：剛送出。不連網 */
    public static native String typingWait(String doing, long secs);
    /** 邊寫邊出字：partial 已經顯示到第 shown 個 byte，過了 ms 顯示到哪：{"shown","text":畫這段,"end":都出來了}。不連網 */
    public static native String typingStep(String partial, int shown, long ms);
    /** 收尾：{"lines","say":[最後還沒念的]} */
    public static native String natashaFinish(long job, String topic);
    /** 插話（job < 0：只停念稿）；錯誤或 null */
    public static native String natashaInterrupt(long job);
    /** 錄音中一段一段給（前 len 個 byte；start：新的一句）：0 還沒開口、1 在講、2 講完了、3 一直沒人講話。不連網 */
    public static native int voiceHear(byte[] pcm, int len, boolean start);
    /** 整段錄音裡有人講話的那一段（同一句的 voiceHear 都給過才準）；沒人講話是空的。不連網 */
    public static native byte[] voiceCut(byte[] pcm);
    /** 聽寫（16kHz 單聲道 s16le）：{"text"}。here 同 natashaSay：在看哪一頁，專有名詞才聽得對；null 是問老師 */
    public static native String natashaListen(byte[] pcm, String here);
    /** 按了一直聊；沒登入是 false。之後每 0.1 秒叫一次 chatTick，到 chatOver 為止。不連網 */
    public static native boolean chatOpen();
    /** here：看得到「在聽」那一列、在最前面、同一串、沒有別的聲音在播。{"do":"pause"（關麥克風）|"resume"（重開）|"end"|"deaf"（改成她講完才聽）,"say":畫面寫的那句}；沒事是 null */
    public static native String chatTick(boolean here);
    /** 他打字或按鈕問了一句：安靜多久從這裡重算 */
    public static native void chatSaid();

    /** 這一下要不要開始一直聊（nook-core 的 open_mic，電腦版同一個）。by："talk"、"button"、"type"、"open"、"own"。
     *  "yes" 開；空的不開；其他是不開、要寫給他看的那句 */
    public static native String talkStart(String by, boolean never, boolean ended, boolean voice, boolean busy, boolean playing, boolean other);
    /** 還要不要撐著螢幕不暗（安靜 2 分鐘、暫停就不用） */
    public static native boolean chatBright();
    /** 整個結束 */
    public static native void chatOver();
    /** 開麥克風，回這次的號碼；barge：她在念時也聽（有回音消除、戴耳機）。不連網 */
    public static native long chatStart(boolean barge);
    /** 這支麥克風現在用哪組裝置（org.quarktech.voice.Line.device）。不連網、不寫檔、不寫 log */
    public static native void chatDevice(long id, String name);
    /** 系統說這個 App 現在收不收得到音（org.quarktech.voice.Line.silenced）。不連網 */
    public static native void chatSilenced(long id, boolean off);
    /** 麥克風一塊一塊給（hers：她 0 沒事、1 在想、2 在念），回什麼見 org.quarktech.voice.Line；結束了 -1。不連網 */
    public static native long chatHear(long id, byte[] pcm, int len, int hers);
    /** 麥克風那邊的事（Talk 的 on 給的）：{"k":"hold"（她先停著）|"cut"（插話）|"listen","n"|"end","text"}；裝置壞了這類是 null。wrote：對方這則已經寫出字了。不連網 */
    public static native String chatOn(int what, int n, boolean wrote);
    /** 第 n 次聽寫，等他真的講完才回，接著叫 chatGot。hers：她正在念的那兩句；here 同 natashaListen */
    public static native void chatSay(long id, int n, String hers, String here);
    /** 聽寫的結果，照順序做：[{"k":"say","text","over"（蓋過她講的）,"held"（他又在講了）}|"go"（從停的地方接著念）|"hold"（他說了等一下）|"note","text"|"moved"|"end","text"|"login"]。
     *  moved：問的那張翻走了；stay：還停著等他；talking：他正在講。不連網 */
    public static native String chatGot(long id, int n, boolean moved, boolean stay, boolean talking);
    /** 按了「換我說」、打字叫她等：前面停著的都不算了 */
    public static native void chatNext();
    /** 1 他開口了、她先停著，2 還有在聽寫的 */
    public static native int chatTurn();
    /** 關麥克風（暫停、結束）：手上的聲音丟掉，還在聽寫的不算 */
    public static native void chatEnd();
    /** 她停著等的時候，這句只是叫她接著說（「繼續」「go on」）。不連網 */
    public static native boolean goOnOnly(String said);
    /** 說的、打的這句只是叫她等（「等一下」「wait」「ちょっと待って」「잠깐만」）：她停著安靜等，不送、不回。不連網 */
    public static native boolean holdOnly(String said);
    /** 念一句：{"rate"}，接著 natashaTtsRead 讀 s16le 單聲道；{"error","busy"} */
    public static native String natashaTts(String text);
    /** 用老師的聲音念一句（上課，#603）：同 natashaTts，一樣用 natashaTtsRead 讀 */
    public static native String tutorTts(String tutor, String text);
    /** 讀進 buf，回幾個 byte；0 是念完 */
    public static native int natashaTtsRead(byte[] buf);

    /** 停念稿：不等網路，在等聲音的 natashaTts、natashaTtsRead 馬上回 */
    public static native void natashaTtsStop();

    /** 先叫醒她（打開她、要說話、開始打字時），不等結果 */
    public static native void natashaWake();

    /** 寫完換成存好的那則，從第幾個 byte 接著長：body 是畫面上那則、reply 是 natashaFinish 給的 reply */
    public static native int typingResume(String body, String reply, String partial, int shown);
    /** 人物模型（tutor 是老師 id，null 是 Natasha）放在 dir（App 私人資料夾），沒有才下載：{"path"} 或 {"error","login"}。會連網，在畫圖執行緒叫 */
    public static native String avatarModel(String dir, String tutor);
    /** 登出、沒登入：停掉還在下載的模型，再刪掉 dir */
    public static native void avatarForget(String dir);
    /**
     * Natasha 人物：開模型（App 私人資料夾的路徑）和畫面大小（像素）→ {"gpu","w","h","ms"} 或 {"error"}。
     * 同一個模型只換大小（摺開摺合）時不重讀模型。會等 GPU，在畫圖執行緒叫，下面三個也是
     */
    public static native String avatarOpen(String modelPath, int width, int height);
    /**
     * 畫一幀寫進 out（allocateDirect(寬×高×4)，預乘 alpha 的 RGBA，ARGB_8888 的 Bitmap 直接 copyPixelsFromBuffer）。
     * state：idle、listening、thinking、speaking、interrupted；mood 是後端的〔…〕字或 null；level 0–1 是播放音量；words 是正在念的那句。
     * silent：沒出聲、只有字幕時這句講了幾秒（嘴照字數動），有聲音給 -1；left 看向左邊的字；pointing 抬手指左邊的內容。
     * 還沒開回 false；out 太小丟 IllegalArgumentException
     */
    public static native boolean avatarDraw(String state, String mood, float level, String words, float silent, boolean left, boolean pointing, java.nio.ByteBuffer out);
    /** 這句在講那張圖（人物轉頭看它） */
    public static native boolean atFigure(String words);
    /**
     * 語音對話的聲波：state 同 avatarDraw，再加 interrupted（被插話）；level 聽的時候給麥克風、講的時候給播放音量（0–1）。
     * 走一步，把 21 條高度（0–1，中間是最新的）填進 out（長度 21）。每幀在 UI 執行緒叫
     */
    public static native void voiceBars(String state, float level, float[] out);
    /** 人物馬上演一下（praise 答對、regret 答錯…），不用在講話；跟 avatarDraw 一樣在畫圖執行緒叫 */
    public static native void avatarReact(String mood);

    /** 上次叫到現在每幀花多久，叫完重算：{"gpu","w","h","frames","p50","p95","gpu_p50","gpu_p95"}（毫秒）；還沒開是 null */
    public static native String avatarStats();
    /** 放掉 GPU 和模型（離開畫面、登出；signOut 也會放）。模型檔由呼叫端刪 */
    public static native void avatarClose();

    /**
     * 單字庫（#1276）畫面現在的樣子：what 是 page（q 是搜尋的字）、item（id）、review、card（q 是他寫的意思）、brief、seen。
     * 欄位見 nook-jni words.rs；不連網
     */
    public static native String wordsSee(String what, long id, String q);
    /** 單字庫的動作（不連網、馬上寫進這台）：op 是 {"do":…}，格式見 nook-jni words.rs 的 act。改完叫 wordsNet 的 push 去送 */
    public static native String wordsDo(String op);
    /** 單字庫連網的（別在主執行緒叫）：op 是 {"do":push|sync|deal|look|dict|clip}，回的見 nook-jni words.rs 的 net */
    public static native String wordsNet(String op);
    /** 單字的圖，key 是 wordsSee 給的 pic：同 natashaFigure，沒有這張、畫不出來回空的陣列，這次拿不到回 null */
    public static native byte[] wordsFigure(long key, int w, int h);
    /** 這句裡哪幾段存過了：[從,到,從,到…]（字串的位置）；不連網 */
    public static native int[] wordsHits(String line);
}
