// ShardX Launcher — Tauri backend.

mod api;
mod cookies;
mod fingerprints;
mod group_zip;
mod launch;
mod mcp_setup;
mod process;
mod profile;
mod proxy;
mod psapi;
mod runtime;
mod settings;
mod store;

use serde_json::Value;

/// App handle set in `run()` setup; lets the axum API reach a webview window.
static APP_HANDLE: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

pub fn app_handle() -> Option<&'static tauri::AppHandle> {
    APP_HANDLE.get()
}

/// Launcher's own webview window (for monitor queries); None when headless.
pub fn main_window() -> Option<tauri::WebviewWindow> {
    use tauri::Manager;
    let app = APP_HANDLE.get()?;
    app.get_webview_window("main")
        .or_else(|| app.webview_windows().into_values().next())
}

/// Tell any open UI window that the on-disk store changed out-of-band — i.e. a
/// profile/proxy created or removed through the automation API or MCP, which
/// writes straight to disk without the React state ever knowing.  The view
/// listens for `store-changed` and reloads, so the new items appear without an
/// app restart.  `kind` ("profiles" | "proxies") is informational; the UI
/// reloads both lists regardless.  No-op when headless (no window).
pub fn notify_store_changed(kind: &str) {
    use tauri::Emitter;
    if let Some(w) = main_window() {
        let _ = w.emit("store-changed", kind);
    }
}

// ---- MCP server download ----

/// Download MCP server source into `<dir>/mcp`; user manages registration.
#[tauri::command]
async fn mcp_download(dir: String) -> Result<String, String> {
    mcp_setup::download_mcp(std::path::Path::new(&dir))
        .await
        .map(|p| p.display().to_string())
        .map_err(|e| e.to_string())
}

// ---- Developer Extensions ----

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct ExtensionInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub path: String,
    pub source_path: Option<String>,
    pub icon_base64: Option<String>,
    pub enabled: bool,
    pub permissions: Vec<String>,
    pub inspect_views: Vec<String>,
}

fn load_disabled_extensions() -> std::collections::HashSet<String> {
    if let Ok(root) = store::config_root() {
        let p = root.join("disabled_extensions.json");
        if let Ok(s) = std::fs::read_to_string(p) {
            if let Ok(list) = serde_json::from_str::<Vec<String>>(&s) {
                return list.into_iter().collect();
            }
        }
    }
    std::collections::HashSet::new()
}

fn save_disabled_extensions(set: &std::collections::HashSet<String>) {
    if let Ok(root) = store::config_root() {
        let p = root.join("disabled_extensions.json");
        let list: Vec<String> = set.iter().cloned().collect();
        if let Ok(s) = serde_json::to_string_pretty(&list) {
            let _ = std::fs::write(p, s);
        }
    }
}

fn extract_icon_base64(ext_dir: &std::path::Path, val: &serde_json::Value) -> Option<String> {
    use base64::Engine;

    let mut icon_rel_path: Option<String> = None;

    if let Some(icons) = val.get("icons").and_then(|v| v.as_object()) {
        for key in &["128", "48", "32", "16", "256"] {
            if let Some(p) = icons.get(*key).and_then(|v| v.as_str()) {
                icon_rel_path = Some(p.to_string());
                break;
            }
        }
        if icon_rel_path.is_none() {
            if let Some((_, v)) = icons.iter().next() {
                if let Some(p) = v.as_str() {
                    icon_rel_path = Some(p.to_string());
                }
            }
        }
    }

    if icon_rel_path.is_none() {
        if let Some(action) = val.get("action").or_else(|| val.get("browser_action")) {
            if let Some(default_icon) = action.get("default_icon") {
                if let Some(p) = default_icon.as_str() {
                    icon_rel_path = Some(p.to_string());
                } else if let Some(map) = default_icon.as_object() {
                    if let Some((_, v)) = map.iter().next() {
                        if let Some(p) = v.as_str() {
                            icon_rel_path = Some(p.to_string());
                        }
                    }
                }
            }
        }
    }

    if let Some(rel) = icon_rel_path {
        let icon_file = ext_dir.join(&rel);
        if icon_file.exists() {
            if let Ok(bytes) = std::fs::read(&icon_file) {
                let mime = if rel.ends_with(".png") {
                    "image/png"
                } else if rel.ends_with(".jpg") || rel.ends_with(".jpeg") {
                    "image/jpeg"
                } else if rel.ends_with(".svg") {
                    "image/svg+xml"
                } else {
                    "image/png"
                };
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                return Some(format!("data:{mime};base64,{b64}"));
            }
        }
    }

    None
}

fn load_extension_sources() -> std::collections::HashMap<String, String> {
    if let Ok(root) = store::config_root() {
        let p = root.join("extension_sources.json");
        if let Ok(s) = std::fs::read_to_string(p) {
            if let Ok(map) = serde_json::from_str::<std::collections::HashMap<String, String>>(&s) {
                return map;
            }
        }
    }
    std::collections::HashMap::new()
}

fn save_extension_sources(map: &std::collections::HashMap<String, String>) {
    if let Ok(root) = store::config_root() {
        let p = root.join("extension_sources.json");
        if let Ok(s) = serde_json::to_string_pretty(map) {
            let _ = std::fs::write(p, s);
        }
    }
}

fn resolve_extension_source(id: &str, sources: &mut std::collections::HashMap<String, String>) -> Option<String> {
    if let Some(s) = sources.get(id) {
        if std::path::Path::new(s).exists() {
            return Some(s.clone());
        }
    }
    // Auto-detect common project folders if previously added without extension_sources.json
    let candidates = [
        format!("F:\\ToolAllvideo\\Extension\\{}", id),
        format!("F:\\ToolAllvideo\\extensions\\{}", id),
    ];
    for cand in &candidates {
        let p = std::path::Path::new(cand);
        if p.exists() && p.is_dir() && p.join("manifest.json").exists() {
            sources.insert(id.to_string(), cand.clone());
            save_extension_sources(sources);
            return Some(cand.clone());
        }
    }
    None
}

fn sync_extension_dir(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            sync_extension_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    // Clean up files in dst that were removed from src
    if let Ok(entries) = std::fs::read_dir(dst) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let src_counterpart = src.join(&name);
            if !src_counterpart.exists() {
                let p = entry.path();
                if let Ok(ty) = entry.file_type() {
                    if ty.is_dir() {
                        let _ = std::fs::remove_dir_all(&p);
                    } else {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }
    Ok(())
}

fn parse_extension_info(id: &str, dir: &std::path::Path, source_path: Option<String>, enabled: bool) -> ExtensionInfo {
    let manifest_file = dir.join("manifest.json");
    let mut name = id.to_string();
    let mut version = "1.0.0".to_string();
    let mut description = String::new();
    let mut icon_base64 = None;
    let mut permissions = Vec::new();
    let mut inspect_views = Vec::new();

    if manifest_file.exists() {
        if let Ok(content) = std::fs::read_to_string(&manifest_file) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                if let Some(n) = val.get("name").and_then(|v| v.as_str()) {
                    name = n.to_string();
                }
                if let Some(v) = val.get("version").and_then(|v| v.as_str()) {
                    version = v.to_string();
                }
                if let Some(d) = val.get("description").and_then(|v| v.as_str()) {
                    description = d.to_string();
                }
                if let Some(perms) = val.get("permissions").and_then(|v| v.as_array()) {
                    for p in perms {
                        if let Some(s) = p.as_str() {
                            permissions.push(s.to_string());
                        }
                    }
                }
                if let Some(bg) = val.get("background").and_then(|v| v.as_object()) {
                    if bg.get("service_worker").is_some() {
                        inspect_views.push("service worker (Inactive)".to_string());
                    } else if bg.get("page").is_some() || bg.get("scripts").is_some() {
                        inspect_views.push("background page".to_string());
                    }
                }
                icon_base64 = extract_icon_base64(dir, &val);
            }
        }
    }

    ExtensionInfo {
        id: id.to_string(),
        name,
        version,
        description,
        path: dir.to_string_lossy().to_string(),
        source_path,
        icon_base64,
        enabled,
        permissions,
        inspect_views,
    }
}

#[tauri::command]
fn extension_list() -> Result<Vec<ExtensionInfo>, String> {
    let global_ext_dir = store::extensions_dir().map_err(|e| e.to_string())?;
    let disabled_set = load_disabled_extensions();
    let mut sources = load_extension_sources();
    let mut list = Vec::new();

    if let Ok(entries) = std::fs::read_dir(&global_ext_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let id = entry.file_name().to_string_lossy().to_string();
                let enabled = !disabled_set.contains(&id);
                let source_path = resolve_extension_source(&id, &mut sources);
                list.push(parse_extension_info(&id, &path, source_path, enabled));
            }
        }
    }
    Ok(list)
}

#[tauri::command]
fn extension_toggle(id: String, enabled: bool) -> Result<(), String> {
    let mut set = load_disabled_extensions();
    if enabled {
        set.remove(&id);
    } else {
        set.insert(id);
    }
    save_disabled_extensions(&set);
    Ok(())
}

#[tauri::command]
fn extension_delete(id: String) -> Result<(), String> {
    let global_ext_dir = store::extensions_dir().map_err(|e| e.to_string())?;
    let target = global_ext_dir.join(&id);
    if target.exists() && target.is_dir() {
        std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
    }
    let mut set = load_disabled_extensions();
    set.remove(&id);
    save_disabled_extensions(&set);

    let mut sources = load_extension_sources();
    sources.remove(&id);
    save_extension_sources(&sources);

    Ok(())
}

#[tauri::command]
fn extension_add(source_dir: String) -> Result<ExtensionInfo, String> {
    let src = std::path::PathBuf::from(&source_dir);
    if !src.exists() || !src.is_dir() {
        return Err("Selected path is not a valid directory".to_string());
    }
    let manifest_file = src.join("manifest.json");
    if !manifest_file.exists() {
        return Err("manifest.json not found in the selected folder. Please pick an unpacked Chrome extension folder.".to_string());
    }

    let folder_name = src.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "custom-extension".to_string());

    let global_ext_dir = store::extensions_dir().map_err(|e| e.to_string())?;
    let dest = global_ext_dir.join(&folder_name);

    sync_extension_dir(&src, &dest).map_err(|e| format!("Failed to copy extension folder: {e}"))?;

    let mut sources = load_extension_sources();
    sources.insert(folder_name.clone(), source_dir.clone());
    save_extension_sources(&sources);

    let disabled_set = load_disabled_extensions();
    let enabled = !disabled_set.contains(&folder_name);

    Ok(parse_extension_info(&folder_name, &dest, Some(source_dir), enabled))
}

#[tauri::command]
fn extension_dir() -> Result<String, String> {
    let global_ext_dir = store::extensions_dir().map_err(|e| e.to_string())?;
    Ok(global_ext_dir.to_string_lossy().to_string())
}

#[tauri::command]
fn extension_reload(id: String, source_dir: Option<String>) -> Result<ExtensionInfo, String> {
    let global_ext_dir = store::extensions_dir().map_err(|e| e.to_string())?;
    let dest = global_ext_dir.join(&id);
    if !dest.exists() || !dest.is_dir() {
        return Err(format!("Extension folder '{id}' does not exist in library."));
    }

    let mut sources = load_extension_sources();
    let effective_source: Option<std::path::PathBuf> = if let Some(ref s) = source_dir {
        let path = std::path::PathBuf::from(s);
        if !path.exists() || !path.is_dir() {
            return Err(format!("Source folder '{}' does not exist.", s));
        }
        if !path.join("manifest.json").exists() {
            return Err("manifest.json not found in the selected folder. Please pick an unpacked Chrome extension folder.".to_string());
        }
        sources.insert(id.clone(), s.clone());
        save_extension_sources(&sources);
        Some(path)
    } else if let Some(s) = resolve_extension_source(&id, &mut sources) {
        Some(std::path::PathBuf::from(s))
    } else {
        None
    };

    if let Some(src) = effective_source {
        sync_extension_dir(&src, &dest).map_err(|e| format!("Failed to sync extension files: {e}"))?;
    } else {
        return Err("NO_SOURCE_PATH".to_string());
    }

    let disabled_set = load_disabled_extensions();
    let enabled = !disabled_set.contains(&id);
    let src_path = sources.get(&id).cloned();

    Ok(parse_extension_info(&id, &dest, src_path, enabled))
}

// ---- Autonomous AI Agent ----

static AGENT_CHILD: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

#[derive(serde::Deserialize)]
pub struct AiAgentConfig {
    pub profile_id: Option<String>,
    pub prompt: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
    pub password: Option<String>,
    pub max_steps: Option<u32>,
}

#[tauri::command]
fn ai_agent_start(app: tauri::AppHandle, config: AiAgentConfig) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use tauri::Emitter;

    // Terminate existing agent if running
    if let Ok(mut g) = AGENT_CHILD.lock() {
        if let Some(mut child) = g.take() {
            let _ = child.kill();
        }
    }

    // Get current launcher settings for API port & token
    let s = settings::load().map_err(|e| e.to_string())?;
    let port = s.api_port;
    let secret = s.api_secret;
    let token = api::long_lived_token(&secret).unwrap_or_default();
    let launcher_url = format!("http://127.0.0.1:{port}");

    // Resolve project root and agent script
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let mut project_root = cwd.clone();
    let mut agent_script = project_root.join("agent").join("agent_runner.mjs");

    let found = cwd
        .ancestors()
        .chain(exe_dir.iter().flat_map(|d| d.ancestors()))
        .find_map(|dir| {
            let candidate = dir.join("agent").join("agent_runner.mjs");
            candidate.exists().then(|| (dir.to_path_buf(), candidate))
        });

    if let Some((root, script)) = found {
        project_root = root;
        agent_script = script;
    }

    if !agent_script.exists() {
        return Err(format!("Agent runner script not found at {}", agent_script.display()));
    }

    let mut cmd = Command::new("node");
    cmd.current_dir(&project_root);
    cmd.arg(&agent_script);
    if let Some(pid) = config.profile_id {
        if !pid.is_empty() {
            cmd.arg(format!("--profile-id={pid}"));
        }
    }
    cmd.arg(format!("--prompt={}", config.prompt));
    if let Some(url) = config.base_url {
        if !url.is_empty() {
            cmd.arg(format!("--base-url={url}"));
        }
    }
    if let Some(key) = config.api_key {
        if !key.is_empty() {
            cmd.arg(format!("--api-key={key}"));
        }
    }
    if let Some(m) = config.model {
        if !m.is_empty() {
            cmd.arg(format!("--model={m}"));
        }
    }
    if let Some(p) = config.password {
        if !p.is_empty() {
            cmd.arg(format!("--password={p}"));
        }
    }
    if let Some(steps) = config.max_steps {
        cmd.arg(format!("--max-steps={steps}"));
    }
    cmd.arg(format!("--launcher-url={launcher_url}"));
    cmd.arg(format!("--api-token={token}"));

    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    let mut child = cmd.spawn().map_err(|e| format!("Failed to spawn agent runner: {e}"))?;
    let stdout = child.stdout.take().ok_or("Failed to capture agent stdout")?;

    if let Ok(mut g) = AGENT_CHILD.lock() {
        *g = Some(child);
    }

    // Spawn background reader thread
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if let Ok(l) = line {
                let trimmed = l.trim();
                if trimmed.starts_with('{') && trimmed.ends_with('}') {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                        let _ = app.emit("ai-agent-event", val);
                    }
                } else if !trimmed.is_empty() {
                    let _ = app.emit("ai-agent-event", serde_json::json!({
                        "type": "log",
                        "message": trimmed
                    }));
                }
            }
        }

        // Clean up
        if let Ok(mut g) = AGENT_CHILD.lock() {
            g.take();
        }
        let _ = app.emit("ai-agent-event", serde_json::json!({
            "type": "status",
            "status": "stopped"
        }));
    });

    Ok(())
}

#[tauri::command]
fn ai_agent_stop(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Emitter;
    if let Ok(mut g) = AGENT_CHILD.lock() {
        if let Some(mut child) = g.take() {
            let _ = child.kill();
        }
    }
    let _ = app.emit("ai-agent-event", serde_json::json!({
        "type": "status",
        "status": "stopped"
    }));
    Ok(())
}

#[tauri::command]
fn ai_agent_is_running() -> Result<bool, String> {
    if let Ok(g) = AGENT_CHILD.lock() {
        Ok(g.is_some())
    } else {
        Ok(false)
    }
}

// ---- Profiles ----

#[tauri::command]
fn profile_list() -> Result<Vec<profile::ProfileMeta>, String> {
    profile::list_all().map_err(|e| e.to_string())
}

#[tauri::command]
fn profile_get(id: String) -> Result<Value, String> {
    let mut stored = profile::load_raw(&id).map_err(|e| e.to_string())?;
    // Backfill gpu_preset_id for legacy profiles by matching webgl.renderer.
    if stored.meta.gpu_preset_id.is_none() {
        if let Some(gid) = infer_gpu_preset_id(&stored.config) {
            stored.meta.gpu_preset_id = Some(gid);
            let _ = profile::save_raw(&mut stored);
        }
    }
    serde_json::to_value(stored).map_err(|e| e.to_string())
}

/// Recover library fingerprint id by matching webgl.renderer (+ screen if ambiguous).
fn infer_gpu_preset_id(config: &serde_json::Map<String, Value>) -> Option<String> {
    let renderer = config.get("webgl")?.get("renderer")?.as_str()?;
    let scr = config.get("screen");
    let sw = scr.and_then(|s| s.get("width")).and_then(|v| v.as_i64());
    let sh = scr.and_then(|s| s.get("height")).and_then(|v| v.as_i64());

    let entries = fingerprints::list_all().ok()?;
    let mut renderer_match: Option<String> = None;
    for e in &entries {
        let er = e
            .payload
            .get("webgl")
            .and_then(|w| w.get("renderer"))
            .and_then(|v| v.as_str());
        if er != Some(renderer) {
            continue;
        }
        let es = e.payload.get("screen");
        let ew = es.and_then(|s| s.get("width")).and_then(|v| v.as_i64());
        let eh = es.and_then(|s| s.get("height")).and_then(|v| v.as_i64());
        if sw.is_some() && ew == sw && eh == sh {
            return Some(e.id.clone());
        }
        renderer_match.get_or_insert_with(|| e.id.clone());
    }
    renderer_match
}

// ---- Realistic Sec-CH-UA-Platform-Version pools (spread per profile) ----

// macOS Sonoma 14.x, Sequoia 15.x, Tahoe 26.x.
const MACOS_PLATFORM_VERSIONS: &[&str] = &[
    "14.6.1", "14.7", "14.7.1", "14.7.2",
    "15.4", "15.4.1", "15.5", "15.6", "15.6.1", "15.7",
    "26.0", "26.0.1", "26.1",
];

// Win 10 21H1+ ("10.0.0"), Win 11 21H2..25H2 ("13"–"17"); weighted to 22H2/23H2/24H2.
const WINDOWS_PLATFORM_VERSIONS: &[&str] = &[
    "10.0.0",
    "13.0.0",
    "14.0.0", "14.0.0", "14.0.0",
    "15.0.0", "15.0.0", "15.0.0", "15.0.0",
    "16.0.0", "16.0.0", "16.0.0",
    "17.0.0",
];

// LTS kernels + current mainline.
const LINUX_PLATFORM_VERSIONS: &[&str] = &[
    "5.15.0", "6.1.0", "6.5.0",
    "6.6.0", "6.8.0", "6.10.0", "6.11.0", "6.12.0",
    "6.14.0", "6.15.0", "6.16.0",
];

/// Write a random platform_version into navigator + client_hints; unknown platforms left alone.
pub(crate) fn randomize_platform_version(payload: &mut serde_json::Map<String, Value>) {
    let platform = payload
        .get("navigator")
        .and_then(|n| n.get("platform"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let pool: &[&str] = match platform {
        "macOS"   => MACOS_PLATFORM_VERSIONS,
        "Windows" => WINDOWS_PLATFORM_VERSIONS,
        "Linux"   => LINUX_PLATFORM_VERSIONS,
        _         => return,
    };
    let pick_idx = (uuid::Uuid::new_v4().as_bytes()[0] as usize) % pool.len();
    let version = pool[pick_idx].to_string();

    if let Some(nav) = payload.get_mut("navigator").and_then(|v| v.as_object_mut()) {
        nav.insert("platform_version".into(), Value::String(version.clone()));
    }
    if let Some(ch) = payload.get_mut("client_hints").and_then(|v| v.as_object_mut()) {
        ch.insert("platform_version".into(), Value::String(version));
    }
}

/// Realistic (hardware_concurrency, deviceMemory) combos per Mac model id.
fn mac_hw_configs(model: &str) -> Option<&'static [(u32, u32)]> {
    Some(match model {
        "mac-m1-air13" | "mac-m1-mbp13" | "mac-m1-imac24" => &[(8, 8), (8, 16)],
        "mac-m1-pro-mbp14" | "mac-m1-pro-mbp16" => &[(8, 16), (10, 16), (10, 32)],
        "mac-m1-max-mbp14" | "mac-m1-max-mbp16" => &[(10, 32)],
        "mac-m2-air13" | "mac-m2-air15" | "mac-m2-mbp13" => &[(8, 8), (8, 16)],
        "mac-m2-pro-mbp14" | "mac-m2-pro-mbp16" => &[(10, 16), (12, 16), (12, 32)],
        "mac-m2-max-mbp14" | "mac-m2-max-mbp16" => &[(12, 32)],
        "mac-m3-air13" | "mac-m3-air15" | "mac-m3-mbp14" | "mac-m3-imac24" => {
            &[(8, 8), (8, 16)]
        }
        "mac-m3-pro-mbp14" | "mac-m3-pro-mbp16" => &[(11, 16), (12, 16), (12, 32)],
        "mac-m3-max-mbp14" | "mac-m3-max-mbp16" => &[(14, 32), (16, 32)],
        "mac-m4-air13" | "mac-m4-air15" | "mac-m4-mbp14" | "mac-m4-imac24" => {
            &[(10, 16), (10, 32)]
        }
        "mac-m4-pro-mbp14" | "mac-m4-pro-mbp16" => &[(12, 16), (14, 16), (14, 32)],
        "mac-m4-max-mbp14" | "mac-m4-max-mbp16" => &[(14, 32), (16, 32)],
        "mac-m5-mbp14" => &[(10, 16), (10, 32)],
        _ => return None,
    })
}

/// Host logical CPU count (counts SMT threads); fallback 8.
fn host_logical_cores() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(8)
}

/// Host physical RAM in GiB, best-effort per OS.
fn host_ram_gb() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        return Some((bytes / (1024 * 1024 * 1024)) as u32);
    }
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = s
            .lines()
            .find(|l| l.starts_with("MemTotal:"))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        return Some((kb / (1024 * 1024)) as u32);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // 0x08000000 = CREATE_NO_WINDOW — suppress the brief console flash a GUI
        // app gets when shelling out to a console-subsystem binary.
        let out = std::process::Command::new("wmic")
            .args(["ComputerSystem", "get", "TotalPhysicalMemory"])
            .creation_flags(0x08000000)
            .output()
            .ok()?;
        let txt = String::from_utf8_lossy(&out.stdout);
        let bytes: u64 = txt.lines().filter_map(|l| l.trim().parse::<u64>().ok()).next()?;
        return Some((bytes / (1024 * 1024 * 1024)) as u32);
    }
    #[allow(unreachable_code)]
    None
}

/// Physical RAM rounded to Chrome's {8,16,32} deviceMemory bucket; unknown → 16.
fn host_ram_bucket_gb() -> u32 {
    match host_ram_gb() {
        Some(gb) if gb >= 32 => 32,
        Some(gb) if gb >= 16 => 16,
        Some(_) => 8,
        None => 16,
    }
}

/// Pick (hardware_concurrency, device_memory): Mac → curated table, Win/Linux → host-bracketed.
pub(crate) fn randomize_hardware(payload: &mut serde_json::Map<String, Value>) {
    let model = payload
        .get("_meta")
        .and_then(|m| m.get("gpu_preset_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let platform = payload
        .get("navigator")
        .and_then(|n| n.get("platform"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let pick8 = || uuid::Uuid::new_v4().as_bytes()[0] as usize;

    let (cores, mem): (u32, u32) = if let Some(pool) = mac_hw_configs(model) {
        pool[pick8() % pool.len()]
    } else if platform == "Windows" || platform == "Linux" {
        let c = host_logical_cores();
        // Real x86 logical-core counts (SMT + Intel hybrid); bracket host within [C-4, C+2].
        const X86_CORES: [u32; 9] = [4, 6, 8, 12, 16, 20, 24, 28, 32];
        let lo = c.saturating_sub(4);
        let hi = c + 2;
        let cand: Vec<u32> = X86_CORES
            .into_iter()
            .filter(|&n| n >= lo && n <= hi)
            .collect();
        let cores = if cand.is_empty() {
            X86_CORES
                .into_iter()
                .min_by_key(|&n| (n as i64 - c as i64).abs())
                .unwrap()
        } else {
            cand[pick8() % cand.len()]
        };
        // deviceMemory: core-tied floor and host-RAM ceiling.
        let real = host_ram_bucket_gb();
        let floor = if cores >= 12 { 16 } else { 8 };
        let mem_cand: Vec<u32> = [8u32, 16, 32]
            .into_iter()
            .filter(|&m| m >= floor && m <= real)
            .collect();
        let mem = if mem_cand.is_empty() {
            real
        } else {
            mem_cand[pick8() % mem_cand.len()]
        };
        (cores, mem)
    } else {
        return;
    };

    if let Some(nav) = payload.get_mut("navigator").and_then(|v| v.as_object_mut()) {
        nav.insert("hardware_concurrency".into(), Value::from(cores));
        nav.insert("device_memory".into(), Value::from(mem));
    }
}

/// Clamp profile.screen to the real display when it's smaller than the FP claim.
/// On Win/Linux always use the real display (presets rarely match user monitors).
fn clamp_screen_to_real_display(
    window: &tauri::WebviewWindow,
    payload: &mut serde_json::Map<String, Value>,
) {
    let Some(monitor) = window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten())
    else {
        eprintln!("[launcher] display: no monitor info — screen clamp skipped");
        return;
    };
    let scale = monitor.scale_factor();
    if scale <= 0.0 {
        eprintln!("[launcher] display: bad scale_factor {scale} — screen clamp skipped");
        return;
    }
    let phys = monitor.size();
    let real_w = (phys.width as f64 / scale).round() as i64;
    let real_h = (phys.height as f64 / scale).round() as i64;
    eprintln!(
        "[launcher] display: name={:?} physical={}x{} scale={} -> logical={}x{}",
        monitor.name(), phys.width, phys.height, scale, real_w, real_h
    );
    if real_w <= 0 || real_h <= 0 {
        return;
    }

    let Some(scr) = payload.get("screen").and_then(|v| v.as_object()) else {
        eprintln!("[launcher] display: profile has no `screen` block — clamp skipped");
        return;
    };
    let fp_w = scr.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
    let fp_h = scr.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
    eprintln!("[launcher] display: fingerprint screen={fp_w}x{fp_h}");
    if fp_w <= 0 || fp_h <= 0 {
        return;
    }
    // macOS keeps curated FP unless real display smaller; Win/Linux always uses real.
    if cfg!(target_os = "macos") {
        if real_w >= fp_w && real_h >= fp_h {
            eprintln!(
                "[launcher] display: real {real_w}x{real_h} >= fp {fp_w}x{fp_h} — keeping FP screen (macOS)"
            );
            return;
        }
    }

    // Preserve FP menubar/dock insets for avail_*.
    let fp_avail_w = scr.get("avail_width").and_then(|v| v.as_i64()).unwrap_or(fp_w);
    let fp_avail_h = scr.get("avail_height").and_then(|v| v.as_i64()).unwrap_or(fp_h);
    let chrome_w = (fp_w - fp_avail_w).max(0);
    let chrome_h = (fp_h - fp_avail_h).max(0);
    let avail_w = (real_w - chrome_w).max(1);
    let avail_h = (real_h - chrome_h).max(1);

    if let Some(scr_mut) = payload.get_mut("screen").and_then(|v| v.as_object_mut()) {
        scr_mut.insert("width".into(), Value::from(real_w));
        scr_mut.insert("height".into(), Value::from(real_h));
        scr_mut.insert("avail_width".into(), Value::from(avail_w));
        scr_mut.insert("avail_height".into(), Value::from(avail_h));
        scr_mut.insert("device_pixel_ratio".into(), Value::from(scale));
    }
    // Keep window inside the avail area.
    if let Some(win) = payload.get_mut("window").and_then(|v| v.as_object_mut()) {
        win.insert("outer_width".into(), Value::from(avail_w));
        win.insert("inner_width".into(), Value::from(avail_w));
        let outer_h = (avail_h - 1).max(1);
        win.insert("outer_height".into(), Value::from(outer_h));
        win.insert("inner_height".into(), Value::from((outer_h - 87).max(1)));
    }
    eprintln!(
        "[launcher] display: CLAMPED screen to real {real_w}x{real_h} \
         (avail {avail_w}x{avail_h}, dpr {scale}) — FP claimed {fp_w}x{fp_h}"
    );
}

#[tauri::command]
fn profile_save(
    window: tauri::WebviewWindow,
    payload: Value,
) -> Result<profile::ProfileMeta, String> {
    // UI saves enrich new profiles; the API persists verbatim.
    save_profile_core(Some(&window), payload, true)
}

/// Enrich a new profile in place: platform_version, hardware, screen clamp.
pub fn enrich_new_config(
    window: Option<&tauri::WebviewWindow>,
    obj: &mut serde_json::Map<String, Value>,
) {
    randomize_platform_version(obj);
    randomize_hardware(obj);
    if let Some(w) = window {
        clamp_screen_to_real_display(w, obj);
    }
}

/// Core of `profile_save` callable without Tauri context; `enrich=false` stores verbatim.
pub fn save_profile_core(
    window: Option<&tauri::WebviewWindow>,
    payload: Value,
    enrich: bool,
) -> Result<profile::ProfileMeta, String> {
    let mut payload = payload;

    let is_new = payload
        .get("_meta")
        .and_then(|m| m.get("id"))
        .and_then(|v| v.as_str())
        .map(|s| s.is_empty())
        .unwrap_or(true);
    if is_new && enrich {
        if let Some(obj) = payload.as_object_mut() {
            enrich_new_config(window, obj);
        }
    }

    let mut stored: profile::StoredProfile =
        serde_json::from_value(payload).map_err(|e| e.to_string())?;
    profile::save_raw(&mut stored).map_err(|e| e.to_string())?;
    let name = stored
        .config
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("(unnamed)")
        .to_string();
    let notes = stored
        .config
        .get("notes")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(profile::ProfileMeta {
        id: stored.meta.id,
        name,
        notes,
        proxy_id: stored.meta.proxy_id,
        last_launched_at: stored.meta.last_launched_at,
        created_at: stored.meta.created_at,
        pinned: stored.meta.pinned,
        folder: stored.meta.folder,
        total_runtime_ms: stored.meta.total_runtime_ms,
    })
}

#[tauri::command]
fn profile_delete(id: String) -> Result<(), String> {
    profile::delete(&id).map_err(|e| e.to_string())
}

#[tauri::command]
fn profile_bind_proxy(profile_id: String, proxy_id: Option<String>) -> Result<(), String> {
    let mut p = profile::load_raw(&profile_id).map_err(|e| e.to_string())?;
    p.meta.proxy_id = proxy_id;
    profile::save_raw(&mut p).map_err(|e| e.to_string())
}

#[tauri::command]
fn profile_clone(id: String) -> Result<profile::ProfileMeta, String> {
    profile::clone_profile(&id).map_err(|e| e.to_string())
}

/// Import profiles verbatim under fresh ids; returns the count.
#[tauri::command]
fn profile_import(payloads: Vec<Value>, default_folder: Option<String>) -> Result<usize, String> {
    let mut n = 0;
    for mut payload in payloads {
        if let Some(obj) = payload.as_object_mut() {
            match obj.get_mut("_meta").and_then(|m| m.as_object_mut()) {
                Some(meta) => {
                    meta.insert("id".into(), Value::String(String::new()));
                    if let Some(ref df) = default_folder {
                        if !df.is_empty() {
                            let curr_folder = meta.get("folder").and_then(|v| v.as_str()).unwrap_or("");
                            if curr_folder.is_empty() {
                                meta.insert("folder".into(), Value::String(df.clone()));
                            }
                        }
                    }
                }
                None => {
                    let mut meta = serde_json::json!({ "id": "" });
                    if let Some(ref df) = default_folder {
                        if !df.is_empty() {
                            meta["folder"] = Value::String(df.clone());
                        }
                    }
                    obj.insert("_meta".into(), meta);
                }
            }
        }
        save_profile_core(None, payload, false)?;
        n += 1;
    }
    notify_store_changed("profiles");
    Ok(n)
}

#[tauri::command]
fn folder_export(folder: String) -> Result<Vec<Value>, String> {
    let list = profile::load_folder_profiles(&folder).map_err(|e| e.to_string())?;
    let vals: Vec<Value> = list.into_iter().filter_map(|p| serde_json::to_value(p).ok()).collect();
    Ok(vals)
}

#[tauri::command]
fn folder_export_to_file(folder: String, path: String) -> Result<usize, String> {
    let list = profile::load_folder_profiles(&folder).map_err(|e| e.to_string())?;
    let count = list.len();
    let json = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(count)
}

#[tauri::command]
fn profiles_export_to_file(ids: Vec<String>, path: String) -> Result<usize, String> {
    let mut list = Vec::new();
    for id in ids {
        if let Ok(stored) = profile::load_raw(&id) {
            list.push(stored);
        }
    }
    let count = list.len();
    let json = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(count)
}

#[tauri::command]
fn profile_import_from_file(path: String, default_folder: Option<String>) -> Result<usize, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let data: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let payloads: Vec<Value> = match data {
        Value::Array(arr) => arr,
        Value::Object(_) => vec![data],
        _ => return Err("Invalid JSON format: expected an object or array of profiles".into()),
    };
    profile_import(payloads, default_folder)
}

#[tauri::command]
fn group_export_zip(folder: String, path: String) -> Result<group_zip::GroupExportSummary, String> {
    group_zip::export_group_to_zip(&folder, std::path::Path::new(&path)).map_err(|e| e.to_string())
}

#[tauri::command]
fn group_import_zip(path: String, folder_override: Option<String>) -> Result<group_zip::GroupImportSummary, String> {
    group_zip::import_group_from_zip(std::path::Path::new(&path), folder_override).map_err(|e| e.to_string())
}

// ---- Clipboard (via tauri-plugin-clipboard-manager; webview navigator.clipboard throws) ----

#[tauri::command]
fn clipboard_write(app: tauri::AppHandle, text: String) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}

#[tauri::command]
fn clipboard_read(app: tauri::AppHandle) -> Result<String, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().read_text().map_err(|e| e.to_string())
}

#[tauri::command]
fn profile_set_pin(id: String, pinned: bool) -> Result<(), String> {
    profile::set_pin(&id, pinned).map_err(|e| e.to_string())
}

#[tauri::command]
fn profile_set_folder(id: String, folder: String) -> Result<(), String> {
    profile::set_folder(&id, &folder).map_err(|e| e.to_string())
}

/// Rename folder (retag profiles); returns count.
#[tauri::command]
fn folder_rename(old: String, new: String) -> Result<usize, String> {
    let n = profile::rename_folder(&old, &new).map_err(|e| e.to_string())?;
    notify_store_changed("profiles");
    Ok(n)
}

/// Delete folder; `delete_profiles` true → remove, false → unfile.
#[tauri::command]
fn folder_delete(folder: String, delete_profiles: bool) -> Result<usize, String> {
    let n = profile::delete_folder(&folder, delete_profiles).map_err(|e| e.to_string())?;
    notify_store_changed("profiles");
    Ok(n)
}

/// Host OS in fingerprint-library vocabulary (macOS/Windows/Linux).
#[tauri::command]
fn host_platform() -> String {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
    .to_string()
}

#[tauri::command]
fn profile_create_from_template(
    window: tauri::WebviewWindow,
    template_id: String,
) -> Result<profile::ProfileMeta, String> {
    create_from_fingerprint_core(Some(&window), &template_id)
}

/// Merge library fingerprint into fresh profile map; tz/lang/geo set to "auto" sentinel.
pub fn merge_library_fingerprint(
    template_id: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let entry = fingerprints::get(template_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("unknown fingerprint id: {template_id}"))?;

    let mut merged = serde_json::Map::new();
    merged.insert(
        "_meta".into(),
        serde_json::json!({
            "id": "",
            "proxy_id": null,
            "last_launched_at": null,
            "gpu_preset_id": entry.id,
        }),
    );
    if let Some(o) = entry.payload.as_object() {
        for (k, v) in o {
            if k == "_meta" { continue; }
            merged.insert(k.clone(), v.clone());
        }
    }

    // launch-time resolver fills tz/lang/geo from the bound proxy
    merged.insert("timezone".into(), Value::String("auto".into()));
    if let Some(nav) = merged.get_mut("navigator").and_then(|v| v.as_object_mut()) {
        nav.insert("language".into(), Value::String("auto".into()));
        nav.remove("accept_language");
        nav.remove("languages");
    }
    merged.insert("geolocation".into(), serde_json::json!({ "mode": "auto" }));
    Ok(merged)
}

/// Build + persist a profile from a library fingerprint id (UI template path).
pub fn create_from_fingerprint_core(
    window: Option<&tauri::WebviewWindow>,
    template_id: &str,
) -> Result<profile::ProfileMeta, String> {
    let merged = merge_library_fingerprint(template_id)?;
    save_profile_core(window, Value::Object(merged), true)
}

/// Produce uniquified fingerprint config WITHOUT persisting (API get-new-fingerprint).
pub fn build_fingerprint_config(
    window: Option<&tauri::WebviewWindow>,
    template_id: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut merged = merge_library_fingerprint(template_id)?;
    enrich_new_config(window, &mut merged);
    ensure_default_noise(&mut merged);
    Ok(merged)
}

/// Add the UI's default noise block (every vector present, disabled, seed 0 —
/// the sentinel `save_raw` fills per-profile) when a config carries none, so
/// API/SDK profiles match UI profiles and get a unique seed instead of none.
pub fn ensure_default_noise(cfg: &mut serde_json::Map<String, Value>) {
    if cfg.contains_key("noise") {
        return;
    }
    cfg.insert(
        "noise".into(),
        serde_json::json!({
            "canvas":       { "enabled": false, "seed": 0 },
            "webgl":        { "enabled": false, "seed": 0, "intensity": 0 },
            "audio":        { "enabled": false, "seed": 0 },
            "client_rects": { "enabled": false, "seed": 0, "max_offset": 0 },
            "sensors":      { "enabled": false, "seed": 0 },
            "fonts":        { "enabled": false, "seed": 0 }
        }),
    );
}

#[derive(serde::Serialize)]
pub struct PresetEnrichPicks {
    pub hardware_concurrency: u32,
    pub device_memory: u32,
    pub platform_version: Option<String>,
}

/// Editor preview: draw a fresh hw + platform_version triple from the same tables save uses.
#[tauri::command]
fn enrich_picks_for_preset(preset_id: String) -> Result<PresetEnrichPicks, String> {
    let entry = fingerprints::get(&preset_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("unknown fingerprint id: {preset_id}"))?;
    let platform = if !entry.platform.is_empty() {
        entry.platform.clone()
    } else {
        entry
            .payload
            .get("navigator")
            .and_then(|n| n.get("platform"))
            .and_then(|v| v.as_str())
            .unwrap_or("Windows")
            .to_string()
    };
    let mut payload = serde_json::Map::new();
    payload.insert(
        "_meta".into(),
        serde_json::json!({ "gpu_preset_id": preset_id }),
    );
    payload.insert(
        "navigator".into(),
        serde_json::json!({ "platform": platform }),
    );
    // Mirror enrich_new_config order: platform_version first, then hardware.
    randomize_platform_version(&mut payload);
    randomize_hardware(&mut payload);
    let nav = payload
        .get("navigator")
        .and_then(|v| v.as_object())
        .ok_or("internal: navigator missing after randomize")?;

    // Check if preset specifies exact real hardware concurrency/memory (e.g. from clearcote)
    let cores = entry
        .payload
        .get("hardware_concurrency")
        .or_else(|| entry.payload.get("navigator").and_then(|n| n.get("hardware_concurrency")))
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or_else(|| {
            nav.get("hardware_concurrency")
                .and_then(|v| v.as_u64())
                .unwrap_or(8) as u32
        });

    let mem = entry
        .payload
        .get("device_memory")
        .or_else(|| entry.payload.get("navigator").and_then(|n| n.get("device_memory")))
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or_else(|| {
            nav.get("device_memory")
                .and_then(|v| v.as_u64())
                .unwrap_or(8) as u32
        });

    let pv = nav
        .get("platform_version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(PresetEnrichPicks {
        hardware_concurrency: cores,
        device_memory: mem,
        platform_version: pv,
    })
}

// ---- Fingerprint library ----

#[tauri::command]
async fn fingerprint_list() -> Result<Vec<fingerprints::LibraryEntry>, String> {
    tokio::task::spawn_blocking(fingerprints::list_all)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn fingerprint_get(id: String) -> Result<Option<fingerprints::LibraryEntry>, String> {
    fingerprints::get(&id).map_err(|e| e.to_string())
}

#[tauri::command]
fn fingerprint_import(json_text: String, id_hint: Option<String>) -> Result<fingerprints::LibraryEntry, String> {
    fingerprints::import(&json_text, id_hint).map_err(|e| e.to_string())
}

#[tauri::command]
fn fingerprint_delete(id: String) -> Result<(), String> {
    fingerprints::delete(&id).map_err(|e| e.to_string())
}

/// Path to fingerprint library dir (UI "Open library folder").
#[tauri::command]
fn fingerprint_dir() -> Result<String, String> {
    store::fingerprints_dir()
        .map(|p| p.display().to_string())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn read_text_file(path: String) -> Result<String, String> {
    std::fs::read_to_string(&path).map_err(|e| e.to_string())
}

// ---- Process tracker ----

#[tauri::command]
fn process_list() -> Vec<process::RunningProfile> {
    process::Tracker::shared().running()
}

#[tauri::command]
async fn process_kill(profile_id: String) -> Result<bool, String> {
    process::Tracker::shared()
        .kill(&profile_id)
        .await
        .map_err(|e| e.to_string())
}

// ---- Proxies ----

#[tauri::command]
fn proxy_list() -> Result<Vec<proxy::ProxyEntry>, String> {
    // Newest-first display order; internal paths still read raw on-disk order.
    let mut list = proxy::list().map_err(|e| e.to_string())?;
    list.reverse();
    Ok(list)
}

#[tauri::command]
fn proxy_save(entry: proxy::ProxyEntry) -> Result<proxy::ProxyEntry, String> {
    proxy::upsert(entry).map_err(|e| e.to_string())
}

#[tauri::command]
fn proxy_delete(id: String) -> Result<(), String> {
    proxy::delete(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn proxy_check(entry: proxy::ProxyEntry) -> Result<u128, String> {
    proxy::probe(&entry).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn proxy_check_udp(entry: proxy::ProxyEntry) -> Result<u128, String> {
    proxy::probe_udp(&entry).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn proxy_geo(entry: proxy::ProxyEntry, provider: Option<String>) -> Result<proxy::GeoInfo, String> {
    proxy::geo_check(&entry, provider).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn proxy_full_test(entry: proxy::ProxyEntry) -> Result<proxy::TestSnapshot, String> {
    proxy::full_test(&entry).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn proxy_test_https_ssl(entry: proxy::ProxyEntry) -> Result<u128, String> {
    proxy::test_https_ssl(&entry, 1500).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn proxy_check_and_clean() -> Result<proxy::CleanReport, String> {
    let report = proxy::check_and_clean(1500).await.map_err(|e| e.to_string())?;
    crate::notify_store_changed("proxies");
    Ok(report)
}

#[tauri::command]
fn proxy_history(id: String) -> Result<Vec<proxy::TestSnapshot>, String> {
    proxy::history(&id).map_err(|e| e.to_string())
}

#[tauri::command]
fn proxy_last_test(id: String) -> Option<proxy::TestSnapshot> {
    proxy::latest_test(&id)
}

#[tauri::command]
fn proxy_bulk_import(text: String, kind: String) -> Result<usize, String> {
    let default_kind = match kind.as_str() {
        "http" => proxy::ProxyKind::Http,
        "https" => proxy::ProxyKind::Https,
        _ => proxy::ProxyKind::Socks5,
    };
    let parsed = proxy::parse_bulk(&text, default_kind);
    proxy::bulk_save(parsed).map_err(|e| e.to_string())
}

/// Parse bulk-import text without saving (preview list with per-row test).
#[tauri::command]
fn proxy_bulk_parse(text: String, kind: String) -> Vec<proxy::ProxyEntry> {
    let default_kind = match kind.as_str() {
        "http" => proxy::ProxyKind::Http,
        "https" => proxy::ProxyKind::Https,
        _ => proxy::ProxyKind::Socks5,
    };
    proxy::parse_bulk(&text, default_kind)
}

/// Persist pre-tested proxies (bulk dialog).
#[tauri::command]
fn proxy_bulk_save(entries: Vec<proxy::ProxyEntry>) -> Result<usize, String> {
    proxy::bulk_save(entries).map_err(|e| e.to_string())
}

#[tauri::command]
fn proxy_set_folder(id: String, folder: String) -> Result<(), String> {
    proxy::set_folder(&id, &folder).map_err(|e| e.to_string())?;
    crate::notify_store_changed("proxies");
    Ok(())
}

#[tauri::command]
fn proxy_folder_rename(old: String, new: String) -> Result<usize, String> {
    let count = proxy::rename_folder(&old, &new).map_err(|e| e.to_string())?;
    crate::notify_store_changed("proxies");
    Ok(count)
}

#[tauri::command]
fn proxy_folder_delete(folder: String, delete_proxies: bool) -> Result<usize, String> {
    let count = proxy::delete_folder(&folder, delete_proxies).map_err(|e| e.to_string())?;
    crate::notify_store_changed("proxies");
    Ok(count)
}

// ---- Launcher ----

#[tauri::command]
async fn launch(profile_id: String) -> Result<u32, String> {
    // UI launches: no CDP, headed.
    launch::launch_profile(&profile_id, false, false)
        .await
        .map(|o| o.pid)
        .map_err(|e| e.to_string())
}

// ---- Cookies ----

/// True if profile has a running browser process.
pub fn is_profile_running(profile_id: &str) -> bool {
    process::Tracker::shared()
        .running()
        .iter()
        .any(|r| r.profile_id == profile_id)
}

#[tauri::command]
fn cookies_export(profile_id: String) -> Result<Vec<cookies::Cookie>, String> {
    cookies::export(&profile_id).map_err(|e| e.to_string())
}

/// Export cookies to a user-picked path; returns count written.
#[tauri::command]
fn cookies_export_to_file(profile_id: String, path: String) -> Result<usize, String> {
    let cookies = cookies::export(&profile_id).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&cookies).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(cookies.len())
}

#[tauri::command]
fn cookies_import(profile_id: String, cookies: Vec<cookies::Cookie>) -> Result<usize, String> {
    // Running browser would clobber the import on exit.
    if is_profile_running(&profile_id) {
        return Err("stop the profile before importing cookies".into());
    }
    cookies::import(&profile_id, &cookies).map_err(|e| e.to_string())
}

// ---- Settings ----

#[tauri::command]
fn settings_get() -> Result<settings::Settings, String> {
    settings::load().map_err(|e| e.to_string())
}

#[tauri::command]
fn settings_save(value: settings::Settings) -> Result<(), String> {
    settings::save(&value).map_err(|e| e.to_string())
}

// ---- Automation API ----

/// API connection info: base URL + permanent Bearer JWT (no raw key exposed).
#[tauri::command]
fn api_info() -> Result<Value, String> {
    let s = settings::ensure_secret().map_err(|e| e.to_string())?;
    let token = api::long_lived_token(&s.api_secret)?;
    Ok(serde_json::json!({
        "enabled": s.api_enabled,
        "port": s.api_port,
        "base_url": format!("http://127.0.0.1:{}", s.api_port),
        "token": token,
    }))
}

/// Rotate API secret; live-swap on running server invalidates prior tokens.
#[tauri::command]
fn api_regenerate_token() -> Result<Value, String> {
    let mut s = settings::load().map_err(|e| e.to_string())?;
    s.api_secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    settings::save(&s).map_err(|e| e.to_string())?;
    api::set_secret(&s.api_secret);
    let token = api::long_lived_token(&s.api_secret)?;
    Ok(serde_json::json!({
        "enabled": s.api_enabled,
        "port": s.api_port,
        "base_url": format!("http://127.0.0.1:{}", s.api_port),
        "token": token,
    }))
}

// ---- ProxyShard billing API ----

/// Saved billing-API key (empty string when unset).
#[tauri::command]
fn ps_get_key() -> Result<String, String> {
    psapi::get_key().map_err(|e| e.to_string())
}

#[tauri::command]
fn ps_set_key(key: String) -> Result<(), String> {
    psapi::set_key(key).map_err(|e| e.to_string())
}

/// Account profile (email, active_orders, wallet_balance cents) — also acts
/// as the "is the key valid?" probe.
#[tauri::command]
async fn ps_me() -> Result<Value, String> {
    psapi::call("GET", "/user/api/me", &[], None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_orders(status: String, offset: Option<i64>, limit: Option<i64>) -> Result<Value, String> {
    let mut q = vec![("status".to_string(), status)];
    if let Some(o) = offset {
        q.push(("offset".into(), o.to_string()));
    }
    if let Some(l) = limit {
        q.push(("limit".into(), l.to_string()));
    }
    psapi::call("GET", "/user/api/orders", &q, None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_order(id: i64) -> Result<Value, String> {
    psapi::call("GET", &format!("/user/api/orders/{id}"), &[], None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_active(order_id: i64) -> Result<Value, String> {
    psapi::call(
        "GET",
        "/user/api/proxies/active",
        &[("order_id".into(), order_id.to_string())],
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

/// Pull an order's active proxies into the local proxy list. Returns count added.
#[tauri::command]
async fn ps_import_order(order_id: i64, kind: String) -> Result<usize, String> {
    psapi::import_order_proxies(order_id, kind)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_products() -> Result<Value, String> {
    psapi::call("GET", "/user/api/proxies/products", &[], None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_available_count() -> Result<Value, String> {
    psapi::call("GET", "/user/api/proxies/available-count", &[], None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_calculate(
    product: String,
    location: Option<String>,
    cycle: Option<String>,
    quantity: Option<i64>,
    promo_code: Option<String>,
    addons_json: Option<String>,
) -> Result<Value, String> {
    let mut q = vec![("product".to_string(), product)];
    if let Some(v) = location.filter(|s| !s.is_empty()) {
        q.push(("location".into(), v));
    }
    if let Some(v) = cycle.filter(|s| !s.is_empty()) {
        q.push(("cycle".into(), v));
    }
    if let Some(v) = quantity {
        q.push(("quantity".into(), v.to_string()));
    }
    if let Some(v) = promo_code.filter(|s| !s.is_empty()) {
        q.push(("promo_code".into(), v));
    }
    // JSON array of add-ons, e.g. [{"addon_key":"p0f_slots","qty":5}].
    // reqwest URL-encodes the value.
    if let Some(v) = addons_json.filter(|s| !s.is_empty()) {
        q.push(("addons_json".into(), v));
    }
    psapi::call("GET", "/user/api/orders/calculate", &q, None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_purchase(body: Value) -> Result<Value, String> {
    psapi::call("POST", "/user/api/orders/purchase", &[], Some(body))
        .await
        .map_err(|e| e.to_string())
}

/// Buy extra GB of residential traffic for an order.
#[tauri::command]
async fn ps_add_bandwidth(id: i64, amount: i64, promo_code: Option<String>) -> Result<Value, String> {
    let mut body = serde_json::json!({ "amount": amount });
    if let Some(p) = promo_code.filter(|s| !s.is_empty()) {
        body["promo_code"] = Value::String(p);
    }
    psapi::call(
        "POST",
        &format!("/user/api/orders/{id}/add-bandwidth"),
        &[],
        Some(body),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Account-owner traffic for a residential proxy type ("standart" | "premium").
#[tauri::command]
async fn ps_profile_traffic(proxy_type: String) -> Result<Value, String> {
    psapi::call(
        "GET",
        "/user/api/proxies/profile",
        &[("proxy_type".into(), proxy_type)],
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_renew(id: i64) -> Result<Value, String> {
    psapi::call("POST", &format!("/user/api/orders/{id}/renew"), &[], None)
        .await
        .map_err(|e| e.to_string())
}

/// Residential location reference data (for the proxy generator).
#[tauri::command]
async fn ps_countries(proxy_type: String) -> Result<Value, String> {
    psapi::call(
        "GET",
        "/user/api/proxies/countries",
        &[("proxy_type".into(), proxy_type)],
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_regions(proxy_type: String, country_code: String) -> Result<Value, String> {
    psapi::call(
        "GET",
        "/user/api/proxies/regions",
        &[
            ("proxy_type".into(), proxy_type),
            ("country_code".into(), country_code),
        ],
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn ps_cities(proxy_type: String, country_code: String, region_code: String) -> Result<Value, String> {
    psapi::call(
        "GET",
        "/user/api/proxies/cities",
        &[
            ("proxy_type".into(), proxy_type),
            ("country_code".into(), country_code),
            ("region_code".into(), region_code),
        ],
        None,
    )
    .await
    .map_err(|e| e.to_string())
}

/// Assign OS-fingerprint signatures to proxy IPs (consumes p0f slots).
/// `items` is an array of `{ ip, signature }`.
#[tauri::command]
async fn ps_signature_set(order_id: i64, items: Value) -> Result<Value, String> {
    psapi::call(
        "POST",
        &format!("/user/api/orders/{order_id}/signature/set"),
        &[],
        Some(serde_json::json!({ "items": items })),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Set/clear an order's tag.
#[tauri::command]
async fn ps_set_tag(id: i64, tag: String) -> Result<Value, String> {
    psapi::call(
        "POST",
        &format!("/user/api/orders/{id}/tag"),
        &[],
        Some(serde_json::json!({ "tag": tag })),
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Bring the main window back from the tray / minimized state and focus it.
fn show_main_window(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub fn run() {
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default();

    #[cfg(not(debug_assertions))]
    {
        // Trong Release build: Ngăn mở nhiều instance
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_main_window(app);
        }));
    }

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let to_tray = settings::load().map(|s| s.minimize_to_tray).unwrap_or(true);
                if window.label() == "main" && to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            profile_list,
            profile_get,
            profile_save,
            profile_delete,
            profile_bind_proxy,
            profile_clone,
            profile_import,
            profile_import_from_file,
            folder_export,
            folder_export_to_file,
            profiles_export_to_file,
            group_export_zip,
            group_import_zip,
            clipboard_write,
            clipboard_read,
            profile_set_pin,
            profile_set_folder,
            folder_rename,
            folder_delete,
            host_platform,
            profile_create_from_template,
            enrich_picks_for_preset,
            fingerprint_list,
            fingerprint_get,
            fingerprint_import,
            fingerprint_delete,
            fingerprint_dir,
            read_text_file,
            process_list,
            process_kill,
            proxy_list,
            proxy_save,
            proxy_delete,
            proxy_check,
            proxy_check_udp,
            proxy_geo,
            proxy_full_test,
            proxy_test_https_ssl,
            proxy_check_and_clean,
            proxy_history,
            proxy_last_test,
            proxy_bulk_import,
            proxy_bulk_parse,
            proxy_bulk_save,
            proxy_set_folder,
            proxy_folder_rename,
            proxy_folder_delete,
            launch,
            settings_get,
            settings_save,
            api_info,
            api_regenerate_token,
            ps_get_key,
            ps_set_key,
            ps_me,
            ps_orders,
            ps_order,
            ps_active,
            ps_import_order,
            ps_products,
            ps_available_count,
            ps_calculate,
            ps_purchase,
            ps_add_bandwidth,
            ps_profile_traffic,
            ps_renew,
            ps_set_tag,
            ps_countries,
            ps_regions,
            ps_cities,
            ps_signature_set,
            cookies_export,
            cookies_export_to_file,
            cookies_import,
            mcp_download,
            extension_list,
            extension_add,
            extension_delete,
            extension_toggle,
            extension_reload,
            extension_dir,
            ai_agent_start,
            ai_agent_stop,
            ai_agent_is_running,
            runtime::runtime_status,
            runtime::runtime_install,
            runtime::launcher_update_check,
        ])
        .setup(|app| {
            let _ = APP_HANDLE.set(app.handle().clone());

            {
                use tauri::menu::{Menu, MenuItem};
                use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
                let show = MenuItem::with_id(app, "tray_show", "Show Launcher", true, None::<&str>)?;
                let quit = MenuItem::with_id(app, "tray_quit", "Quit", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&show, &quit])?;
                if let Some(icon) = app.default_window_icon().cloned() {
                    TrayIconBuilder::with_id("main")
                        .icon(icon)
                        .tooltip("ShardX Launcher")
                        .menu(&menu)
                        .show_menu_on_left_click(false)
                        .on_menu_event(|app, e| match e.id.as_ref() {
                            "tray_show" => show_main_window(app),
                            "tray_quit" => app.exit(0),
                            _ => {}
                        })
                        .on_tray_icon_event(|tray, e| {
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            } = e
                            {
                                show_main_window(tray.app_handle());
                            }
                        })
                        .build(app)?;
                }
            }

            // Win/Linux: strip native caption since macOS-only titleBarStyle:Overlay leaves it.
            #[cfg(not(target_os = "macos"))]
            {
                use tauri::Manager;
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_decorations(false);
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            #[cfg(target_os = "macos")]
            {
                use tauri::Manager;
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }

            // Migrate already-created profiles' UA + client_hints to the
            // current engine version (independent of the fingerprint seed).
            tauri::async_runtime::spawn(async {
                runtime::ensure_profiles_migrated().await;
            });

            // Pre-warm fingerprints library index into memory concurrently on startup.
            tauri::async_runtime::spawn(async {
                let _ = tokio::task::spawn_blocking(crate::fingerprints::list_all).await;
            });

            // Clean up temporary profiles from crashed runs.
            match profile::purge_temporary() {
                Ok(n) if n > 0 => eprintln!("[launcher] purged {n} stale temporary profile(s)"),
                Ok(_) => {}
                Err(e) => eprintln!("[launcher] temporary purge failed: {e}"),
            }

            // API task on the shared tokio runtime.
            match settings::ensure_secret() {
                Ok(s) if s.api_enabled => {
                    let (secret, port) = (s.api_secret.clone(), s.api_port);
                    tauri::async_runtime::spawn(async move {
                        api::serve(secret, port).await;
                    });
                }
                Ok(_) => eprintln!("[launcher] automation API disabled in settings"),
                Err(e) => eprintln!("[launcher] API secret init failed: {e}"),
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
