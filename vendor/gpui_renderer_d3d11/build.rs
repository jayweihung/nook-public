#![allow(clippy::disallowed_methods, reason = "build scripts are exempt")]

use std::{
    env, fs,
    path::{Path, PathBuf},
};

const SHADER_MODULES: [&str; 8] = [
    "quad",
    "opaque_quad",
    "shadow",
    "path_tile",
    "underline",
    "monochrome_sprite",
    "subpixel_sprite",
    "polychrome_sprite",
];

/// Pairs of (entry point suffix, compiled file suffix).
const SHADER_STAGES: [(&str, &str); 2] = [("vertex", "vs"), ("fragment", "ps")];

fn shader_object_name(module: &str, file_suffix: &str) -> String {
    format!("{module}_{file_suffix}.cso")
}

/// Builds that target Windows embed precompiled HLSL shaders.
///
/// On Windows they are compiled with `fxc.exe`. Other hosts (e.g. cross-compiling
/// with `cargo-xwin`) have no `fxc.exe`, so set `GPUI_SHADERS_DIR` to a directory
/// containing the `.cso` files from gpui_renderer_d3d11's `OUT_DIR` in a Windows build with
/// the same HLSL sources.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/shaders.hlsl");
    println!("cargo:rerun-if-env-changed=GPUI_FXC_PATH");
    println!("cargo:rerun-if-env-changed=GPUI_SHADERS_DIR");

    let targets_windows = env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !targets_windows {
        return;
    }
    #[cfg(windows)]
    let debug_assertions = env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some();
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    if let Some(shaders_dir) = env::var_os("GPUI_SHADERS_DIR") {
        copy_precompiled_shaders(Path::new(&shaders_dir), &out_dir);
    } else {
        #[cfg(windows)]
        shader_compilation::compile_shaders(&out_dir, debug_assertions);

        // NOOK: Windows 版（含測試用的 debug）在 CI 的 Linux 機器用 cargo xwin 編，沒有 fxc：
        // 拿 prebuilt/shaders.hex（Windows 編譯機的 fxc 編好的 16 個 .cso，存成十六進位文字，才看得到 diff）還原。
        // shaders.hlsl 和還原出來的每個檔都要對得上 prebuilt/*.sha256，對不上就不編
        #[cfg(not(windows))]
        {
            let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
            let prebuilt = root.join("prebuilt");
            println!("cargo:rerun-if-changed={}", prebuilt.display());
            unpack_shaders(&prebuilt.join("shaders.hex"), &out_dir);
            check_sha256(&prebuilt.join("hlsl.sha256"), &root);
            check_sha256(&prebuilt.join("cso.sha256"), &out_dir);
        }
    }
}

/// NOOK: `== <檔名>` 一行，後面是那個檔的十六進位
#[cfg(not(windows))]
fn unpack_shaders(hex: &Path, out_dir: &Path) {
    let text = fs::read_to_string(hex).expect("prebuilt/shaders.hex");
    for part in text.split("== ").skip(1) {
        let (name, body) = part.split_once('\n').expect("檔名後面要換行");
        assert!(
            SHADER_MODULES.iter().any(|m| SHADER_STAGES
                .iter()
                .any(|(_, s)| shader_object_name(m, s) == name)),
            "prebuilt/shaders.hex 有不認得的檔名：{name}"
        );
        let digits: String = body.split_whitespace().collect();
        let bytes: Vec<u8> = (0..digits.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).expect("不是十六進位"))
            .collect();
        fs::write(out_dir.join(name), bytes).expect("寫不進 OUT_DIR");
    }
}

/// NOOK
#[cfg(not(windows))]
fn check_sha256(sums: &Path, dir: &Path) {
    let ok = std::process::Command::new("sha256sum")
        .args(["-c", "--quiet"])
        .arg(sums)
        .current_dir(dir)
        .status()
        .expect("sha256sum");
    assert!(
        ok.success(),
        "{} 對不上：在 Windows 重編 release，把 OUT_DIR 的 .cso 重寫成 prebuilt/shaders.hex，再重寫 prebuilt/*.sha256",
        sums.display()
    );
}

fn copy_precompiled_shaders(shaders_dir: &Path, out_dir: &Path) {
    println!("cargo:rerun-if-changed={}", shaders_dir.display());
    for module in SHADER_MODULES {
        for (_, file_suffix) in SHADER_STAGES {
            let name = shader_object_name(module, file_suffix);
            let source = shaders_dir.join(&name);
            fs::copy(&source, out_dir.join(&name)).unwrap_or_else(|e| {
                panic!(
                    "Failed to copy {} from GPUI_SHADERS_DIR: {e}",
                    source.display()
                )
            });
        }
    }
}

#[cfg(windows)]
mod shader_compilation {
    use std::{
        path::{Path, PathBuf},
        process::{self, Command},
    };

    pub fn compile_shaders(out_dir: &Path, debug_assertions: bool) {
        let shader_path =
            PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/shaders.hlsl");
        let fxc_path = find_fxc_compiler();

        let optimization_flags: &[&str] = if debug_assertions {
            &["/Od", "/Zi"]
        } else {
            &["/O3"]
        };

        for module in super::SHADER_MODULES {
            for (entry_point_suffix, file_suffix) in super::SHADER_STAGES {
                let entry_point = format!("{module}_{entry_point_suffix}");
                let profile = format!("{file_suffix}_4_1");
                let output_path = out_dir.join(super::shader_object_name(module, file_suffix));
                let output = Command::new(&fxc_path)
                    .args(["/nologo", "/T", &profile, "/E", &entry_point, "/Fo"])
                    .arg(&output_path)
                    .args(optimization_flags)
                    .arg(&shader_path)
                    .output();

                match output {
                    Ok(result) if result.status.success() => {}
                    Ok(result) => {
                        println!(
                            "cargo::error=Shader compilation failed for {entry_point}:\n{}",
                            String::from_utf8_lossy(&result.stderr)
                        );
                        process::exit(1);
                    }
                    Err(e) => {
                        println!("cargo::error=Failed to run fxc for {entry_point}: {e}");
                        process::exit(1);
                    }
                }
            }
        }
    }

    /// You can set the `GPUI_FXC_PATH` environment variable to specify the path to the fxc.exe compiler.
    fn find_fxc_compiler() -> PathBuf {
        if let Ok(path) = std::env::var("GPUI_FXC_PATH")
            && Path::new(&path).exists()
        {
            return PathBuf::from(path);
        }

        let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
        let sdk = find_msvc_tools::find_windows_sdk(&target_arch)
            .unwrap_or_else(|| panic!("Failed to find the Windows SDK"));
        sdk.path()
            .map(|directory| directory.join("fxc.exe"))
            .find(|path| path.is_file())
            .unwrap_or_else(|| {
                panic!(
                    "Failed to find fxc.exe in Windows SDK {}. Set GPUI_FXC_PATH to its location.",
                    sdk.sdk_version()
                )
            })
    }
}
