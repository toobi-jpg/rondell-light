// The names of the build, for its version resource
#[allow(dead_code, unused_imports, unused_macros)]
#[path = "src/brand.rs"]
mod brand;

fn main() {
    println!("cargo:rerun-if-changed=src/brand.rs");
    slint_build::compile("ui/overlay.slint").unwrap();
    // The exe's icon (Explorer, the startup shortcut, the tray) and its manifest (DPI, Common Controls v6, long paths)
    println!("cargo:rerun-if-changed=assets/rondell.rc");
    println!("cargo:rerun-if-changed=assets/rondell.exe.manifest");
    let icon = if brand::LIGHT { "light/rondell-light.ico" } else { "rondell.ico" };
    println!("cargo:rerun-if-changed=assets/{icon}");
    println!("cargo:rerun-if-changed=assets/tray-dark.ico");
    println!("cargo:rerun-if-changed=assets/tray-light.ico");
    // rondell_ship: the release profile, the build people run (paths.rs installed). PROFILE says "release" for fast too,
    // so the profile's folder decides: the one holding `build` in OUT_DIR, which is <target>\<profile>\build\<pkg>\out,
    // or <pkg>\<hash>\out from cargo 1.100 on
    println!("cargo::rustc-check-cfg=cfg(rondell_ship)");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    let build = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build"));
    let ship = build.and_then(|p| p.parent()).and_then(|p| p.file_name()).is_some_and(|n| n == "release");
    if ship {
        println!("cargo::rustc-cfg=rondell_ship");
    }
    // VERSIONINFO (Properties > Details) takes Cargo.toml's version, so the two never drift; a release build says so in
    // Comments, which a packager can check
    let v = |k: &str| std::env::var(k).unwrap();
    let mut macros = vec![
        format!("RONDELL_VER_MAJOR={}", v("CARGO_PKG_VERSION_MAJOR")),
        format!("RONDELL_VER_MINOR={}", v("CARGO_PKG_VERSION_MINOR")),
        format!("RONDELL_VER_PATCH={}", v("CARGO_PKG_VERSION_PATCH")),
        format!("RONDELL_VER_STR=\"{}\"", v("CARGO_PKG_VERSION")),
        format!("RONDELL_NAME=\"{}\"", brand::NAME),
        format!("RONDELL_ID=\"{}\"", brand::ID),
        format!("RONDELL_EXE=\"{}\"", brand::EXE),
        format!("RONDELL_ICO=\"{icon}\""),
    ];
    if ship {
        macros.push("RONDELL_SHIP".into());
    }
    embed_resource::compile("assets/rondell.rc", &macros).manifest_required().unwrap();
    // The DLLs the exe imports load from System32 only (LOAD_LIBRARY_SEARCH_SYSTEM32), never from its own folder: main's
    // SetDefaultDllDirectories comes too late for them
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/DEPENDENTLOADFLAG:0x800");
    }
    assets(&out);
    root_files(&out);
}

// The files the app reads (src/assets.rs): the stock settings, the models' catalog, the licences, and
// services.json when it's there (services.rs), only the keys services.example.json names. Built into the exe, so no file
// beside it, or in an update's package, is ever trusted for them. Only a services.json that exists is watched (cargo
// reruns every build for a missing one): after adding one, touch build.rs.
fn root_files(out: &std::path::Path) {
    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let mut rs = String::new();
    for (name, file) in
        [("DEFAULTS_JSON", "Rondell.defaults.json"), ("MODELS_JSON", "assets/Rondell.models.json"), ("NOTICES_TXT", "assets/Rondell.notices.txt")]
    {
        let path = root.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        rs += &format!("pub const {name}: &str = include_str!({:?});\n", path.to_str().unwrap());
    }
    let services = root.join("services.json");
    let text = match std::fs::read_to_string(&services) {
        Ok(t) => {
            println!("cargo:rerun-if-changed={}", services.display());
            let json = |t: &str| -> serde_json::Map<String, serde_json::Value> {
                serde_json::from_str(t.trim_start_matches('\u{feff}')).expect("services.json isn't a JSON object")
            };
            let known = json(&std::fs::read_to_string(root.join("services.example.json")).unwrap());
            let mut v = json(&t);
            v.retain(|k, _| known.contains_key(k));
            serde_json::Value::Object(v).to_string()
        }
        Err(_) => "{}".into(),
    };
    rs += &format!("pub const SERVICES_JSON: &str = {text:?};\n");
    std::fs::write(out.join("root_files.rs"), rs).unwrap();
}

// The pages' files, built into the exe (src/assets.rs): settings/ (Settings and the note window) and the answer page's
// template.html and lib/ (one folder deep, as qsguard serves it); licences, READMEs, the mock host (settings/mock.js, a
// plain browser's and the tests') and the like stay out. A sorted table of include_bytes!, keyed "settings/index.html",
// "quicksearch/lib/fonts/x.woff2".
fn assets(out: &std::path::Path) {
    use std::path::{Path, PathBuf};
    fn walk(dir: &Path, key: &str, exts: &[&str], depth: u32, files: &mut Vec<(String, PathBuf)>) {
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if path.is_dir() {
                if depth > 0 {
                    walk(&path, &format!("{key}/{name}"), exts, depth - 1, files);
                }
            } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.contains(&e)) {
                println!("cargo:rerun-if-changed={}", path.display());
                files.push((format!("{key}/{name}"), path));
            }
        }
    }
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let qs = root.join("QuickSearch");
    let mut files = Vec::new();
    walk(&root.join("settings"), "settings", &["html", "js", "css", "woff2", "jpg"], 0, &mut files);
    files.retain(|(key, _)| key != "settings/mock.js");
    walk(&qs.join("lib"), "quicksearch/lib", &["js", "css", "woff2"], 1, &mut files);
    let template = qs.join("template.html");
    println!("cargo:rerun-if-changed={}", template.display());
    files.push(("quicksearch/template.html".into(), template));
    files.sort();
    let mut rs = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (key, path) in &files {
        rs += &format!("    ({key:?}, include_bytes!({:?})),\n", path.to_str().unwrap());
    }
    rs += "];\n";
    std::fs::write(out.join("assets.rs"), rs).unwrap();
}
