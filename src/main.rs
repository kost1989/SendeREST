mod curl_parser;
mod http_client;
mod ui;

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "SendeREST",
        options,
        Box::new(|_cc| Ok(Box::new(ui::SendeRestApp::default()))),
    )
}
