// Windows: подсистема "windows" — не создавать консольное окно при запуске
// (двойной клик по exe открывает GUI сразу). Атрибут действует только на
// Windows-сборку; на Linux/macOS игнорируется. Для отладки stderr пишется
// в терминал, если приложение запущено ИЗ терминала (WinMain наследует
// стандартные хендлы), и теряется при запуске двойным кликом — это норма
// для GUI-приложений (логи можно смотреть через DebugView или запуск из cmd).
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod curl_parser;
mod http_client;
mod ui;

fn main() -> Result<(), eframe::Error> {
    use eframe::egui_wgpu;
    use eframe::Renderer;
    use egui_wgpu::wgpu;
    use egui_wgpu::WgpuConfiguration;

    // Иконка окна и панели задач (встроена в бинарник на этапе компиляции)
    let icon = eframe::icon_data::from_png_bytes(&include_bytes!("../assets/SendeREST_256x256.png")[..])
        .expect("Встроенная иконка assets/SendeREST_256x256.png должна быть валидным PNG");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            // Wayland: композитор ищет иконку по app_id в .desktop-файлах;
            // имя совпадает с desktop-файлом из .deb/AppImage (sendrest.desktop)
            .with_app_id("sendrest"),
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
