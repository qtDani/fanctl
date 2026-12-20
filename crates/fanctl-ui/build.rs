// Turns assets/icon.svg (drawn in `currentColor`) into:
//   - fanctl.ico embedded in the exe (white), so Explorer and the taskbar show it
//   - raw RGBA images for the window icon and for the tray (white and black variants,
//     picked at runtime to match the taskbar's light/dark theme)
// To change the icon, copy one of assets/icon-options/*.svg over assets/icon.svg.
use std::path::{Path, PathBuf};

const APP_COLOR: &str = "#FFFFFF";

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;

fn render(svg: &str, color: &str, size: u32) -> resvg::tiny_skia::Pixmap {
    let svg = svg.replace("currentColor", color);
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).expect("valid icon.svg");
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).unwrap();
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap
}

/// Straight (non-premultiplied) RGBA, as egui and tray-icon expect.
fn rgba(p: &resvg::tiny_skia::Pixmap) -> Vec<u8> {
    p.pixels().iter().flat_map(|px| {
        let c = px.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect()
}

/// An .ico whose entries are PNGs (supported since Windows Vista).
fn ico(svg: &str, sizes: &[u32]) -> Vec<u8> {
    let pngs: Vec<Vec<u8>> = sizes.iter().map(|&s| render(svg, APP_COLOR, s).encode_png().unwrap()).collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&s, png) in sizes.iter().zip(&pngs) {
        let dim = if s >= 256 { 0 } else { s as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for png in pngs {
        out.extend_from_slice(&png);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.svg");
    println!("cargo:rerun-if-changed=build.rs");
    let svg = std::fs::read_to_string("assets/icon.svg").expect("assets/icon.svg");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let write = |name: &str, data: &[u8]| std::fs::write(out.join(name), data).unwrap();

    write("tray_white_32.rgba", &rgba(&render(&svg, "#FFFFFF", 32)));
    write("tray_black_32.rgba", &rgba(&render(&svg, "#1B1B1F", 32)));
    write("window_64.rgba", &rgba(&render(&svg, APP_COLOR, 64)));

    let ico_path = out.join("fanctl.ico");
    std::fs::write(&ico_path, ico(&svg, &[16, 20, 24, 32, 40, 48, 64, 128, 256])).unwrap();
    // Declares Windows 10/11 support. Without it Windows treats fanctl as a Vista-era app,
    // which can't have the transparent child window the taskbar badges need (taskbar.rs).
    let manifest_path = out.join("fanctl.manifest");
    std::fs::write(&manifest_path, MANIFEST).unwrap();
    let rc = out.join("fanctl.rc");
    let rc_path = |p: &Path| p.display().to_string().replace('\\', "/");
    std::fs::write(&rc, format!("1 ICON \"{}\"\n1 24 \"{}\"\n", rc_path(&ico_path), rc_path(&manifest_path))).unwrap();
    embed_resource::compile(Path::new(&rc), embed_resource::NONE).manifest_optional().unwrap();
}
