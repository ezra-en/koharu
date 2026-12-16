//! Workspace commands: a folder whose `.khr` files are chapters.

use std::{path::PathBuf, sync::Arc};

use anyhow::{Context as _, Result};
use serde::Serialize;
use specta::Type;
use tauri::{State, Window};
use tauri_runtime_cef::CefRuntime;

use super::Result as CommandResult;
use crate::{
    app::App,
    workspace::{Workspace, WorkspaceChapter},
};

/// The active workspace, its chapters, and the chapter open in it.
#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    pub root: String,
    pub name: String,
    pub chapters: Vec<WorkspaceChapter>,
    pub open: Option<String>,
}

fn active(app: &App) -> Result<Workspace> {
    app.workspace
        .lock()
        .clone()
        .context("no workspace is open")
}

fn info(app: &App, workspace: &Workspace) -> Result<WorkspaceInfo> {
    let open = app.project.lock().as_ref().and_then(|project| {
        let path = workspace.chapter_path(&project.name).ok()?;
        (project.session.lock().path() == path).then(|| project.name.clone())
    });
    Ok(WorkspaceInfo {
        root: workspace.root().to_string_lossy().into_owned(),
        name: workspace.name(),
        chapters: workspace.chapters()?,
        open,
    })
}

/// Opens `path` as the active workspace, closing any open project first.
#[tauri::command]
#[specta::specta]
pub fn open_workspace(app: State<'_, Arc<App>>, path: String) -> CommandResult<WorkspaceInfo> {
    let workspace = Workspace::new(PathBuf::from(path))?;
    app.close();
    let info = info(&app, &workspace)?;
    *app.workspace.lock() = Some(workspace);
    Ok(info)
}

/// Clears the active workspace and closes the open project.
#[tauri::command]
#[specta::specta]
pub fn close_workspace(app: State<'_, Arc<App>>) {
    app.workspace.lock().take();
    app.close();
}

#[tauri::command]
#[specta::specta]
pub fn get_workspace(app: State<'_, Arc<App>>) -> CommandResult<Option<WorkspaceInfo>> {
    let workspace = app.workspace.lock().clone();
    Ok(workspace
        .as_ref()
        .map(|workspace| info(&app, workspace))
        .transpose()?)
}

#[tauri::command]
#[specta::specta]
pub async fn open_workspace_chapter(app: State<'_, Arc<App>>, name: String) -> CommandResult<()> {
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || {
        let workspace = active(&app)?;
        let session = workspace.open_chapter(&name)?;
        app.open(name, session)
    })
    .await??)
}

#[tauri::command]
#[specta::specta]
pub async fn create_workspace_chapter(app: State<'_, Arc<App>>, name: String) -> CommandResult<()> {
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || {
        let workspace = active(&app)?;
        let session = workspace.create_chapter(&name)?;
        app.open(name, session)
    })
    .await??)
}

/// Picks a folder to open as a workspace, or `None` when cancelled.
#[tauri::command]
#[specta::specta]
pub async fn pick_workspace_folder(window: Window<CefRuntime>) -> CommandResult<Option<String>> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Open workspace folder")
        .set_parent(&window)
        .pick_folder()
        .await;
    Ok(picked.map(|folder| folder.path().to_string_lossy().into_owned()))
}

/// Deletes a chapter, closing it first if it's the open project.
#[tauri::command]
#[specta::specta]
pub fn delete_workspace_chapter(app: State<'_, Arc<App>>, name: String) -> CommandResult<()> {
    let workspace = active(&app)?;
    if app
        .project
        .lock()
        .as_ref()
        .is_some_and(|project| project.name == name)
    {
        app.close();
    }
    Ok(workspace.remove_chapter(&name)?)
}
