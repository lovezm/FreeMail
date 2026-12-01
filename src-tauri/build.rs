use std::{env, path::PathBuf, process::Command};

fn xcrun(args: &[&str]) -> Option<String> {
    let out = Command::new("xcrun").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn apple_translation() {
    println!("cargo:rustc-check-cfg=cfg(apple_translation)");
    println!("cargo:rerun-if-changed=native/MailTranslation.swift");
    for name in ["MACOSX_DEPLOYMENT_TARGET", "DEVELOPER_DIR", "SDKROOT"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    // Other platforms and older SDKs still build the normal mailbox client.
    let version = xcrun(&["--sdk", "macosx", "--show-sdk-version"]);
    if !version
        .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
        .is_some_and(|v| v >= 26)
    {
        println!("cargo:warning=当前开发工具没有 macOS 26 SDK，跳过苹果离线翻译桥接");
        return;
    }
    let (arch, minimum) = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => ("arm64", "11.0"),
        Ok("x86_64") => ("x86_64", "10.13"),
        _ => return,
    };
    let deployment = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| minimum.into());
    // Older Intel systems don't ship the Swift runtime. Don't make the whole
    // mail client depend on it when building for that compatibility range.
    let mut components = deployment.split('.').map(|s| s.parse::<u32>().unwrap_or(0));
    let macos = (
        components.next().unwrap_or(0),
        components.next().unwrap_or(0),
    );
    if arch == "x86_64" && macos < (10, 15) {
        println!(
            "cargo:warning=兼容旧 Intel 系统，此构建使用本机服务翻译；启用系统翻译请将最低系统设为 10.15 或更新"
        );
        return;
    }
    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"]).expect("macOS SDK");
    let swift = PathBuf::from(xcrun(&["--sdk", "macosx", "--find", "swiftc"]).expect("swiftc"));
    let toolchain = swift.parent().unwrap().parent().unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = format!("{arch}-apple-macosx{deployment}");
    let status = Command::new(&swift)
        .args([
            "-parse-as-library",
            "-O",
            "-sdk",
            &sdk,
            "-target",
            &target,
            "-emit-library",
            "-static",
            "-module-name",
            "FreeMailTranslation",
            "native/MailTranslation.swift",
            "-o",
        ])
        .arg(out.join("libFreeMailTranslation.a"))
        .status()
        .expect("执行 Swift 编译器");
    assert!(status.success(), "编译原生翻译桥接失败");
    println!("cargo:rustc-cfg=apple_translation");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    println!(
        "cargo:rustc-link-search=native={}",
        toolchain.join("lib/swift/macosx").display()
    );
    println!("cargo:rustc-link-lib=static=FreeMailTranslation");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}

fn main() {
    apple_translation();
    tauri_build::build()
}
