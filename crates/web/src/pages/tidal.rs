//! Web terminal for the built-in tidal-dl-ng CLI.

use std::cell::RefCell;
use std::rc::Rc;

use common::{Job, TermIn, TermOut};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::prelude::*;

use crate::components::Icon;
use crate::{api, ctx};

const MAX_LINES: usize = 4000;

#[derive(Clone, Copy, PartialEq, Default)]
struct Style {
    fg: u8, // 0 = default, 1..=16 palette
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
}

#[derive(PartialEq)]
enum Mode {
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    Charset,
}

/// A tiny terminal emulator: enough of VT100/ANSI for rich progress bars.
struct Term {
    lines: Vec<Vec<(char, Style)>>,
    row: usize,
    col: usize,
    style: Style,
    mode: Mode,
    params: String,
}

impl Term {
    fn new() -> Term {
        Term { lines: vec![vec![]], row: 0, col: 0, style: Style::default(), mode: Mode::Normal, params: String::new() }
    }

    fn line(&mut self) -> &mut Vec<(char, Style)> {
        while self.lines.len() <= self.row {
            self.lines.push(vec![]);
        }
        &mut self.lines[self.row]
    }

    fn put(&mut self, c: char) {
        let (col, style) = (self.col, self.style);
        let line = self.line();
        while line.len() < col {
            line.push((' ', Style::default()));
        }
        if col < line.len() {
            line[col] = (c, style);
        } else {
            line.push((c, style));
        }
        self.col += 1;
    }

    fn newline(&mut self) {
        self.row += 1;
        self.col = 0;
        self.line();
        if self.lines.len() > MAX_LINES {
            let cut = self.lines.len() - MAX_LINES;
            self.lines.drain(..cut);
            self.row -= cut;
        }
    }

    fn sgr(&mut self) {
        let p: Vec<u32> = if self.params.is_empty() { vec![0] } else { self.params.split(';').map(|x| x.parse().unwrap_or(0)).collect() };
        let mut i = 0;
        while i < p.len() {
            match p[i] {
                0 => self.style = Style::default(),
                1 => self.style.bold = true,
                2 => self.style.dim = true,
                3 => self.style.italic = true,
                4 => self.style.underline = true,
                22 => {
                    self.style.bold = false;
                    self.style.dim = false
                }
                23 => self.style.italic = false,
                24 => self.style.underline = false,
                30..=37 => self.style.fg = (p[i] - 30 + 1) as u8,
                90..=97 => self.style.fg = (p[i] - 90 + 9) as u8,
                39 => self.style.fg = 0,
                38 => {
                    // 38;5;n or 38;2;r;g;b — map roughly onto the 16-colour palette
                    if p.get(i + 1) == Some(&5) {
                        let n = p.get(i + 2).copied().unwrap_or(7);
                        self.style.fg = if n < 16 { n as u8 + 1 } else { 8 };
                        i += 2;
                    } else if p.get(i + 1) == Some(&2) {
                        let (r, g, b) = (p.get(i + 2).copied().unwrap_or(0), p.get(i + 3).copied().unwrap_or(0), p.get(i + 4).copied().unwrap_or(0));
                        self.style.fg = if g > r && g > b { 3 } else if r > g && r > b { 2 } else if b > r { 5 } else { 8 };
                        i += 4;
                    }
                }
                40..=47 | 49 | 100..=107 => {}
                48 => {
                    i += if p.get(i + 1) == Some(&5) { 2 } else { 4 };
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn csi(&mut self, fin: char) {
        let params = self.params.trim_start_matches('?').to_string();
        let n = params.split(';').next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(1).max(1);
        match fin {
            'm' => self.sgr(),
            'A' => self.row = self.row.saturating_sub(n),
            'B' => {
                self.row += n;
                self.line();
            }
            'C' => self.col += n,
            'D' => self.col = self.col.saturating_sub(n),
            'G' => self.col = n - 1,
            'E' => {
                self.row += n;
                self.col = 0;
                self.line();
            }
            'F' => {
                self.row = self.row.saturating_sub(n);
                self.col = 0;
            }
            'K' => {
                let mode = params.parse::<u32>().unwrap_or(0);
                let col = self.col;
                let line = self.line();
                match mode {
                    0 => line.truncate(col),
                    1 => {
                        for c in line.iter_mut().take(col + 1) {
                            *c = (' ', Style::default());
                        }
                    }
                    _ => line.clear(),
                }
            }
            'J' => {
                let mode = params.parse::<u32>().unwrap_or(0);
                if mode >= 2 {
                    self.lines = vec![vec![]];
                    self.row = 0;
                    self.col = 0;
                } else if mode == 0 {
                    let col = self.col;
                    self.line().truncate(col);
                    self.lines.truncate(self.row + 1);
                }
            }
            'H' | 'f' => {
                // Absolute positioning: treat relative to the last 40 lines.
                let mut it = params.split(';');
                let r = it.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(1).max(1);
                let c = it.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(1).max(1);
                let top = self.lines.len().saturating_sub(40);
                self.row = top + r - 1;
                self.col = c - 1;
                self.line();
            }
            _ => {}
        }
    }

    fn feed(&mut self, s: &str) {
        for c in s.chars() {
            match self.mode {
                Mode::Normal => match c {
                    '\x1b' => self.mode = Mode::Esc,
                    '\n' => self.newline(),
                    '\r' => self.col = 0,
                    '\x08' => self.col = self.col.saturating_sub(1),
                    '\t' => {
                        let next = (self.col / 8 + 1) * 8;
                        while self.col < next {
                            self.put(' ');
                        }
                    }
                    '\x07' => {}
                    c if (c as u32) < 0x20 => {}
                    c => self.put(c),
                },
                Mode::Esc => match c {
                    '[' => {
                        self.params.clear();
                        self.mode = Mode::Csi;
                    }
                    ']' => self.mode = Mode::Osc,
                    '(' | ')' => self.mode = Mode::Charset,
                    _ => self.mode = Mode::Normal,
                },
                Mode::Charset => self.mode = Mode::Normal,
                Mode::Csi => {
                    if c.is_ascii_digit() || c == ';' || c == '?' || c == '>' || c == '=' {
                        self.params.push(c);
                    } else if ('@'..='~').contains(&c) {
                        self.csi(c);
                        self.mode = Mode::Normal;
                    }
                }
                Mode::Osc => match c {
                    '\x07' => self.mode = Mode::Normal,
                    '\x1b' => self.mode = Mode::OscEsc,
                    _ => {}
                },
                Mode::OscEsc => self.mode = Mode::Normal,
            }
        }
    }

    fn html(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            let mut cur: Option<Style> = None;
            for (c, st) in line {
                if cur != Some(*st) {
                    if cur.is_some() {
                        out.push_str("</span>");
                    }
                    let mut cls = format!("c{}", st.fg);
                    if st.bold {
                        cls.push_str(" b");
                    }
                    if st.dim {
                        cls.push_str(" d");
                    }
                    if st.italic {
                        cls.push_str(" i");
                    }
                    if st.underline {
                        cls.push_str(" u");
                    }
                    out.push_str(&format!("<span class=\"{cls}\">"));
                    cur = Some(*st);
                }
                match c {
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '&' => out.push_str("&amp;"),
                    c => out.push(*c),
                }
            }
            if cur.is_some() {
                out.push_str("</span>");
            }
            out.push('\n');
        }
        out
    }
}

fn ws_url() -> String {
    let loc = web_sys::window().unwrap().location();
    let proto = if loc.protocol().unwrap_or_default() == "https:" { "wss" } else { "ws" };
    format!("{proto}://{}/api/tidal/ws", loc.host().unwrap_or_default())
}

#[component]
pub fn Tidal() -> impl IntoView {
    let app = ctx();
    let term = Rc::new(RefCell::new(Term::new()));
    let html = RwSignal::new(String::new());
    let running = RwSignal::new(false);
    let installed = RwSignal::new(true);
    let command = RwSignal::new(None::<String>);
    let connected = RwSignal::new(false);
    let input = RwSignal::new(String::new());
    let url = RwSignal::new(String::new());
    let history: RwSignal<Vec<String>> = RwSignal::new(
        crate::pages::release_storage_get("upbeat:tidal:history").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
    );
    let hist_pos = RwSignal::new(None::<usize>);
    let socket: StoredValue<Option<web_sys::WebSocket>, LocalStorage> = StoredValue::new_local(None);
    let alive = StoredValue::new(true);
    let screen_ref = NodeRef::<leptos::html::Pre>::new();

    let scroll = move || {
        if let Some(el) = screen_ref.get_untracked() {
            el.set_scroll_top(el.scroll_height());
        }
    };

    // --- WebSocket with auto-reconnect ---
    let connect: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    {
        let term = term.clone();
        let connect2 = connect.clone();
        *connect.borrow_mut() = Some(Rc::new(move || {
            let Ok(ws) = web_sys::WebSocket::new(&ws_url()) else { return };
            let t = term.clone();
            let onmsg = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
                let Some(text) = ev.data().as_string() else { return };
                let Ok(msg) = serde_json::from_str::<TermOut>(&text) else { return };
                match msg {
                    TermOut::Output { data } => {
                        t.borrow_mut().feed(&data);
                        html.set(t.borrow().html());
                        request_animation_frame(scroll);
                    }
                    TermOut::State { running: r, command: c, installed: i } => {
                        running.set(r);
                        command.set(c);
                        installed.set(i);
                    }
                    TermOut::Started { command: c, .. } => {
                        running.set(true);
                        command.set(Some(c));
                    }
                    TermOut::Exit { code } => {
                        running.set(false);
                        command.set(None);
                        if code == 0 {
                            app.releases_rev.update(|n| *n += 1);
                        }
                    }
                    TermOut::Cleared => {
                        *t.borrow_mut() = Term::new();
                        html.set(String::new());
                    }
                }
            });
            ws.set_onmessage(Some(onmsg.as_ref().unchecked_ref()));
            onmsg.forget();
            let t = term.clone();
            let onopen = Closure::<dyn FnMut()>::new(move || {
                // the server replays the scrollback on connect
                *t.borrow_mut() = Term::new();
                connected.set(true);
            });
            ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));
            onopen.forget();
            let again = connect2.clone();
            let onclose = Closure::<dyn FnMut()>::new(move || {
                connected.set(false);
                if alive.try_get_value().unwrap_or(false) {
                    let again = again.clone();
                    gloo_timers::callback::Timeout::new(2000, move || {
                        if let Some(f) = again.borrow().clone() {
                            f()
                        }
                    })
                    .forget();
                }
            });
            ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));
            onclose.forget();
            socket.set_value(Some(ws));
        }));
    }
    if let Some(f) = connect.borrow().clone() {
        f();
    }
    on_cleanup(move || {
        alive.set_value(false);
        socket.with_value(|s| {
            if let Some(ws) = s {
                let _ = ws.close();
            }
        });
    });

    let send = move |m: TermIn| {
        socket.with_value(|s| {
            if let Some(ws) = s {
                let _ = ws.send_with_str(&serde_json::to_string(&m).unwrap());
            }
        });
    };

    let run = move |args: String| {
        let args = args.trim().to_string();
        if args.is_empty() {
            return;
        }
        history.update(|h| {
            h.retain(|x| *x != args);
            h.push(args.clone());
            if h.len() > 50 {
                h.remove(0);
            }
            crate::pages::release_storage_set("upbeat:tidal:history", &serde_json::to_string(h).unwrap_or_default());
        });
        hist_pos.set(None);
        send(TermIn::Run { args });
    };

    let submit = move || {
        let v = input.get_untracked();
        input.set(String::new());
        if running.get_untracked() {
            send(TermIn::Input { data: format!("{v}\r") });
        } else {
            run(v);
        }
    };

    let on_key = move |ev: web_sys::KeyboardEvent| {
        match ev.key().as_str() {
            "Enter" => {
                ev.prevent_default();
                submit();
            }
            "ArrowUp" if !running.get_untracked() => {
                ev.prevent_default();
                let h = history.get_untracked();
                if h.is_empty() {
                    return;
                }
                let pos = hist_pos.get_untracked().map(|p| p.saturating_sub(1)).unwrap_or(h.len() - 1);
                hist_pos.set(Some(pos));
                input.set(h[pos].clone());
            }
            "ArrowDown" if !running.get_untracked() => {
                ev.prevent_default();
                let h = history.get_untracked();
                match hist_pos.get_untracked() {
                    Some(p) if p + 1 < h.len() => {
                        hist_pos.set(Some(p + 1));
                        input.set(h[p + 1].clone());
                    }
                    _ => {
                        hist_pos.set(None);
                        input.set(String::new());
                    }
                }
            }
            "c" if ev.ctrl_key() && running.get_untracked() => {
                ev.prevent_default();
                send(TermIn::Input { data: "\x03".into() });
            }
            _ => {}
        }
    };

    let install = move |_| {
        spawn_local(async move {
            match api::post::<_, Job>("/api/tidal/install", &serde_json::json!({})).await {
                Ok(j) => {
                    app.upsert_job(j.clone());
                    app.ok(format!("Installing tidal-dl-ng — follow job #{}", j.id));
                }
                Err(e) => app.err(e),
            }
        });
    };

    let quick = move |label: &'static str, args: &'static str| {
        view! { <button class="chip-btn" disabled=move || running.get() on:click=move |_| run(args.to_string())>{label}</button> }
    };

    view! {
        <div class="page tidal-page">
            <header class="page-head">
                <div>
                    <h1>"tidal-dl-ng"</h1>
                    <p class="muted">"The tidal-dl-ng CLI, running inside the container. Finished downloads show up in the library."</p>
                </div>
                <div class="row gap">
                    <span class=move || if connected.get() { "dot ok" } else { "dot bad" }></span>
                    <span class="muted small">{move || if connected.get() { "connected" } else { "connecting…" }}</span>
                </div>
            </header>

            <Show when=move || !installed.get()>
                <section class="card warn-card">
                    <div class="row gap">
                        <Icon name="alert" />
                        <div class="grow">
                            <div class="strong">"tidal-dl-ng is not installed"</div>
                            <div class="muted small">"It was removed from PyPI, so the package spec is configurable in Settings (git URL, wheel or mirror). It installs into a persistent virtualenv in the data volume."</div>
                        </div>
                        <a class="btn ghost" href="/settings">"Settings"</a>
                        <button class="btn primary" on:click=install><Icon name="download" />"Install"</button>
                    </div>
                </section>
            </Show>

            <section class="card">
                <div class="row gap wrap">
                    <div class="search grow">
                        <Icon name="music" />
                        <input placeholder="Paste a TIDAL track / album / playlist / artist URL…" prop:value=move || url.get()
                            on:input=move |ev| url.set(event_target_value(&ev))
                            on:keydown=move |ev| if ev.key() == "Enter" { let u = url.get_untracked(); if !u.trim().is_empty() { run(format!("dl {}", shell_quote(u.trim()))); url.set(String::new()); } } />
                    </div>
                    <button class="btn primary" disabled=move || running.get() || url.with(|u| u.trim().is_empty())
                        on:click=move |_| { let u = url.get_untracked(); run(format!("dl {}", shell_quote(u.trim()))); url.set(String::new()); }>
                        <Icon name="download" />"Download"
                    </button>
                </div>
                <div class="row gap wrap mt">
                    {quick("Login", "login")}
                    {quick("Logout", "logout")}
                    {quick("Show config", "cfg")}
                    {quick("Favourite albums", "dl_fav albums")}
                    {quick("Favourite tracks", "dl_fav tracks")}
                    {quick("Help", "--help")}
                    <button class="chip-btn" disabled=move || running.get() on:click=move |_| {
                        let dir = app.settings.get_untracked().map(|s| s.tidal_download_dir).unwrap_or_default();
                        run(format!("cfg download_base_path {}", shell_quote(&dir)));
                    }>"Set download folder → inbox"</button>
                </div>
            </section>

            <section class="terminal">
                <div class="term-bar">
                    <span class="term-dots"><i></i><i></i><i></i></span>
                    <span class="mono small grow truncate">{move || command.get().unwrap_or_else(|| "idle — type a tidal-dl-ng command".into())}</span>
                    <Show when=move || running.get()>
                        <button class="chip-btn" on:click=move |_| send(TermIn::Input { data: "\x03".into() })>"Ctrl-C"</button>
                        <button class="chip-btn danger" on:click=move |_| send(TermIn::Kill)>"Kill"</button>
                    </Show>
                    <button class="chip-btn" on:click=move |_| send(TermIn::Clear)>"Clear"</button>
                </div>
                <pre class="term-screen" node_ref=screen_ref inner_html=move || html.get()></pre>
                <div class="term-input">
                    <span class="prompt mono">{move || if running.get() { "›" } else { "tidal-dl-ng $" }}</span>
                    <input class="mono" spellcheck="false" autocomplete="off"
                        placeholder=move || if running.get() { "send input to the running command (Enter)" } else { "dl <url> · login · cfg · dl_fav albums · --help" }
                        prop:value=move || input.get()
                        on:input=move |ev| input.set(event_target_value(&ev))
                        on:keydown=on_key />
                </div>
            </section>
        </div>
    }
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=?&%+@,".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
