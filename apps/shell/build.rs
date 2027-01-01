const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <assemblyIdentity
    type="win32"
    name="NobodyNot543.Norbanner"
    version="1.0.0.0"
    processorArchitecture="*"
  />
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and Windows 11 -->
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#;

// Compile the same shader sources and profiles used by the renderer, on the
// build machine instead of on every user's login or first desktop frame.
#[cfg(windows)]
fn build_shaders() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, path::PathBuf};
    use windows::{
        Win32::Graphics::Direct3D::{Fxc::D3DCompile, ID3DBlob},
        core::s,
    };
    let output = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    for shader in ["blob", "gel"] {
        let source = fs::read(format!("src/render/{shader}.hlsl"))?;
        for (suffix, entry, target) in [
            ("vs", s!("vs"), s!("vs_4_0")),
            ("ps", s!("ps"), s!("ps_4_0")),
        ] {
            let mut code: Option<ID3DBlob> = None;
            let mut diagnostics: Option<ID3DBlob> = None;
            // SAFETY: The input and output pointers are valid until D3DCompile returns.
            let result = unsafe {
                D3DCompile(source.as_ptr().cast(), source.len(), s!("shader.hlsl"),
                    None, None, entry, target, 0, 0, &mut code, Some(&mut diagnostics))
            };
            if let Err(error) = result {
                let detail = diagnostics.map_or_else(String::new, |blob| unsafe {
                    String::from_utf8_lossy(std::slice::from_raw_parts(
                        blob.GetBufferPointer() as *const u8, blob.GetBufferSize()
                    )).into_owned()
                });
                return Err(format!("{shader}/{suffix}: {error} {detail}").into());
            }
            let code = code.ok_or("shader compiler returned no bytecode")?;
            let bytes = unsafe { std::slice::from_raw_parts(
                code.GetBufferPointer() as *const u8, code.GetBufferSize()
            ) };
            fs::write(output.join(format!("{shader}.{suffix}.cso")), bytes)?;
        }
    }
    println!("cargo:rustc-cfg=precompiled_shaders");
    Ok(())
}

fn build_wallpaper_catalog() {
    use std::{env, fs, path::PathBuf};
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let settings = root.join("../settings");
    let catalog = settings.join("src/wallpaper-catalog.tsv");
    println!("cargo:rerun-if-changed={}", catalog.display());
    let manifest = fs::read_to_string(&catalog).expect("wallpaper catalog");
    let mut rows = String::from("static BUNDLED: &[(&str, &str, &[u8])] = &[\n");
    for line in manifest.lines().filter(|line| !line.trim().is_empty() && !line.starts_with('#')) {
        let columns: Vec<_> = line.split('\t').collect();
        assert_eq!(columns.len(), 4);
        let name = columns[2];
        assert!(name.ends_with(".jpg") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)));
        let image = settings.join("wallpapers").join(name);
        println!("cargo:rerun-if-changed={}", image.display());
        rows.push_str(&format!("({:?}, {:?}, include_bytes!({:?})),\n", columns[1], name, image.to_string_lossy()));
    }
    rows.push_str("];\n");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").expect("out dir")).join("gallery_catalog.rs"), rows)
        .expect("generated gallery catalog");
}

fn main() {
    build_wallpaper_catalog();
    println!("cargo:rustc-check-cfg=cfg(precompiled_shaders)");
    println!("cargo:rerun-if-changed=src/render/blob.hlsl");
    println!("cargo:rerun-if-changed=src/render/gel.hlsl");
    // Native Windows builds embed the bytecode. Cross-builds on other hosts
    // retain the original runtime compiler fallback.
    #[cfg(windows)]
    if let Err(error) = build_shaders() {
        panic!("could not compile renderer shaders at build time: {error}");
    }
    println!("cargo:rerun-if-changed=../../assets/brand/mewon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let mut resources = winresource::WindowsResource::new();
    resources.set_icon("../../assets/brand/mewon.ico");
    // Code signing checks that every signed file names the same product.
    resources.set("ProductName", "Mewon's");
    resources.set("FileDescription", "Mewon's desktop shell");
    // Ensure Microsoft.Windows.Common-Controls 6.0.0.0 is declared so shell
    // extensions (like utshellext.dll) find modern exports like LoadIconWithScaleDown
    // (ordinal 381) instead of failing on comctl32 v5 (issue #23).
    resources.set_manifest(MANIFEST);
    // winresource's RC-string escaping adds a backslash before apostrophes.
    // rc.exe can retain that slash in version metadata. In a double-quoted
    // RC value an apostrophe needs no escaping; leave every other field,
    // the generated icon and the manifest unchanged.
    #[cfg(windows)]
    {
        let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"))
            .join("mewons-brand.rc");
        resources.write_resource_file(&path).expect("write Windows resources");
        let generated = std::fs::read_to_string(&path).expect("read Windows resources");
        let corrected = generated.replace(r"Mewon\'s", "Mewon's");
        std::fs::write(&path, corrected).expect("write exact Mewon's brand resources");
        resources.set_resource_file(path.to_str().expect("resource path"));
    }
    if let Err(error) = resources.compile() {
        // The icon and manifest are cosmetic during non-Windows builds or missing rc:
        // a missing resource compiler must not block the build.
        println!("cargo:warning=no se pudieron incrustar los recursos: {error}");
    }
}
