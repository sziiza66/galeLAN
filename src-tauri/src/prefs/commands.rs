use eyre::eyre;
use serde::Deserialize;
use tauri::{AppHandle, Manager, Window, command, window::Color};

use super::Prefs;
use crate::{
    state::ManagerExt,
    util::{cmd::Result, window::WindowExt},
};

#[command]
pub fn get_prefs(app: AppHandle) -> Prefs {
    app.lock_prefs().clone()
}

#[command]
pub async fn set_prefs(mut value: Prefs, app: AppHandle) -> Result<()> {
    use crate::{
        profile::lan::{LanState, groups, storage},
        util::path::default_app_data_dir,
    };
    value.validate_game_prefs()?;
    let old = {
        let mut prefs = app.lock_prefs();
        if prefs.data_dir == value.data_dir {
            prefs.set(value, &app, None)?;
            return Ok(());
        }
        prefs.data_dir.clone()
    };
    // Reject invalid destinations before disconnecting a running group or
    // changing any paths in memory or in data.sqlite3.
    old.validate_change(&value.data_dir)?;
    let to = value.data_dir.to_path_buf();
    let storage = app.state::<LanState>().storage.clone();
    let previous = old.clone();
    let result = storage::move_exclusively(
        storage.clone(),
        &old,
        &to,
        &default_app_data_dir(),
        move || {
            app.app_state().with_idle_profiles(|prefs, manager| {
                eyre::ensure!(
                    prefs.data_dir == previous,
                    "data folder changed during relocation"
                );
                prefs.set(value, &app, Some(manager))
            })
        },
    )
    .await;
    groups::resume_listener(storage).await;
    result?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Zoom {
    Set { factor: f32 },
    Modify { delta: f32 },
}

#[command]
pub fn zoom_window(value: Zoom, window: Window, app: AppHandle) -> Result<()> {
    let mut prefs = app.lock_prefs();
    prefs.zoom_factor = match value {
        Zoom::Set { factor } => factor,
        Zoom::Modify { delta } => prefs.zoom_factor + delta,
    }
    .clamp(0.5, 1.5);

    window
        .get_webview_window("main")
        .unwrap()
        .zoom(f64::from(prefs.zoom_factor))
        .map_err(|err| eyre!(err))?;

    prefs.save(app.db())?;

    Ok(())
}

#[command]
pub fn get_system_fonts() -> Result<Vec<String>> {
    font_kit::source::SystemSource::new()
        .all_families()
        .map_err(|err| eyre!(err).into())
}

#[command]
pub async fn get_system_accent_color() -> Result<Option<Color>> {
    crate::util::color::system_accent()
        .await
        .map_err(|err| eyre!(err).into())
}
