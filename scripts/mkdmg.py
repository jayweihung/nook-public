#!/usr/bin/env python3
"""mkdmg.py <磁碟名> <資料夾> <輸出.dmg>：不掛載就把資料夾包成 .dmg。

hdiutil create 要掛載，得請沙箱外的系統服務幫忙，CI 步驟的沙箱不准（#945 行動 96）。
makehybrid 不用掛載，但替每個檔填「圖示位置 -1,-1」，codesign --strict 會當成多餘的
Finder 資訊擋下，所以壓縮前把那 4 個位元組清成 0。qt-app 和 Nook 各放一份，內容相同。
"""
import os, struct, subprocess, sys, tempfile

ICON = slice(58, 62)  # 目錄紀錄裡 Finder 資訊（從 48 起）的圖示位置


def clean(path):
    """把 HFS+ 目錄裡每個檔和資料夾的圖示位置清成 0，回傳清了幾個。"""
    done = 0
    with open(path, "r+b") as f:
        def at(off, n):
            f.seek(off)
            return f.read(n)
        part = 512 * struct.unpack(">I", at(1032, 4))[0]  # Apple 分割表第 2 筆的起點
        head = at(part + 1024, 512)
        if head[:2] != b"H+":
            sys.exit("mkdmg: 不是 HFS+（makehybrid 的格式變了）")
        size = struct.unpack(">I", head[40:44])[0]
        runs = struct.unpack(">16I", head[288:352])  # 目錄檔的 8 段（起點、長度）
        blocks = [b for s, n in zip(runs[::2], runs[1::2]) for b in range(s, s + n)]
        where = lambda off: part + blocks[off // size] * size + off % size
        first = at(where(0), 512)
        leaf, node = struct.unpack(">I", first[24:28])[0], struct.unpack(">H", first[32:34])[0]
        while leaf:
            data = b"".join(at(where(leaf * node + i), 512) for i in range(0, node, 512))
            for i in range(1, struct.unpack(">H", data[10:12])[0] + 1):
                rec = struct.unpack(">H", data[node - 2 * i:][:2])[0]
                rec += 2 + struct.unpack(">H", data[rec:rec + 2])[0]
                if data[rec:rec + 2] in (b"\0\1", b"\0\2") and data[rec:][ICON] == b"\xff" * 4:
                    f.seek(where(leaf * node + rec + ICON.start))
                    f.write(b"\0" * 4)
                    done += 1
            leaf = struct.unpack(">I", data[:4])[0]
    return done


def main(name, src, out):
    with tempfile.TemporaryDirectory(dir=os.path.dirname(os.path.abspath(out))) as t:
        raw = t + "/raw.dmg"
        run = lambda *a: subprocess.run(["hdiutil", *a], check=True)
        run("makehybrid", "-quiet", "-hfs", "-hfs-volume-name", name, "-o", raw, src)
        if not clean(raw):
            sys.exit("mkdmg: 一個檔都沒清到（makehybrid 的格式變了）")
        run("convert", "-quiet", raw, "-format", "UDZO", "-ov", "-o", out)
        run("verify", "-quiet", out)


if __name__ == "__main__":
    main(*sys.argv[1:])
