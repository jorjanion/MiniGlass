use anyhow::Result;
use windows::core::s;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11Device, ID3D11PixelShader, ID3D11RenderTargetView, ID3D11VertexShader,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_WRITE, D3D11_USAGE_DYNAMIC,
    D3D11_VIEWPORT,
};

use miniglass_core::weather::WeatherCondition;
use miniglass_core::{LiveShaderKind, ThemeId, WeatherSnapshot};
use miniglass_render::shaders::compile_hlsl;
use miniglass_render::RenderDevice;

pub const LIVE_WALLPAPERS_HLSL: &str = include_str!("../../../assets/shaders/live_wallpapers.hlsl");

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LiveWallpaperUniforms {
    pub resolution: [f32; 2],
    pub cursor_uv: [f32; 2],
    pub time: f32,
    pub mode: u32,
    pub aspect: f32,
    pub oled_cap: f32,
    pub accent_color: [f32; 4],
    pub weather_code: u32,
    pub is_day: f32,
    pub dither_amp: f32,
    pub _pad: f32,
}

impl Default for LiveWallpaperUniforms {
    fn default() -> Self {
        Self {
            resolution: [1920.0, 1080.0],
            cursor_uv: [0.5, 0.5],
            time: 0.0,
            mode: 1,
            aspect: 16.0 / 9.0,
            oled_cap: 1.0,
            accent_color: [0.42, 0.73, 0.98, 1.0],
            weather_code: 0,
            is_day: 1.0,
            dither_amp: 1.0 / 255.0,
            _pad: 0.0,
        }
    }
}

pub fn live_shader_mode(kind: LiveShaderKind) -> u32 {
    match kind {
        LiveShaderKind::None => 0,
        LiveShaderKind::LiquidCaustics => 1,
        LiveShaderKind::AuroraDrift => 2,
        LiveShaderKind::WeatherSky => 3,
    }
}

pub fn weather_condition_code(condition: WeatherCondition) -> u32 {
    match condition {
        WeatherCondition::Clear => 0,
        WeatherCondition::PartlyCloudy => 1,
        WeatherCondition::Cloudy => 2,
        WeatherCondition::Fog => 3,
        WeatherCondition::Drizzle => 4,
        WeatherCondition::Rain => 5,
        WeatherCondition::Snow => 6,
        WeatherCondition::Thunderstorm => 7,
    }
}

pub fn oled_luminance_cap(theme: ThemeId) -> f32 {
    if theme == ThemeId::OledPure {
        0.42
    } else {
        1.0
    }
}

/// Returns `true` when live wallpaper rendering should pause to maintain 0% idle GPU/CPU.
pub fn should_pause_live_wallpaper(
    pause_in_fullscreen: bool,
    fullscreen_active: bool,
    battery_saver: bool,
    on_battery: bool,
) -> bool {
    (pause_in_fullscreen && fullscreen_active) || battery_saver || on_battery
}

#[allow(clippy::too_many_arguments)]
pub fn build_live_uniforms(
    kind: LiveShaderKind,
    width: u32,
    height: u32,
    cursor_uv: [f32; 2],
    time: f32,
    theme: ThemeId,
    accent: [f32; 4],
    weather: &WeatherSnapshot,
) -> LiveWallpaperUniforms {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    LiveWallpaperUniforms {
        resolution: [w, h],
        cursor_uv: [cursor_uv[0].clamp(0.0, 1.0), cursor_uv[1].clamp(0.0, 1.0)],
        time,
        mode: live_shader_mode(kind),
        aspect: w / h,
        oled_cap: oled_luminance_cap(theme),
        accent_color: accent,
        weather_code: weather_condition_code(weather.condition),
        is_day: if weather.is_day { 1.0 } else { 0.0 },
        dither_amp: 1.0 / 255.0,
        _pad: 0.0,
    }
}

pub struct LiveShaderPipeline {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
}

impl LiveShaderPipeline {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let vs_blob = compile_hlsl(
            LIVE_WALLPAPERS_HLSL,
            s!("VSMain"),
            s!("vs_4_0"),
            "live_wallpaper_vs",
        )?;
        let ps_blob = compile_hlsl(
            LIVE_WALLPAPERS_HLSL,
            s!("PSMain"),
            s!("ps_4_0"),
            "live_wallpaper_ps",
        )?;

        unsafe {
            let vs_bytes = std::slice::from_raw_parts(
                vs_blob.GetBufferPointer() as *const u8,
                vs_blob.GetBufferSize(),
            );
            let ps_bytes = std::slice::from_raw_parts(
                ps_blob.GetBufferPointer() as *const u8,
                ps_blob.GetBufferSize(),
            );

            let mut vs = None;
            device.CreateVertexShader(vs_bytes, None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(ps_bytes, None, Some(&mut ps))?;

            let aligned = std::mem::size_of::<LiveWallpaperUniforms>().div_ceil(16) * 16;
            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: aligned as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut cb = None;
            device.CreateBuffer(&cb_desc, None, Some(&mut cb))?;

            Ok(Self {
                vs: vs.expect("vertex shader created"),
                ps: ps.expect("pixel shader created"),
                cb: cb.expect("constant buffer created"),
            })
        }
    }

    /// Renders the procedural live wallpaper shader into `rtv`.
    ///
    /// # Safety
    /// Caller must hold `device.lock` and ensure `rtv` belongs to `device.d3d_device`.
    pub unsafe fn render_locked(
        &self,
        device: &RenderDevice,
        rtv: &ID3D11RenderTargetView,
        width: u32,
        height: u32,
        uniforms: &LiveWallpaperUniforms,
    ) {
        let ctx = &device.d3d_context;
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width.max(1) as f32,
            Height: height.max(1) as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        device.update_constant_buffer(&self.cb, uniforms);
        ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        ctx.RSSetViewports(Some(&[vp]));
        ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx.VSSetShader(&self.vs, None);
        ctx.PSSetShader(&self.ps, None);
        ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
        ctx.Draw(3, 0);
        ctx.OMSetRenderTargets(None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_uniforms_layout_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<LiveWallpaperUniforms>(), 64);
        assert_eq!(std::mem::size_of::<LiveWallpaperUniforms>() % 16, 0);
    }

    #[test]
    fn live_wallpaper_hlsl_compiles_on_d3d11_device() {
        let dev = RenderDevice::new().expect("render device");
        let _pipeline = LiveShaderPipeline::new(&dev.d3d_device)
            .expect("live_wallpapers.hlsl must compile cleanly");
    }

    #[test]
    fn pause_policy_respects_fullscreen_and_battery() {
        assert!(!should_pause_live_wallpaper(true, false, false, false));
        assert!(should_pause_live_wallpaper(true, true, false, false));
        assert!(!should_pause_live_wallpaper(false, true, false, false));
        assert!(should_pause_live_wallpaper(false, false, true, false));
        assert!(should_pause_live_wallpaper(false, false, false, true));
    }

    #[test]
    fn oled_cap_and_shader_modes_match_contract() {
        assert_eq!(live_shader_mode(LiveShaderKind::None), 0);
        assert_eq!(live_shader_mode(LiveShaderKind::LiquidCaustics), 1);
        assert_eq!(live_shader_mode(LiveShaderKind::AuroraDrift), 2);
        assert_eq!(live_shader_mode(LiveShaderKind::WeatherSky), 3);

        assert!(oled_luminance_cap(ThemeId::OledPure) < 0.5);
        assert!((oled_luminance_cap(ThemeId::LiquidGlass) - 1.0).abs() < 1e-5);
        assert_eq!(weather_condition_code(WeatherCondition::Clear), 0);
        assert_eq!(weather_condition_code(WeatherCondition::Thunderstorm), 7);
    }
}
