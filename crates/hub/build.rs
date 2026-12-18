use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    resources();
}

/// Adds the icon and the version shown by Windows.
///
/// shortcut: uses `windres` of the GNU toolchain this project builds with, switch to `rc.exe` if
/// it ever moves to MSVC.
fn resources() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let icon = "assets/nyx.ico";
    println!("cargo:rerun-if-changed={icon}");
    let version = env::var("CARGO_PKG_VERSION").expect("cargo sets the version");
    let numbers = version.replace('.', ",");
    let script = format!(
        r#"1 ICON "nyx.ico"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041F04B0"
    BEGIN
      VALUE "CompanyName", "GearTech"
      VALUE "FileDescription", "Nyx"
      VALUE "ProductName", "Nyx"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x041F, 0x04B0
  END
END
"#
    );
    fs::copy(icon, out.join("nyx.ico")).expect("the icon exists");
    fs::write(out.join("nyx.rc"), script).expect("OUT_DIR is writable");
    // Relative names, because windres breaks on spaces in paths.
    let status = Command::new("windres")
        .current_dir(&out)
        .args(["nyx.rc", "-O", "coff", "-o", "nyx.res.o"])
        .status()
        .expect("windres of the GNU toolchain is on PATH");
    assert!(status.success(), "windres failed");
    println!(
        "cargo:rustc-link-arg-bins={}",
        out.join("nyx.res.o").display()
    );
}
