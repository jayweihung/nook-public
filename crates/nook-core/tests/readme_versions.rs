//! README「在 Windows 自己編」的版本表：公司照它切 commit，寫錯就編錯版（#822 行動 9）。
//! 每一列「設定頁加號後面」的 commit 要在這個 repo 的歷史裡、是現在這版的祖先，版號 0.1.<N> 的 N 要等於那個 commit 的 commit 數，
//! 兩欄日期是 YYYY-MM-DD 或「還沒」。要 git 和完整歷史（CI 的 src/nook 帶 .git）。
//! 公開版（nook-public，#763）是匯出的，沒有私人 repo 的歷史：有 VERSION 檔就只核格式，和 VERSION 寫的那版對不對得上

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

fn day_ok(s: &str) -> bool {
    s == "還沒"
        || (s.len() == 10
            && s.char_indices().all(|(i, c)| {
                if i == 4 || i == 7 {
                    c == '-'
                } else {
                    c.is_ascii_digit()
                }
            }))
}

#[test]
fn 版本表的_commit_和版號對得起來() {
    let md = include_str!("../../../README.md");
    let at = md
        .find("| 版本（tag `v<版本>`） | 設定頁加號後面 | 自己編過 | 用過 |")
        .expect("README 找不到版本表");
    let rows: Vec<_> = md[at..]
        .lines()
        .skip(2)
        .take_while(|l| l.starts_with('|'))
        .collect();
    assert!(!rows.is_empty(), "版本表沒有任何一列");
    // 公開版：VERSION 是「0.1.<N>+<commit 7 碼>」，那版要是表上有的就要對得上
    let exported =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../VERSION")).ok();
    for row in rows {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        let [ver, commit, built, used] = cells[..] else {
            panic!("版本表這列不是四欄：{row}")
        };
        let commit = commit.trim_matches('`');
        assert!(
            commit.len() >= 7 && commit.chars().all(|c| c.is_ascii_hexdigit()),
            "設定頁加號後面要 7 碼以上的 hex：{row}"
        );
        assert!(
            ver.strip_prefix("0.1.")
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())),
            "版本寫 0.1.<數字>：{row}"
        );
        if let Some(v) = exported.as_deref().map(str::trim) {
            let (vn, vc) = v.split_once('+').expect("VERSION 要是 0.1.<N>+<commit>");
            assert!(
                vn != ver || vc.starts_with(commit) || commit.starts_with(vc),
                "VERSION {v} 跟表上 {ver} 那列的 commit 對不上：{row}"
            );
        } else {
            let full = git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{commit}^{{commit}}"),
            ])
            .unwrap_or_else(|| panic!("git 找不到 {commit}（要完整歷史）：{row}"));
            assert!(
                git(&["merge-base", "--is-ancestor", &full, "HEAD"]).is_some(),
                "{commit} 不在現在這版的歷史裡：{row}"
            );
            let n = git(&["rev-list", "--count", &full]).unwrap();
            assert_eq!(
                ver,
                format!("0.1.{n}"),
                "版號要是 0.1.<那個 commit 的 commit 數>：{row}"
            );
        }
        assert!(
            day_ok(built) && day_ok(used),
            "日期寫 YYYY-MM-DD 或「還沒」：{row}"
        );
        assert!(
            built != "還沒" || used == "還沒",
            "還沒自己編過不會先用過：{row}"
        );
    }
}
