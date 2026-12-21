use std::path::Path;

#[cfg(windows)]
fn compile_shader(
    shader_path: &Path,
    entry: &str,
    target: &str,
    out_file: &Path,
) {
    use std::ffi::CString;
    use windows::core::PCSTR;
    use windows::Win32::Graphics::Direct3D::Fxc::{
        D3DCompile, D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
    };
    use windows::Win32::Graphics::Direct3D::ID3DBlob;

    let source = std::fs::read(shader_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", shader_path.display()));
    let source_name = CString::new(shader_path.to_string_lossy().as_bytes())
        .expect("shader path contains NUL");
    let entry_c = CString::new(entry).expect("entry point contains NUL");
    let target_c = CString::new(target).expect("target profile contains NUL");

    let mut code: Option<ID3DBlob> = None;
    let mut err: Option<ID3DBlob> = None;
    let flags = D3DCOMPILE_OPTIMIZATION_LEVEL3 | D3DCOMPILE_ENABLE_STRICTNESS;

    let hr = unsafe {
        D3DCompile(
            source.as_ptr() as *const _,
            source.len(),
            PCSTR::from_raw(source_name.as_ptr() as *const u8),
            None,
            None,
            PCSTR::from_raw(entry_c.as_ptr() as *const u8),
            PCSTR::from_raw(target_c.as_ptr() as *const u8),
            flags,
            0,
            &mut code,
            Some(&mut err),
        )
    };

    if let Err(e) = hr {
        let msg = err
            .map(|b| unsafe {
                std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())
            })
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .unwrap_or_else(|| format!("{e:?}"));
        panic!(
            "HLSL compile error ({} @ {entry}/{target}): {msg}",
            shader_path.display()
        );
    }

    let blob = code.expect("D3DCompile returned null blob");
    let bytecode = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
    };
    std::fs::write(out_file, bytecode)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", out_file.display()));
}

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    let out_dir = Path::new(&out_dir);
    let shader_dir = Path::new(&manifest_dir).join("../../assets/shaders");

    let shaders = [
        ("liquid_glass.hlsl", "VSMain", "vs_4_0", "liquid_glass_vs.cso"),
        ("liquid_glass.hlsl", "PSMain", "ps_4_0", "liquid_glass_ps.cso"),
        ("dual_kawase.hlsl", "VSMain", "vs_4_0", "dual_kawase_vs.cso"),
        (
            "dual_kawase.hlsl",
            "PSDownsample",
            "ps_4_0",
            "dual_kawase_down_ps.cso",
        ),
        (
            "dual_kawase.hlsl",
            "PSUpsample",
            "ps_4_0",
            "dual_kawase_up_ps.cso",
        ),
        (
            "wallpaper_transitions.hlsl",
            "VSMain",
            "vs_4_0",
            "wallpaper_transitions_vs.cso",
        ),
        (
            "wallpaper_transitions.hlsl",
            "PSMain",
            "ps_4_0",
            "wallpaper_transitions_ps.cso",
        ),
    ];

    let mut watched = Vec::new();
    for (file, _entry, _target, _out) in &shaders {
        if !watched.contains(file) {
            watched.push(*file);
            println!("cargo:rerun-if-changed=../../assets/shaders/{file}");
        }
    }

    #[cfg(windows)]
    for (file, entry, target, out_name) in &shaders {
        let shader_path = shader_dir.join(file);
        let out_file = out_dir.join(out_name);
        compile_shader(&shader_path, entry, target, &out_file);
    }

    #[cfg(not(windows))]
    {
        let _ = (&shader_dir, out_dir);
        panic!("HLSL precompilation requires a Windows build host");
    }
}
