fn main() {
    println!("cargo:rerun-if-changed=../../assets/icons/miniglass.ico");
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icons/miniglass.ico");
        res.set("FileDescription", "MiniGlass Liquid Glass Desktop Suite");
        res.set("ProductName", "MiniGlass");
        res.set("LegalCopyright", "Copyright (C) jorjanion (GPL-3.0-only)");

        let pkg_version = env!("CARGO_PKG_VERSION");
        let manifest = format!(
            r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="{pkg_version}.0"
    processorArchitecture="*"
    name="jorjanion.MiniGlass"
    type="win32"
  />
  <description>MiniGlass Liquid Glass Desktop Suite</description>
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
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}" />
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#
        );
        res.set_manifest(&manifest);

        if let Err(err) = res.compile() {
            panic!("failed to embed Windows application icon and manifest: {err}");
        }
    }
}
