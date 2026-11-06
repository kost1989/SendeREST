mod curl_parser;
mod http_client;
mod ui;

fn main() -> Result<(), eframe::Error> {
    use eframe::egui_wgpu;
    use eframe::Renderer;
    use egui_wgpu::wgpu;
    use egui_wgpu::WgpuConfiguration;

    let options = eframe::NativeOptions {
        // Рендерер wgpu (Vulkan/DX12/Metal) вместо glow (OpenGL):
        // на Windows 10 часто нет нормального OpenGL 2.0+ (старые драйверы,
        // RDP, виртуалки) — из-за этого glow падает с ошибкой
        // "egui_glow requires opengl 2.0+". DX12 доступен на любой Windows 10.
        renderer: Renderer::Wgpu,
        wgpu_options: WgpuConfiguration {
            wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(egui_wgpu::WgpuSetupCreateNew {
                instance_descriptor: wgpu::InstanceDescriptor {
                    // PRIMARY = Vulkan + Metal + DX12; GL исключён сознательно:
                    // тот же старый OpenGL, что ломал glow
                    backends: wgpu::Backends::PRIMARY,
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };

    eframe::run_native(
        "SendeREST",
        options,
        Box::new(|_cc| Ok(Box::new(ui::SendeRestApp::default()))),
    )
}
