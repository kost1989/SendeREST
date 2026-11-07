fn main() {
    // Встраиваем иконку и метаданные версии в exe для Windows (PE-ресурсы).
    // На не-Windows таргетах ничего не делаем.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/SendeREST.ico");
        println!("cargo:rerun-if-changed=build.rs");
        winresource::WindowsResource::new()
            .set_icon("assets/SendeREST.ico")
            .set("FileDescription", "SendeREST — API client")
            .set("ProductName", "SendeREST")
            .set("FileVersion", env!("CARGO_PKG_VERSION"))
            .set("ProductVersion", env!("CARGO_PKG_VERSION"))
            .compile()
            .expect("Не удалось скомпилировать ресурсы Windows (иконка)");
    }
}
