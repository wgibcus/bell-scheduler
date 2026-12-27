//! Embeds assets/app-icon.ico in the Windows program file, so Explorer,
//! shortcuts and pinned taskbar buttons show the same icon as the window.
//! Writes the compiled resource (.res) directly: no resource compiler needed.
use std::{env, fs, path::PathBuf};

const ICO: &str = "assets/app-icon.ico";

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // header size
    for part in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(part.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes()); // data version
    out.extend(0x1010u16.to_le_bytes()); // moveable, discardable
    out.extend(0x0409u16.to_le_bytes()); // language
    out.extend([0; 8]); // version, characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICO}");
    let is = |key: &str, value: &str| env::var(key).is_ok_and(|v| v == value);
    if !is("CARGO_CFG_TARGET_OS", "windows") || !is("CARGO_CFG_TARGET_ENV", "msvc") {
        return;
    }
    let ico = fs::read(ICO).expect("the program icon is readable");
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut out = Vec::new();
    resource(&mut out, 0, 0, &[]); // marks a 32-bit resource file
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let entry = &ico[6 + 16 * i as usize..][..16];
        let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let (size, offset) = (number(8), number(12));
        resource(&mut out, 3, i + 1, &ico[offset..offset + size]); // RT_ICON
        group.extend(&entry[..12]);
        group.extend((i + 1).to_le_bytes());
    }
    resource(&mut out, 14, 1, &group); // RT_GROUP_ICON
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app-icon.res");
    fs::write(&path, out).expect("the icon resource is writable");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}
