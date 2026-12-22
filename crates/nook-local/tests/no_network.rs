//! 本機的內容不能離開這台（#921）：這個 crate 沒有相依套件，程式也不碰網路、不開別的程式。

#[test]
fn 沒有任何相依() {
    let lock = include_str!("../../../Cargo.lock").replace("\r\n", "\n");
    let me = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"nook-local\"\n"))
        .expect("Cargo.lock 裡有 nook-local");
    assert!(!me.contains("dependencies"), "{me}");
}

#[test]
fn 程式不碰網路也不開別的程式() {
    for (f, s) in [
        ("lib.rs", include_str!("../src/lib.rs")),
        ("front.rs", include_str!("../src/front.rs")),
        ("origin.rs", include_str!("../src/origin.rs")),
        ("sources.rs", include_str!("../src/sources.rs")),
    ] {
        for line in s.lines().filter(|l| !l.trim_start().starts_with("//")) {
            for bad in [
                "std::net",
                "net::",
                "TcpStream",
                "UdpSocket",
                "process::",
                "Command",
                "unsafe",
                "println!",
                "eprintln!",
            ] {
                assert!(!line.contains(bad), "{f} 用了 {bad}：{line}");
            }
        }
    }
}
