use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for (name, color) in [
        ("gray", [110, 116, 124]),
        ("green", [28, 143, 74]),
        ("yellow", [220, 167, 22]),
    ] {
        fs::write(out.join(format!("{name}.ico")), ico(color)).unwrap();
    }
    let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="CodexResumer" version="1.0.0.0"/>
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
  </windowsSettings></application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
</assembly>"#;
    fs::write(out.join("app.manifest"), manifest).unwrap();
    let path = |name: &str| out.join(name).display().to_string().replace('\\', "\\\\");
    let part = |name: &str| env::var(name).unwrap();
    let (major, minor, patch) = (
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH"),
    );
    let resource = format!(
        r#"
1 ICON "{}"
2 ICON "{}"
3 ICON "{}"
1 24 "{}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "CompanyName", "Georgi Petrov"
   VALUE "FileDescription", "CodexResumer"
   VALUE "FileVersion", "{major}.{minor}.{patch}"
   VALUE "LegalCopyright", "Copyright (c) 2026 Georgi Petrov. MIT License."
   VALUE "InternalName", "codexresumer"
   VALUE "OriginalFilename", "codexresumer.exe"
   VALUE "ProductName", "CodexResumer"
   VALUE "ProductVersion", "{major}.{minor}.{patch}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#,
        path("gray.ico"),
        path("green.ico"),
        path("yellow.ico"),
        path("app.manifest")
    );
    let rc = out.join("codexresumer.rc");
    fs::write(&rc, resource).unwrap();
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}

fn segment(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((x - a.0 - t * dx).powi(2) + (y - a.1 - t * dy).powi(2)).sqrt()
}

fn render(size: u32, color: [u8; 3]) -> Vec<u8> {
    let strokes = [
        ((0.23, 0.30), (0.10, 0.50)),
        ((0.10, 0.50), (0.23, 0.70)),
        ((0.77, 0.30), (0.90, 0.50)),
        ((0.90, 0.50), (0.77, 0.70)),
        ((0.62, 0.29), (0.44, 0.29)),
        ((0.44, 0.29), (0.36, 0.39)),
        ((0.36, 0.39), (0.36, 0.61)),
        ((0.36, 0.61), (0.44, 0.71)),
        ((0.44, 0.71), (0.62, 0.71)),
    ];
    let mut pixels = vec![];
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0u32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = (x as f32 + (sx as f32 + 0.5) / 4.0) / size as f32;
                    let fy = (y as f32 + (sy as f32 + 0.5) / 4.0) / size as f32;
                    let radius = 0.18;
                    let dx = fx - fx.clamp(radius, 1.0 - radius);
                    let dy = fy - fy.clamp(radius, 1.0 - radius);
                    if dx * dx + dy * dy > radius * radius {
                        continue;
                    }
                    let glyph = strokes.iter().any(|&(a, b)| segment(fx, fy, a, b) <= 0.035);
                    for c in 0..3 {
                        sum[c] += u32::from(if glyph { 255 } else { color[c] });
                    }
                    sum[3] += 255;
                }
            }
            let alpha = sum[3] / 16;
            let channel = |c: usize| (sum[c] * 255).checked_div(sum[3]).unwrap_or(0) as u8;
            pixels.extend_from_slice(&[channel(2), channel(1), channel(0), alpha as u8]);
        }
    }
    pixels
}

fn ico(color: [u8; 3]) -> Vec<u8> {
    let sizes: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 128];
    let mut images = vec![];
    for size in sizes {
        let pixels = render(size, color);
        let stride = size.div_ceil(32) * 4;
        let mut bytes = vec![];
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&(size as i32).to_le_bytes());
        bytes.extend_from_slice(&((size * 2) as i32).to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&(size * size * 4 + stride * size).to_le_bytes());
        bytes.extend_from_slice(&[0; 16]);
        for row in (0..size).rev() {
            bytes.extend_from_slice(
                &pixels[(row * size * 4) as usize..((row + 1) * size * 4) as usize],
            );
        }
        bytes.extend(std::iter::repeat_n(0, (stride * size) as usize));
        images.push(bytes);
    }
    let mut bytes = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + sizes.len() as u32 * 16;
    for (size, image) in sizes.iter().zip(&images) {
        bytes.extend_from_slice(&[*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        bytes.extend_from_slice(&(image.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in images {
        bytes.extend(image);
    }
    bytes
}
