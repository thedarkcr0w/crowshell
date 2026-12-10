// Shared by the apps' build scripts (`include!`): gives a program its icon and the name
// Windows and Task Manager show for it. The resource file is written here, byte by byte, so
// no resource compiler is needed; the linker takes it as it is.
// <https://learn.microsoft.com/en-us/windows/win32/menurc/resource-file-formats>

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, language: u16, data: &[u8]) {
    let words = |v: &[u16]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // this header's size
    out.extend(words(&[0xFFFF, kind, 0xFFFF, id]));
    out.extend(0u32.to_le_bytes()); // data version
    out.extend(words(&[0x1030, language])); // moveable, pure, discardable
    out.extend([0; 8]); // version, characteristics
    out.extend(data);
    pad(out);
}

fn pad(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// The pictures of an .ico, and the group that lists them.
fn icons(out: &mut Vec<u8>, ico: &[u8]) {
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes(ico[i..i + 4].try_into().unwrap()) as usize;
    let count = u16_at(4);
    let mut group = ico[..6].to_vec();
    for n in 0..count {
        let entry = 6 + 16 * n as usize;
        let (size, at) = (u32_at(entry + 8), u32_at(entry + 12));
        resource(out, 3, n + 1, 0, &ico[at..at + size]);
        group.extend(&ico[entry..entry + 12]);
        group.extend((n + 1).to_le_bytes());
    }
    resource(out, 14, 1, 0, &group);
}

/// A block of a version resource: a key, a value and blocks inside.
fn block(key: &str, text: bool, value: &[u8], inside: &[Vec<u8>]) -> Vec<u8> {
    let length = if text { value.len() / 2 } else { value.len() };
    let mut b = vec![0, 0];
    b.extend((length as u16).to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    pad(&mut b);
    b.extend(value);
    for i in inside {
        pad(&mut b);
        b.extend(i);
    }
    let length = (b.len() as u16).to_le_bytes();
    b[..2].copy_from_slice(&length);
    b
}

fn version(name: &str) -> Vec<u8> {
    let mut parts = env!("CARGO_PKG_VERSION").split('.').map(|p| p.parse().unwrap_or(0u32));
    let mut part = || parts.next().unwrap_or(0);
    let (high, low) = (part() << 16 | part(), part() << 16);
    let fixed: Vec<u8> = [
        0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0,
    ]
    .iter()
    .flat_map(|v: &u32| v.to_le_bytes())
    .collect();
    let text = |key: &str, v: &str| {
        let v: Vec<u8> = v.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        block(key, true, &v, &[])
    };
    let strings = block(
        "040904B0",
        true,
        &[],
        &[
            text("FileDescription", name),
            text("ProductName", "CrowShell"),
            text("CompanyName", "CrowShell"),
            text("FileVersion", env!("CARGO_PKG_VERSION")),
            text("ProductVersion", env!("CARGO_PKG_VERSION")),
        ],
    );
    let strings = block("StringFileInfo", true, &[], &[strings]);
    let language = block("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let language = block("VarFileInfo", true, &[], &[language]);
    block("VS_VERSION_INFO", false, &fixed, &[strings, language])
}

/// `icon`: one of `assets/icons`; `name`: what people call the program.
fn describe(icon: &str, name: &str) {
    let ico = format!("../../assets/icons/{icon}.ico");
    println!("cargo:rerun-if-changed={ico}");
    println!("cargo:rerun-if-changed=../../build/resources.rs");
    let mut out = Vec::new();
    resource(&mut out, 0, 0, 0, &[]); // how a resource file of 32-bit Windows begins
    out[16..32].fill(0);
    icons(&mut out, &std::fs::read(&ico).expect("the app's icon"));
    resource(&mut out, 16, 1, 0x0409, &version(name));
    let file = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("app.res");
    std::fs::write(&file, out).expect("the resource file");
    println!("cargo:rustc-link-arg-bins={}", file.display());
}
