// Общее оформление PE файлов клиента и службы; собственных версий у crates нет.
use std::{env, fs, path::PathBuf};

pub fn configure(original_filename: &str, description: &str, binary: &str) {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let props = root.join("Directory.Build.props");
    let icon = root.join("experiments/rust-ui/assets/connecting-bridge.ico");
    println!("cargo:rerun-if-changed={}", props.display());
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=../windows-product.rs");
    println!("cargo:rerun-if-env-changed=NOTHINGVPN_BUILD_VERSION");
    let version = env::var("NOTHINGVPN_BUILD_VERSION").unwrap_or_else(|_| {
        let xml = fs::read_to_string(&props).expect("Directory.Build.props");
        xml.split_once("<Version>")
            .and_then(|(_, tail)| tail.split_once("</Version>"))
            .expect("Product Version in Directory.Build.props")
            .0
            .trim()
            .to_owned()
    });
    let numbers: Vec<u16> = version
        .split('.')
        .map(|part| {
            part.parse::<u16>()
                .expect("Version component must be a u16")
        })
        .collect();
    assert_eq!(
        numbers.len(),
        3,
        "Product version must be major.minor.patch"
    );
    assert_eq!(
        version,
        format!("{}.{}.{}", numbers[0], numbers[1], numbers[2]),
        "Product version must use canonical decimal components"
    );
    println!("cargo:rustc-env=NOTHINGVPN_PRODUCT_VERSION={version}");

    #[cfg(windows)]
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let fixed = (u64::from(numbers[0]) << 48)
            | (u64::from(numbers[1]) << 32)
            | (u64::from(numbers[2]) << 16);
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon(icon.to_str().expect("Icon path"))
            .set("ProductName", "Connecting Bridge")
            .set("CompanyName", "NothingVpn")
            .set("FileDescription", description)
            .set("OriginalFilename", original_filename)
            .set("InternalName", original_filename)
            .set("ProductVersion", &version)
            .set("FileVersion", &version)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, fixed)
            .set_version_info(winresource::VersionInfo::FILEVERSION, fixed);
        resource
            .compile_for(binary)
            .expect("Windows product resources");
    }

    #[cfg(not(windows))]
    let _ = (original_filename, description, binary);
}
