use crate::components::ui::{Button, ButtonVariant, Card};
use crate::components::*;
use crate::{Route, api};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
struct UploadState {
    id: u64,
    filename: String,
    progress: f64, // 0.0-1.0, 1.0 = server processing
}

#[component]
pub fn ModuleDetail(id: i64) -> Element {
    let can_write = use_can_write();
    let module = use_resource(move || async move { api::get_module(id).await });
    let mut artifacts = use_resource(move || async move { api::module_artifacts(id).await });
    let mut uploads = use_signal(Vec::<UploadState>::new);
    let mut confirm_delete = use_signal(|| false);
    let mut next_upload_id = use_signal(|| 0u64);
    let mut uploaded = use_signal(|| 0u64);
    let nav = use_navigator();

    let on_files = move |e: FormEvent| {
        for file in e.files() {
            let name = file.name();
            let upload_id = *next_upload_id.read();
            *next_upload_id.write() += 1;
            uploads.write().push(UploadState {
                id: upload_id,
                filename: name.clone(),
                progress: 0.0,
            });
            spawn(async move {
                let result = match file.read_bytes().await {
                    Ok(bytes) => {
                        #[cfg(target_arch = "wasm32")]
                        {
                            let n = name.clone();
                            api::upload_artifact(id, &n.clone(), bytes.to_vec(), move |p| {
                                for u in uploads.write().iter_mut() {
                                    if u.id == upload_id {
                                        u.progress = p;
                                    }
                                }
                            })
                            .await
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            let _ = bytes;
                            Ok(())
                        }
                    }
                    Err(e) => Err(api::ApiError::Network(format!("read failed: {e:?}"))),
                };
                uploads.write().retain(|u| u.id != upload_id);
                match result {
                    Ok(()) => {
                        toast_ok(format!("uploaded {name}"));
                        artifacts.restart();
                        *uploaded.write() += 1;
                    }
                    Err(e) => toast_error(format!("{name}: {e}")),
                }
            });
        }
    };
    let title = match &*module.read_unchecked() {
        Some(Ok(m)) => format!("{} {} — raptor", m.name, m.version),
        _ => format!("Module #{id} — raptor"),
    };

    rsx! {
        document::Title { "{title}" }
        match &*module.read_unchecked() {
            Some(Ok(m)) => rsx! {
                h1 { class: PAGE_TITLE, "{m.name} {m.version}" }
                div { class: "mb-4 space-y-1",
                    p { class: "text-sm text-fg-dim", "type {m.module_type}" }
                    SigningKey { module_id: id, refresh: uploaded() }
                }
            },
            Some(Err(e)) => rsx! { p { class: "text-err", "{e}" } },
            None => rsx! { p { class: "text-muted-foreground", "Loading…" } },
        }
        div { class: "mb-4 flex gap-2",
            if can_write {
                Button {
                    variant: ButtonVariant::Destructive,
                    onclick: move |_| confirm_delete.set(true),
                    "Delete module"
                }
            }
        }
        Card {
            h2 { class: "mb-2 font-semibold text-foreground", "Artifacts" }
            // A file input stretched over the dropzone: browsers natively accept
            // drag-and-drop onto <input type=file>, no JS drop handling needed.
            if can_write {
                label { class: "relative mb-4 block cursor-pointer rounded border-2 border-dashed border-border p-6 text-center text-sm text-muted-foreground hover:border-primary hover:text-foreground",
                    "Drop files here or click to browse"
                    input {
                        r#type: "file",
                        multiple: true,
                        class: "absolute inset-0 h-full w-full cursor-pointer opacity-0",
                        onchange: on_files,
                    }
                }
            }
            for u in uploads() {
                div { key: "{u.id}", class: "mb-2 text-sm",
                    span { class: "text-fg-dim", "{u.filename} " }
                    div { class: "mt-1 h-1.5 w-full rounded bg-accent",
                        div {
                            class: "h-1.5 rounded bg-primary transition-all",
                            style: "width: {u.progress * 100.0}%",
                        }
                    }
                }
            }
            match &*artifacts.read_unchecked() {
                Some(Ok(list)) if list.is_empty() => rsx! {
                    p { class: "text-sm text-muted-foreground", "No artifacts yet." }
                },
                Some(Ok(list)) => rsx! {
                    table { class: TABLE,
                        thead {
                            tr {
                                th { class: TH, "Filename" }
                                th { class: TH, "Size" }
                                th { class: TH, "SHA1" }
                                th { class: TH, "" }
                            }
                        }
                        tbody {
                            for a in list.clone() {
                                tr { key: "{a.id}",
                                    td { class: TD,
                                        a {
                                            class: "text-primary hover:underline",
                                            href: api::artifact_download_href(id, a.id),
                                            download: "{a.provided_filename}",
                                            "{a.provided_filename}"
                                        }
                                    }
                                    td { class: TD, "{a.size} B" }
                                    td { class: "{TD} font-mono text-xs", "{a.hashes.sha1}" }
                                    td { class: TD,
                                        if can_write {
                                            button {
                                                class: "text-xs text-err hover:underline",
                                                onclick: move |_| {
                                                    spawn(async move {
                                                        match api::delete_artifact(id, a.id).await {
                                                            Ok(()) => {
                                                                toast_ok("artifact deleted");
                                                                artifacts.restart();
                                                            }
                                                            Err(e) => toast_error(e.to_string()),
                                                        }
                                                    });
                                                },
                                                "Delete"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                Some(Err(e)) => rsx! { p { class: "text-sm text-err", "{e}" } },
                None => rsx! { p { class: "text-muted-foreground", "Loading…" } },
            }
        }
        // --- metadata panel (issue #35) ---
        Card { class: "mt-4",
            MetadataPanel { prefix: format!("/rest/v1/softwaremodules/{id}/metadata"), show_visible: true }
        }
        // --- end metadata panel ---
        ConfirmDialog {
            title: "Delete module".to_string(),
            message: "Delete this module and all its artifacts?".to_string(),
            open: confirm_delete,
            on_confirm: move |_| {
                spawn(async move {
                    match api::delete_module(id).await {
                        Ok(()) => {
                            toast_ok("module deleted");
                            nav.push(Route::modules());
                        }
                        Err(e) => toast_error(e.to_string()),
                    }
                });
            },
        }
    }
}

/// The signing-key hash recorded from the module's MCUboot image (#198);
/// renders nothing for a module without one. `refresh` changes re-fetch it.
#[component]
pub fn SigningKey(module_id: i64, #[props(default)] refresh: u64) -> Element {
    let key = use_resource(use_reactive!(|module_id, refresh| async move {
        let _ = refresh;
        api::module_keyhash(module_id).await
    }));
    match &*key.read_unchecked() {
        Some(Ok(Some(k))) => rsx! {
            span { class: "text-sm text-fg-dim",
                "signing key "
                span { class: "font-mono text-xs break-all", "{k}" }
            }
        },
        _ => rsx! {},
    }
}
