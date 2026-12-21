use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11Device, ID3D11PixelShader, ID3D11SamplerState, ID3D11VertexShader,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_SAMPLER_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DYNAMIC,
    D3D11_CPU_ACCESS_WRITE,
};

pub const LIQUID_GLASS_VS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/liquid_glass_vs.cso"));
pub const LIQUID_GLASS_PS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/liquid_glass_ps.cso"));
pub const DUAL_KAWASE_VS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/dual_kawase_vs.cso"));
pub const DUAL_KAWASE_DOWN_PS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/dual_kawase_down_ps.cso"));
pub const DUAL_KAWASE_UP_PS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/dual_kawase_up_ps.cso"));
pub const WALLPAPER_TRANSITIONS_VS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/wallpaper_transitions_vs.cso"));
pub const WALLPAPER_TRANSITIONS_PS_CSO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/wallpaper_transitions_ps.cso"));

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GlassUniforms {
    pub resolution: [f32; 2],
    pub panel_origin: [f32; 2],
    pub panel_size: [f32; 2],
    pub corner_radius: f32,
    pub time: f32,

    pub tint_color: [f32; 4],
    pub accent_color: [f32; 4],
    pub specular_color: [f32; 4],

    pub refraction_strength: f32,
    pub chromatic_strength: f32,
    pub noise_dither: f32,
    pub hover_progress: f32,

    pub cursor_pos: [f32; 2],
    pub blur_mix: f32,
    pub is_oled_pure: f32,

    pub backdrop_uv_rect: [f32; 4],
}

impl Default for GlassUniforms {
    fn default() -> Self {
        Self {
            resolution: [400.0, 100.0],
            panel_origin: [0.0, 0.0],
            panel_size: [400.0, 100.0],
            corner_radius: 22.0,
            time: 0.0,
            tint_color: [0.09, 0.11, 0.15, 0.48],
            accent_color: [0.42, 0.73, 0.98, 0.92],
            specular_color: [0.92, 0.96, 1.0, 0.42],
            refraction_strength: 0.85,
            chromatic_strength: 0.45,
            noise_dither: 1.0 / 255.0,
            hover_progress: 0.0,
            cursor_pos: [200.0, 50.0],
            blur_mix: 0.82,
            is_oled_pure: 0.0,
            backdrop_uv_rect: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct KawaseUniforms {
    pub texel_size: [f32; 2],
    pub offset: f32,
    pub _pad: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TransitionUniforms {
    pub resolution: [f32; 2],
    pub origin_uv: [f32; 2],
    pub progress: f32,
    pub mode: u32,
    pub aspect: f32,
    pub dither_amp: f32,
    pub old_tex_aspect: f32,
    pub new_tex_aspect: f32,
    pub _pad: [f32; 2],
}

impl Default for TransitionUniforms {
    fn default() -> Self {
        Self {
            resolution: [1920.0, 1080.0],
            origin_uv: [0.5, 0.5],
            progress: 1.0,
            mode: 1,
            aspect: 16.0 / 9.0,
            dither_amp: 1.0 / 255.0,
            old_tex_aspect: 16.0 / 9.0,
            new_tex_aspect: 16.0 / 9.0,
            _pad: [0.0, 0.0],
        }
    }
}

pub struct CompiledGlassShaders {
    pub glass_vs: ID3D11VertexShader,
    pub glass_ps: ID3D11PixelShader,
    pub glass_cb: ID3D11Buffer,

    pub kawase_vs: ID3D11VertexShader,
    pub kawase_down_ps: ID3D11PixelShader,
    pub kawase_up_ps: ID3D11PixelShader,
    pub kawase_cb: ID3D11Buffer,

    pub transition_vs: ID3D11VertexShader,
    pub transition_ps: ID3D11PixelShader,
    pub transition_cb: ID3D11Buffer,

    pub linear_clamp: ID3D11SamplerState,
}

impl CompiledGlassShaders {
    pub fn compile_all(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let mut glass_vs = None;
            device.CreateVertexShader(LIQUID_GLASS_VS_CSO, None, Some(&mut glass_vs))?;
            let mut glass_ps = None;
            device.CreatePixelShader(LIQUID_GLASS_PS_CSO, None, Some(&mut glass_ps))?;

            let mut kawase_vs = None;
            device.CreateVertexShader(DUAL_KAWASE_VS_CSO, None, Some(&mut kawase_vs))?;
            let mut kawase_down_ps = None;
            device.CreatePixelShader(DUAL_KAWASE_DOWN_PS_CSO, None, Some(&mut kawase_down_ps))?;
            let mut kawase_up_ps = None;
            device.CreatePixelShader(DUAL_KAWASE_UP_PS_CSO, None, Some(&mut kawase_up_ps))?;

            let mut transition_vs = None;
            device.CreateVertexShader(
                WALLPAPER_TRANSITIONS_VS_CSO,
                None,
                Some(&mut transition_vs),
            )?;
            let mut transition_ps = None;
            device.CreatePixelShader(
                WALLPAPER_TRANSITIONS_PS_CSO,
                None,
                Some(&mut transition_ps),
            )?;

            let glass_cb = create_dynamic_cb(device, std::mem::size_of::<GlassUniforms>())?;
            let kawase_cb = create_dynamic_cb(device, std::mem::size_of::<KawaseUniforms>())?;
            let transition_cb =
                create_dynamic_cb(device, std::mem::size_of::<TransitionUniforms>())?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut linear_clamp = None;
            device.CreateSamplerState(&samp_desc, Some(&mut linear_clamp))?;

            Ok(Self {
                glass_vs: glass_vs.unwrap(),
                glass_ps: glass_ps.unwrap(),
                glass_cb,
                kawase_vs: kawase_vs.unwrap(),
                kawase_down_ps: kawase_down_ps.unwrap(),
                kawase_up_ps: kawase_up_ps.unwrap(),
                kawase_cb,
                transition_vs: transition_vs.unwrap(),
                transition_ps: transition_ps.unwrap(),
                transition_cb,
                linear_clamp: linear_clamp.unwrap(),
            })
        }
    }
}

unsafe fn create_dynamic_cb(device: &ID3D11Device, byte_width: usize) -> Result<ID3D11Buffer> {
    let aligned = byte_width.div_ceil(16) * 16;
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: aligned as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buf = None;
    device.CreateBuffer(&desc, None, Some(&mut buf))?;
    Ok(buf.unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_hlsl_shaders_compile() {
        let shaders = [
            ("liquid_glass_vs", LIQUID_GLASS_VS_CSO),
            ("liquid_glass_ps", LIQUID_GLASS_PS_CSO),
            ("dual_kawase_vs", DUAL_KAWASE_VS_CSO),
            ("dual_kawase_down_ps", DUAL_KAWASE_DOWN_PS_CSO),
            ("dual_kawase_up_ps", DUAL_KAWASE_UP_PS_CSO),
            ("wallpaper_transitions_vs", WALLPAPER_TRANSITIONS_VS_CSO),
            ("wallpaper_transitions_ps", WALLPAPER_TRANSITIONS_PS_CSO),
        ];
        for (name, cso) in shaders {
            assert!(cso.len() >= 4, "{name} bytecode is too short");
            assert_eq!(&cso[..4], b"DXBC", "{name} is missing DXBC header");
        }
        let dev = crate::RenderDevice::new().expect("render device");
        let _compiled =
            CompiledGlassShaders::compile_all(&dev.d3d_device).expect("create shaders from CSO");
    }
}
