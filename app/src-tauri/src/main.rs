// Release builds on Windows: no console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod profile;

use std::sync::Mutex;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::commands::AppState;

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let profile = profile::Profile::from_args(app.handle())?;
            // Each profile gets its own web view data, so two copies of the app can run side by side.
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title(profile.window_title())
                .inner_size(960.0, 640.0)
                .min_inner_size(640.0, 420.0)
                .data_directory(profile.dir.join("webview"))
                .build()?;
            app.manage(AppState {
                profile,
                node: Mutex::new(None),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_profile,
            commands::start_node,
            commands::search,
            commands::send_message,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the app");
}
