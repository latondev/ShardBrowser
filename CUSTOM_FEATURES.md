# Tổng Hợp Tính Năng Custom — ShardBrowser (Migration Guide cho AI)

> **Mục đích tài liệu:** Ghi lại toàn bộ các tính năng custom, chỉnh sửa Backend/Frontend, tối ưu build và thư mục công cụ riêng đã thêm trên nền `ProxyShard/ShardBrowser` (từ commit gốc `ac8603c` ~ `v2.0.0` đến `HEAD` `939663c` + cấu hình local hiện tại).
> Sau khi cập nhật code mới nhất từ `upstream` (`ProxyShard/ShardBrowser` `v2.1.6+` / Chrome `158`), chỉ cần đưa file này cho AI để port lại đầy đủ mà không bỏ sót tính năng và không phá hỏng các bản vá chống phát hiện (anti-detect) của bản mới.

---

## Quy tắc dành cho AI khi port lên Upstream (`v2.1.6+`)

1. **Kiểm tra code upstream trước khi code:** Bản upstream `v2.1.0` – `v2.1.6+` đã refactor lớn giao diện (`ProfileFormDialog`, side panel, Settings), thêm **Extension Library**, **Team Server**, **Trash**, **Automation Builder** và **Chrome 158**. Luôn đọc code mới của upstream trước để **tích hợp / mở rộng** vào kiến trúc mới, tuyệt đối không copy-paste đè file cũ.
2. **Không phá anti-detect của Chrome 158:** Chú ý các cảnh báo ở mục `proxy.rs` và `launch.rs` bên dưới.
3. **Giữ nguyên các thư mục độc lập** (`Testing/`, `DesployGit/`, `agent/`, `ExtensionGit/`, `FingerprintGen/`).

---

## 1. Cấu Hình Build, Dev Workflow & Runtime (Ưu tiên làm trước)

### 1.1. Build 32 luồng (CPU i9-14th gen)
- **Tạo mới `.cargo/config.toml`** ở root repo:
  ```toml
  [build]
  jobs = 32

  [env]
  CMAKE_BUILD_PARALLEL_LEVEL = "32"
  ```
- **Cập nhật `src-tauri/Cargo.toml`**:
  - Thêm dependency `rayon = "1.10"` (dùng cho quét song song thư viện Fingerprint).
  - Thêm profile tối ưu tốc độ compile & link trên Windows:
    ```toml
    [profile.dev]
    incremental = true
    codegen-units = 256
    debug = "line-tables-only"

    [profile.release]
    codegen-units = 32
    ```

### 1.2. Script chạy Dev `.exe` độc lập (build 1 lần, bấm `.exe` chạy ngay)
- **Trong `package.json`**:
  - Thêm script:
    ```json
    "build:dev": "tauri build --debug --no-bundle -- -j 32"
    ```
    (Build bản debug có `debug_assertions = true`, nhúng sẵn `../dist` vào `src-tauri/target/debug/shardx-launcher.exe` để double-click chạy trực tiếp không cần chạy Vite, đồng thời bỏ qua đóng gói MSI/NSIS).
  - Giữ các script custom phục vụ công cụ riêng:
    - `"check2fa": "node Testing/Check2faGit/run_batch_2fa.js"`
    - `"gen:fingerprints": "node FingerprintGen/generate_8k_fingerprints.mjs"`
    - `"proxify:start": "cmd /c \"cd /d Testing\\proxify && start.bat\""`
    - `"proxify:check": "cmd /c \"cd /d Testing\\proxify && check_proxies.bat\""`
    - `"tabitoken:start": "npm --prefix Testing/tabitoken start"`
    - `"wavespeed:start": "npm --prefix Testing/wavespeed start"`
  - Giữ dependencies: `"axios"`, `"puppeteer-core"`.

### 1.3. Cổng Dev & Khởi động Cửa sổ Chính
- **`vite.config.ts` & `src-tauri/tauri.conf.json`**:
  - Đổi cổng dev server từ `1420` → `2120` (HMR port `1421` → `2121`, `devUrl`: `http://127.0.0.1:2120`).
  - Trong `vite.config.ts` → `server.watch.ignored`: thêm `"**/Testing/**"`, `"**/DesployGit/**"`.
  - Trong `tauri.conf.json` → `app.windows[0]`: đảm bảo có `"label": "main"`.
- **`src-tauri/src/lib.rs`**:
  - Bọc `tauri_plugin_single_instance` trong `#[cfg(not(debug_assertions))]` để bản dev/debug có thể mở nhiều instance hoặc chạy song song khi test.
  - Trong `.setup(|app| ...)`: gọi `w.show()`, `w.unminimize()`, `w.set_focus()` cho cửa sổ `"main"` (kèm `w.set_decorations(false)` trên non-macOS).

---

## 2. Quản Lý Proxy: Check & Clear (HTTPS/SSL) + Proxy Folder

### 2.1. Kiểm tra HTTPS/SSL nghiêm ngặt & Tự động xóa proxy lỗi (`Check & Clear`)
- **Backend (`src-tauri/src/proxy.rs`)**:
  - Struct `CleanReport { total: usize, kept: usize, removed: usize, removed_names: Vec<String> }`.
  - Hàm `pub async fn test_https_ssl(entry: &ProxyEntry, max_latency_ms: u128) -> Result<u128>`:
    - Dùng `reqwest::Client` với proxy (`socks5h`, `http`, `https`), timeout = `max_latency_ms` (mặc định `1500` ms), verify TLS nghiêm ngặt khi gọi `https://api.ipify.org`.
    - Chỉ trả `Ok(latency_ms)` khi HTTP 2xx **và** `elapsed <= max_latency_ms`.
  - Hàm `pub async fn check_and_clean(max_latency_ms: u128) -> Result<CleanReport>`:
    - Kiểm tra đồng thời tối đa 15 proxy qua `tokio::sync::Semaphore::new(15)`.
    - Giữ lại các proxy đạt chuẩn, lưu lại `ProxyStore` và xóa lịch sử test của các proxy bị loại trong `history`.
- **Tauri Commands (`src-tauri/src/lib.rs`)**:
  - `proxy_test_https_ssl(entry: proxy::ProxyEntry) -> Result<u128, String>` (1500ms).
  - `proxy_check_and_clean() -> Result<proxy::CleanReport, String>` (1500ms, gọi `crate::notify_store_changed("proxies")`).
- **Frontend**:
  - `src/entities/proxy/model/api.ts`: thêm type `CleanReport` và invoke `proxyCheckAndClean`, `proxyTestHttpsSsl`.
  - `src/entities/proxy/lib/useProxy.tsx`: thêm state `cleaning: boolean` và action `checkAndClean()` (hiển thị `confirmModal` cảnh báo trước khi xóa, toast kết quả tiếng Việt).
  - `src/features/manage-proxies/ui/CheckCleanProxyButton.tsx`: nút **"Check & Clear"** đặt trong `ProxyToolbar` (`src/widgets/ProxyTable/ProxyToolbar.tsx`).

### 2.2. Phân nhóm / Folder cho Proxy
- **Backend (`src-tauri/src/proxy.rs` & `psapi.rs`)**:
  - Thêm field `#[serde(default)] pub folder: String` vào `ProxyEntry` (khởi tạo `folder: String::new()` ở mọi chỗ tạo `ProxyEntry`, kể cả `psapi::import_order_proxies`).
  - Trong `parse_one`: hỗ trợ parse `folder=...` và `group=...` trong phần comment `#...`.
  - Thêm các hàm: `load_folder_proxies(folder: &str)`, `set_folder(id: &str, folder: &str)`, `rename_folder(old: &str, new: &str)`, `delete_folder(name: &str, delete_proxies: bool)` (không cho phép sửa/xóa `"all"`).
- **Tauri Commands (`src-tauri/src/lib.rs`)**:
  - `proxy_set_folder`, `proxy_folder_rename`, `proxy_folder_delete` (đều gọi `notify_store_changed("proxies")`).

> **⚠️ CẢNH BÁO UPSTREAM (`proxy.rs`):**
> Bản fork cũ đã sửa `ProxyEntry::to_proxy_server_arg()` bỏ `user:pass@` khỏi `--proxy-server=...`. **KHÔNG** tự ý áp dụng thay đổi này lên bản upstream `v2.1.6+` / Chrome 158 nếu upstream đã xử lý proxy auth theo cơ chế riêng. Cần kiểm tra cách upstream truyền proxy credentials cho Chrome 158 trước.

---

## 3. Developer Unpacked Extensions Manager + Per-Profile Mode

> **Lưu ý khi port lên v2.1.6+:** Upstream từ `v2.1.1` đã có sẵn **Extension Library** (tải từ Chrome Web Store và tự update). Khi port, hãy kiểm tra cấu trúc Extension của upstream và **tích hợp thêm các tính năng Developer Unpacked Extension bên dưới** vào đúng UI/backend của upstream (tránh tạo 2 trang Extensions trùng lặp).

### 3.1. Backend (`src-tauri/src/store.rs`, `lib.rs`, `launch.rs`)
- **Thư mục & File lưu trữ**:
  - `store::extensions_dir()` → `$CONFIG/shardx-launcher/extensions/`.
  - `disabled_extensions.json`: danh sách `id` bị tắt toàn cục.
  - `extension_sources.json`: map `id -> source_path` (lưu đường dẫn thư mục code gốc của dev extension để sync nhanh).
- **Struct `ExtensionInfo`**:
  `id`, `name`, `version`, `description`, `path`, `source_path`, `icon_base64` (đọc từ `icons` hoặc `action.default_icon` trong `manifest.json`), `enabled`, `permissions`, `inspect_views`.
- **Hàm đồng bộ `sync_extension_dir(src, dst)`**:
  Copy đệ quy toàn bộ file từ `src` sang `dst` và **xóa các file/thư mục dư thừa** trong `dst` không còn tồn tại ở `src`.
- **Tauri Commands (`lib.rs`)**:
  - `extension_list()`, `extension_add(source_dir)`, `extension_toggle(id, enabled)`, `extension_delete(id)`, `extension_dir()`,
  - `extension_reload(id, source_dir: Option<String>)`: đồng bộ lại từ `source_path` đã lưu (nếu mất nguồn thì trả lỗi `"NO_SOURCE_PATH"` để UI mở dialog chọn lại folder nguồn).
  - *(Lưu ý khi port: bỏ các path hardcode `F:\ToolAllvideo\Extension\...` trong `resolve_extension_source`, thay bằng đường dẫn động hoặc `ExtensionGit/` nếu cần).*
- **Per-Profile Extension Override (`launch.rs` & profile JSON)**:
  - Đọc 2 field trên profile: `extension_mode: "all" | "custom" | "none"` (mặc định `"all"`) và `extensions: Vec<String>`.
  - Logic nạp lúc launch:
    - `"none"`: không nạp extension.
    - `"custom"`: chỉ nạp các extension có `id` nằm trong `profile.extensions` (ghi đè trạng thái bật/tắt toàn cục).
    - `"all"`: nạp tất cả extension đang bật trong Library (`!disabled_set.contains(&id)`).
  - Đồng thời quét thêm `<user_data_dir>/extensions/*` (nếu có `manifest.json`), gộp lại truyền qua `--load-extension=...` và `--disable-extensions-except=...` (kiểm tra để hợp nhất khéo với danh sách extension từ Web Store của upstream v2.1.6+).

### 3.2. Frontend
- `src/entities/extension/*` + `src/shared/types/index.ts` (`ExtensionInfo`).
- Trang quản lý `src/pages/extensions/index.tsx` (thêm vào Sidebar nếu upstream chưa có tab hoặc bổ sung nút **Add Unpacked**, **Reload/Sync**, **Open Source Folder**, **Inspect Views / Permissions modal** vào trang Extensions của upstream).
- Trong Form sửa Profile (`InlineEditor.tsx` ở bản cũ → tương ứng `ProfileFormDialog` / tabs mới ở upstream): thêm `SegmentControl` chọn `All active` / `Custom select` / `Disabled` và danh sách checkbox chọn extension khi ở mode `Custom select`.

---

## 4. Export / Import Nhóm Profile (JSON & Full ZIP Kèm Cookies)

- **Module Rust mới (`src-tauri/src/group_zip.rs`)**:
  - Structs: `GroupManifest`, `GroupProfileItem`, `GroupExportSummary`, `GroupImportSummary`.
  - `export_group_to_zip(folder: &str, zip_path: &Path)`: xuất toàn bộ profile thuộc folder (trừ temporary), giải mã & xuất cookie từng profile qua `cookies::export(&id)` vào `cookies/<id>.json`, đóng gói cùng `group-data.json`.
  - `import_group_from_zip(zip_path: &Path, folder_override: Option<String>)`: bảo vệ Zip Slip, validate schema, tạo profile với ID mới, import lại cookie vào profile mới, **tự động rollback** các profile vừa tạo nếu có lỗi giữa chừng.
- **Mở rộng `src-tauri/src/profile.rs`**:
  - `load_folder_profiles(folder: &str)` (hỗ trợ `""` hoặc `"all"`).
  - `delete_folder` so sánh `trim().eq_ignore_ascii_case(target)`; `delete` xử lý lỗi file/dir an toàn hơn.
- **Tauri Commands (`lib.rs`)**:
  - `profile_import(payloads, default_folder: Option<String>)` (hỗ trợ gán folder mặc định nếu profile import chưa có folder, gọi `notify_store_changed("profiles")`).
  - `profile_import_from_file(path, default_folder)`
  - `folder_export(folder)`, `folder_export_to_file(folder, path)`, `profiles_export_to_file(ids, path)`
  - `group_export_zip(folder, path)`, `group_import_zip(path, folder_override)`
  - Gọi `notify_store_changed("profiles")` trong `folder_rename` và `folder_delete`.
- **HTTP API (`src-tauri/src/api.rs`)**:
  - `POST /profiles/:id/clone`
  - `GET /folders/:folder/export`
  - `POST /folders/:folder/import`
  - `POST /folders/:folder/export-zip` (body `{ "path": "..." }`)
  - `POST /folders/import-zip` (body `{ "path": "...", "folder": "..." }`)

---

## 5. Chỉnh Sửa Local Automation HTTP API (`src-tauri/src/api.rs`)

Các script trong `Testing/` và `agent/` phụ thuộc trực tiếp vào các hành vi sau:
1. **`POST /profiles/:id/start` tái sử dụng CDP (idempotent)**:
   - Nếu profile đang chạy và đã có CDP endpoint → trả luôn JSON `{ profile_id, pid, headless, cdp }` không bật thêm cửa sổ.
   - Nếu profile đang chạy nhưng chưa có CDP (ví dụ user mở từ UI) → kill sạch, chờ `800ms`, rồi launch lại với CDP bật.
2. **`GET /proxies` trả kèm `username`, `password`, `folder`, `notes`**:
   - Bản gốc của tác giả ẩn `username`/`password` trên API. Bản custom trả đầy đủ để script Puppeteer/automation tự cấu hình proxy auth/tunnel.
3. **`POST /proxies` nhận thêm `folder: Option<String>`**.
4. **Tự động fallback cổng API (`port..port + 10`)**:
   - Nếu cổng cấu hình (mặc định `40325`) bị chiếm, thử lần lượt 10 cổng kế tiếp và lưu `actual_port` vào `settings`.

---

## 6. Phát Hiện Đóng Trình Duyệt, Chống Chạy Ngầm & Event `profile-stopped`

> **Lưu ý khi port lên v2.1.6+:** Bản `v2.1.0` upstream có đề cập sửa lỗi trạng thái running trên Windows. Hãy kiểm tra thực tế trên bản mới trước; nếu đóng cửa sổ Chrome trên Windows mà launcher vẫn báo đang chạy (do tiến trình con background), hãy port phần dưới đây.

- **`src-tauri/src/launch.rs`**:
  - Các cờ bổ sung khi launch: `--no-default-browser-check`, `--password-store=basic`, `--disable-background-mode`, `--disable-background-networking`, `--disable-component-update`, `--no-service-autorun`, `--silent-debugger-extension-api`, `--disable-blink-features=AutomationControlled`, `--test-type`.
  - **⚠️ CẢNH BÁO ANTI-DETECT:** Trên Chrome 158 của tác giả, cần kiểm tra kỹ xem `--disable-blink-features=AutomationControlled` và `--test-type` có gây lộ/sai khác chữ ký so với patch C++ của Chrome 158 hay không trước khi giữ lại!
  - Chỉ gắn `CREATE_NO_WINDOW` (`0x08000000`) khi `headless == true`.
- **`src-tauri/src/process.rs`**:
  - `Tracker::track(..., headless: bool)` thêm vòng lặp kiểm tra mỗi `1500ms` trên Windows bằng `win_util::has_active_browser_window(pid)` (`EnumWindows` tìm `Chrome_WidgetWin_1` visible có kích thước `> 50x50`).
  - Nếu cửa sổ biến mất 2 lần liên tiếp (sau khi đã từng hiện, hoặc quá 6 giây khởi động) → đóng êm bằng `taskkill /PID` (timeout 3s) → kill cây tiến trình con bằng `taskkill /F /T /PID` → emit event Tauri `"profile-stopped"` + `notify_store_changed("profiles")`.
- **Frontend (`useProfile.tsx`)**:
  - Lắng nghe `listen<string>("profile-stopped", ...)` để xóa `running[profileId]` ngay lập tức và reload danh sách profile.

---

## 7. Tăng Tốc Thư Viện Fingerprint Lớn (8.000+ Fingerprint)

- **`src-tauri/src/fingerprints.rs`**:
  - Cache 2 tầng: RAM (`OnceLock<RwLock<Option<Vec<LibraryEntry>>>>`) + file index trên đĩa (`$CONFIG/shardx-launcher/fingerprints_index.json`).
  - Lần đầu chưa có index → dùng `rayon::into_par_iter()` đọc song song toàn bộ `*.json`, strip `payload = Value::Null` trong `list_all()` để không đẩy hàng trăm MB qua IPC, sau đó ghi ra `fingerprints_index.json`.
  - `get(id)` đọc thẳng file `<id>.json` thay vì duyệt toàn bộ `list_all()`.
  - `import()` và `delete()` gọi `invalidate_cache()`.
  - `wrap_payload` fallback tốt hơn cho `gpu` (`webgl1/webgl2.debug.UNMASKED_RENDERER_WEBGL`), `platform`, `chrome`, `label`.
- **`src-tauri/src/lib.rs`**:
  - Pre-warm `fingerprints::list_all()` bất đồng bộ lúc khởi động app.

---

## 8. Autonomous AI Agent Runner (`ai_agent_*`)

- **Tauri Commands (`src-tauri/src/lib.rs`)**:
  - `ai_agent_start(app, config: AiAgentConfig)`: kill tiến trình cũ nếu đang chạy, lấy `api_port` và tạo `api::long_lived_token(&secret)`, chạy `node agent/agent_runner.mjs` với `CREATE_NO_WINDOW`, truyền các tham số `--profile-id`, `--prompt`, `--base-url`, `--api-key`, `--model`, `--password`, `--max-steps`, `--launcher-url`, `--api-token`.
  - Tìm `agent/agent_runner.mjs` bằng cách duyệt `ancestors()` của `current_dir()` và `current_exe()` (hỗ trợ chạy trực tiếp từ `src-tauri/target/debug/shardx-launcher.exe`).
  - Đọc `stdout` từng dòng và emit về Frontend qua event `"ai-agent-event"`.
  - `ai_agent_stop`, `ai_agent_is_running`.

---

## 9. Thư Mục & File Độc Lập Cần Giữ Nguyên Khi Update

Khi tách nhánh từ `upstream/main` mới nhất (hoặc rebase), **giữ nguyên / copy nguyên trạng** các thư mục & file sau (không ghi đè file của upstream):

| Đường dẫn | Vai trò |
| :--- | :--- |
| `Testing/` | Toàn bộ 13 bộ tool automation & test (`Check2faGit`, `docShard`, `flow`, `git`, `mailticking`, `proxify`, `proxy5`, `rapidapi`, `seekai-browser-use`, `tabitoken`, `Test`, `uipath`, `wavespeed`) |
| `DesployGit/` | Account Hub (Docker/VPS dashboard + bot) |
| `agent/` | `agent_runner.mjs` (AI vision browser agent) |
| `ExtensionGit/` | `server/` và các unpacked developer extensions |
| `FingerprintGen/` | `generate_8k_fingerprints.mjs` và thư viện sinh 8k+ fingerprint |
| `inspect_flow_live.cjs`, `test_direct_type.cjs` | Script test nhanh ở root |
| `.agents/`, `.claude/`, `.cursor/`, `.gemini/`, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `specs/`, `.mcp.json` | Quy tắc workspace & skills của AI Agent |
| `CUSTOM_FEATURES.md` | Tài liệu hướng dẫn port này |

> **Lưu ý:** Không commit các file chứa secret/log local như `.env`, `github-2fa-secrets.txt`, `logs/`, `Testing/*/results*` (kiểm tra `.gitignore`).

---

## 10. Prompt Mẫu Cho AI Sau Khi Update Lên Bản Tác Giả Mới Nhất

Sau khi bạn cập nhật nhánh lên `upstream/main` (`v2.1.6+`), hãy copy nguyên đoạn dưới đây gửi cho AI:

```text
Tôi vừa cập nhật repo lên bản mới nhất của tác giả (ProxyShard/ShardBrowser v2.1.6+).
Hãy đọc kỹ file CUSTOM_FEATURES.md ở thư mục gốc và thực hiện lần lượt:
1. Kiểm tra kiến trúc mới của upstream (đặc biệt là src-tauri/src/, src/, package.json) để xem phần nào upstream đã có sẵn (như Extension Library, UI Settings/ProfileFormDialog, Windows process status) nhằm tránh làm trùng hoặc xung đột với Chrome 158 anti-detect.
2. Giữ nguyên toàn bộ thư mục công cụ độc lập (Testing/, DesployGit/, agent/, ExtensionGit/, FingerprintGen/).
3. Port đầy đủ các tính năng custom trong CUSTOM_FEATURES.md (ưu tiên mục 1 build 32 luồng & build:dev, mục 2 Check & Clear proxy + proxy folder, mục 3 Developer Extension reload & per-profile mode, mục 4 Group ZIP export/import, mục 5 API /proxies credentials & /profiles/:id/start tái sử dụng CDP, mục 7 cache fingerprint 8k+, mục 8 ai_agent_*).
4. Cuối cùng kiểm tra typecheck, build thử bằng `npm.cmd run build:dev` và liệt kê rõ những gì đã port và những lưu ý kiểm thử.
```

---

## 11. Checklist Kiểm Tra Sau Khi Port Xong

- [ ] `npm.cmd run build:dev` chạy thành công với 32 luồng, tạo ra `src-tauri/target/debug/shardx-launcher.exe` chạy độc lập không cần Vite.
- [ ] Trang **Proxies**: nút **Check & Clear** kiểm tra HTTPS/SSL <= 1500ms hoạt động và xóa được proxy lỗi; hỗ trợ phân folder proxy.
- [ ] Trang **Extensions** & Form Profile: thêm/xóa/bật/tắt/Reload & Sync unpacked extension hoạt động; profile có thể chọn mode `All active` / `Custom select` / `Disabled`.
- [ ] Export / Import Group ZIP kèm cookies giải mã hoạt động đúng và rollback khi lỗi.
- [ ] Local HTTP API (`127.0.0.1:40325`): `GET /proxies` trả đủ `username`/`password`/`folder`; `POST /profiles/:id/start` trả CDP endpoint dùng lại được cho `Testing/` scripts.
- [ ] Đóng cửa sổ trình duyệt bằng tay cập nhật trạng thái profile về stopped ngay lập tức, không còn process ngầm.
- [ ] Thư viện 8.000+ fingerprint load nhanh qua `fingerprints_index.json`.
