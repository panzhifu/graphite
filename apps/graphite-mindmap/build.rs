use std::{
    env, fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use image::{DynamicImage, ImageBuffer, ImageFormat};

const SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let svg = manifest_dir.join("../../assets/graphite-icon.svg");
    println!("cargo:rerun-if-changed={}", svg.display());

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let png_256 = render_svg(&svg);
    let full_png = out.join("graphite-icon-256.png");
    fs::write(&full_png, &png_256).unwrap();

    let ico = build_ico(&png_256);
    let ico_path = out.join("graphite.ico");
    fs::write(&ico_path, ico).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        write_windows_resources(&ico_path, &out);
    }
}

fn render_svg(svg_path: &Path) -> Vec<u8> {
    let svg = fs::read(svg_path).unwrap();
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(&svg, &options).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(256, 256).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::default(),
        &mut pixmap.as_mut(),
    );

    let buffer = ImageBuffer::from_raw(256, 256, pixmap.data().to_vec()).unwrap();
    let image = DynamicImage::ImageRgba8(buffer);
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn build_ico(full_png: &[u8]) -> Vec<u8> {
    let full = image::load_from_memory_with_format(full_png, ImageFormat::Png).unwrap();
    let entries: Vec<(u32, Vec<u8>)> = SIZES
        .iter()
        .map(|&size| {
            let resized = if size == 256 {
                full.clone()
            } else {
                DynamicImage::ImageRgba8(image::imageops::resize(
                    &full.to_rgba8(),
                    size,
                    size,
                    image::imageops::FilterType::Lanczos3,
                ))
            };
            let mut bytes = Cursor::new(Vec::new());
            resized.write_to(&mut bytes, ImageFormat::Png).unwrap();
            (size, bytes.into_inner())
        })
        .collect();

    let mut ico = Vec::new();
    ico.extend_from_slice(&0_u16.to_le_bytes());
    ico.extend_from_slice(&1_u16.to_le_bytes());
    ico.extend_from_slice(&(entries.len() as u16).to_le_bytes());

    let mut offset = 6 + 16 * entries.len() as u32;
    for (size, data) in &entries {
        ico.push(if *size == 256 { 0 } else { *size as u8 });
        ico.push(if *size == 256 { 0 } else { *size as u8 });
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1_u16.to_le_bytes());
        ico.extend_from_slice(&32_u16.to_le_bytes());
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in entries {
        ico.extend_from_slice(&data);
    }
    ico
}

fn write_windows_resources(ico_path: &Path, out: &Path) {
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let numeric = format!(
        "{},0",
        version.split(['-', '+']).next().unwrap().replace('.', ",")
    );
    let icon = ico_path.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        "#pragma code_page(65001)\n#include <windows.h>\n1 ICON \"{icon}\"\n1 RT_MANIFEST \"gpui.manifest.xml\"\n1 VERSIONINFO\nFILEVERSION {numeric}\nPRODUCTVERSION {numeric}\nFILEOS VOS_NT_WINDOWS32\nFILETYPE VFT_APP\nBEGIN\n BLOCK \"StringFileInfo\"\n BEGIN\n BLOCK \"040904B0\"\n BEGIN\n VALUE \"ProductName\", \"Graphite\\0\"\n VALUE \"FileDescription\", \"Graphite node graph editor\\0\"\n VALUE \"FileVersion\", \"{version}\\0\"\n VALUE \"ProductVersion\", \"{version}\\0\"\n END\n END\n BLOCK \"VarFileInfo\"\n BEGIN\n VALUE \"Translation\", 0x409, 1200\n END\nEND\n"
    );
    let rc_path = out.join("app.rc");
    fs::write(&rc_path, rc).unwrap();

    // graphite-mindmap is the single owner of RT_MANIFEST. gpui-fast-windows has its
    // own manifest disabled via its `windows-manifest-provided-by-host`
    // feature; ratex no longer pulls in gpui-pre. Embed GPUI's canonical
    // activation manifest here so DPI awareness / Common Controls stay
    // identical to the framework default while avoiding two `1 RT_MANIFEST`
    // entries at link time.
    fs::write(out.join("gpui.manifest.xml"), GPUI_MANIFEST).unwrap();

    embed_resource::compile_for(rc_path, [env!("CARGO_PKG_NAME")], embed_resource::NONE)
        .manifest_required()
        .expect("compile Windows application resources");
}

const GPUI_MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
    <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
        <security>
            <requestedPrivileges>
                <requestedExecutionLevel level="asInvoker" uiAccess="false" />
            </requestedPrivileges>
        </security>
    </trustInfo>
    <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
        <application>
            <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
        </application>
    </compatibility>
    <application xmlns="urn:schemas-microsoft-com:asm.v3">
        <windowsSettings>
            <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
            <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
            <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
        </windowsSettings>
    </application>
    <dependency>
        <dependentAssembly>
            <assemblyIdentity
                type="win32"
                name="Microsoft.Windows.Common-Controls"
                version="6.0.0.0"
                processorArchitecture="*"
                publicKeyToken="6595b64144ccf1df"
            />
        </dependentAssembly>
    </dependency>
</assembly>
"#;
