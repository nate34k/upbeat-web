//! Picard-style tag editor: select tracks on the left, edit the merged
//! metadata of the selection on the right, then save it to the files.

use std::collections::BTreeSet;

use common::{RenameFilesRequest, RenamePreview, ReleaseDetail, TagEditRequest, TagOp};
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::rctx;
use crate::api;
use crate::components::Icon;
use crate::ctx;

#[derive(Clone, PartialEq)]
enum Edit {
    Set(Vec<String>),
    Remove,
}

#[derive(Clone, PartialEq)]
struct Row {
    key: String,
    /// Same values across all selected tracks?
    common: Option<Vec<String>>,
    /// How many selected tracks have this tag.
    present: usize,
}

const COMMON_KEYS: [&str; 18] = [
    "TITLE", "ARTIST", "ALBUM", "ALBUMARTIST", "DATE", "ORIGINALDATE", "TRACKNUMBER", "TRACKTOTAL", "DISCNUMBER",
    "DISCTOTAL", "GENRE", "LABEL", "CATALOGNUMBER", "BARCODE", "ISRC", "COMPOSER", "COMMENT", "MUSICBRAINZ_ALBUMID",
];

fn rows_for(d: &ReleaseDetail, selected: &BTreeSet<String>) -> Vec<Row> {
    let tracks: Vec<_> = d.tracks.iter().filter(|t| selected.contains(&t.file_name)).collect();
    let mut keys: Vec<String> = Vec::new();
    for t in &tracks {
        for e in &t.tags {
            if !keys.contains(&e.key) {
                keys.push(e.key.clone());
            }
        }
    }
    // Picard-ish ordering: well-known tags first, then the rest alphabetically.
    keys.sort_by_key(|k| (COMMON_KEYS.iter().position(|c| c == k).unwrap_or(usize::MAX), k.clone()));
    keys.into_iter()
        .map(|key| {
            let vals: Vec<Option<Vec<String>>> =
                tracks.iter().map(|t| t.tags.iter().find(|e| e.key == key).map(|e| e.values.clone())).collect();
            let present = vals.iter().filter(|v| v.is_some()).count();
            let first = vals.first().cloned().flatten();
            let common = if vals.iter().all(|v| *v == vals[0]) { first } else { None };
            Row { key, common, present }
        })
        .collect()
}

#[component]
pub fn TagsTab() -> impl IntoView {
    let app = ctx();
    let rc = rctx();
    let selected = RwSignal::new(BTreeSet::<String>::new());
    let edits = RwSignal::new(Vec::<(String, Edit)>::new());
    let saving = RwSignal::new(false);
    let new_key = RwSignal::new(String::new());
    let new_val = RwSignal::new(String::new());
    let filter = RwSignal::new(String::new());

    // Select every track initially (and whenever the track list changes shape).
    Effect::new(move |prev: Option<Vec<String>>| {
        let names: Vec<String> = rc.with_detail(|d| d.tracks.iter().map(|t| t.file_name.clone()).collect()).unwrap_or_default();
        if prev.as_ref() != Some(&names) {
            selected.set(names.iter().cloned().collect());
        }
        names
    });

    let rows = Memo::new(move |_| {
        let sel = selected.get();
        rc.with_detail(|d| rows_for(d, &sel)).unwrap_or_default()
    });
    let track_count = move || rc.with_detail(|d| d.tracks.len()).unwrap_or(0);

    let set_edit = move |key: String, e: Option<Edit>| {
        edits.update(|list| {
            list.retain(|(k, _)| *k != key);
            if let Some(e) = e {
                list.push((key, e));
            }
        });
    };
    let edit_of = move |key: &str| edits.with(|l| l.iter().find(|(k, _)| k == key).map(|(_, e)| e.clone()));

    let save = move |_| {
        let ops: Vec<TagOp> = edits
            .get_untracked()
            .into_iter()
            .map(|(key, e)| match e {
                Edit::Set(values) => TagOp::Set { key, values },
                Edit::Remove => TagOp::Remove { key },
            })
            .collect();
        if ops.is_empty() {
            return;
        }
        let files: Vec<String> = selected.get_untracked().into_iter().collect();
        let id = rc.id.get_untracked();
        saving.set(true);
        spawn_local(async move {
            match api::post::<_, ReleaseDetail>(&format!("/api/releases/{id}/tags"), &TagEditRequest { files, ops }).await {
                Ok(d) => {
                    rc.detail.set(Some(Ok(d)));
                    edits.set(vec![]);
                    app.ok("Tags saved to files");
                }
                Err(e) => app.err(e),
            }
            saving.set(false);
        });
    };

    let remove_art = move |_| {
        let files: Vec<String> = selected.get_untracked().into_iter().collect();
        let id = rc.id.get_untracked();
        spawn_local(async move {
            match api::post::<_, ReleaseDetail>(&format!("/api/releases/{id}/tags"), &TagEditRequest { files, ops: vec![TagOp::RemovePictures] }).await {
                Ok(d) => {
                    rc.detail.set(Some(Ok(d)));
                    app.ok("Embedded artwork removed");
                }
                Err(e) => app.err(e),
            }
        });
    };

    let add_tag = move || {
        let k = new_key.get_untracked().trim().to_uppercase();
        if k.is_empty() {
            return;
        }
        let vals: Vec<String> = new_val.get_untracked().lines().map(|l| l.to_string()).filter(|l| !l.is_empty()).collect();
        set_edit(k, Some(Edit::Set(vals)));
        new_key.set(String::new());
        new_val.set(String::new());
    };

    view! {
        <div class="tag-editor">
            <section class="card track-pick">
                <div class="card-head">
                    <h2>"Tracks"</h2>
                    <div class="row gap">
                        <button class="link small" on:click=move |_| selected.set(rc.with_detail(|d| d.tracks.iter().map(|t| t.file_name.clone()).collect()).unwrap_or_default())>"All"</button>
                        <button class="link small" on:click=move |_| selected.set(BTreeSet::new())>"None"</button>
                    </div>
                </div>
                <div class="track-list">
                    {move || rc.with_detail(|d| d.tracks.iter().map(|t| {
                        let name = t.file_name.clone();
                        let n1 = name.clone();
                        let n2 = name.clone();
                        view! {
                            <label class="track-item" class:on=move || selected.with(|s| s.contains(&n1))>
                                <input type="checkbox"
                                    prop:checked=move || selected.with(|s| s.contains(&n2))
                                    on:change=move |ev| {
                                        let on = event_target_checked(&ev);
                                        let n = name.clone();
                                        selected.update(|s| { if on { s.insert(n); } else { s.remove(&n); } });
                                    } />
                                <span class="track-no">{t.track.map(|n| format!("{n:02}")).unwrap_or_else(|| "··".into())}</span>
                                <span class="grow truncate">
                                    <span class="truncate strong">{t.title.clone()}</span>
                                    <span class="muted small truncate mono">{t.file_name.clone()}</span>
                                </span>
                                {(!t.pictures.is_empty()).then(|| view! { <span title="Has embedded artwork" class="muted"><Icon name="image" size=14 /></span> })}
                            </label>
                        }
                    }).collect_view())}
                </div>
            </section>

            <section class="card tag-panel">
                <div class="card-head">
                    <div>
                        <h2>"Metadata"</h2>
                        <span class="muted small">{move || format!("Editing {} of {} track(s)", selected.with(|s| s.len()), track_count())}</span>
                    </div>
                    <div class="row gap">
                        <div class="search small-search">
                            <Icon name="search" size=14 />
                            <input placeholder="Filter tags" prop:value=move || filter.get() on:input=move |ev| filter.set(event_target_value(&ev)) />
                        </div>
                        <button class="btn ghost" on:click=remove_art title="Strip embedded pictures from the selected tracks"><Icon name="image" />"Remove artwork"</button>
                        <button class="btn ghost" disabled=move || edits.with(|e| e.is_empty()) on:click=move |_| edits.set(vec![])>"Revert"</button>
                        <button class="btn primary" disabled=move || edits.with(|e| e.is_empty()) || saving.get() || selected.with(|s| s.is_empty()) on:click=save>
                            <Icon name="save" />{move || format!("Save {} change(s)", edits.with(|e| e.len()))}
                        </button>
                    </div>
                </div>

                <Show when=move || selected.with(|s| !s.is_empty()) fallback=|| view! { <div class="empty small">"Select one or more tracks to edit their tags."</div> }>
                    <div class="tag-table">
                        <div class="tag-row head">
                            <span>"Tag"</span>
                            <span>"Value " <span class="muted small">"(one value per line)"</span></span>
                            <span></span>
                        </div>
                        {move || {
                            let f = filter.get().to_uppercase();
                            let total = selected.with(|s| s.len());
                            let mut list = rows.get();
                            // staged new keys that don't exist yet
                            for (k, e) in edits.get() {
                                if !list.iter().any(|r| r.key == k) && matches!(e, Edit::Set(_)) {
                                    list.push(Row { key: k, common: Some(vec![]), present: 0 });
                                }
                            }
                            list.into_iter()
                                .filter(|r| f.is_empty() || r.key.contains(&f))
                                .map(|r| {
                                    let key = r.key.clone();
                                    let staged = edit_of(&key);
                                    let removed = staged == Some(Edit::Remove);
                                    let changed = staged.is_some();
                                    let value_text = match &staged {
                                        Some(Edit::Set(v)) => v.join("\n"),
                                        _ => r.common.clone().map(|v| v.join("\n")).unwrap_or_default(),
                                    };
                                    let mixed = r.common.is_none() && !matches!(staged, Some(Edit::Set(_)));
                                    let partial = r.present > 0 && r.present < total;
                                    let rows_n = value_text.lines().count().clamp(1, 6);
                                    let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
                                    view! {
                                        <div class="tag-row" class:changed=changed class:removed=removed>
                                            <span class="tag-key mono" title=key.clone()>
                                                {key.clone()}
                                                {partial.then(|| view! { <span class="muted small">{format!(" ({}/{})", r.present, total)}</span> })}
                                            </span>
                                            <textarea class="input tag-val" rows=rows_n
                                                placeholder={if mixed { "<multiple values — type to overwrite all>" } else { "" }}
                                                prop:value={if mixed { String::new() } else { value_text }}
                                                disabled=removed
                                                on:change=move |ev| {
                                                    let v: Vec<String> = event_target_value(&ev).lines().map(|l| l.to_string()).filter(|l| !l.is_empty()).collect();
                                                    set_edit(k1.clone(), Some(Edit::Set(v)));
                                                } />
                                            <span class="row gap-s">
                                                {if changed {
                                                    view! { <button class="icon-btn" title="Undo" on:click=move |_| set_edit(k2.clone(), None)><Icon name="refresh" size=15 /></button> }.into_any()
                                                } else {
                                                    view! { <button class="icon-btn danger" title="Delete tag" on:click=move |_| set_edit(k3.clone(), Some(Edit::Remove))><Icon name="trash" size=15 /></button> }.into_any()
                                                }}
                                            </span>
                                        </div>
                                    }
                                })
                                .collect_view()
                        }}
                        <div class="tag-row add">
                            <input class="input mono" list="tag-keys" placeholder="NEW TAG" prop:value=move || new_key.get() on:input=move |ev| new_key.set(event_target_value(&ev)) />
                            <textarea class="input tag-val" rows=1 placeholder="value" prop:value=move || new_val.get() on:input=move |ev| new_val.set(event_target_value(&ev)) />
                            <button class="icon-btn" title="Add tag" on:click=move |_| add_tag()><Icon name="plus" size=16 /></button>
                        </div>
                        <datalist id="tag-keys">
                            {COMMON_KEYS.iter().map(|k| view! { <option value=*k /> }).collect_view()}
                        </datalist>
                    </div>
                </Show>
            </section>
        </div>
        <RenameFiles />
    }
}

#[component]
fn RenameFiles() -> impl IntoView {
    let app = ctx();
    let rc = rctx();
    let pattern = RwSignal::new("{disc_prefix}{track} - {title}".to_string());
    let preview = RwSignal::new(Vec::<RenamePreview>::new());

    let run = move |apply: bool| {
        let id = rc.id.get_untracked();
        let req = RenameFilesRequest { pattern: pattern.get_untracked(), apply };
        spawn_local(async move {
            match api::post::<_, Vec<RenamePreview>>(&format!("/api/releases/{id}/rename-files"), &req).await {
                Ok(p) => {
                    preview.set(p);
                    if apply {
                        app.ok("Files renamed");
                        rc.reload();
                    }
                }
                Err(e) => app.err(e),
            }
        });
    };

    view! {
        <section class="card">
            <div class="card-head">
                <div>
                    <h2>"Rename files from tags"</h2>
                    <span class="muted small">"Placeholders: {track} {disc} {disc_prefix} {title} {artist} {albumartist} {album} {year} or any {TAG}"</span>
                </div>
            </div>
            <div class="row gap">
                <input class="input grow mono" prop:value=move || pattern.get() on:input=move |ev| pattern.set(event_target_value(&ev)) />
                <button class="btn ghost" on:click=move |_| run(false)>"Preview"</button>
                <button class="btn" on:click=move |_| run(true)>"Rename"</button>
            </div>
            <Show when=move || !preview.with(|p| p.is_empty())>
                <table class="table compact mt">
                    <thead><tr><th>"Current"</th><th></th><th>"New"</th></tr></thead>
                    <tbody>
                        {move || preview.get().into_iter().map(|p| {
                            let same = p.from == p.to;
                            view! {
                                <tr class:muted=same>
                                    <td class="mono small">{p.from}</td>
                                    <td class="muted">"→"</td>
                                    <td class="mono small" class:strong=!same>{p.to}</td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
            </Show>
        </section>
    }
}
