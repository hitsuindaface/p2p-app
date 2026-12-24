// Release builds on Windows: no console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod profile;
mod trust;

use std::sync::Mutex;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::commands::AppState;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let profile = profile::Profile::from_args(app.handle())?;
            // Each profile gets its own web view data, so two copies of the app can run side by side.
            // Tauri's own drag-and-drop stays on: it hands the UI real file paths, which the
            // backend needs to stream files from disk (see api.ts onFileDrop).
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title(profile.window_title())
                .inner_size(960.0, 640.0)
                .min_inner_size(640.0, 420.0)
                .data_directory(profile.dir.join("webview"))
                .build()?;
            app.manage(AppState {
                store: Mutex::new(None),
                unlocking: Default::default(),
                profile,
                node: Mutex::new(None),
                transfers: Mutex::default(),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_profile,
            commands::unlock,
            commands::search,
            commands::send_message,
            commands::safety_number,
            commands::get_verified,
            commands::set_verified,
            commands::file_info,
            commands::send_file,
            commands::accept_file,
            commands::decline_file,
            commands::get_history_chats,
            commands::get_history,
            commands::get_save_history,
            commands::set_save_history,
            commands::add_contact,
            commands::set_name,
            commands::get_relays,
            commands::add_relay,
            commands::remove_relay,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the app");
}
