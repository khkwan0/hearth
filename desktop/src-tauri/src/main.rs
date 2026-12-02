#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|arg| arg == "--mcp") {
        hearth_desktop::mcp_stdio();
        return;
    }
    hearth_desktop::run();
}
