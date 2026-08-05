#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{env, fs, path::PathBuf, rc::Rc, time::Duration};

use chrono::Local;
use shiyong_capture_windows::{CaptureEvent, CaptureService};
use shiyong_domain::{CreateNoteInput, NoteSummary};
use shiyong_storage::NoteStore;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let benchmark_mode = env::args_os().any(|argument| argument == "--benchmark");
    let data_dir = application_data_dir()?;
    fs::create_dir_all(&data_dir)?;
    let store = Rc::new(NoteStore::open(data_dir.join("shiyong.db"))?);
    let ui = AppWindow::new()?;
    let note_model = Rc::new(VecModel::<NoteRow>::default());
    ui.set_notes(ModelRc::from(note_model.clone()));

    refresh_notes(&store, &note_model, "");
    ui.set_status_text("原生模式 · 本地存储".into());

    {
        let store = Rc::clone(&store);
        let model = Rc::clone(&note_model);
        ui.on_search(move |query| refresh_notes(&store, &model, query.as_str()));
    }

    {
        let store = Rc::clone(&store);
        let model = Rc::clone(&note_model);
        let weak = ui.as_weak();
        ui.on_save_note(move |original, purpose, source_app, source_title| {
            let result = store.create(CreateNoteInput {
                original_text: original.to_string(),
                content_text: None,
                content_document: None,
                purpose: purpose.to_string(),
                source_app: non_empty(source_app.as_str()),
                source_title: non_empty(source_title.as_str()),
                source_url: None,
            });
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(_) => {
                        ui.set_original_text("".into());
                        ui.set_purpose_text("".into());
                        ui.set_source_app("".into());
                        ui.set_source_title("".into());
                        ui.set_capture_view(false);
                        ui.set_notice_text("已保存到本地".into());
                        refresh_notes(&store, &model, "");
                    }
                    Err(_) => ui.set_notice_text("保存失败，请检查内容后重试".into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        ui.on_select_note(move |index| {
            if let Some(ui) = weak.upgrade()
                && let Some(note) = ui.get_notes().row_data(index as usize)
            {
                ui.set_selected_index(index);
                ui.set_selected_preview(note.preview);
                ui.set_selected_purpose(note.purpose);
                ui.set_selected_meta(format!("{} · {}", note.source, note.date).into());
            }
        });
    }

    ui.on_close_app(|| {
        let _ = slint::quit_event_loop();
    });

    let weak = ui.as_weak();
    let mut capture_service = match CaptureService::start(move |event| {
        if let CaptureEvent::Selection { selection, .. } = event {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_original_text(selection.text.into());
                    ui.set_purpose_text("".into());
                    ui.set_source_app(selection.source_app.unwrap_or_default().into());
                    ui.set_source_title(selection.source_title.unwrap_or_default().into());
                    ui.set_notice_text("已读取选区，请补充用途".into());
                    ui.set_capture_view(true);
                    let _ = ui.window().show();
                }
            });
        }
    }) {
        Ok(service) => {
            ui.set_capture_ready(true);
            Some(service)
        }
        Err(_) => {
            ui.set_capture_ready(false);
            ui.set_status_text("原生模式 · 划词服务不可用".into());
            None
        }
    };

    if benchmark_mode {
        ui.window().set_minimized(true);
        slint::Timer::single_shot(Duration::from_secs(5), || {
            let _ = slint::quit_event_loop();
        });
    }

    let result = ui.run();
    if let Some(mut service) = capture_service.take() {
        let _ = service.shutdown();
    }
    result.map_err(Into::into)
}

fn application_data_dir() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let roaming = env::var_os("APPDATA").ok_or("APPDATA is unavailable")?;
    Ok(PathBuf::from(roaming).join("com.shiyong.desktop"))
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn refresh_notes(store: &NoteStore, model: &VecModel<NoteRow>, query: &str) {
    let notes = if query.trim().is_empty() {
        store.list(Some(100))
    } else {
        store.search(query, Some(100))
    };
    match notes {
        Ok(notes) => model.set_vec(notes.into_iter().map(note_row).collect::<Vec<_>>()),
        Err(_) => model.set_vec(Vec::new()),
    }
}

fn note_row(note: NoteSummary) -> NoteRow {
    NoteRow {
        id: note.id.to_string().into(),
        preview: note.original_preview.into(),
        purpose: note.purpose.into(),
        source: note
            .source_app
            .unwrap_or_else(|| "手动记录".to_owned())
            .into(),
        date: note
            .created_at
            .with_timezone(&Local)
            .format("%m月%d日 %H:%M")
            .to_string()
            .into(),
    }
}
