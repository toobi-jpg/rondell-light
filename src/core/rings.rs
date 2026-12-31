// Rules → rings, and a ring's items as the overlay draws them. rule_ring runs on the copy's worker (a `jev` rule makes an HTTP call); the rest builds the "ring"
// command App::command takes, on the UI thread.
use std::collections::HashSet;

use serde_json::{json, Value};
use windows::{
    core::w,
    Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
};

use super::{bookmarks, clipboard, engine, jev, pattern, provider, route, send, CancelToken, CoreMsg, Press};
use crate::{paths, pure};

// A ring that opens: an off one (is_off) never does by any route, so every opener finds it as gone
pub fn find_ring<'a>(settings: &'a Value, id: &str) -> Option<&'a Value> {
    any_ring(settings, id).filter(|r| !is_off(r))
}

fn any_ring<'a>(settings: &'a Value, id: &str) -> Option<&'a Value> {
    if id.is_empty() {
        return None;
    }
    settings["rings"].as_array()?.iter().find(|r| r["id"] == id)
}

// A ring turned off ("off": true; missing or anything else = on): no rule, key, gesture or folder opens it
pub fn is_off(ring: &Value) -> bool {
    ring.get("off") == Some(&Value::Bool(true))
}

// Whether the shared (global) keys and gesture may open the ring when its rules match ("shared": false = no; missing = yes)
pub fn shares(ring: &Value) -> bool {
    ring.get("shared") != Some(&Value::Bool(false))
}

// Whether the ring with this id is there but off (a gone one isn't)
pub fn ring_off(settings: &Value, id: &str) -> bool {
    any_ring(settings, id).is_some_and(is_off)
}

// A setting read as text: strings as they are, numbers as written
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "1" } else { "0" }.into()),
        _ => None,
    }
}

// Whether app (lowercase exe, "" = unknown) is one of a rule's or pill's apps: names compared without case, ".exe"
// added to a name without it. No list, or one with only blanks, = any app; an unknown app is in no named list.
pub fn app_in(apps: &Value, app: &str) -> bool {
    let Some(list) = apps.as_array() else { return true };
    let mut named = false;
    for name in list.iter().filter_map(text) {
        let mut name = name.trim().to_lowercase();
        if name.is_empty() {
            continue;
        }
        named = true;
        if !name.ends_with(".exe") {
            name.push_str(".exe");
        }
        if name == app {
            return true;
        }
    }
    !named
}

// Whether a rule's sites hold the press's site (pure::site_in: it or under one). No list, or an empty one, = any site; an
// unknown site ("") is in no named list
fn sites_ok(sites: &Value, site: &str) -> bool {
    let Some(list) = sites.as_array().filter(|l| !l.is_empty()) else { return true };
    pure::site_in(list.iter().filter_map(Value::as_str), site)
}

// Whether a "not in" list (rings' notApps, excludedApps) names an app
pub fn names_apps(apps: &Value) -> bool {
    apps.as_array().is_some_and(|l| l.iter().filter_map(text).any(|n| !n.trim().is_empty()))
}

// Whether app is in a "not in" list: as app_in, but no list, or one with only blanks, holds none
pub fn app_out(apps: &Value, app: &str) -> bool {
    names_apps(apps) && app_in(apps, app)
}

// Rondell stays out of the app: it's one of excludedApps, or of the ring's notApps (a ring's own key or gesture)
pub fn stays_out(settings: &Value, ring: Option<&str>, app: &str) -> bool {
    app_out(&settings["excludedApps"], app) || ring.and_then(|r| find_ring(settings, r)).is_some_and(|r| app_out(&r["notApps"], app))
}

// A ring's own rules that can match (the rules naming it), in file order. One that never can is left out: words or a
// pattern not typed yet (a new ring's first rule), an empty Jev question, an unknown `when` (rings.js canMatch)
fn rules_of<'a>(settings: &'a Value, ring: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
    settings["rules"].as_array().into_iter().flatten().filter(move |r| r["ring"].as_str() == Some(ring) && can_match(r))
}

fn can_match(rule: &Value) -> bool {
    let filled = |k: &str| rule[k].as_str().is_some_and(|s| !s.is_empty());
    match rule["when"].as_str().unwrap_or("") {
        "any" | "nothing" | "text" | "files" | "kind" => true,
        "contains" => rule["values"].as_array().into_iter().flatten().filter_map(text).any(|v| !v.is_empty()),
        "regex" => filled("pattern"),
        "jev" => filled("question"),
        _ => false,
    }
}

// Whether a rule that can match names the ring: then its own key or gesture opens it only where one does (own_ring)
pub fn has_rules(settings: &Value, ring: &str) -> bool {
    rules_of(settings, ring).next().is_some()
}

// The apps a ring's own key or gesture can open it in, known before the copy: its rules' `apps` lists when every rule
// names some (else None: a rule matches in any app). Elsewhere none of its rules can match (own_ring), so the key passes
pub fn own_apps(settings: &Value, ring: &str) -> Option<Vec<Value>> {
    let lists: Vec<Value> = rules_of(settings, ring).map(|r| r["apps"].clone()).collect();
    (!lists.is_empty() && lists.iter().all(names_apps)).then_some(lists)
}

// Whether two rings' own keys can't both apply in any app: both have own_apps and no app is in both (one key may then be
// both rings', the app in front picking: hook build, trigger_hit; rings.js appsApart)
pub fn apps_apart(settings: &Value, a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (own_apps(settings, a), own_apps(settings, b)) else { return false };
    let names = |l: &Value| -> Vec<String> {
        l.as_array()
            .into_iter()
            .flatten()
            .filter_map(text)
            .map(|n| n.trim().to_lowercase())
            .filter(|n| !n.is_empty())
            .map(|n| if n.ends_with(".exe") { n } else { n + ".exe" })
            .collect()
    };
    !a.iter().flat_map(names).any(|n| b.iter().any(|l| app_in(l, &n)))
}

// A ring's own key or gesture does nothing in this app: none of its rules' apps (own_apps)
pub fn own_out(settings: &Value, ring: &str, app: &str) -> bool {
    own_apps(settings, ring).is_some_and(|l| !l.iter().any(|a| app_in(a, app)))
}

// The ring a ring's own key or gesture opens for the press: one with rules only where one of its own rules matches,
// checked as rule_ring checks them (whatever its Shared keys); one without rules anywhere; a gone or off one never
pub fn own_ring(settings: &Value, ring: &str, press: &Press) -> (Option<String>, bool) {
    if find_ring(settings, ring).is_none() {
        return (None, false);
    }
    if !has_rules(settings, ring) {
        return (Some(ring.to_string()), false);
    }
    pick_ring(settings, press, Some(ring))
}

// A rule's or pill's `at` and `under` against where the press began (absent or null = anywhere, over anything; a
// malformed one fails). Only comparisons: the press read the cursor, its monitor and what was under it (N25)
fn cursor_in(cfg: &Value, press: &Press) -> bool {
    at_in(&cfg["at"], press) && under_in(&cfg["under"], press)
}

fn at_in(at: &Value, press: &Press) -> bool {
    if at.is_null() {
        return true;
    }
    let name = move |k: &str| at[k].as_str().unwrap_or("");
    let rect = || {
        let r: Vec<f64> = at["rect"].as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
        <[f64; 4]>::try_from(r).ok()
    };
    let at = match name("area") {
        "corner" => pure::At::corner(name("corner")),
        "edge" => pure::At::edge(name("edge")),
        "monitor" => Some(pure::At::Monitor(name("monitor"))),
        "region" => rect().map(|r| pure::At::Region(name("monitor"), r)),
        _ => None,
    };
    at.is_some_and(|at| pure::at_holds(&at, press.cursor, press.monitor.as_ref()))
}

fn under_in(under: &Value, press: &Press) -> bool {
    if under.is_null() {
        return true;
    }
    let u = &press.under;
    match under["what"].as_str() {
        Some("taskbar") => u.taskbar,
        Some("desktop") => u.desktop,
        Some("titlebar") => u.titlebar,
        // an app's windows: the taskbar and desktop (explorer.exe's) are their own `what`
        Some("app") => !u.taskbar && !u.desktop && under["apps"].is_array() && app_in(&under["apps"], &u.app),
        _ => false,
    }
}

// Whether a rule or pill is for a title bar: only then does a press ask the window under the cursor (capture.rs
// under_cursor, up to 50 ms before the copy is read)
pub fn titlebar_used(settings: &Value) -> bool {
    let titlebar = |v: &Value| v["under"]["what"] == "titlebar";
    let mut pills = settings["rings"].as_array().into_iter().flatten().flat_map(|r| r["pills"].as_array().into_iter().flatten());
    settings["rules"].as_array().into_iter().flatten().any(titlebar) || pills.any(titlebar)
}

// Whether a rule or a condition is for sites: only then does a press read a browser's address bar (core/site.rs). A
// rule's `sites`, a pill's showIf on the site, or an If on it (its conds, its lanes), in a ring's or a keyed library pill
pub fn site_used(settings: &Value) -> bool {
    let on_site = |c: &Value| c["source"] == "site";
    let if_site = |st: &Value| st["type"] == "if" && (on_site(st) || st["conds"].as_array().is_some_and(|l| l.iter().any(on_site)));
    let mut pills = settings["rings"].as_array().into_iter().flatten().flat_map(|r| r["pills"].as_array().into_iter().flatten()).chain(keyed_library(settings));
    settings["rules"].as_array().into_iter().flatten().any(|r| r["sites"].as_array().is_some_and(|l| !l.is_empty()))
        || pills.any(|p| on_site(&p["showIf"]) || engine::pill_steps(p).into_iter().any(if_site))
}

// Whether every copied file is of a files rule's `types` (extensions: "pdf", ".PDF" and "*.pdf" alike). No list, or
// one with only blanks, = any file or folder; a folder is of no named type, so a copy with one falls through.
fn types_in(types: &Value, press: &Press) -> bool {
    let named: Vec<String> = types
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(text)
        .map(|t| t.trim().trim_start_matches(['*', '.']).to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    named.is_empty()
        || press.folders.is_empty() && press.files.iter().all(|f| f.extension().is_some_and(|e| named.contains(&e.to_string_lossy().to_lowercase())))
}

// Case-insensitive for every script, not ASCII only
fn contains_fold(text: &str, value: &str) -> bool {
    text.to_lowercase().contains(&value.to_lowercase())
}

// The ring of the first rule that matches the press: its selection ("" = nothing selected), copied files and app.
// (ring id, whether a jev rule asked Jev or its model). A rule whose ring is gone or off (no kind guess or model asked),
// or whose regex doesn't compile, is skipped, as is one whose ring is not in the app (its notApps), left out of the
// shared keys (shares: only they pick by rules), whose `at` / `under` the press doesn't meet or whose `sites` don't hold
// its site. "kind" rules share one guess of what the selection is (route).
pub fn rule_ring(settings: &Value, press: &Press) -> (Option<String>, bool) {
    pick_ring(settings, press, None)
}

// rule_ring, or with `only` that ring's own rules alone (own_ring: its Shared keys don't matter)
fn pick_ring(settings: &Value, press: &Press, only: Option<&str>) -> (Option<String>, bool) {
    let mut asked_jev = false;
    let mut kind = None;
    let selection = press.selection.as_str();
    for rule in settings["rules"].as_array().into_iter().flatten() {
        let when = rule["when"].as_str().unwrap_or("");
        let ring = rule["ring"].as_str().unwrap_or("");
        if only.is_some_and(|o| o != ring)
            || when != "any" && (when == "nothing") != selection.is_empty()
            || !app_in(&rule["apps"], &press.app)
            || !sites_ok(&rule["sites"], &press.site)
            || !cursor_in(rule, press)
            || find_ring(settings, ring).is_some_and(|r| app_out(&r["notApps"], &press.app) || only.is_none() && !shares(r))
        {
            continue;
        }
        let matched = match when {
            "any" | "nothing" | "text" => true,
            "files" => !(press.files.is_empty() && press.folders.is_empty()) && types_in(&rule["types"], press),
            "contains" => rule["values"].as_array().into_iter().flatten().filter_map(text).any(|v| !v.is_empty() && contains_fold(selection, &v)),
            // the selection's start with PCRE's tight limits (N25); a search PCRE gives up on doesn't match
            "regex" => rule["pattern"].as_str().is_some_and(|p| {
                !p.is_empty()
                    && pattern::compile_tight(p).is_ok_and(|re| re.is_match(pure::cut_chars(selection, route::RULE_CHARS).as_bytes()).unwrap_or(false))
            }),
            "kind" => find_ring(settings, ring).is_some() && route::rule_matches(rule, selection, settings, &mut kind),
            "jev" if rule["question"].as_str().is_some_and(|q| !q.is_empty()) && find_ring(settings, ring).is_some() => {
                asked_jev = true;
                send(CoreMsg::Hud { text: "Jev...".into(), ms: 1100 });
                match jev::rule_matches(rule, press, settings, &CancelToken::new()) {
                    Ok(m) => {
                        send(CoreMsg::Hud { text: String::new(), ms: 0 });
                        m
                    }
                    // e.g. no key: the rule doesn't match, the next one is checked (one naming a model: only Jev answers)
                    Err(e) => {
                        let e: String = e.chars().take(60).collect();
                        let text = if rule["model"].as_str().is_some_and(|m| !m.is_empty()) { e } else { format!("Jev: {e}") };
                        send(CoreMsg::Hud { text, ms: 3000 });
                        false
                    }
                }
            }
            _ => false,
        };
        if matched && find_ring(settings, ring).is_some() {
            return (Some(ring.to_string()), asked_jev);
        }
    }
    (None, asked_jev)
}

// The pill a quick tap runs (the ring's `tap`, default "ring" = none: the ring stays open). A prompt pill doesn't: its
// bar grows out of a ring pill, so the ring stays open instead; nor does a folder pill (its sub ring would replace the
// ring the tap leaves open).
pub fn tap_pill(settings: &Value, ring: &Value) -> Option<Value> {
    let id = ring.get("tap").map_or(Some("ring".to_string()), text).unwrap_or_default();
    engine::find_pill(settings, &id).filter(|p| p["input"].as_str() != Some("prompt") && folder_of(p).is_empty())
}

fn step_is(step: &Value, types: &[&str]) -> bool {
    step["type"].as_str().is_some_and(|t| types.contains(&t))
}

// An AI step that writes (an ai step without questions, the chat panel's too: Ask AI with a decision model decides)
fn writes(step: &Value) -> bool {
    step_is(step, &["ai"]) && engine::text::questions(step).is_none()
}

pub fn model_preset<'a>(settings: &'a Value, id: &Value) -> Option<&'a Value> {
    let id = text(id).unwrap_or_default();
    settings["models"].as_array()?.iter().find(|m| text(&m["id"]).unwrap_or_default() == id)
}

// The logo for a model's name (src/icons.rs has the logos); "" = none. A router's id names the model last
// ("anthropic/claude-sonnet-5.5").
pub fn model_icon(model: &str) -> &'static str {
    let m = model.rsplit('/').next().unwrap_or(model).to_ascii_lowercase();
    let mut o = m.chars();
    if m.starts_with("claude") {
        "claude"
    } else if m.starts_with("gemini") {
        "gemini"
    } else if m.starts_with("gpt") || m.starts_with("chatgpt") || (o.next() == Some('o') && o.next().is_some_and(|c| c.is_ascii_digit())) {
        "openai"
    } else {
        ""
    }
}

pub(crate) fn is_hex_color(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()))
}

// claude / gemini / openai / local (a local or built-in model): the provider of the pill's first AI step that writes; else
// the first Ask AI step that decides: one that still names another model is that model's, the rest jev; none: no AI
// (settings/state.js pillFamily does the same)
pub fn pill_family(settings: &Value, pill: &Value) -> &'static str {
    let steps = engine::pill_steps(pill);
    let family = |model: &Value| {
        let Some(preset) = model_preset(settings, model) else { return "none" };
        match preset["provider"].as_str() {
            Some("anthropic") => "claude",
            Some("google") => "gemini",
            Some("openai") => "openai",
            Some("local" | "builtin") => "local",
            Some("typesafe") => "jev",
            _ => match model_icon(preset["model"].as_str().unwrap_or("")) {
                "" => "none",
                icon => icon,
            },
        }
    };
    if let Some(step) = steps.iter().find(|s| writes(s)) {
        return family(&step["model"]);
    }
    match steps.iter().find(|s| engine::text::questions(s).is_some()) {
        Some(s) if text(&s["model"]).is_some_and(|m| !m.is_empty() && m != "jev") => family(&s["model"]),
        Some(_) => "jev",
        None => "none",
    }
}

// A pill's hover colour: its own, else the hoverColor of the theme it wears (its named look's, else the settings theme's;
// a look without one is Auto), else its AI family's from pillColors (settings/state.js pillColor does the same)
pub fn pill_color(settings: &Value, pill: &Value) -> String {
    if is_hex_color(&pill["color"]) {
        return pill["color"].as_str().unwrap_or_default().to_string();
    }
    let ring = pill["id"].as_str().and_then(|id| ring_of_pill(settings, id)).unwrap_or(&Value::Null);
    // (RustyFiles' look has none)
    let global = if crate::look::current().is_some() { &Value::Null } else { &settings["theme"] };
    let hover = &look_theme(settings, ring, Some(pill)).unwrap_or(global)["hoverColor"];
    if is_hex_color(hover) {
        return hover.as_str().unwrap_or_default().to_string();
    }
    let family = pill_family(settings, pill);
    let own = &settings["pillColors"][family];
    let color = match family {
        _ if is_hex_color(own) => own.as_str().unwrap_or_default(),
        "claude" => "#d97757",
        "gemini" => "#4285f4",
        "openai" | "jev" => "#ffffff",
        "local" => "#9bd8a9",
        _ => "#eeeae3",
    };
    crate::look::current().and_then(|l| l.hover_color(family, color)).unwrap_or_else(|| color.to_string())
}

// "auto" icons: a step's icon when the pill has no AI step. settings/pills.js AUTO_ICONS must agree
// (tests/settings-ring.test.js reads both).
const AUTO_ICONS: &[(&str, &str)] = &[
    ("open", "globe"),
    ("run", "app-window"),
    ("keys", "key-command"),
    ("append", "page-plus"),
    ("copy", "copy"),
    ("paste", "paste-clipboard"),
    ("notify", "bell"),
    ("stop", "square"),
    ("files", "page-search"),
    ("jev", "typesafe"),
    ("find", "typesafe"),
    ("ring", "color-wheel"),
    ("actions", "square-cursor"),
    ("screenshot", "frame-simple"),
    ("box", "square-dashed"),
    ("click", "cursor-pointer"),
    ("panel", "layout-right"),
    ("transform", "type"),
    ("set", "code-brackets"),
    ("window", "app-window"),
    ("ask", "help-circle"),
    ("readfile", "page"),
    ("system", "computer"),
    ("readtext", "text-magnifying-glass"),
    ("pickcolor", "color-picker"),
    ("savefile", "floppy-disk"),
    ("rename", "edit-pencil"),
    ("convert", "media-image"),
    ("note", "notes"),
    ("api", "data-transfer-both"),
    ("bookmarks", "bookmark"),
    ("clipboard", "paste-clipboard"),
];
const MEDIA_ICONS: &[(&str, &str)] = &[
    ("playpause", "play"),
    ("next", "skip-next"),
    ("previous", "skip-prev"),
    ("volup", "sound-high"),
    ("voldown", "sound-low"),
    ("mute", "sound-off"),
    ("volume", "sound-high"),
    ("mic", "microphone-mute"),
    ("output", "headset"),
];
// A System step's Wi-Fi or Bluetooth: by its radio (missing = Wi-Fi); the other System actions wear computer
const RADIO_ICONS: &[(&str, &str)] = &[("wifi", "wifi"), ("bluetooth", "bluetooth")];
// A local model's pill: a server on this computer; a built-in model's: one that comes with Rondell (settings/pills.js
// LOCAL_ICON, BUILTIN_ICON, ANTIGRAVITY_ICON)
const LOCAL_ICON: &str = "server";
const BUILTIN_ICON: &str = "box";
const ANTIGRAVITY_ICON: &str = "terminal";

// The icon a pill shows: its own (a logo, a library icon, "file:<name>.png", "" = none), or for "auto" the first writing AI
// step's model icon, else the icon of the first step that has one (an Ask AI step that decides: Jev's, the only model that
// answers questions)
pub fn pill_icon(settings: &Value, pill: &Value) -> String {
    match pill.get("icon") {
        None => {}
        Some(Value::String(s)) if s == "auto" => {}
        // a folder pill the Ring card gave the old ring icon wears today's (the page's normPill loads it as auto)
        Some(Value::String(s)) if s == "three-points-circle" && pill["steps"].as_array().is_some_and(|a| a.len() == 1 && a[0]["type"] == "ring") => {}
        Some(Value::String(s)) => return s.clone(),
        Some(_) => return String::new(),
    }
    let steps = engine::pill_steps(pill);
    if let Some(step) = steps.iter().find(|s| writes(s)) {
        return preset_icon(settings, &step["model"]);
    }
    for step in steps {
        let decides = engine::text::questions(step).is_some();
        let kind = if decides { "jev" } else { step["type"].as_str().unwrap_or("") };
        if kind == "media" {
            if let Some((_, icon)) = MEDIA_ICONS.iter().find(|(a, _)| step["action"].as_str() == Some(*a)) {
                return icon.to_string();
            }
        }
        if kind == "system" && step["action"] == "wireless" {
            let radio = if step["radio"].as_str() == Some("bluetooth") { "bluetooth" } else { "wifi" };
            return RADIO_ICONS.iter().find(|(r, _)| *r == radio).map_or("", |(_, i)| *i).to_string();
        }
        // a panel step's icon is what it opens, so pills migrated from Open History / Open last answer keep theirs
        if kind == "panel" && ["", "open"].contains(&step["action"].as_str().unwrap_or("")) {
            match step["what"].as_str().unwrap_or("") {
                "history" => return "clock".into(),
                "words" => {}
                _ => return "message".into(), // any other what opens the newest, as panel_step reads it
            }
        }
        if let Some((_, icon)) = AUTO_ICONS.iter().find(|(t, _)| *t == kind) {
            return icon.to_string();
        }
    }
    String::new()
}

// A model's icon on a pill: its logo (a local model: LOCAL_ICON, a built-in one: BUILTIN_ICON, one of the Antigravity CLI
// whatever its name: ANTIGRAVITY_ICON; a compatible provider's
// logo for a model of its own; "message" for another provider's model or one not set up)
fn preset_icon(settings: &Value, model: &Value) -> String {
    let preset = model_preset(settings, model);
    match preset.map(|p| &p["provider"]) {
        Some(p) if p == "local" => return LOCAL_ICON.into(),
        Some(p) if p == "builtin" => return BUILTIN_ICON.into(),
        Some(p) if p == "antigravity" => return ANTIGRAVITY_ICON.into(),
        _ => {}
    }
    let logo = preset.map_or("", |p| model_icon(p["model"].as_str().unwrap_or("")));
    let own = preset.and_then(|p| provider::compat(p["provider"].as_str().unwrap_or(""))).map_or("message", |c| c.id);
    if logo.is_empty() {
        own.into()
    } else {
        logo.into()
    }
}

// A user icon's file for "file:<name>.png": Icons\<name>.png in the user's folder (paths::icons_dir); None when it's missing or the name
// isn't a plain PNG file name (nothing outside Icons\)
pub fn pill_icon_file(icon: &str) -> Option<String> {
    let name = icon.strip_prefix("file:")?;
    let stem = name.len().checked_sub(4).filter(|n| name.get(*n..).is_some_and(|e| e.eq_ignore_ascii_case(".png"))).map(|n| &name[..n])?;
    if stem.is_empty() || stem.len() > 80 || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return None;
    }
    let path = paths::icons_dir().join(name);
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

// A pill whose icon is "auto" and comes from a Run step (pill_icon's order): that step's program, whose own icon the ring
// shows (launcher::icon; settings/steps.js autoProgram is the same). The Run card's own glyph counts as "auto": it is
// what Auto shows there, and the card gave it to the pills it made.
pub fn auto_program(settings: &Value, pill: &Value) -> Option<String> {
    let glyph = AUTO_ICONS.iter().find(|(t, _)| *t == "run").map_or("", |(_, i)| *i);
    if pill.get("icon").is_some_and(|i| i != "auto" && i != glyph) {
        return None;
    }
    let step = icon_step(settings, pill)?;
    let command = step["command"].as_str().unwrap_or("").trim();
    (step["type"] == "run" && !command.is_empty()).then(|| command.to_string())
}

// A pill whose icon is "auto" and comes from an Open step on a plain web link: it wears the default browser's icon
// (launcher::icon::browser; the Settings page keeps the globe). A link with a {name} (a search on the selection) is a
// site's, not the browser's: it keeps the globe.
pub fn auto_browser(settings: &Value, pill: &Value) -> bool {
    if pill.get("icon").is_some_and(|i| i != "auto") {
        return false;
    }
    let Some(step) = icon_step(settings, pill) else {
        return false;
    };
    let url = step["url"].as_str().unwrap_or("").trim();
    let lower = url.to_lowercase();
    step["type"] == "open" && !engine::text::has_vars(url) && ["http://", "https://", "www."].iter().any(|p| lower.starts_with(p))
}

// The step an "auto" icon comes from when no step writes: the first with an icon of its own (its lanes left out: they
// come after it)
fn icon_step<'a>(settings: &Value, pill: &'a Value) -> Option<&'a Value> {
    let steps = engine::pill_steps(pill);
    if steps.iter().any(|s| writes(s)) {
        return None;
    }
    steps.into_iter().find(|s| {
        let own: serde_json::Map<String, Value> =
            s.as_object().into_iter().flatten().filter(|(k, _)| !["yesSteps", "noSteps"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        !pill_icon(settings, &json!({"steps": [own]})).is_empty()
    })
}

pub fn pill_hint(pill: &Value) -> String {
    // (nothing is asked for a pill whose first step this build hasn't got: it says so at once)
    if pill["input"].as_str() != Some("prompt") || engine::step_missing(&pill["steps"][0]) {
        return String::new();
    }
    match pill["hint"].as_str().filter(|h| !h.is_empty()) {
        Some(h) => h.to_string(),
        None => match pill["label"].as_str().filter(|l| !l.is_empty()) {
            Some(l) => format!("{l} · ask anything"),
            None => "Ask anything".into(),
        },
    }
}

// panel.theme; "system" follows Windows' app theme; RustyFiles' look has its own (look.rs)
fn panel_theme(settings: &Value) -> &'static str {
    if let Some(look) = crate::look::current() {
        return if look.light { "light" } else { "dark" };
    }
    let theme = settings["panel"]["theme"].as_str().unwrap_or("system");
    if theme == "system" {
        let (mut light, mut size) = (0u32, 4u32);
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut light as *mut u32 as *mut _),
                Some(&mut size),
            )
        };
        return if read.is_ok() && light != 0 { "light" } else { "dark" };
    }
    if theme == "light" {
        "light"
    } else {
        "dark"
    }
}

// A pill's apps, at, under and showIf against the press: false leaves it out of the ring (its own hotkey and the ring's
// tap run it all the same). showIf tests the selection (nothing selected passes no test), the clipboard, the answer panel, the app
// and window in front, the page's site, or the time (engine::text::condition); judged on the UI thread, so nothing that
// may wait (no file test; a regex reads the text's start with PCRE's tight limits). A test that can't run doesn't match.
fn pill_shown(pill: &Value, press: &Press) -> bool {
    if engine::pill_missing(pill) || !app_in(&pill["apps"], &press.app) || !cursor_in(pill, press) {
        return false;
    }
    let cfg = &pill["showIf"];
    if !cfg.is_object() || cfg["test"].as_str().unwrap_or("").is_empty() {
        return true;
    }
    let source = cfg["source"].as_str().unwrap_or("selection");
    let text = match source {
        "" | "selection" => press.selection.as_str(),
        "clipboard" => press.clipboard.as_str(),
        "panel" | "app" | "title" | "time" | "site" => "",
        _ => return false,
    };
    if matches!(source, "" | "selection") && text.is_empty() {
        return false;
    }
    let (weekday, minute) = engine::launch::clock();
    let title = if source == "title" { engine::launch::window_title(press.target) } else { String::new() };
    let facts = engine::text::Facts {
        panel_open: crate::answer::panel_open(),
        app: &press.app,
        title: &title,
        site: &press.site,
        weekday,
        minute,
        file: None,
        ui_thread: true,
    };
    engine::text::condition(cfg, &|_| text.to_string(), &facts) == Ok(true)
}

// One ring item. A missing user icon draws none; iconOnly needs an icon.
pub fn pill_item(settings: &Value, pill: &Value, press: &Press, slot: &str, ring_icons_only: bool) -> Value {
    let mut icon = pill_icon(settings, pill);
    let mut icon_file = String::new();
    if icon.starts_with("file:") {
        match pill_icon_file(&icon) {
            Some(f) => icon_file = f,
            None => icon.clear(),
        }
    } else if let Some(file) = auto_program(settings, pill)
        .or_else(|| auto_browser(settings, pill).then(super::launcher::icon::browser).flatten())
        .and_then(|c| super::launcher::icon::file(&c))
    {
        icon_file = file; // its program's own icon, or the browser's (none found yet: app-window, the globe)
    }
    let files: Vec<String> =
        if engine::pill_attaches_selection(pill) { press.files.iter().map(|f| f.to_string_lossy().into_owned()).collect() } else { Vec::new() };
    let folder = folder_of(pill);
    // (a Bookmarks or Clipboard history pill's ring wears the look of the ring it's in: that ring's pick)
    let sub = if bookmarks::ring::is_bm(&folder) || clipboard::ring::is_clip(&folder) {
        ring_of_pill(settings, &text(&pill["id"]).unwrap_or_default())
    } else {
        find_ring(settings, &folder)
    };
    json!({
        "id": text(&pill["id"]).unwrap_or_default(),
        "label": pill["label"].as_str().unwrap_or(""),
        "slot": slot,
        "prompt": pill_hint(pill),
        // A welcome practice bar (N93) opens no chat panel: its mimicked answer shows in the status pill
        "search": press.practice.is_none() && engine::pill_shows_answer(pill),
        "find": engine::pill_finds_as_typed(pill),
        "media": engine::pill_only_media(pill),
        "icon": icon,
        "iconFile": icon_file,
        "iconOnly": !icon.is_empty() && (ring_icons_only || pill["iconOnly"] == true),
        // the icon's own colour ("": Auto, as today; app.rs Look::of)
        "iconColor": if is_hex_color(&pill["iconColor"]) { pill["iconColor"].clone() } else { json!("") },
        "color": pill_color(settings, pill),
        "accept": engine::pill_attach(settings, pill),
        "files": files,
        "jev": engine::pill_jev_bar(pill),
        // Its bar may continue a recent conversation; a bar with a selection asks about that, so it never does, nor a
        // practice bar (it matches none of the user's: Enter sends at once)
        "route": press.practice.is_none() && press.selection.is_empty() && engine::pill_continues(pill),
        // A folder opens its sub ring on hover or on release as that ring's pick says (none: the template ringPick)
        "folderPick": if folder.is_empty() {
            Value::Null
        } else {
            sub.map(|r| &r["pick"]).filter(|p| p.is_object()).unwrap_or(&settings["ringPick"]).clone()
        },
        "folder": folder,
        "dial": pill["dial"].is_object(),
    })
}

// A folder pill (its one step opens a ring): that ring's id, else "". A held ring opens it without running the pill (App's
// sub rings, pure::RingPicker), which is the same only when opening the ring is all the pill does. A Bookmarks pill's is
// a ring of its bookmarks, read as it opens (bookmarks::ring); a Clipboard history pill's a ring of its copies
// (clipboard::ring) only with show "ring" (else its step opens the clipboard panel).
fn folder_of(pill: &Value) -> String {
    if pill["dial"].is_object() {
        return String::new();
    }
    match engine::pill_steps(pill).as_slice() {
        [step] if step_is(step, &["ring"]) => text(&step["ring"]).unwrap_or_default(),
        [step] if step_is(step, &["bookmarks"]) => text(&pill["id"]).filter(|id| !id.is_empty()).map_or(String::new(), |id| bookmarks::ring::pill_ring(&id)),
        [step] if step_is(step, &["clipboard"]) && clipboard::ring::show_of(step) == clipboard::ring::Show::Ring => {
            text(&pill["id"]).filter(|id| !id.is_empty()).map_or(String::new(), |id| clipboard::ring::pill_ring(&id))
        }
        _ => String::new(),
    }
}

// The ring's pills that show for this press, in ring order (clockwise by slot, pure::slot_rank; app.rs lays them out by
// count, so a pill that doesn't show leaves no gap): one per slot (the first that shows), none for slot "" (tap only).
// A folder whose ring is off isn't there at all.
pub fn ring_items(settings: &Value, ring: &Value, press: &Press) -> Vec<Value> {
    let icons_only = icons_only(settings, ring);
    let mut taken = HashSet::new();
    let mut items = Vec::new();
    for pill in ring["pills"].as_array().into_iter().flatten() {
        let slot = text(&pill["slot"]).unwrap_or_default();
        if slot.is_empty() || taken.contains(&slot) || !pill_shown(pill, press) || ring_off(settings, &folder_of(pill)) {
            continue;
        }
        items.push(pill_item(settings, pill, press, &slot, icons_only));
        taken.insert(slot);
    }
    items.sort_by_key(|it| pure::slot_rank(it["slot"].as_str().unwrap_or("")));
    // a ring holds its formation's most (pure::ring_max): a file with more (odd slot names) shows its first, so every
    // formation lays out what is shown
    items.truncate(pure::ring_max(ring_formation(settings, ring)));
    items
}

// The ring's pills with an icon show only it: its iconsOnly, or a round formation
pub fn icons_only(settings: &Value, ring: &Value) -> bool {
    ring["iconsOnly"] == true || round_formation(settings, ring)
}

// Row, Hexagon and Square lay out only round pills (pure::ring_line, ring_grid): there every pill with an icon is
// icon-only whatever the ring's iconsOnly, which stays its own choice for Circle and Column (settings/look.js
// ROUND_LAYOUTS).
fn round_formation(settings: &Value, ring: &Value) -> bool {
    matches!(ring_formation(settings, ring), pure::Formation::Row | pure::Formation::Hexagon | pure::Formation::Square)
}

// The ring's formation: its own look's, else the global one's (ring_command)
fn ring_formation(settings: &Value, ring: &Value) -> pure::Formation {
    let look = [&ring["look"], &settings["ringLook"]].into_iter().find(|v| v.is_object());
    pure::RingLook::parse(look.and_then(|l| l["formation"].as_str()).unwrap_or(""), None, None, None, None).formation
}

// The ring a pill is in
pub fn ring_of_pill<'a>(settings: &'a Value, id: &str) -> Option<&'a Value> {
    settings["rings"].as_array()?.iter().find(|r| r["pills"].as_array().is_some_and(|p| p.iter().any(|p| p["id"] == id)))
}

fn library_pills(settings: &Value) -> impl Iterator<Item = &Value> + Clone {
    settings["library"]["pills"].as_array().into_iter().flatten()
}

// The library's pills with a key: no ring turns them off, so they count wherever an on ring's pill does for a run by key
// (hook.rs build, clipboard's listener, icons)
pub fn keyed_library(settings: &Value) -> impl Iterator<Item = &Value> {
    library_pills(settings).filter(|p| p["hotkey"].is_number() || p["hotkey"].as_str().is_some_and(|h| !h.trim_start_matches('$').is_empty()))
}

// A named look's theme (settings looks[].theme) the ring or, given, its pill wears (pure::look_id), else None: the settings
// theme
fn look_theme<'a>(settings: &'a Value, ring: &Value, pill: Option<&Value>) -> Option<&'a Value> {
    let looks = settings["looks"].as_array().map(Vec::as_slice).unwrap_or_default();
    let id = crate::pure::look_id(pill.and_then(|p| p["lookId"].as_str()), ring["lookId"].as_str(), |id| looks.iter().any(|l| l["id"] == id));
    id.and_then(|id| looks.iter().find(|l| l["id"] == id)).map(|l| &l["theme"])
}

// look_theme as the ring command's glass: Null for the settings theme
fn look_glass(settings: &Value, ring: &Value, pill: Option<&Value>) -> Value {
    look_theme(settings, ring, pill).cloned().unwrap_or(Value::Null)
}

// A pill's glass by its id (app.rs set_theme: a bar or status pill on screen follows its look's edits)
pub fn pill_glass(settings: &Value, id: &str) -> Value {
    let ring = ring_of_pill(settings, id).unwrap_or(&Value::Null);
    let mut pills = ring["pills"].as_array().into_iter().flatten().chain(library_pills(settings));
    look_glass(settings, ring, pills.find(|p| p["id"] == id))
}

// App::command's "ring": where answers open, the theme, the attachable file types, the ring's own look, hover sound,
// cursor and pick (rings[].look / sound / hideCursor / pick; one without them, or no ring: the globals ringLook /
// ringSound / hideCursor / ringPick), its id (a sub ring goes back to it) and the items
pub fn ring_command(settings: &Value, ring: &Value, mut items: Vec<Value>) -> Value {
    let panel = &settings["panel"];
    let own = |k: &str, global: &str| [&ring[k], &settings[global]].into_iter().find(|v| v.is_object()).cloned().unwrap_or(Value::Null);
    // The glass (app.rs show_ring): a named look's theme where the ring or a pill wears one (pure::look_id), else none
    // (the settings theme)
    // (a library pill's bar has no ring: its own look still counts)
    let pills = ring["pills"].as_array().into_iter().flatten().chain(library_pills(settings));
    for it in items.iter_mut().filter(|it| it.is_object()) {
        let g = look_glass(settings, ring, pills.clone().find(|p| p["id"] == it["id"]));
        if !g.is_null() {
            it["glass"] = g;
        }
    }
    json!({
        "cmd": "ring",
        "hideCursor": ring["hideCursor"].as_bool().unwrap_or(settings["hideCursor"] == true),
        "panel": panel.get("mode").map_or(Some("last".to_string()), text).unwrap_or_default(),
        "monitor": panel.get("monitor").and_then(text).unwrap_or_default(),
        "theme": panel_theme(settings),
        "types": super::provider::file_kinds(),
        "look": own("look", "ringLook"),
        "sound": own("sound", "ringSound"),
        "pick": own("pick", "ringPick"),
        "ring": ring["id"].as_str().unwrap_or(""),
        "glass": look_glass(settings, ring, None),
        "items": items,
    })
}

// A ring a mouse gesture opens (hook.rs gesture_ring) always opens with Orbit over GESTURE_OPEN_MS, whatever its look's
// motion and ms (look.ms is the whole open's length, pure::ring_speed); the look's other keys stay. A Null look becomes one.
pub const GESTURE_OPEN_MS: u32 = 700;

pub fn gesture_open(cmd: &mut Value) {
    cmd["look"]["motion"] = "orbit".into();
    cmd["look"]["ms"] = GESTURE_OPEN_MS.into();
}

// A look's spot {x, y}, if it holds two numbers
fn look_spot(look: &Value) -> Option<(f64, f64)> {
    Some((look["spot"]["x"].as_f64()?, look["spot"]["y"].as_f64()?))
}

// A ring opened by its press or as a folder's (hook.rs run_ring, open_folder_ring) opens at its look's fixed spot, if it
// has one (pure::fixed_spot: a row, a column or a square); App::show_ring reads `spot`. Sub rings, the way back, a pill's
// own bar and Ask me rings open where they always did.
pub fn with_spot(cmd: &mut Value) {
    let look = &cmd["look"];
    let formation = pure::RingLook::parse(look["formation"].as_str().unwrap_or(""), None, None, None, None).formation;
    if let Some((x, y)) = pure::fixed_spot(formation, look["position"].as_str(), look_spot(look)) {
        cmd["spot"] = json!({"x": x, "y": y});
    }
}

// Settings → Edit ring → Pick on screen (op ringPlace, App::place_open): the ring as the page has it, unsaved edits too,
// its `pills` in ring order, at its spot (none yet: the middle) for dragging. Nothing judges the pills (no press: N1,
// N25); it makes no sound, hides no cursor, leans, names or drags past nothing.
pub fn place_command(settings: &Value, ring: &Value, pills: &[Value]) -> Value {
    let press = Press::empty(0);
    let mut ring = ring.clone();
    ring["pills"] = pills.to_vec().into();
    let icons_only = icons_only(settings, &ring);
    let items = pills
        .iter()
        .filter(|p| p.is_object())
        .take(pure::ring_max(ring_formation(settings, &ring)))
        .map(|p| pill_item(settings, p, &press, &text(&p["slot"]).unwrap_or_default(), icons_only))
        .collect();
    let mut cmd = ring_command(settings, &ring, items);
    cmd["sound"] = Value::Null;
    cmd["hideCursor"] = false.into();
    cmd["pick"]["past"] = 0.into();
    for k in ["magnet", "magnetIcons", "hoverName"] {
        cmd["look"][k] = false.into();
    }
    let (x, y) = pure::spot_or_middle(look_spot(&cmd["look"]));
    cmd["spot"] = json!({"x": x, "y": y});
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(selection: &str, app: &str) -> Press {
        let mut p = Press::empty(1);
        p.selection = selection.into();
        p.app = app.into();
        p
    }

    fn settings() -> Value {
        json!({
            "models": [{"id": "haiku", "provider": "anthropic", "model": "claude-haiku-5-5", "name": "Haiku"},
                       {"id": "g", "provider": "google", "model": "gemini-3-pro", "name": "Gemini"},
                       {"id": "x", "provider": "other", "model": "gpt-5", "name": "GPT"},
                       {"id": "q", "provider": "local", "model": "qwen3.5:0.8b", "name": "Qwen"},
                       {"id": "b", "provider": "builtin", "model": "qwen3.5-2b", "name": "Qwen3.5 2B"}],
            "rules": [{"when": "files", "types": [".PDF", " ", "*.docx"], "ring": "pdfs"},
                      {"when": "files", "ring": "files"},
                      {"when": "contains", "values": ["YouTube.com", ""], "ring": "video"},
                      {"when": "regex", "pattern": "i)^ÄBC", "ring": "regex"},
                      {"when": "text", "apps": ["code"], "ring": "code"},
                      {"when": "text", "ring": "gone"},
                      {"when": "text", "ring": "text"},
                      {"when": "nothing", "ring": "nothing"}],
            "rings": [{"id": "pdfs"}, {"id": "files"}, {"id": "video"}, {"id": "regex"}, {"id": "code"}, {"id": "text", "pills": [
                        {"id": "a", "slot": "left", "steps": [{"type": "ai", "model": "haiku", "files": true}]},
                        {"id": "b", "slot": "left", "steps": []},
                        {"id": "c", "slot": "right", "showIf": {"test": "contains", "values": ["straße"]}, "steps": []},
                        {"id": "d", "slot": "right", "apps": ["notepad"], "steps": [{"type": "media", "action": "next"}]},
                        {"id": "e", "slot": "", "steps": []}]},
                      {"id": "nothing", "tap": "e"}],
            "pillColors": {"claude": "#123456", "gemini": "nope"},
            "panel": {"theme": "light", "mode": "cursor"},
        })
    }

    #[test]
    fn apps() {
        assert!(app_in(&Value::Null, "x.exe"));
        assert!(app_in(&json!([" ", ""]), ""));
        assert!(app_in(&json!(["Code"]), "code.exe"));
        assert!(app_in(&json!(["notepad.EXE"]), "notepad.exe"));
        assert!(!app_in(&json!(["code"]), ""));
        assert!(!app_in(&json!(["code", {}]), "notepad.exe"));
        // "Not in": no list, or only blanks, holds none; an unknown app is in none
        assert!(!app_out(&Value::Null, "x.exe") && !app_out(&json!([" ", ""]), "x.exe") && !app_out(&json!([]), ""));
        assert!(app_out(&json!(["Steam"]), "steam.exe") && app_out(&json!(["GAME.EXE"]), "game.exe"));
        assert!(!app_out(&json!(["steam"]), "") && !app_out(&json!(["steam", 3]), "code.exe"));
    }

    // A ring's notApps: its rules are skipped in those apps (the next rule is checked), together with a rule's own apps
    #[test]
    fn not_in_apps() {
        let s = json!({
            "rules": [{"when": "text", "apps": ["code", "notepad"], "ring": "code"}, {"when": "text", "ring": "text"}, {"when": "nothing", "ring": "nothing"}],
            "rings": [{"id": "code", "notApps": ["Notepad.exe"]}, {"id": "text", "notApps": ["game", " "]}, {"id": "nothing", "notApps": []}],
            "excludedApps": ["steam"],
        });
        assert_eq!(rule_ring(&s, &press("hi", "code.exe")).0.as_deref(), Some("code"));
        assert_eq!(rule_ring(&s, &press("hi", "notepad.exe")).0.as_deref(), Some("text"), "only in code and notepad, not in notepad: in code");
        assert_eq!(rule_ring(&s, &press("hi", "game.exe")), (None, false), "not in the game: no rule after it");
        assert_eq!(rule_ring(&s, &press("hi", "")).0.as_deref(), Some("text"), "an unknown app is in no list");
        assert_eq!(rule_ring(&s, &press("", "game.exe")).0.as_deref(), Some("nothing"), "an empty list leaves the ring alone");
        // Rondell stays out of excludedApps (every key, gesture and ring) and of a ring's notApps (its own key or gesture)
        assert!(stays_out(&s, None, "steam.exe") && stays_out(&s, Some("nothing"), "steam.exe"));
        assert!(stays_out(&s, Some("text"), "game.exe") && !stays_out(&s, None, "game.exe") && !stays_out(&s, Some("code"), "game.exe"));
        assert!(!stays_out(&s, Some("gone"), "notepad.exe") && !stays_out(&json!({}), Some("text"), "steam.exe"));
    }

    // A ring left out of the shared keys ("shared": false): a shared key or gesture skips its rules and the next match in
    // order opens; none left = none
    #[test]
    fn shared_off() {
        let s = json!({
            "rules": [{"when": "nothing", "apps": ["krita"], "ring": "krita"}, {"when": "nothing", "ring": "nothing"}, {"when": "text", "ring": "text"}],
            "rings": [{"id": "krita", "shared": false}, {"id": "nothing", "shared": true}, {"id": "text", "shared": false}],
        });
        assert_eq!(rule_ring(&s, &press("", "krita.exe")).0.as_deref(), Some("nothing"), "krita is skipped, the next match opens");
        assert_eq!(rule_ring(&s, &press("hi", "krita.exe")), (None, false), "no other ring matches: none");
        let mut on = s.clone();
        on["rings"][0].as_object_mut().unwrap().remove("shared");
        assert_eq!(rule_ring(&on, &press("", "krita.exe")).0.as_deref(), Some("krita"), "missing = shared");
    }

    // A ring's own key or gesture opens it only where one of its own rules matches (its Shared keys don't matter); a ring
    // with no rules opens anywhere; a gone one never
    #[test]
    fn own_keys_follow_the_rings_rules() {
        let s = json!({
            "rules": [{"when": "text", "ring": "text"}, {"when": "nothing", "apps": ["krita"], "ring": "krita"}],
            "rings": [{"id": "krita", "shared": false}, {"id": "text"}, {"id": "loose"}, {"id": "off", "off": true}],
        });
        assert_eq!(own_ring(&s, "krita", &press("", "krita.exe")), (Some("krita".into()), false), "in krita, nothing selected: it opens");
        assert_eq!(own_ring(&s, "krita", &press("", "notepad.exe")).0, None, "another app: nothing");
        assert_eq!(own_ring(&s, "krita", &press("hi", "krita.exe")).0, None, "text selected: its rule doesn't match; another ring's rule never opens it");
        assert_eq!(own_ring(&s, "text", &press("hi", "")).0.as_deref(), Some("text"));
        assert_eq!(own_ring(&s, "loose", &press("", "notepad.exe")).0.as_deref(), Some("loose"), "no rules: anywhere");
        assert_eq!(own_ring(&s, "off", &press("", "")).0, None);
        assert_eq!(own_ring(&s, "gone", &press("", "")).0, None);
        // the app part is known before the copy: elsewhere the key passes (hook stays_out), the gesture isn't matched
        assert!(!own_out(&s, "krita", "krita.exe") && own_out(&s, "krita", "notepad.exe"));
        assert!(!own_out(&s, "text", "notepad.exe") && !own_out(&s, "loose", "notepad.exe"), "a rule for any app, or none: no app check");
    }

    // A rule that can never match (a new ring's empty Text with words, an empty pattern or Jev question, an unknown
    // `when`) doesn't count: a ring with only such rules opens anywhere by its own key, as one without rules
    #[test]
    fn rules_that_cant_match_dont_hold_own_keys() {
        let s = json!({
            "rules": [{"when": "contains", "values": [], "apps": ["krita"], "ring": "fresh"}, {"when": "regex", "pattern": "", "ring": "fresh"},
                      {"when": "jev", "question": "", "ring": "fresh"}, {"when": "someday", "ring": "fresh"},
                      {"when": "contains", "values": ["", "todo"], "ring": "words"}],
            "rings": [{"id": "fresh"}, {"id": "words"}],
        });
        assert!(!has_rules(&s, "fresh") && own_apps(&s, "fresh").is_none());
        assert_eq!(own_ring(&s, "fresh", &press("", "notepad.exe")).0.as_deref(), Some("fresh"), "anywhere");
        assert!(!own_out(&s, "fresh", "notepad.exe"));
        assert!(has_rules(&s, "words") && own_ring(&s, "words", &press("hi", "")).0.is_none(), "a word typed: it counts");
    }

    // "Anything": whatever is selected, nothing too; its apps hold as for any rule, and order decides among rules
    #[test]
    fn anything_rules() {
        let s = json!({
            "rules": [{"when": "files", "ring": "files"}, {"when": "any", "apps": ["krita"], "ring": "krita"},
                      {"when": "text", "ring": "text"}, {"when": "nothing", "ring": "nothing"}],
            "rings": [{"id": "files"}, {"id": "krita"}, {"id": "text"}, {"id": "nothing"}],
        });
        let mut file = press(r"C:\a.png", "krita.exe");
        file.files = vec![r"C:\a.png".into()];
        for p in [press("", "krita.exe"), press("hi", "krita.exe"), file.clone()] {
            assert_eq!(own_ring(&s, "krita", &p).0.as_deref(), Some("krita"), "{:?}", p.selection);
        }
        assert_eq!(own_ring(&s, "krita", &press("", "notepad.exe")).0, None);
        assert_eq!(own_ring(&s, "krita", &press("hi", "notepad.exe")).0, None);
        // a shared key: the first rule that matches, by order
        assert_eq!(rule_ring(&s, &press("", "krita.exe")).0.as_deref(), Some("krita"));
        assert_eq!(rule_ring(&s, &press("hi", "krita.exe")).0.as_deref(), Some("krita"));
        assert_eq!(rule_ring(&s, &file).0.as_deref(), Some("files"), "the files rule comes first");
        assert_eq!(rule_ring(&s, &press("hi", "notepad.exe")).0.as_deref(), Some("text"));
        assert_eq!(rule_ring(&s, &press("", "notepad.exe")).0.as_deref(), Some("nothing"));
        // its own key passes outside krita (known before the copy)
        assert!(has_rules(&s, "krita") && own_apps(&s, "krita").is_some());
        assert!(own_out(&s, "krita", "notepad.exe") && !own_out(&s, "krita", "krita.exe"));
        let anywhere = json!({"rules": [{"when": "any", "ring": "r"}], "rings": [{"id": "r", "shared": false}]});
        assert!(has_rules(&anywhere, "r") && own_apps(&anywhere, "r").is_none());
        assert_eq!(rule_ring(&anywhere, &press("", "")).0, None, "left out of the shared keys");
        assert_eq!(own_ring(&anywhere, "r", &press("x", "notepad.exe")).0.as_deref(), Some("r"));
    }

    // Two rings' own keys can be one key when their rules' apps are apart: no app in both, each with every rule naming apps
    #[test]
    fn apps_apart_rings() {
        let s = json!({
            "rules": [{"when": "nothing", "apps": ["Krita"], "ring": "a"}, {"when": "text", "apps": ["photoshop.exe"], "ring": "b"},
                      {"when": "text", "apps": ["gimp", "krita.exe"], "ring": "c"}, {"when": "text", "ring": "d"}],
            "rings": [{"id": "a"}, {"id": "b"}, {"id": "c"}, {"id": "d"}, {"id": "e"}],
        });
        assert!(apps_apart(&s, "a", "b") && apps_apart(&s, "b", "a") && apps_apart(&s, "b", "c"));
        assert!(!apps_apart(&s, "a", "c"), "krita in both");
        assert!(!apps_apart(&s, "a", "d") && !apps_apart(&s, "a", "e"), "a rule for any app, or no rules: anywhere");
    }

    // A rule's sites: the press's site or one under it; another site or an unknown one skips the rule and the next is
    // checked. No list, an empty one or not a list is any site
    #[test]
    fn site_rules() {
        let s = json!({
            "rules": [{"when": "text", "sites": ["youtube.com", "www.github.com"], "ring": "video"}, {"when": "text", "ring": "text"}],
            "rings": [{"id": "video"}, {"id": "text"}],
        });
        let on = |site: &str| Press { site: site.into(), ..press("hi", "chrome.exe") };
        assert_eq!(rule_ring(&s, &on("youtube.com")).0.as_deref(), Some("video"));
        assert_eq!(rule_ring(&s, &on("m.youtube.com")).0.as_deref(), Some("video"), "under one");
        assert_eq!(rule_ring(&s, &on("github.com")).0.as_deref(), Some("video"), "an entry read as a host");
        assert_eq!(rule_ring(&s, &on("notyoutube.com")).0.as_deref(), Some("text"), "another site: the next rule");
        assert_eq!(rule_ring(&s, &on("")).0.as_deref(), Some("text"), "an unknown site is in no list");
        for sites in [json!([]), json!("youtube.com"), Value::Null] {
            let open = json!({"rules": [{"when": "text", "sites": sites, "ring": "text"}], "rings": [{"id": "text"}]});
            assert_eq!(rule_ring(&open, &on("")).0.as_deref(), Some("text"), "{sites}: any site, an unknown one too");
        }
        assert_eq!(own_ring(&s, "video", &on("example.com")).0, None, "its own key: only where a rule's sites hold");
        // a pill's showIf on the site
        let ring =
            json!({"id": "r", "pills": [{"id": "yt", "slot": "top", "showIf": {"source": "site", "test": "is", "sites": ["youtube.com"]}, "steps": []}]});
        let shown = |p: &Press| ring_items(&json!({}), &ring, p).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&on("m.youtube.com")), ["yt"]);
        assert!(shown(&on("example.com")).is_empty() && shown(&on("")).is_empty());
    }

    // A press begun at `cursor` on DISPLAY1 (1920 × 1080 at 100 %), over `under`
    fn at(selection: &str, app: &str, cursor: (i32, i32), under: crate::core::Under) -> Press {
        let monitor = Some(pure::Monitor { device: r"\\.\DISPLAY1".into(), rect: (0, 0, 1920, 1080), scale: 1.0 });
        Press { cursor, monitor, under, ..press(selection, app) }
    }

    // A rule's `at` and `under` beside its `when` and `apps`: one the press doesn't meet is skipped and the next is checked;
    // a malformed one never matches, an absent one is anywhere
    #[test]
    fn cursor_rules() {
        use crate::core::Under;
        let s = json!({
            "rules": [{"when": "text", "apps": ["code"], "at": {"area": "corner", "corner": "top-left"}, "ring": "corner"},
                      {"when": "nothing", "under": {"what": "app", "apps": ["explorer"]}, "ring": "explorer"},
                      {"when": "nothing", "under": {"what": "taskbar"}, "ring": "taskbar"},
                      {"when": "nothing", "under": {"what": "app", "apps": ["Spotify"]}, "at": {"area": "region", "monitor": r"\\.\DISPLAY1", "rect": [0.5, 0.0, 1.0, 0.5]}, "ring": "music"},
                      {"when": "text", "at": {"area": "edge", "edge": "sideways"}, "ring": "bad"},
                      {"when": "text", "under": {"what": "app", "apps": "spotify"}, "ring": "bad"},
                      {"when": "text", "at": {"area": "region", "monitor": r"\\.\DISPLAY1", "rect": [0, 0, 1]}, "ring": "bad"},
                      {"when": "text", "under": {"what": "window"}, "ring": "bad"},
                      {"when": "text", "under": {"what": "titlebar"}, "ring": "title"},
                      {"when": "text", "ring": "text"},
                      {"when": "nothing", "ring": "nothing"}],
            "rings": [{"id": "corner"}, {"id": "explorer"}, {"id": "taskbar"}, {"id": "music"}, {"id": "bad"}, {"id": "title"}, {"id": "text"}, {"id": "nothing"}],
        });
        let ring = |p: &Press| rule_ring(&s, p).0;
        assert_eq!(ring(&at("hi", "code.exe", (10, 10), Under::default())).as_deref(), Some("corner"));
        assert_eq!(ring(&at("hi", "notepad.exe", (10, 10), Under::default())).as_deref(), Some("text"), "its apps still count");
        assert_eq!(ring(&at("hi", "code.exe", (900, 10), Under::default())).as_deref(), Some("text"), "not in the corner");
        let taskbar = Under { taskbar: true, app: "explorer.exe".into(), ..Default::default() };
        assert_eq!(ring(&at("", "code.exe", (900, 1070), taskbar.clone())).as_deref(), Some("taskbar"), "not explorer.exe's app rule");
        assert_eq!(ring(&at("hi", "code.exe", (900, 1070), taskbar)).as_deref(), Some("text"), "its when still counts");
        // over an app: its windows, not the taskbar or desktop explorer.exe also owns
        let explorer = Under { app: "explorer.exe".into(), ..Default::default() };
        assert_eq!(ring(&at("", "code.exe", (500, 500), explorer.clone())).as_deref(), Some("explorer"), "over its window");
        assert_eq!(ring(&at("", "code.exe", (500, 500), Under { desktop: true, ..explorer })).as_deref(), Some("nothing"), "over the desktop");
        let spotify = Under { app: "spotify.exe".into(), ..Default::default() };
        assert_eq!(ring(&at("", "code.exe", (1500, 200), spotify.clone())).as_deref(), Some("music"), "over Spotify, not in front");
        assert_eq!(ring(&at("", "code.exe", (500, 200), spotify.clone())).as_deref(), Some("nothing"), "both must hold");
        assert_eq!(ring(&at("hi", "x.exe", (500, 500), Under { titlebar: true, ..Default::default() })).as_deref(), Some("title"));
        // a press that read no monitor meets no `at`; a rule without one doesn't care
        assert_eq!(ring(&press("hi", "code.exe")).as_deref(), Some("text"));
        let mut gone = at("", "code.exe", (1500, 200), spotify);
        gone.monitor.as_mut().unwrap().device = r"\\.\DISPLAY2".into();
        assert_eq!(ring(&gone).as_deref(), Some("nothing"), "the region's monitor isn't the cursor's");
    }

    // A pill's `at` and `under` hide it as its apps and showIf do (no gap: N23)
    #[test]
    fn cursor_pills() {
        use crate::core::Under;
        let ring = json!({"id": "r", "pills": [
            {"id": "edge", "slot": "top", "at": {"area": "edge", "edge": "left"}, "steps": []},
            {"id": "title", "slot": "right", "under": {"what": "titlebar"}, "apps": ["notepad"], "steps": []},
            {"id": "desk", "slot": "bottom", "under": {"what": "desktop"}, "showIf": {"test": "contains", "values": ["x"]}, "steps": []},
            {"id": "screen", "slot": "left", "at": {"area": "monitor", "monitor": r"\\.\DISPLAY1"}, "steps": []},
            {"id": "bad", "slot": "top-left", "at": {"area": "corner"}, "steps": []},
            {"id": "any", "slot": "top-right", "at": null, "under": null, "steps": []}]});
        let shown = |p: &Press| ring_items(&json!({}), &ring, p).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let (title, desk) = (Under { titlebar: true, ..Default::default() }, Under { desktop: true, ..Default::default() });
        assert_eq!(shown(&at("x", "notepad.exe", (5, 500), title)), ["edge", "any", "title", "screen"]);
        assert_eq!(shown(&at("x", "code.exe", (900, 500), desk.clone())), ["any", "desk", "screen"]);
        assert_eq!(shown(&at("y", "code.exe", (900, 500), desk)), ["any", "screen"], "showIf still counts");
        assert_eq!(shown(&press("x", "notepad.exe")), ["any"], "no monitor read: no `at` holds");
    }

    // A press asks the window for its title bar only while a rule or a pill is for one
    #[test]
    fn titlebar_only_when_used() {
        assert!(!titlebar_used(&json!({})) && !titlebar_used(&settings()));
        let other = json!({"rules": [{"under": {"what": "taskbar"}}], "rings": [{"pills": [{"under": {"what": "desktop"}}, {"at": {"area": "edge", "edge": "top"}}]}, {}]});
        assert!(!titlebar_used(&other));
        assert!(titlebar_used(&json!({"rules": [{"when": "text"}, {"under": {"what": "titlebar"}}]})));
        assert!(titlebar_used(&json!({"rings": [{"pills": []}, {"pills": [{"id": "a"}, {"under": {"what": "titlebar"}}]}]})));
    }

    // Every stock ring stays open after a quick tap, and shows each of its pills (none can be reached by the tap alone)
    // with an icon no other pill of the ring has, whatever provider its AI pills use
    #[test]
    fn stock_rings_open_on_a_tap_with_every_pill() {
        let mut stock: Value = serde_json::from_str(include_str!("../../Rondell.defaults.json")).unwrap();
        crate::store::fit_build(&mut stock);
        for ring in stock["rings"].as_array().unwrap() {
            let id = ring["id"].as_str().unwrap();
            assert!(tap_pill(&stock, ring).is_none(), "{id}: a tap runs a pill");
            assert_eq!(ring_items(&stock, ring, &press("hello", "")).len(), ring["pills"].as_array().unwrap().len(), "{id}: a pill that never shows");
            if id == "programs" {
                continue; // (each wears its program's own icon)
            }
            for models in [
                json!([]),
                json!([{"id": "fast", "provider": "openai", "model": "gpt-6-luna"}, {"id": "strong", "provider": "openai", "model": "gpt-6.1-sol"}]),
            ] {
                let mut s = stock.clone();
                s["models"] = models;
                let icons: Vec<String> = ring_items(&s, ring, &press("hello", "")).iter().map(|i| i["icon"].as_str().unwrap().to_string()).collect();
                assert_eq!(icons.iter().collect::<HashSet<_>>().len(), icons.len(), "{id}: {icons:?}");
            }
        }
    }

    // A press reads a browser's address bar only while a rule's sites, a pill's showIf or an If (its conds, its lanes) is
    // for sites; an empty sites list is any site
    #[test]
    fn sites_only_when_used() {
        assert!(!site_used(&json!({})) && !site_used(&settings()));
        let stock: Value = serde_json::from_str(include_str!("../../Rondell.defaults.json")).unwrap();
        assert!(!site_used(&stock));
        let other = json!({"rules": [{"when": "text", "sites": []}], "rings": [{"pills": [{"showIf": {"source": "app", "test": "is"}, "steps": [{"type": "if", "source": "selection"}]}]}],
            "library": {"pills": [{"steps": [{"type": "if", "source": "site"}]}]}});
        assert!(!site_used(&other), "a library pill without a key never runs");
        assert!(site_used(&json!({"rules": [{"when": "text"}, {"when": "text", "sites": ["youtube.com"]}]})));
        assert!(site_used(&json!({"rings": [{"pills": [{"showIf": {"source": "site", "test": "is", "sites": ["youtube.com"]}}]}]})));
        let lane = json!({"type": "if", "source": "selection", "yesSteps": [{"type": "if", "match": "any", "conds": [{"source": "app"}, {"source": "site", "test": "is"}]}]});
        assert!(site_used(&json!({"rings": [{"pills": [{"steps": [lane]}]}]})));
        assert!(site_used(&json!({"library": {"pills": [{"hotkey": "^!y", "steps": [{"type": "if", "source": "site"}]}]}})));
    }

    #[test]
    fn rules_in_order() {
        let s = settings();
        let mut files = press("C:\\a.txt", "explorer.exe");
        files.files = vec!["C:\\a.txt".into()];
        assert_eq!(rule_ring(&s, &files), (Some("files".into()), false));
        // a typed files rule: every file of its types, any case
        files.files = vec!["C:\\a.Pdf".into(), "C:\\b.docx".into()];
        assert_eq!(rule_ring(&s, &files).0.as_deref(), Some("pdfs"));
        files.files.push("C:\\x.zip".into());
        assert_eq!(rule_ring(&s, &files).0.as_deref(), Some("files"), "another type falls through");
        files.files.pop();
        files.folders.push("C:\\folder".into());
        assert_eq!(rule_ring(&s, &files).0.as_deref(), Some("files"), "so does a folder");
        // A folder alone is a files copy, not its path's text
        let mut folder = press("C:\\folder", "explorer.exe");
        folder.folders = vec!["C:\\folder".into()];
        assert_eq!(rule_ring(&s, &folder).0.as_deref(), Some("files"));
        // Any case, any script
        assert_eq!(rule_ring(&s, &press("see youtube.COM/x", "")).0.as_deref(), Some("video"));
        assert_eq!(rule_ring(&s, &press("äbc def", "")).0.as_deref(), Some("regex"));
        assert_eq!(rule_ring(&s, &press("hello", "code.exe")).0.as_deref(), Some("code"));
        // a rule whose ring is gone is skipped
        assert_eq!(rule_ring(&s, &press("hello", "notepad.exe")).0.as_deref(), Some("text"));
        assert_eq!(rule_ring(&s, &press("", "notepad.exe")).0.as_deref(), Some("nothing"));
        assert_eq!(rule_ring(&json!({}), &press("x", "")), (None, false));
    }

    // A regex rule runs on the copy worker (N25): on the selection's first route::RULE_CHARS characters with PCRE's
    // tight limits (pattern::TIGHT); a search it gave up on doesn't match, so the next rule is checked
    #[test]
    fn regex_rules_answer_quickly() {
        let s = |p: &str| json!({"rules": [{"when": "regex", "pattern": p, "ring": "r"}, {"when": "text", "ring": "text"}], "rings": [{"id": "r"}, {"id": "text"}]});
        assert_eq!(rule_ring(&s(r"i)^order \d+$"), &press("Order 12345", "")).0.as_deref(), Some("r"));
        assert_eq!(rule_ring(&s("needle"), &press(&("x".repeat(5000) + "needle"), "")).0.as_deref(), Some("text"), "past the text's start");
        let hostile = "a".repeat(300_000);
        // gives up at the first starting point; just under the limit at every one (the slowest a pattern can be), of which
        // RULE_CHARS holds 8 times pattern::slow_search's
        for (p, most) in [("(a+)+[^a]", 0.25), (pattern::SLOW, 20.0)] {
            let unit = pattern::slow_search();
            let started = crate::win::thread_cpu();
            assert_eq!(rule_ring(&s(p), &press(&hostile, "")).0.as_deref(), Some("text"), "{p}");
            let took = crate::win::thread_cpu() - started;
            assert!(took < unit.mul_f64(most), "{p}: {took:?} of CPU, slow_search {unit:?}");
        }
    }

    // "the selection is …": the rules decide these on their own, with no model
    #[test]
    fn kind_rules() {
        let s = json!({"languages": ["en"], "rules": [{"when": "kind", "kind": "phone", "ring": "call"}, {"when": "kind", "kind": "email", "ring": "gone"},
                       {"when": "kind", "kind": "email", "ring": "mail"}, {"when": "text", "ring": "text"}],
                       "rings": [{"id": "call"}, {"id": "mail"}, {"id": "text"}]});
        assert_eq!(rule_ring(&s, &press("+44 20 7946 0958", "")).0.as_deref(), Some("call"));
        assert_eq!(rule_ring(&s, &press("Lisa <lisa@example.com>", "")).0.as_deref(), Some("mail"), "a rule whose ring is gone is skipped");
        assert_eq!(rule_ring(&s, &press("https://example.com", "")), (Some("text".into()), false));
    }

    // An off ring never opens: its rules fall through to the next (a jev rule asks no model), and it is found as gone
    #[test]
    fn an_off_rings_rules_fall_through() {
        let s = json!({"languages": ["en"],
            "rules": [{"when": "kind", "kind": "email", "ring": "mail"}, {"when": "jev", "question": "Is it a bill?", "ring": "bills"},
                      {"when": "contains", "values": ["@"], "ring": "mail"}, {"when": "text", "ring": "text"}],
            "rings": [{"id": "mail", "off": true}, {"id": "bills", "off": true}, {"id": "text", "off": false}]});
        assert_eq!(rule_ring(&s, &press("lisa@example.com", "")), (Some("text".into()), false));
        assert!(find_ring(&s, "mail").is_none() && find_ring(&s, "text").is_some());
        assert!(ring_off(&s, "mail") && !ring_off(&s, "text") && !ring_off(&s, "gone") && !ring_off(&s, ""));
    }

    // A folder to an off ring isn't in its parent ring at all (one to a gone ring still is, as before)
    #[test]
    fn a_folder_to_an_off_ring_is_hidden() {
        let s = json!({"rings": [{"id": "a", "pills": [
                {"id": "f1", "slot": "left", "steps": [{"type": "ring", "ring": "sub"}]},
                {"id": "f2", "slot": "right", "steps": [{"type": "ring", "ring": "on"}]},
                {"id": "f3", "slot": "top", "steps": [{"type": "ring", "ring": "gone"}]},
                {"id": "f4", "slot": "bottom", "steps": [{"type": "copy"}, {"type": "ring", "ring": "sub"}]}]},
            {"id": "sub", "off": true}, {"id": "on"}]});
        let ids: Vec<String> = ring_items(&s, &s["rings"][0], &Press::empty(1)).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids, ["f3", "f2", "f4"], "not a folder: it shows, its ring step says the ring is off");
    }

    #[test]
    fn items_one_per_slot() {
        let s = settings();
        let ring = find_ring(&s, "text").unwrap();
        let ids = |p: &Press| ring_items(&s, ring, p).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // B loses the left slot to a; c shows only for its text (any case), d only in notepad; in ring order (right
        // before left, clockwise from the top)
        assert_eq!(ids(&press("hello", "x.exe")), ["a"]);
        assert_eq!(ids(&press("STRASSE straße", "x.exe")), ["c", "a"]);
        assert_eq!(ids(&press("hello", "notepad.exe")), ["d", "a"]);
        let mut p = press("hello", "x.exe");
        p.files = vec!["C:\\f.png".into()];
        let a = &ring_items(&s, ring, &p)[0];
        assert_eq!((a["icon"].as_str(), a["color"].as_str(), a["slot"].as_str()), (Some("claude"), Some("#123456"), Some("left")));
        assert_eq!(a["files"], json!(["C:\\f.png"]));
        assert_eq!(a["accept"]["kinds"], json!(["image", "pdf", "text"]));
        assert_eq!(a["accept"]["name"], "Haiku");
        // An older file with gaps between its spots: its pills in clockwise rank order, laid out evenly by their count
        let pills: Vec<Value> =
            ["right", "left", "bottom-right", "bottom-left", "top-right"].iter().map(|s| json!({"id": s, "slot": s, "steps": []})).collect();
        let old = json!({ "pills": pills });
        let order: Vec<String> = ring_items(&s, &old, &press("hello", "")).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(order, ["top-right", "right", "bottom-right", "bottom-left", "left"]);
        let pos = pure::ring_layout(&[150.0; 5], &pure::RingLook::default());
        assert!(pos[0].0 == 0.0 && (pos[1].0 + pos[4].0).abs() < 0.1 && (pos[2].0 + pos[3].0).abs() < 0.1, "{pos:?}");
        // More than a circle holds (slot names no build wrote): its first 10 in rank order, so every formation lays out
        // the same pills
        let many: Vec<Value> =
            ["top", "x1", "x2", "x3", "x4", "left", "x5", "x6", "x7", "x8", "tenth", "x9"].iter().map(|s| json!({"id": s, "slot": s, "steps": []})).collect();
        let ids: Vec<String> = ring_items(&s, &json!({ "pills": many }), &press("hello", "")).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids.len(), 10);
        assert_eq!((ids[0].as_str(), ids[1].as_str(), ids[2].as_str(), ids[9].as_str()), ("top", "left", "tenth", "x7"), "{ids:?}");
        // A hexagon shows its 36 (pure::ring_max) in rank order, "11" after "tenth"; a circle of 11 its first 10
        let ranked = |n: usize, look: Value| json!({"look": look, "pills": (0..n).rev().map(|i| json!({"id": format!("p{i}"), "slot": pure::slot_name(i), "steps": []})).collect::<Vec<_>>()});
        let ids = |ring: &Value| ring_items(&s, ring, &press("hello", "")).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let hex = ids(&ranked(37, json!({"formation": "hexagon"})));
        assert_eq!((hex.len(), hex[9].as_str(), hex[10].as_str(), hex[35].as_str()), (36, "p9", "p10", "p35"), "{hex:?}");
        let circle = ids(&ranked(11, json!({"formation": "circle"})));
        assert_eq!((circle.len(), circle[9].as_str()), (10, "p9"), "{circle:?}");
    }

    // showIf's regex runs on the UI thread as the ring opens (N25): on the text's start, and PCRE gives up early
    // (pattern::TIGHT); a search it gave up on hides the pill
    #[test]
    fn show_if_regex_answers_quickly() {
        let pill = |p: &str| json!({"id": "r", "showIf": {"test": "regex", "pattern": p}});
        assert!(pill_shown(&pill(r"i)^order \d+$"), &press("Order 12345", "")));
        assert!(!pill_shown(&pill(r"i)^order \d+$"), &press("Order 12a", "")));
        assert!(pill_shown(&pill(r"^(\w+\s?)+$"), &press(&"word ".repeat(100), "")), "a repeated group over the whole text");
        let hostile = "a".repeat(30_000);
        // gives up at the first starting point; just under the limit at every one (the slowest a pattern can be), as many as
        // pattern::slow_search's
        for (p, most) in [("(a+)+[^a]", 0.25), (pattern::SLOW, 4.0)] {
            let unit = pattern::slow_search();
            let started = crate::win::thread_cpu();
            assert!(!pill_shown(&pill(p), &press(&hostile, "")), "{p}");
            let took = crate::win::thread_cpu() - started;
            assert!(took < unit.mul_f64(most), "{p}: {took:?} of CPU, slow_search {unit:?}");
        }
    }

    // Row, Hexagon and Square draw icon-only pills whatever the ring's iconsOnly; Circle, Column and Sphere follow it (the
    // ring's own look, else the global one); a pill without an icon keeps its label anywhere
    #[test]
    fn round_layouts_make_pills_icon_only() {
        let pills = json!([{"id": "a", "slot": "top", "icon": "globe", "steps": []}, {"id": "b", "slot": "right", "icon": "", "steps": []}]);
        let only = |s: &Value, ring: Value| ring_items(s, &ring, &Press::empty(1)).iter().map(|i| i["iconOnly"] == true).collect::<Vec<_>>();
        let s = json!({"ringLook": {"formation": "circle"}});
        for (form, round) in [("circle", false), ("column", false), ("sphere", false), ("row", true), ("hexagon", true), ("square", true), ("diamond", false)] {
            let look = json!({"formation": form});
            assert_eq!(only(&s, json!({"look": look, "pills": pills})), [round, false], "{form}");
            assert_eq!(only(&s, json!({"look": look, "iconsOnly": true, "pills": pills})), [true, false], "{form}, Icons only on");
            assert_eq!(only(&json!({"ringLook": look}), json!({"pills": pills})), [round, false], "{form} on the global look");
        }
    }

    #[test]
    fn icons_and_colours() {
        let s = settings();
        let pill = |steps: Value| json!({"steps": steps});
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "ai", "model": "x"}]))), "openai");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "ai", "panel": true, "model": "missing"}]))), "message");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "media", "action": "mute"}]))), "sound-off");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "media", "action": "mic"}]))), "microphone-mute");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "media", "action": "output", "device": "x"}]))), "headset");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "system", "action": "wireless"}]))), "wifi");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "system", "action": "wireless", "radio": "bluetooth", "turn": "off"}]))), "bluetooth");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "system", "action": "theme", "radio": "bluetooth"}]))), "computer");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "media", "action": "?"}, {"type": "if", "yesSteps": [{"type": "open"}]}]))), "globe");
        assert_eq!(pill_icon(&s, &json!({"icon": "star"})), "star");
        assert_eq!(pill_icon(&s, &json!({"icon": null})), "");
        assert_eq!(pill_color(&s, &json!({"color": "#ABCDEF"})), "#ABCDEF");
        assert_eq!(pill_color(&s, &pill(json!([{"type": "ai", "model": "g"}]))), "#4285f4");
        let find = json!({"type": "ai", "model": "jev", "input": "{s1.picture}", "questions": [{"id": "q1", "kind": "find"}]});
        assert_eq!(pill_color(&s, &pill(json!([{"type": "screenshot"}, find]))), "#ffffff", "Find on screen asks Jev");
        assert_eq!(pill_family(&s, &pill(json!([{"type": "ai", "model": "x"}]))), "openai");
        assert_eq!(model_icon("o3-mini"), "openai");
        // A local model: its own icon and colour, whatever its name
        assert_eq!(
            (
                pill_icon(&s, &pill(json!([{"type": "ai", "panel": true, "model": "q"}]))).as_str(),
                pill_family(&s, &pill(json!([{"type": "ai", "model": "q"}])))
            ),
            ("server", "local")
        );
        assert_eq!(pill_color(&s, &pill(json!([{"type": "ai", "model": "q"}]))), "#9bd8a9");
        // The hover colour of the theme a pill wears: under its own, over its family's; a look's is its own (none: Auto)
        let gemini = json!([{"type": "ai", "model": "g"}]);
        let mut t = s.clone();
        t["theme"] = json!({"name": "acrylic", "hoverColor": "#112233"});
        t["looks"] = json!([{"id": "lk", "theme": {"name": "flat", "hoverColor": "#445566"}}, {"id": "auto", "theme": {"name": "flat"}}]);
        t["rings"] = json!([{"id": "r", "pills": [{"id": "p", "steps": gemini}, {"id": "o", "color": "#ABCDEF", "steps": gemini}]},
                            {"id": "rl", "lookId": "lk", "pills": [{"id": "l", "steps": gemini}, {"id": "g", "lookId": "global", "steps": gemini}]},
                            {"id": "ra", "lookId": "auto", "pills": [{"id": "a", "steps": gemini}]}]);
        let worn = |id: &str| pill_color(&t, ring_of_pill(&t, id).unwrap()["pills"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap());
        assert_eq!(
            (worn("o"), worn("p"), worn("l"), worn("g"), worn("a")),
            ("#ABCDEF".into(), "#112233".into(), "#445566".into(), "#112233".into(), "#4285f4".into())
        );
        assert_eq!(pill_color(&t, &json!({"lookId": "lk", "steps": gemini})), "#445566", "a pill in no ring wears its own look");
        t["theme"]["hoverColor"] = json!("red");
        assert_eq!(pill_color(&t, &json!({"id": "p", "steps": gemini})), "#4285f4", "not a #rrggbb: Auto");
        // A built-in model runs on this PC too: the same colour, an icon of its own
        assert_eq!(
            (
                pill_icon(&s, &pill(json!([{"type": "ai", "model": "b"}]))).as_str(),
                pill_family(&s, &pill(json!([{"type": "ai", "panel": true, "model": "b"}])))
            ),
            ("box", "local")
        );
        assert_eq!(model_icon("omni"), "");
        // The Antigravity CLI's: a neutral icon of its own, no maker's logo
        let agent = json!({"models": [{"id": "a", "provider": "antigravity", "model": "gemini-4-hydrogen-low"}]});
        assert_eq!(pill_icon(&agent, &pill(json!([{"type": "ai", "model": "a"}]))), "terminal");
        assert!(crate::icons::library("terminal").is_some());
        // A compatible provider: a router's model by its own name, else the provider's logo; no family of its own
        assert_eq!((model_icon("anthropic/claude-x"), model_icon("google/gemini-3-pro"), model_icon("x/y/o3")), ("claude", "gemini", "openai"));
        let s = json!({"models": [{"id": "r", "provider": "vercel", "model": "anthropic/claude-sonnet-5.5"}, {"id": "d", "provider": "deepseek", "model": "deepseek-chat"}]});
        assert_eq!(
            (pill_icon(&s, &pill(json!([{"type": "ai", "model": "r"}]))).as_str(), pill_family(&s, &pill(json!([{"type": "ai", "model": "r"}])))),
            ("claude", "claude")
        );
        assert_eq!(
            (pill_icon(&s, &pill(json!([{"type": "ai", "model": "d"}]))).as_str(), pill_family(&s, &pill(json!([{"type": "ai", "model": "d"}])))),
            ("deepseek", "none")
        );
        assert!(pill_icon_file("file:../x.png").is_none() && pill_icon_file("file:a b.png").is_none());
    }

    // A pill that only asks Jev wears TypeSafe's logo, whatever model a step still names: only Jev answers questions
    // (settings/pills.js autoIcon)
    #[test]
    fn jev_auto_icon() {
        let s = settings();
        let pill = |steps: Value| json!({"icon": "auto", "steps": steps});
        // Ask AI that decides: Jev's logo; an ai step that writes still comes first
        let ask = |model: &str| json!({"type": "ai", "model": model, "questions": [{"id": "q1", "kind": "yesno", "text": "Scam?"}]});
        assert_eq!(pill_icon(&s, &pill(json!([ask("jev"), {"type": "notify"}]))), "typesafe");
        assert_eq!(pill_icon(&s, &pill(json!([{"type": "copy"}, ask("jev")]))), "copy", "the first step with an icon");
        assert_eq!(pill_icon(&s, &pill(json!([ask("jev"), {"type": "ai", "panel": true, "model": "haiku"}]))), "claude", "an AI step comes first");
        assert_eq!(pill_icon(&s, &pill(json!([ask("q")]))), "typesafe");
        assert_eq!(pill_icon(&s, &pill(json!([ask("jev"), {"type": "ai", "model": "haiku"}]))), "claude");
        assert_eq!(
            (pill_family(&s, &pill(json!([ask("jev")]))), pill_family(&s, &pill(json!([ask("jev"), {"type": "ai", "model": "haiku"}])))),
            ("jev", "claude")
        );
        // a deciding step that still names another model: that model's family (tests/ask-ai.test.js, the same pills)
        assert_eq!((pill_family(&s, &pill(json!([ask("q")]))), pill_family(&s, &pill(json!([{"type": "notify"}, ask("q"), ask("jev")])))), ("local", "local"));
        assert!(crate::icons::get("typesafe").is_some());
    }

    // A Chat panel step's icon is what it opens (settings/pills.js autoIcon)
    #[test]
    fn panel_auto_icon() {
        let s = settings();
        let icon = |step: Value| pill_icon(&s, &json!({"steps": [step]}));
        assert_eq!(icon(json!({"type": "panel", "action": "open", "what": "history"})), "clock");
        assert_eq!(icon(json!({"type": "panel", "what": "history"})), "clock");
        assert_eq!(icon(json!({"type": "panel", "action": "open"})), "message");
        assert_eq!(icon(json!({"type": "panel"})), "message");
        assert_eq!(icon(json!({"type": "panel", "action": "open", "what": "newest"})), "message");
        for other in [
            json!({"type": "panel", "what": "words"}),
            json!({"type": "panel", "action": "close"}),
            json!({"type": "panel", "action": "toggle"}),
            json!({"type": "panel", "action": "show", "what": "history"}),
        ] {
            assert_eq!(icon(other.clone()), "layout-right", "{other}");
        }
    }

    // A Run pill wears its program's icon only while its icon is Auto and the Run step is what gives it (settings/steps.js
    // autoProgram)
    #[test]
    fn run_program_icon() {
        let s = settings();
        let run = json!({"type": "run", "command": " spotify.exe "});
        let prog = |pill: Value| auto_program(&s, &pill);
        assert_eq!(prog(json!({"steps": [run]})).as_deref(), Some("spotify.exe"));
        assert_eq!(
            prog(json!({"icon": "auto", "steps": [{"type": "if", "yesSteps": [run]}, {"type": "copy"}]})).as_deref(),
            Some("spotify.exe"),
            "an If has no icon: its lane's Run comes next"
        );
        assert_eq!(prog(json!({"icon": "star", "steps": [run]})), None, "the user's icon wins");
        assert_eq!(prog(json!({"icon": "app-window", "steps": [run]})).as_deref(), Some("spotify.exe"), "the Run card's glyph is what Auto shows");
        assert_eq!(prog(json!({"icon": "", "steps": [run]})), None);
        assert_eq!(prog(json!({"steps": [{"type": "copy"}, run]})), None, "another step's icon comes first");
        assert_eq!(prog(json!({"steps": [run, {"type": "ai", "model": "x"}]})), None, "a writing AI step comes first");
        assert_eq!(prog(json!({"steps": [{"type": "run", "command": ""}]})), None);
        assert_eq!(prog(json!({"steps": [{"type": "window", "app": "spotify.exe"}]})), None);
    }

    // An Auto-icon pill whose icon comes from an Open step on a web link wears the default browser's icon
    #[test]
    fn open_browser_icon() {
        let s = settings();
        let open = |url: &str| json!({"type": "open", "url": url});
        let browser = |pill: Value| auto_browser(&s, &pill);
        assert!(browser(json!({"icon": "auto", "steps": [open("https://www.google.com")]})));
        assert!(browser(json!({"steps": [open(" HTTP://x.com")]})) && browser(json!({"steps": [open("www.x.com")]})));
        assert!(browser(json!({"steps": [{"type": "if", "yesSteps": [open("https://x.com")]}]})), "an If has no icon: its lane's Open comes next");
        assert!(!browser(json!({"icon": "globe", "steps": [open("https://x.com")]})), "the user's icon wins");
        assert!(!browser(json!({"steps": [open("mailto:a@x.com")]})) && !browser(json!({"steps": [open("{selection}")]})), "not a web link");
        assert!(!browser(json!({"steps": [open("https://translate.google.com/?sl=auto&text={selection}")]})), "a templated link keeps the globe");
        assert!(!browser(json!({"steps": [{"type": "copy"}, open("https://x.com")]})), "another step's icon comes first");
        assert!(!browser(json!({"steps": [open("https://x.com"), {"type": "ai", "model": "x"}]})), "a writing AI step comes first");
        assert!(!browser(json!({"steps": [{"type": "run", "command": "x.exe"}]})));
    }

    #[test]
    fn tap_and_command() {
        let s = settings();
        assert_eq!(tap_pill(&s, find_ring(&s, "nothing").unwrap()).map(|p| p["id"].clone()), Some(json!("e")));
        assert!(tap_pill(&s, find_ring(&s, "text").unwrap()).is_none());
        // A folder pill as the quick tap is ignored, as a prompt pill is
        let folder = json!({"rings": [{"id": "t", "tap": "f", "pills": [{"id": "f", "steps": [{"type": "ring", "ring": "sub"}]}, {"id": "x", "steps": [{"type": "copy"}]}]}, {"id": "sub"}]});
        assert!(tap_pill(&folder, find_ring(&folder, "t").unwrap()).is_none());
        let mut copy = folder.clone();
        copy["rings"][0]["tap"] = json!("x");
        assert!(tap_pill(&copy, find_ring(&copy, "t").unwrap()).is_some());
        let cmd = ring_command(&s, &Value::Null, vec![]);
        assert_eq!((cmd["panel"].as_str(), cmd["monitor"].as_str(), cmd["theme"].as_str()), (Some("cursor"), Some(""), Some("light")));
        assert_eq!(cmd["types"]["ps1"], "text");
        assert!(cmd["look"].is_null());
        assert_eq!(cmd["hideCursor"], false);
        assert_eq!(ring_command(&json!({"hideCursor": true}), &Value::Null, vec![])["hideCursor"], true);
        // Named looks: the ring's glass, each item's own (pill, else ring), none for Global; an unknown id is unset
        let looks =
            json!({"looks": [{"id": "lk-b", "name": "Bright", "theme": {"name": "flat"}}, {"id": "lk-c", "name": "Calm", "theme": {"name": "liquid"}}]});
        let ring =
            json!({"lookId": "lk-b", "pills": [{"id": "a"}, {"id": "b", "lookId": "lk-c"}, {"id": "c", "lookId": "global"}, {"id": "d", "lookId": "lk-gone"}]});
        let items = ["a", "b", "c", "d", "x"].iter().map(|id| json!({"id": id})).collect();
        let cmd = ring_command(&looks, &ring, items);
        let glass: Vec<Value> = cmd["items"].as_array().unwrap().iter().map(|it| it["glass"]["name"].clone()).collect();
        assert_eq!((cmd["glass"]["name"].clone(), glass), (json!("flat"), vec![json!("flat"), json!("liquid"), Value::Null, json!("flat"), json!("flat")]));
        assert!(ring_command(&looks, &json!({"lookId": "lk-gone", "pills": []}), vec![])["glass"].is_null());
        assert!(ring_command(&s, &Value::Null, vec![json!({"id": "a"})])["items"][0].get("glass").is_none());
        // By pill id (a bar or status pill on screen): the same, none for a pill in no ring
        let mut with_ring = looks.clone();
        with_ring["rings"] = json!([ring]);
        let by_id: Vec<Value> = ["a", "b", "c", "x"].iter().map(|id| pill_glass(&with_ring, id)["name"].clone()).collect();
        assert_eq!(by_id, [json!("flat"), json!("liquid"), Value::Null, Value::Null]);
        let mut ask = crate::store::answer_it_loaded("s1", json!(90));
        ask.push(json!({"type": "ai", "panel": true}));
        let jev_bar = json!({"input": "prompt", "label": "Ask", "steps": ask});
        assert!(engine::pill_jev_bar(&jev_bar) && pill_item(&s, &jev_bar, &Press::empty(1), "left", false)["jev"] == true);
        assert_eq!(pill_hint(&jev_bar), "Ask · ask anything");
        // an unnamed pill draws no label (overlay.slint then centres its icon); its bar doesn't start with " · "
        let unnamed = json!({"input": "prompt", "icon": "edit-pencil", "steps": []});
        assert_eq!(pill_hint(&unnamed), "Ask anything");
        let item = pill_item(&s, &unnamed, &Press::empty(1), "left", false);
        assert_eq!((item["label"].as_str(), item["iconOnly"].as_bool()), (Some(""), Some(false)), "no label, and not the icon-only circle");
        // the icon's own colour reaches the item; Auto (none) or a bad one is ""
        assert_eq!(item["iconColor"], "", "Auto");
        let tinted =
            |c: Value| pill_item(&s, &json!({"icon": "edit-pencil", "iconColor": c, "steps": []}), &Press::empty(1), "left", false)["iconColor"].clone();
        assert_eq!((tinted(json!("#ff8800")), tinted(json!("red")), tinted(json!("#ff88"))), (json!("#ff8800"), json!(""), json!("")));
        // Following up recent answers: a prompt pill's answer step with `continue`, its bar with nothing selected
        let follows = json!({"input": "prompt", "label": "Ask", "steps": [{"type": "ai", "panel": true, "continue": true}]});
        let mut press = Press::empty(1);
        assert_eq!(pill_item(&s, &follows, &press, "left", false)["route"], true);
        press.selection = "some text".into();
        assert_eq!(pill_item(&s, &follows, &press, "left", false)["route"], false, "a bar with a selection asks about it");
        assert!(!engine::pill_continues(&json!({"input": "prompt", "steps": [{"type": "ai", "panel": true}]})), "off unless set");
        let mut jev = jev_bar.clone();
        jev["steps"][2]["continue"] = true.into();
        assert_eq!(pill_item(&s, &jev, &Press::empty(1), "left", false)["route"], true, "a Jev bar's too (Jev only for a new one)");
        // A welcome practice press's (N93): its bar routes nowhere (Enter sends at once) and opens no chat panel
        use std::sync::Arc;
        let practice = Arc::new(crate::core::Practice { canned: Arc::new(json!({})), settings: Arc::new(json!({})) });
        let bar = |p: &Press| {
            let item = pill_item(&s, &follows, p, "left", false);
            (item["route"].clone(), item["search"].clone())
        };
        assert_eq!(bar(&Press::empty(1)), (json!(true), json!(true)));
        assert_eq!(bar(&Press { practice: Some(practice), ..Press::empty(1) }), (json!(false), json!(false)));
        // A folder pill: one step that opens a ring; a pill that does more before it isn't one
        let item = |steps: Value| pill_item(&s, &json!({"steps": steps}), &Press::empty(1), "left", false)["folder"].clone();
        assert_eq!(item(json!([{"type": "ring", "ring": "more"}])), "more");
        assert_eq!(item(json!([{"type": "copy"}, {"type": "ring", "ring": "more"}])), "");
        assert_eq!(item(json!([{"type": "if", "yesSteps": [{"type": "ring", "ring": "more"}]}])), "");
    }

    // A folder opens as its sub ring's pick says; a sub ring without one (or none at all) as the template does
    #[test]
    fn a_folder_carries_its_sub_rings_pick() {
        let s = json!({"ringPick": {"sub": "hover", "hoverMs": 300, "past": 0},
            "rings": [{"id": "a", "pick": {"sub": "hover", "hoverMs": 300, "past": 40}},
                      {"id": "b", "pick": {"sub": "release", "hoverMs": 650, "past": 0}}, {"id": "c"}]});
        let item = |steps: Value| pill_item(&s, &json!({"steps": steps}), &Press::empty(1), "left", false)["folderPick"].clone();
        assert_eq!(item(json!([{"type": "ring", "ring": "b"}])), s["rings"][1]["pick"]);
        assert_eq!(item(json!([{"type": "ring", "ring": "c"}])), s["ringPick"]);
        assert_eq!(item(json!([{"type": "ring", "ring": "gone"}])), s["ringPick"]);
        assert_eq!(item(json!([{"type": "copy"}])), Value::Null, "not a folder");
    }

    // A Bookmarks pill is a folder of its own ring of bookmarks (bookmarks::ring), opening as the ring it's in picks, in
    // the bookmark icon
    #[test]
    fn a_bookmarks_pill_is_a_folder() {
        let s = json!({"ringPick": {"sub": "hover", "hoverMs": 300},
            "rings": [{"id": "a", "pick": {"sub": "release", "hoverMs": 650}, "pills": [{"id": "bm", "steps": [{"type": "bookmarks", "folder": "bar"}]}]}]});
        let item = |pill: Value| pill_item(&s, &pill, &Press::empty(1), "left", false);
        let it = item(s["rings"][0]["pills"][0].clone());
        assert_eq!((&it["folder"], &it["folderPick"], &it["icon"]), (&json!(":bm:bm"), &s["rings"][0]["pick"], &json!("bookmark")));
        assert_eq!(item(json!({"id": "other", "steps": [{"type": "bookmarks"}]}))["folderPick"], s["ringPick"], "in no ring: the template's");
        assert_eq!(item(json!({"id": "bm2", "steps": [{"type": "copy"}, {"type": "bookmarks"}]}))["folder"], "", "the one step only");
        assert_eq!(item(json!({"steps": [{"type": "bookmarks"}]}))["folder"], "", "no id, no ring");
    }

    // A Clipboard history pill showing the ring is a folder of its own ring of copies (clipboard::ring), as a Bookmarks
    // pill is; showing the panel (missing or unknown too) it's a pill whose step opens the clipboard panel
    #[test]
    fn a_clipboard_pill_is_a_folder() {
        let s = json!({"ringPick": {"sub": "hover", "hoverMs": 300},
            "rings": [{"id": "a", "pick": {"sub": "release", "hoverMs": 650}, "pills": [{"id": "clip", "steps": [{"type": "clipboard", "show": "ring"}]}]}]});
        let item = |pill: Value| pill_item(&s, &pill, &Press::empty(1), "left", false);
        let it = item(s["rings"][0]["pills"][0].clone());
        assert_eq!((&it["folder"], &it["folderPick"], &it["icon"]), (&json!(":clip:clip"), &s["rings"][0]["pick"], &json!("paste-clipboard")));
        assert_eq!(item(json!({"id": "c2", "steps": [{"type": "clipboard", "show": "ring"}, {"type": "copy"}]}))["folder"], "", "the one step only");
        assert_eq!(item(json!({"steps": [{"type": "clipboard", "show": "ring"}]}))["folder"], "", "no id, no ring");
        for show in [json!("panel"), json!("Ring"), json!(null)] {
            let it = item(json!({"id": "clip", "steps": [{"type": "clipboard", "show": show}]}));
            assert_eq!((&it["folder"], &it["icon"]), (&json!(""), &json!("paste-clipboard")), "{show}");
        }
    }

    // The opened ring's own look, sound and cursor; a ring without them (or none: a pill's own hotkey) gets the globals
    #[test]
    fn command_uses_the_rings_look() {
        let s = json!({"ringLook": {"w": 150, "motion": "spring"}, "ringSound": {"sound": "clink", "volume": 50}, "hideCursor": true,
            "ringPick": {"sub": "hover", "hoverMs": 300, "past": 0},
            "rings": [{"id": "a", "look": {"w": 200, "motion": "orbit"}, "sound": {"sound": "deep", "volume": 80}, "hideCursor": false,
                       "pick": {"sub": "release", "hoverMs": 500, "past": 40}, "pills": [{"id": "p"}]}, {"id": "b"}]});
        let cmd = ring_command(&s, find_ring(&s, "a").unwrap(), vec![]);
        assert_eq!((&cmd["look"], &cmd["sound"], &cmd["hideCursor"]), (&s["rings"][0]["look"], &s["rings"][0]["sound"], &json!(false)));
        assert_eq!((&cmd["pick"], &cmd["ring"]), (&s["rings"][0]["pick"], &json!("a")));
        let cmd = ring_command(&s, find_ring(&s, "b").unwrap(), vec![]);
        assert_eq!((&cmd["look"], &cmd["sound"], &cmd["hideCursor"]), (&s["ringLook"], &s["ringSound"], &json!(true)));
        assert_eq!(cmd["pick"], s["ringPick"]);
        assert_eq!(ring_of_pill(&s, "p").map(|r| &r["id"]), Some(&json!("a")));
        assert!(ring_of_pill(&s, "q").is_none());
    }

    // A library pill has no ring: a key makes it count, its own look is still worn, and find_pill finds it after the rings'
    #[test]
    fn a_library_pill_with_a_key() {
        let theme = json!({"name": "flat"});
        let s = json!({"looks": [{"id": "l", "theme": theme}],
            "rings": [{"id": "a", "pills": [{"id": "same", "label": "ring"}]}],
            "library": {"pills": [{"id": "k", "hotkey": "^!1", "lookId": "l"}, {"id": "none"}, {"id": "blank", "hotkey": "$"}, {"id": "same", "label": "lib"}]}});
        assert_eq!(keyed_library(&s).map(|p| p["id"].as_str().unwrap()).collect::<Vec<_>>(), ["k"]);
        assert_eq!(engine::find_pill(&s, "k").unwrap()["hotkey"], "^!1");
        assert_eq!(engine::find_pill(&s, "same").unwrap()["label"], "ring", "a ring's first");
        assert_eq!(pill_glass(&s, "k"), theme);
        let cmd = ring_command(&s, &Value::Null, vec![json!({"id": "k"})]);
        assert_eq!((&cmd["items"][0]["glass"], &cmd["ring"]), (&theme, &json!("")));
        assert!(keyed_library(&json!({})).next().is_none());
    }

    // A gesture's ring opens with Orbit over 700 ms, whatever its look says; the look's other keys stay
    #[test]
    fn a_gesture_opens_with_orbit() {
        let mut cmd = ring_command(&json!({}), &Value::Null, vec![]);
        assert_eq!(cmd["look"], Value::Null);
        gesture_open(&mut cmd);
        assert_eq!(cmd["look"], json!({"motion": "orbit", "ms": 700}));
        let s = json!({"rings": [{"id": "a", "look": {"formation": "row", "motion": "spring", "ms": 300, "w": 180}}]});
        let mut cmd = ring_command(&s, find_ring(&s, "a").unwrap(), vec![]);
        gesture_open(&mut cmd);
        assert_eq!(cmd["look"], json!({"formation": "row", "motion": "orbit", "ms": 700, "w": 180}));
        assert_eq!(cmd["ring"], "a");
        assert_eq!(s["rings"][0]["look"]["motion"], "spring", "the settings stay as they are");
    }

    // A row, column or square whose position is fixed opens at its spot (none: the middle); any other ring, or one at the
    // cursor, gets none
    #[test]
    fn a_fixed_ring_carries_its_spot() {
        let spot = |look: Value| {
            let mut cmd = ring_command(&json!({}), &json!({"id": "r", "look": look}), vec![]);
            with_spot(&mut cmd);
            cmd.get("spot").cloned()
        };
        assert_eq!(spot(json!({"formation": "row", "position": "fixed", "spot": {"x": 0.25, "y": 0.75}})), Some(json!({"x": 0.25, "y": 0.75})));
        assert_eq!(spot(json!({"formation": "square", "position": "fixed"})), Some(json!({"x": 0.5, "y": 0.5})));
        assert_eq!(spot(json!({"formation": "circle", "position": "fixed", "spot": {"x": 0.25, "y": 0.75}})), None, "kept, but a circle opens at the cursor");
        assert_eq!(spot(json!({"formation": "column", "spot": {"x": 0.25, "y": 0.75}})), None);
        let mut cmd = ring_command(&json!({}), &Value::Null, vec![]);
        with_spot(&mut cmd);
        assert!(cmd.get("spot").is_none());
    }

    // Pick on screen's ring: the page's pills as given (no showIf, no slots judged), at the look's spot or the middle,
    // silent, nothing leaning, named or dragged past
    #[test]
    fn a_place_ring_is_the_pages_ring() {
        let s = settings();
        let ring = json!({"id": "r", "look": {"formation": "row", "magnet": true, "spot": {"x": 0.25, "y": 0.75}}, "pick": {"sub": "hover", "past": 40}, "hideCursor": true});
        let pills = [
            json!({"id": "a", "slot": "top", "icon": "globe", "showIf": {"test": "contains", "values": ["x"]}, "steps": []}),
            json!({"id": "b", "slot": "", "icon": "star", "steps": []}),
        ];
        let cmd = place_command(&s, &ring, &pills);
        let ids: Vec<&str> = cmd["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(cmd["items"][0]["iconOnly"], true, "a row's pills are round");
        assert_eq!((&cmd["ring"], &cmd["spot"], &cmd["sound"], &cmd["hideCursor"]), (&json!("r"), &json!({"x": 0.25, "y": 0.75}), &Value::Null, &json!(false)));
        assert_eq!(
            (&cmd["pick"]["past"], &cmd["look"]["magnet"], &cmd["look"]["magnetIcons"], &cmd["look"]["hoverName"]),
            (&json!(0), &json!(false), &json!(false), &json!(false))
        );
        assert_eq!(place_command(&s, &json!({"id": "r", "look": {"formation": "row"}}), &pills)["spot"], json!({"x": 0.5, "y": 0.5}));
        // as many as its formation holds (pure::ring_max)
        let many: Vec<Value> = (0..50).map(|i| json!({"id": format!("p{i}"), "steps": []})).collect();
        let shown = |f: &str| place_command(&s, &json!({"id": "r", "look": {"formation": f}}), &many)["items"].as_array().map_or(0, Vec::len);
        assert_eq!([shown("square"), shown("hexagon"), shown("row")], [48, 36, 10]);
    }
}
