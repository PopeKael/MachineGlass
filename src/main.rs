#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use machineglass::{
    config::{self, Config},
    engine::Engine,
    model::*,
    skin::{self, LoadedSkin},
    storage::{self, Entry, StorageManager},
    tray::{self, Tray},
};
use std::collections::{HashMap, HashSet};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const ACCENT: Color32 = Color32::from_rgb(63, 213, 183);
const BLUE: Color32 = Color32::from_rgb(98, 167, 244);
const MUTED: Color32 = Color32::from_rgb(150, 166, 183);
const PIN_GOLD: Color32 = Color32::from_rgb(255, 193, 73);

fn window_is_topmost(handle: Option<isize>) -> Option<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_TOPMOST,
    };
    let hwnd = handle? as windows_sys::Win32::Foundation::HWND;
    // SAFETY: The HWND is borrowed from the live eframe window.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    Some(style & WS_EX_TOPMOST as isize != 0)
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Processes,
    Instrument,
    Storage,
}
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Cpu,
    Memory,
    Name,
    Pid,
}

struct DashboardMetric {
    label: &'static str,
    value: String,
    detail: String,
    percent: Option<f64>,
    history: Vec<HistoryPoint>,
    color: Color32,
}

struct MachineGlass {
    engine: Engine,
    tray: Option<Tray>,
    config: Config,
    skin: Option<LoadedSkin>,
    page: Page,
    query: String,
    sort: Sort,
    descending: bool,
    selected: Option<ProcessIdentity>,
    capture: Option<PathBuf>,
    capture_after_ms: Option<u64>,
    capture_requested: bool,
    quit_observed: bool,
    always_on_top: bool,
    window_handle: Option<isize>,
    settings_open: bool,
    settings_error: Option<String>,
    storage_manager: StorageManager,
    drive_index: Option<usize>,
    storage_root: Option<PathBuf>,
    storage_selected: Option<PathBuf>,
    storage_hovered: Option<PathBuf>,
    storage_cached_display_logged: HashSet<PathBuf>,
}

fn apply_visuals(ctx: &egui::Context, _amber_skin: bool) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(16, 23, 32);
    visuals.window_fill = Color32::from_rgb(23, 32, 44);
    visuals.extreme_bg_color = Color32::from_rgb(12, 18, 26);
    visuals.selection.bg_fill = Color32::from_rgb(28, 76, 74);
    ctx.set_visuals(visuals);
}

#[cfg(windows)]
fn set_start_at_logon(enabled: bool) -> std::io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteValueW, RegSetValueExW,
    };
    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE_NAME: &str = "MachineGlass";
    let subkey: Vec<u16> = RUN_KEY.encode_utf16().chain(std::iter::once(0)).collect();
    let name: Vec<u16> = VALUE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = ptr::null_mut();
    // SAFETY: The strings are NUL-terminated UTF-16 and key is a valid output slot.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let result = if enabled {
        match std::env::current_exe() {
            Err(error) => Err(error),
            Ok(executable) => {
                let mut command = vec![b'"' as u16];
                command.extend(executable.as_os_str().encode_wide());
                command.extend([b'"' as u16, 0]);
                if command.len() > 261 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "Executable path is too long for a Windows logon entry",
                    ))
                } else {
                    let bytes: Vec<u8> =
                        command.iter().flat_map(|unit| unit.to_ne_bytes()).collect();
                    // SAFETY: key is open for setting values; name and command are terminated UTF-16.
                    let status = unsafe {
                        RegSetValueExW(
                            key,
                            name.as_ptr(),
                            0,
                            REG_SZ,
                            bytes.as_ptr(),
                            bytes.len() as u32,
                        )
                    };
                    if status == 0 {
                        Ok(())
                    } else {
                        Err(std::io::Error::from_raw_os_error(status as i32))
                    }
                }
            }
        }
    } else {
        // SAFETY: key is open for setting values; name is a terminated UTF-16 string.
        let status = unsafe { RegDeleteValueW(key, name.as_ptr()) };
        if status == 0 || status == 2 {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(status as i32))
        }
    };
    // SAFETY: key was successfully opened above and is closed exactly once.
    unsafe { RegCloseKey(key) };
    result
}

#[cfg(not(windows))]
fn set_start_at_logon(_enabled: bool) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows logon startup is only available on Windows",
    ))
}

fn bytes(v: u64) -> String {
    if v >= 1 << 30 {
        format!("{:.2} GiB", v as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MiB", v as f64 / (1u64 << 20) as f64)
    }
}
fn compact_bytes(v: u64) -> String {
    if v >= 1 << 30 {
        format!("{:.1}G", v as f64 / (1u64 << 30) as f64)
    } else if v >= 1 << 20 {
        format!("{:.0}M", v as f64 / (1u64 << 20) as f64)
    } else {
        format!("{:.0}K", v as f64 / 1024.0)
    }
}
fn percent(r: &Reading<f64>) -> String {
    match r {
        Reading::Value(v) => format!("{v:.1}%"),
        _ => reading_status(r).into(),
    }
}
fn reading_status<T>(reading: &Reading<T>) -> &'static str {
    match reading {
        Reading::Value(_) => "Measured",
        Reading::WarmingUp => "Sampling…",
        Reading::Unsupported(_) => "Unsupported",
        Reading::Unavailable(_) => "Unavailable",
    }
}
fn adapter_status(reading: &Reading<Vec<Gpu>>) -> &'static str {
    match reading {
        Reading::Value(adapters) if adapters.is_empty() => "Unavailable",
        _ => reading_status(reading),
    }
}
fn memory_value(r: &Reading<u64>) -> String {
    r.value()
        .map(|v| bytes(*v))
        .unwrap_or_else(|| "Unavailable".into())
}

fn storage_color(index: usize) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(36, 112, 113),
        Color32::from_rgb(52, 89, 132),
        Color32::from_rgb(112, 91, 46),
        Color32::from_rgb(94, 70, 119),
        Color32::from_rgb(42, 113, 85),
        Color32::from_rgb(130, 74, 70),
        Color32::from_rgb(52, 105, 115),
        Color32::from_rgb(105, 100, 55),
    ];
    COLORS[index % COLORS.len()]
}

struct StorageDraw<'a> {
    children: &'a HashMap<PathBuf, Vec<PathBuf>>,
    entries: &'a HashMap<PathBuf, Entry>,
    hovered: Option<PathBuf>,
    selected: &'a mut Option<PathBuf>,
    capacity: Option<u64>,
    prepared: bool,
}

impl StorageDraw<'_> {
    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        parent: &Path,
        rect: egui::Rect,
        depth: usize,
        parent_color: Color32,
    ) {
        if depth >= 8 || rect.width() < 14.0 || rect.height() < 14.0 {
            return;
        }
        let mut children: Vec<&Entry> = self
            .children
            .get(parent)
            .into_iter()
            .flatten()
            .filter_map(|path| self.entries.get(path))
            .collect();
        if children.is_empty() {
            return;
        }
        let total_discovered = children.iter().map(|entry| entry.size).sum::<u64>();
        let mut remainder_size = 0;
        let mut remainder_count = 0;
        if !self.prepared && children.len() > 79 {
            children.select_nth_unstable_by(79, |a, b| b.size.cmp(&a.size));
            remainder_size = children[79..].iter().map(|entry| entry.size).sum();
            remainder_count = children.len() - 79;
            children.truncate(79);
        }
        if !self.prepared {
            children.sort_by_key(|entry| std::cmp::Reverse(entry.size));
        }
        let mut visible: Vec<Entry> = children.into_iter().cloned().collect();
        if remainder_count > 0 {
            visible.push(Entry {
                path: parent.join(".machineglass-other-entries"),
                parent: parent.to_path_buf(),
                name: "Other discovered items".into(),
                is_dir: false,
                size: remainder_size,
                aggregate_count: remainder_count as u64,
                aggregate: true,
                unmapped: false,
            });
        }
        if depth == 0
            && let Some(capacity) = self.capacity
            && capacity > total_discovered
        {
            visible.push(Entry {
                path: parent.join(".machineglass-unmapped-space"),
                parent: parent.to_path_buf(),
                name: "Free + not yet mapped".into(),
                is_dir: false,
                size: capacity - total_discovered,
                aggregate_count: 0,
                aggregate: false,
                unmapped: true,
            });
        }
        visible.retain(|entry| entry.size > 0);
        let layout = squarified_layout(&visible, rect);
        for (entry, piece) in visible.iter().zip(layout) {
            let piece = piece.shrink(1.0);
            let fill = if entry.unmapped {
                Color32::from_rgb(29, 39, 51)
            } else if entry.is_dir {
                storage_color(path_color_index(&entry.path))
            } else {
                parent_color
            };
            let painter = ui.painter();
            painter.rect_filled(piece, 2.0, fill);
            painter.rect_stroke(
                piece,
                2.0,
                egui::Stroke::new(1.0_f32, Color32::from_rgb(12, 18, 26)),
                egui::StrokeKind::Inside,
            );
            let response = ui.interact(
                piece,
                egui::Id::new(("storage", &entry.path)),
                egui::Sense::click(),
            );
            if response.hovered() {
                self.hovered = Some(entry.path.clone());
            }
            if response.clicked() && entry.is_dir {
                *self.selected = Some(entry.path.clone());
            }
            if piece.width() > 80.0 && piece.height() > 36.0 {
                let title = if entry.unmapped {
                    format!("{} · {}", entry.name, bytes(entry.size))
                } else if entry.aggregate {
                    format!("{} ({} items)", entry.name, entry.aggregate_count)
                } else {
                    entry.name.clone()
                };
                painter.text(
                    piece.left_top() + egui::vec2(5.0, 4.0),
                    egui::Align2::LEFT_TOP,
                    title,
                    egui::FontId::proportional(12.0),
                    Color32::WHITE,
                );
                if !entry.unmapped {
                    painter.text(
                        piece.left_bottom() + egui::vec2(5.0, -4.0),
                        egui::Align2::LEFT_BOTTOM,
                        bytes(entry.size),
                        egui::FontId::proportional(10.0),
                        Color32::WHITE,
                    );
                }
            } else if !entry.unmapped && piece.width() >= 28.0 && piece.height() >= 70.0 {
                let compact_name: String = entry.name.chars().take(6).collect();
                painter.text(
                    piece.center_top() + egui::vec2(0.0, 4.0),
                    egui::Align2::CENTER_TOP,
                    compact_name,
                    egui::FontId::proportional(9.0),
                    Color32::WHITE,
                );
                painter.text(
                    piece.center_bottom() - egui::vec2(0.0, 4.0),
                    egui::Align2::CENTER_BOTTOM,
                    compact_bytes(entry.size),
                    egui::FontId::proportional(9.0),
                    Color32::WHITE,
                );
            }
            if entry.is_dir && piece.width() > 34.0 && piece.height() > 34.0 {
                let nested = egui::Rect::from_min_max(
                    piece.min + egui::vec2(1.0, 20.0),
                    piece.max - egui::vec2(1.0, 1.0),
                );
                self.draw(ui, &entry.path, nested, depth + 1, fill);
            }
        }
    }
}

fn path_color_index(path: &Path) -> usize {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in path.to_string_lossy().to_ascii_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash as usize
}

fn squarified_layout(entries: &[Entry], bounds: egui::Rect) -> Vec<egui::Rect> {
    let total = entries
        .iter()
        .map(|entry| entry.size.max(1) as f64)
        .sum::<f64>();
    if total <= 0.0 || bounds.is_negative() || entries.is_empty() {
        return Vec::new();
    }
    let area = f64::from(bounds.width()) * f64::from(bounds.height());
    let mut remaining: Vec<(usize, f64)> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (index, area * entry.size.max(1) as f64 / total))
        .collect();
    let mut layout = vec![egui::Rect::NOTHING; entries.len()];
    let mut frame = bounds;
    while !remaining.is_empty() && frame.width() > 0.0 && frame.height() > 0.0 {
        let short_side = f64::from(frame.width().min(frame.height()));
        let mut row = Vec::new();
        while let Some(next) = remaining.first().copied() {
            let current_worst = squarify_worst(&row, short_side);
            row.push(next);
            if !remaining.is_empty() && squarify_worst(&row, short_side) > current_worst {
                row.pop();
                break;
            }
            remaining.remove(0);
        }
        if row.is_empty() {
            row.push(remaining.remove(0));
        }
        let row_area = row.iter().map(|(_, item_area)| item_area).sum::<f64>();
        if frame.width() >= frame.height() {
            let strip_width = (row_area / f64::from(frame.height())) as f32;
            let mut y = frame.top();
            for (position, (index, item_area)) in row.iter().enumerate() {
                let height = if position + 1 == row.len() {
                    frame.bottom() - y
                } else {
                    (*item_area / f64::from(strip_width.max(0.001))) as f32
                };
                layout[*index] = egui::Rect::from_min_size(
                    egui::pos2(frame.left(), y),
                    egui::vec2(strip_width.min(frame.width()), height.max(0.0)),
                );
                y += height;
            }
            frame.min.x += strip_width.min(frame.width());
        } else {
            let strip_height = (row_area / f64::from(frame.width())) as f32;
            let mut x = frame.left();
            for (position, (index, item_area)) in row.iter().enumerate() {
                let width = if position + 1 == row.len() {
                    frame.right() - x
                } else {
                    (*item_area / f64::from(strip_height.max(0.001))) as f32
                };
                layout[*index] = egui::Rect::from_min_size(
                    egui::pos2(x, frame.top()),
                    egui::vec2(width.max(0.0), strip_height.min(frame.height())),
                );
                x += width;
            }
            frame.min.y += strip_height.min(frame.height());
        }
    }
    layout
}

fn squarify_worst(row: &[(usize, f64)], short_side: f64) -> f64 {
    if row.is_empty() || short_side <= 0.0 {
        return f64::INFINITY;
    }
    let sum = row.iter().map(|(_, area)| area).sum::<f64>();
    let min = row
        .iter()
        .map(|(_, area)| *area)
        .fold(f64::INFINITY, f64::min);
    let max = row.iter().map(|(_, area)| *area).fold(0.0, f64::max);
    let side_squared = short_side * short_side;
    (side_squared * max / (sum * sum)).max((sum * sum) / (side_squared * min))
}

impl MachineGlass {
    fn set_page(&mut self, page: Page, ctx: &egui::Context) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.update_window_chrome(ctx);
    }

    fn update_window_chrome(&self, ctx: &egui::Context) {
        let overlay_mode = self.page == Page::Overview && self.config.amber_skin;
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!overlay_mode));
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(!overlay_mode));
        let size = match (self.page, overlay_mode) {
            (Page::Overview, true) => [780.0, 259.13],
            (Page::Overview, false) => [780.0, 228.0],
            _ => [780.0, 720.0],
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            size[0], size[1],
        )));
    }

    fn new(
        cc: &eframe::CreationContext<'_>,
        capture: Option<PathBuf>,
        page: Page,
        query: String,
        storage_drive: Option<String>,
        capture_after_ms: Option<u64>,
        config: Config,
    ) -> Self {
        apply_visuals(&cc.egui_ctx, config.amber_skin);
        if config.start_at_logon
            && let Err(error) = set_start_at_logon(true)
        {
            config::log(&format!(
                "Could not restore the enabled logon startup entry: {error}"
            ));
        }
        cc.egui_ctx.style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(6.0, 4.0);
            s.spacing.button_padding = egui::vec2(7.0, 4.0);
        });
        let drives = storage::local_drives();
        let drive_index = storage_drive
            .as_deref()
            .and_then(|label| {
                drives
                    .iter()
                    .position(|drive| drive.label.eq_ignore_ascii_case(label))
            })
            .unwrap_or(0);
        let initial_root = drives.get(drive_index).map(|drive| drive.root.clone());
        config::log(concat!(
            "Starting MachineGlass ",
            env!("CARGO_PKG_VERSION"),
            "; direct Win32 provider"
        ));
        let tray = Tray::new(cc)
            .map_err(|e| {
                config::log(&format!(
                    "Tray unavailable; closing window exits normally: {e}"
                ))
            })
            .ok();
        let skin = config
            .amber_skin
            .then(|| LoadedSkin::load_brassworks(&cc.egui_ctx))
            .transpose()
            .unwrap_or_else(|error| {
                config::log(&format!("Brassworks overlay load failed: {error}"));
                None
            });
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let window_handle = cc
            .window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(window) => Some(window.hwnd.get()),
                _ => None,
            });
        Self {
            engine: Engine::start(config.clone(), cc.egui_ctx.clone()),
            tray,
            config,
            skin,
            page,
            query,
            sort: Sort::Cpu,
            descending: true,
            selected: None,
            capture,
            capture_after_ms,
            capture_requested: false,
            quit_observed: false,
            always_on_top: window_is_topmost(window_handle).unwrap_or(false),
            window_handle,
            settings_open: false,
            settings_error: None,
            storage_manager: StorageManager::start(drives),
            drive_index: Some(drive_index),
            storage_root: initial_root.clone(),
            storage_selected: initial_root,
            storage_hovered: None,
            storage_cached_display_logged: HashSet::new(),
        }
    }

    fn set_settings(
        &mut self,
        ctx: &egui::Context,
        amber_skin: Option<bool>,
        start_at_logon: Option<bool>,
    ) {
        if let Some(enabled) = amber_skin {
            if enabled
                && self.skin.is_none()
                && let Ok(loaded) = LoadedSkin::load_brassworks(ctx)
            {
                self.skin = Some(loaded);
            }
            if enabled && self.skin.is_none() {
                self.settings_error = Some("Brassworks artwork could not be loaded.".into());
                return;
            }
            if !enabled {
                self.skin = None;
            }
            self.config.amber_skin = enabled;
            apply_visuals(ctx, enabled);
            self.update_window_chrome(ctx);
        }
        if let Some(enabled) = start_at_logon {
            match set_start_at_logon(enabled) {
                Ok(()) => {
                    self.config.start_at_logon = enabled;
                    self.settings_error = None;
                }
                Err(error) => self.settings_error = Some(error.to_string()),
            }
        }
        if let Err(error) = self.config.save() {
            self.settings_error = Some(format!("Could not save settings: {error}"));
            config::log(&format!("Settings save failed: {error}"));
        }
    }

    fn settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        egui::Window::new("MachineGlass settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(300.0)
            .show(ctx, |ui| {
                let mut amber_skin = self.config.amber_skin;
                if ui
                    .checkbox(&mut amber_skin, "Use Brassworks skin")
                    .changed()
                {
                    self.set_settings(ctx, Some(amber_skin), None);
                }
                ui.label("Adds live instrument dials, brass trim and breathing amber light.");
                ui.add_space(6.0);
                let mut start_at_logon = self.config.start_at_logon;
                if ui
                    .checkbox(&mut start_at_logon, "Start at Windows logon")
                    .changed()
                {
                    self.set_settings(ctx, None, Some(start_at_logon));
                }
                if let Some(error) = &self.settings_error {
                    ui.colored_label(Color32::LIGHT_RED, error);
                }
            });
        self.settings_open = open;
    }

    fn storage(&mut self, ui: &mut egui::Ui) {
        ui.heading("Storage");
        ui.label("Logical file sizes; small files grouped. The remaining area is free space plus items not yet mapped.");
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Drive");
            let selected_text = self
                .drive_index
                .and_then(|i| self.storage_manager.drives().get(i))
                .map(|d| d.label.as_str())
                .unwrap_or("Select a local drive");
            egui::ComboBox::from_id_salt("storage_drive")
                .selected_text(selected_text)
                .show_ui(ui, |ui| {
                    for (index, drive) in self.storage_manager.drives().iter().enumerate() {
                        if ui
                            .selectable_value(&mut self.drive_index, Some(index), &drive.label)
                            .clicked()
                        {
                            changed = true;
                        }
                    }
                });
            if let Some(root) = &self.storage_root {
                ui.label(if self.storage_manager.is_refreshing(root) {
                    "Background refresh · active"
                } else {
                    "Background refresh · waiting"
                });
            }
        });
        if changed
            && let Some(drive) = self
                .drive_index
                .and_then(|i| self.storage_manager.drives().get(i))
        {
            self.storage_root = Some(drive.root.clone());
            self.storage_selected = Some(drive.root.clone());
            if let Some(session) = self.storage_manager.session(&drive.root) {
                config::log(&format!(
                    "Storage UI selected drive={} session_id={} snapshot_nodes={} inventory_entries={} cached_render_snapshot={} refreshing={}",
                    drive.label,
                    session.id(),
                    session.tree().discovered_count(),
                    session.inventory_count(),
                    session.tree().has_cached_snapshot(),
                    self.storage_manager.is_refreshing(&drive.root)
                ));
            }
        }
        if self.storage_manager.drives().is_empty() {
            ui.colored_label(MUTED, "No fixed or removable local drives are available.");
            return;
        }
        let Some(root) = self.storage_root.clone() else {
            ui.label("No drive selected.");
            return;
        };
        let Some(session) = self.storage_manager.session(&root) else {
            ui.label("Loading the saved map for this drive…");
            return;
        };
        let tree = session.tree();
        if tree.has_cached_snapshot() && self.storage_cached_display_logged.insert(root.clone()) {
            config::log(&format!(
                "Storage UI displaying persisted treemap drive={} session_id={} snapshot_nodes={} inventory_entries={} manager_elapsed_ms={} selected_path={} refreshing={}",
                root.display(),
                session.id(),
                tree.discovered_count(),
                session.inventory_count(),
                self.storage_manager.elapsed_ms(),
                self.storage_selected.as_deref().unwrap_or(&root).display(),
                self.storage_manager.is_refreshing(&root)
            ));
        }
        let entries = tree.entries();
        ui.horizontal_wrapped(|ui| {
            if let Some(selected) = &self.storage_selected {
                if selected != &root && ui.button("← Parent").clicked() {
                    self.storage_selected = selected
                        .parent()
                        .map(Path::to_path_buf)
                        .or(Some(root.clone()));
                }
                ui.label(
                    self.storage_selected
                        .as_deref()
                        .unwrap_or(&root)
                        .display()
                        .to_string(),
                );
            }
            let action_path = self
                .storage_hovered
                .as_ref()
                .and_then(|path| entries.get(path))
                .filter(|entry| !entry.aggregate && !entry.unmapped)
                .map(|entry| entry.path.clone())
                .or_else(|| self.storage_selected.clone());
            if let Some(path) = action_path
                && ui.button("Open in Explorer").clicked()
                && let Err(error) = std::process::Command::new("explorer.exe").arg(path).spawn()
            {
                config::log(&format!(
                    "Could not open storage location in Explorer: {error}"
                ));
            }
            let count = session.inventory_count();
            if count == 0 && tree.has_cached_snapshot() {
                ui.label("Inventory loading · saved map ready");
            } else {
                ui.label(format!("{count} inventory records"));
            }
            if tree.inaccessible_count() > 0 {
                let response = ui.label(format!("{} unreadable", tree.inaccessible_count()));
                response.on_hover_ui(|ui| {
                    ui.heading("Unreadable items");
                    ui.label("The scanner could not complete this filesystem operation:");
                    let issues = tree.inaccessible_issues();
                    for issue in issues.iter().take(8) {
                        ui.separator();
                        ui.label(issue.path.display().to_string());
                        ui.label(format!("{}: {}", issue.operation, issue.reason));
                    }
                    if issues.len() > 8 {
                        ui.label(format!("{} more unreadable items", issues.len() - 8));
                    }
                });
            }
            if self.storage_manager.is_refreshing(&root) {
                ui.label(if tree.has_cached_snapshot() {
                    "Cached map · verifying…"
                } else {
                    "Scanning…"
                });
            } else if tree.finished().is_none() {
                ui.label(if self.storage_manager.is_loading_cache() {
                    "Saved map · loading other drive caches…"
                } else {
                    "Saved map · refresh queued"
                });
            } else if let Some(error) = tree.error() {
                ui.colored_label(Color32::YELLOW, format!("Scan could not start: {error}"));
            } else if let Some(cancelled) = tree.finished() {
                ui.label(if cancelled {
                    "Scan cancelled"
                } else if tree.inaccessible_count() > 0 {
                    "Scan complete · some locations unreadable"
                } else if tree.changed() == Some(false) {
                    "Scan complete · no changes"
                } else if tree.changed() == Some(true) {
                    "Scan complete · map updated"
                } else {
                    "Scan complete"
                });
            }
        });
        let selected = self.storage_selected.clone().unwrap_or(root.clone());
        let size = tree.entry(&selected).map(|e| e.size).unwrap_or(0);
        ui.label(format!(
            "{} · {} discovered{}",
            selected.display(),
            bytes(size),
            if selected == root {
                let total = tree
                    .total_bytes()
                    .map(bytes)
                    .unwrap_or_else(|| "unavailable".into());
                let free = tree
                    .free_bytes()
                    .map(bytes)
                    .unwrap_or_else(|| "unavailable".into());
                format!(" · total {total} · free {free}")
            } else {
                String::new()
            }
        ));
        let freshness = if self.storage_manager.is_loading_cache() && !tree.has_cached_snapshot() {
            "Loading saved map"
        } else if self.storage_manager.is_refreshing(&root) {
            if tree.has_cached_snapshot() {
                "Refreshing saved map"
            } else {
                "Building initial map"
            }
        } else if tree.has_cached_snapshot() {
            "Saved map"
        } else {
            "Map unavailable"
        };
        let age = session.last_completed().map(|when| {
            std::time::SystemTime::now()
                .duration_since(when)
                .unwrap_or_default()
        });
        let age_text = age.map_or_else(
            || {
                if tree.has_cached_snapshot() {
                    "completion time unavailable (legacy cache)".to_owned()
                } else {
                    "no completed refresh yet".to_owned()
                }
            },
            |age| {
                format!(
                    "last completed refresh {:.0} min ago",
                    age.as_secs_f64() / 60.0
                )
            },
        );
        ui.label(format!("{freshness} · {age_text}"));
        let available = ui.available_size().max(egui::vec2(1.0, 1.0));
        let (rect, _) = ui.allocate_exact_size(available, egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, Color32::from_rgb(12, 18, 26));
        self.storage_hovered = None;
        let has_children = tree
            .children()
            .get(&selected)
            .is_some_and(|children| !children.is_empty());
        let capacity = if selected == root {
            tree.total_bytes()
        } else {
            None
        };
        if selected == root && capacity.is_none() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drive capacity unavailable; treemap scale unavailable",
                egui::FontId::proportional(14.0),
                MUTED,
            );
        } else if !has_children {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Waiting for directory entries…",
                egui::FontId::proportional(14.0),
                MUTED,
            );
        } else {
            let mut drawing = StorageDraw {
                children: tree.children(),
                entries,
                hovered: None,
                selected: &mut self.storage_selected,
                capacity,
                prepared: tree.render_prepared(),
            };
            drawing.draw(
                ui,
                &selected,
                rect,
                0,
                storage_color(path_color_index(&selected)),
            );
            self.storage_hovered = drawing.hovered;
            if let Some(path) = &self.storage_hovered
                && let Some(entry) = entries.get(path)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if entry.unmapped {
                    ui.label(format!("{} · {}", entry.name, bytes(entry.size)));
                } else {
                    ui.label(format!(
                        "{} · {}{}",
                        entry.path.display(),
                        bytes(entry.size),
                        if entry.is_dir {
                            " · directory"
                        } else {
                            " · file"
                        }
                    ));
                }
            }
        }
    }

    fn overview(
        &mut self,
        ui: &mut egui::Ui,
        s: &Snapshot,
        history: &[HistoryPoint],
        gpu_history: &[GpuHistoryPoint],
    ) {
        let gpu = s.gpus.value().and_then(|gpus| gpus.first());
        let graph_end_ms = history
            .last()
            .map(|point| point.unix_ms)
            .into_iter()
            .chain(gpu_history.last().map(|point| point.unix_ms))
            .min()
            .unwrap_or(s.unix_ms);
        let graph_window = GraphWindow {
            interval_ms: self.config.sample_interval_ms,
            end_ms: graph_end_ms,
            has_current_value: false,
        };
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
        ui.columns(7, |cols| {
            let cpu_points = history.to_vec();
            compact_metric(
                &mut cols[0],
                "CPU",
                &percent(&s.cpu_percent),
                "",
                &cpu_points,
                ACCENT,
                GraphWindow {
                    has_current_value: s.cpu_percent.value().is_some(),
                    ..graph_window
                },
            );

            let ram_value = s.memory.value().map_or_else(
                || "Unavailable".into(),
                |m| format!("{} / {}", bytes(m.used_bytes()), bytes(m.total_bytes)),
            );
            let ram_points: Vec<_> = history
                .iter()
                .map(|p| HistoryPoint {
                    unix_ms: p.unix_ms,
                    cpu_percent: p.memory_percent,
                    memory_percent: None,
                })
                .collect();
            compact_metric(
                &mut cols[1],
                "RAM",
                &s.memory.value().map_or_else(
                    || reading_status(&s.memory).to_owned(),
                    |m| format!("{:.1}%", m.percent()),
                ),
                &ram_value,
                &ram_points,
                BLUE,
                GraphWindow {
                    has_current_value: s.memory.value().is_some(),
                    ..graph_window
                },
            );

            for (index, shared) in [(2, false), (3, true)] {
                let (label, used, total) = if shared {
                    (
                        "GPU shared",
                        gpu.map(|g| &g.shared_used_bytes),
                        gpu.map(|g| &g.shared_limit_bytes),
                    )
                } else {
                    (
                        "GPU dedicated",
                        gpu.map(|g| &g.dedicated_used_bytes),
                        gpu.map(|g| &g.dedicated_total_bytes),
                    )
                };
                let percentage = used.zip(total).map_or_else(
                    || adapter_status(&s.gpus).to_owned(),
                    |(u, t)| reading_ratio(u, t),
                );
                let has_current_value = used.zip(total).is_some_and(
                    |(u, t)| matches!((u.value(), t.value()), (Some(_), Some(total)) if *total > 0),
                );
                let extra = used.zip(total).map_or_else(
                    || "Unavailable".into(),
                    |(u, t)| format!("{} / {}", memory_value(u), memory_value(t)),
                );
                let points = gpu_memory_history(gpu_history, gpu, shared);
                compact_metric(
                    &mut cols[index],
                    label,
                    &percentage,
                    &extra,
                    &points,
                    BLUE,
                    GraphWindow {
                        has_current_value,
                        ..graph_window
                    },
                );
            }

            for (index, (label, filter)) in [
                (
                    "GPU overall",
                    (|_: &GpuEngine| true) as fn(&GpuEngine) -> bool,
                ),
                ("Compute", compute_engine as fn(&GpuEngine) -> bool),
                ("3D", three_d_engine as fn(&GpuEngine) -> bool),
            ]
            .into_iter()
            .enumerate()
            {
                let activity = gpu.map_or_else(
                    || match &s.gpus {
                        Reading::WarmingUp => Reading::WarmingUp,
                        Reading::Unsupported(reason) => Reading::Unsupported(reason.clone()),
                        Reading::Unavailable(reason) => Reading::Unavailable(reason.clone()),
                        Reading::Value(_) => {
                            Reading::Unavailable("No hardware GPU adapters detected".into())
                        }
                    },
                    |g| g.activity(filter),
                );
                let points: Vec<_> = gpu_history
                    .iter()
                    .map(|p| {
                        let value = gpu
                            .and_then(|gpu| p.adapters.iter().find(|adapter| adapter.id == gpu.id))
                            .and_then(|adapter| adapter.activity(filter).value().copied());
                        HistoryPoint {
                            unix_ms: p.unix_ms,
                            cpu_percent: value,
                            memory_percent: None,
                        }
                    })
                    .collect();
                let extra = if label == "GPU overall" {
                    gpu.and_then(|g| {
                        g.engines
                            .value()
                            .and_then(|engines| busiest_engine(engines, filter))
                    })
                    .map_or_else(
                        || activity.reason().to_owned(),
                        |engine| engine.label.clone(),
                    )
                } else {
                    gpu.and_then(|g| {
                        g.engines
                            .value()
                            .and_then(|engines| busiest_engine(engines, filter))
                    })
                    .map_or_else(
                        || activity.reason().to_owned(),
                        |engine| engine.label.clone(),
                    )
                };
                compact_metric(
                    &mut cols[index + 4],
                    label,
                    &percent(&activity),
                    &extra,
                    &points,
                    ACCENT,
                    GraphWindow {
                        has_current_value: activity.value().is_some(),
                        ..graph_window
                    },
                );
            }
        });
    }

    fn brassworks_overview(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: Option<&Snapshot>,
        history: &[HistoryPoint],
        gpu_history: &[GpuHistoryPoint],
        age: Option<Duration>,
        error: Option<&str>,
    ) {
        let bounds = ui.max_rect();
        let canvas = fit_skin_canvas(bounds);
        let painter = ui.painter_at(bounds);
        painter.rect_filled(bounds, 0.0, Color32::from_rgb(8, 12, 15));
        let Some(skin) = self.skin.as_ref() else {
            painter.text(
                canvas.center(),
                egui::Align2::CENTER_CENTER,
                "Brassworks artwork unavailable",
                egui::FontId::proportional(12.0),
                Color32::LIGHT_RED,
            );
            return;
        };
        let definition = skin.definition;
        let overlay_id = skin.overlay.id();
        let background_id = skin.background.as_ref().map(|texture| texture.id());
        if let Some(background_id) = background_id {
            painter.image(
                background_id,
                canvas,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let metrics = snapshot.map(|s| dashboard_metrics(s, history, gpu_history));
        if let Some(metrics) = &metrics {
            for (index, (slot, metric)) in definition.metrics.iter().zip(metrics).enumerate() {
                let gauge = slot.gauge.in_canvas(canvas);
                paint_brassworks_gauge(&painter, gauge, metric.percent);
                let readout = slot.readout.in_canvas(canvas);
                paint_brassworks_readout(&painter, readout, metric);
                ui.interact(
                    readout,
                    egui::Id::new(("brassworks-reading", index)),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!(
                    "{} · {}",
                    metric.label,
                    if metric.detail.is_empty() {
                        "live reading"
                    } else {
                        &metric.detail
                    }
                ));
            }
        } else {
            for slot in definition.metrics {
                let gauge = slot.gauge.in_canvas(canvas);
                painter.text(
                    gauge.center(),
                    egui::Align2::CENTER_CENTER,
                    "…",
                    egui::FontId::proportional(11.0),
                    Color32::from_rgb(218, 187, 135),
                );
            }
        }
        painter.image(
            overlay_id,
            canvas,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        paint_brassworks_glow(&painter, canvas, ui.ctx().input(|input| input.time) as f32);
        if self.always_on_top {
            painter.image(
                skin.active_pin.id(),
                definition.pin_button.in_canvas(canvas),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        if let Some(s) = snapshot {
            let badge = definition.read_only_badge.in_canvas(canvas);
            let fresh = error.is_none()
                && age
                    .is_some_and(|a| a.as_millis() < (self.config.sample_interval_ms * 3) as u128);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                if fresh {
                    "■ LIVE · READ ONLY"
                } else {
                    "■ WAITING / STALE"
                },
                egui::FontId::proportional(11.0),
                if fresh {
                    Color32::from_rgb(63, 239, 231)
                } else {
                    Color32::YELLOW
                },
            );
            let status = definition.status_strip.in_canvas(canvas);
            let gpu = s.gpus.value().and_then(|gpus| gpus.first());
            let gpu_name = gpu.map_or("GPU · unavailable", |g| g.name.as_str());
            let age_text =
                age.map_or_else(|| "…".to_owned(), |a| format!("{:.1}s", a.as_secs_f64()));
            let status_text = format!(
                "Win32 · read only   {} ms   GPU · {}   {}",
                self.config.sample_interval_ms, gpu_name, age_text
            );
            painter.text(
                status.left_center() + egui::vec2(4.0, 0.0),
                egui::Align2::LEFT_CENTER,
                status_text,
                egui::FontId::proportional(9.0),
                Color32::from_rgb(228, 194, 148),
            );
            if let Some(error) = error {
                painter.text(
                    status.left_bottom() + egui::vec2(6.0, -3.0),
                    egui::Align2::LEFT_BOTTOM,
                    error,
                    egui::FontId::proportional(8.0),
                    Color32::YELLOW,
                );
            }
        }

        let nav = definition.navigation.in_canvas(canvas);
        egui::Area::new(egui::Id::new("brassworks-navigation"))
            .fixed_pos(nav.min)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                ui.set_min_size(nav.size());
                ui.horizontal(|ui| {
                    let selected = match self.page {
                        Page::Overview => "Overview",
                        Page::Processes => "Processes",
                        Page::Instrument => "The instrument",
                        Page::Storage => "Storage",
                    };
                    egui::ComboBox::from_id_salt("brassworks-navigation-select")
                        .selected_text(selected)
                        .width((nav.width() - 30.0).max(65.0))
                        .show_ui(ui, |ui| {
                            for (page, label) in [
                                (Page::Overview, "Overview"),
                                (Page::Processes, "Processes"),
                                (Page::Instrument, "The instrument"),
                                (Page::Storage, "Storage"),
                            ] {
                                if ui.selectable_label(self.page == page, label).clicked() {
                                    self.set_page(page, ui.ctx());
                                }
                            }
                        });
                });
            });

        let settings = definition.settings_button.in_canvas(canvas);
        if ui
            .interact(
                settings,
                egui::Id::new("brassworks-settings"),
                egui::Sense::click(),
            )
            .on_hover_text("MachineGlass settings")
            .clicked()
        {
            self.settings_open = true;
        }
        let pin = definition.pin_button.in_canvas(canvas);
        if ui
            .interact(pin, egui::Id::new("brassworks-pin"), egui::Sense::click())
            .on_hover_text("Keep MachineGlass above other windows")
            .clicked()
        {
            self.always_on_top = !self.always_on_top;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.always_on_top {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                }));
        }
        for (region, id, command) in [
            (
                definition.minimize_button,
                "brassworks-minimize",
                egui::ViewportCommand::Minimized(true),
            ),
            (
                definition.close_button,
                "brassworks-close",
                egui::ViewportCommand::Close,
            ),
        ] {
            if ui
                .interact(
                    region.in_canvas(canvas),
                    egui::Id::new(id),
                    egui::Sense::click(),
                )
                .clicked()
            {
                ui.ctx().send_viewport_cmd(command);
            }
        }
        if ui
            .interact(
                definition.maximize_button.in_canvas(canvas),
                egui::Id::new("brassworks-maximize"),
                egui::Sense::click(),
            )
            .clicked()
        {
            let maximized = ui
                .ctx()
                .input(|input| input.viewport().maximized.unwrap_or(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        let drag = definition.drag_region.in_canvas(canvas);
        if ui
            .interact(drag, egui::Id::new("brassworks-drag"), egui::Sense::drag())
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }

    fn processes(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        ui.heading("Process inspection");
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search name, PID or executable path")
                    .desired_width(330.0),
            );
            ui.label("Sort by");
            egui::ComboBox::from_id_salt("sort")
                .selected_text(match self.sort {
                    Sort::Cpu => "CPU",
                    Sort::Memory => "Memory",
                    Sort::Name => "Name",
                    Sort::Pid => "PID",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.sort, Sort::Cpu, "CPU");
                    ui.selectable_value(&mut self.sort, Sort::Memory, "Memory");
                    ui.selectable_value(&mut self.sort, Sort::Name, "Name");
                    ui.selectable_value(&mut self.sort, Sort::Pid, "PID");
                });
            ui.checkbox(&mut self.descending, "Descending");
        });
        ui.label(RichText::new("Read only · unavailable values retain the Windows error · parent PID is an observed relationship, not proof of current parent identity").color(MUTED));
        let Some(processes) = s.processes.value() else {
            ui.label(s.processes.reason());
            return;
        };
        let q = self.query.to_lowercase();
        let mut rows: Vec<_> = processes
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.pid.to_string().contains(&q)
                    || p.path
                        .value()
                        .is_some_and(|path| path.to_lowercase().contains(&q))
            })
            .collect();
        rows.sort_by(|a, b| {
            // Missing measurements always sort last, in either direction.
            let cmp = match self.sort {
                Sort::Cpu => match (a.cpu_percent.value(), b.cpu_percent.value()) {
                    (None, Some(_)) => return std::cmp::Ordering::Greater,
                    (Some(_), None) => return std::cmp::Ordering::Less,
                    (Some(a), Some(b)) => a.total_cmp(b),
                    _ => a.pid.cmp(&b.pid),
                },
                Sort::Memory => match (a.working_set_bytes.value(), b.working_set_bytes.value()) {
                    (None, Some(_)) => return std::cmp::Ordering::Greater,
                    (Some(_), None) => return std::cmp::Ordering::Less,
                    (Some(a), Some(b)) => a.cmp(b),
                    _ => a.pid.cmp(&b.pid),
                },
                Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Sort::Pid => a.pid.cmp(&b.pid),
            };
            if self.descending { cmp.reverse() } else { cmp }
        });
        ui.label(format!("{} of {} processes", rows.len(), processes.len()));
        ui.separator();
        let name_width = (ui.available_width() - 438.0).clamp(180.0, 280.0);
        let row_ui =
            |ui: &mut egui::Ui, p: Option<&Process>, selected: &mut Option<ProcessIdentity>| {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(name_width, 22.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(name_width);
                            if let Some(p) = p {
                                let response = ui.add_sized(
                                    [name_width, 22.0],
                                    egui::Button::selectable(
                                        p.identity.is_some() && *selected == p.identity,
                                        &p.name,
                                    )
                                    .truncate(),
                                );
                                if response.clicked() {
                                    *selected = p.identity;
                                }
                                response.on_hover_text(
                                    p.path
                                        .value()
                                        .map(String::as_str)
                                        .unwrap_or_else(|| p.path.reason()),
                                );
                            } else {
                                ui.strong("Process");
                            }
                        },
                    );
                    for (width, value) in [
                        (75.0, p.map_or("PID".into(), |p| p.pid.to_string())),
                        (
                            90.0,
                            p.map_or("Parent PID".into(), |p| p.parent_pid.to_string()),
                        ),
                        (100.0, p.map_or("CPU".into(), |p| percent(&p.cpu_percent))),
                        (
                            125.0,
                            p.map_or("Working set".into(), |p| memory_value(&p.working_set_bytes)),
                        ),
                    ] {
                        ui.allocate_ui(egui::vec2(width, 22.0), |ui| {
                            ui.set_min_width(width);
                            let response = ui.monospace(value);
                            if let Some(p) = p {
                                if width == 100.0 {
                                    response.on_hover_text(p.cpu_percent.reason());
                                } else if width == 125.0 {
                                    response.on_hover_text(p.working_set_bytes.reason());
                                }
                            }
                        });
                    }
                });
            };
        row_ui(ui, None, &mut self.selected);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, 31.0, rows.len(), |ui, range| {
                for i in range {
                    row_ui(ui, Some(rows[i]), &mut self.selected);
                }
            });
    }

    fn instrument(&self, ui: &mut egui::Ui, s: &Snapshot, history: &[HistoryPoint]) {
        ui.heading("The instrument");
        ui.label(concat!(
            "MachineGlass ",
            env!("CARGO_PKG_VERSION"),
            " · Technical preview"
        ));
        ui.add_space(16.0);
        ui.heading("MachineGlass monitoring itself");
        if let Some(p) = s
            .processes
            .value()
            .and_then(|rows| rows.iter().find(|p| p.pid == std::process::id()))
        {
            ui.label(format!(
                "PID {} · CPU {} · working set {}",
                p.pid,
                percent(&p.cpu_percent),
                memory_value(&p.working_set_bytes)
            ));
        }
        ui.label(format!(
            "Last acquisition: {:.2} ms · configured interval: {} ms",
            s.collection_ms, self.config.sample_interval_ms
        ));
        ui.label(format!(
            "History: {} / {} core snapshots · configured retention: {} minutes",
            history.len(),
            self.config.history_capacity(),
            self.config.history_seconds / 60
        ));
        ui.add_space(16.0);
        ui.heading("Measurement sources");
        for line in [
            "CPU: GetSystemTimes, kernel + user − idle deltas",
            "Physical RAM: GlobalMemoryStatusEx",
            "Processes: Toolhelp snapshot, GetProcessTimes, K32GetProcessMemoryInfo",
            "Executable path: QueryFullProcessImageNameW",
            "Uptime: GetTickCount64 (includes sleep; Windows fast startup can retain uptime)",
            "Identity: PID + Windows creation timestamp; inaccessible identity is not invented",
        ] {
            ui.label(line);
        }
        ui.add_space(16.0);
        ui.heading("Capabilities");
        ui.label("Live: CPU, RAM, processes, uptime, WDDM GPU engines and adapter memory.");
        ui.label(
            "Not implemented: temperature, storage, network, services, scans, trace persistence.",
        );
        ui.label(
            "No administrator requirement, telemetry upload, process control or file cleanup.",
        );
        ui.add_space(16.0);
        ui.heading("Local application data");
        ui.label(config::data_dir().display().to_string());
        ui.label("config.json: sampling / retention. machineglass.log: bounded internal errors and lifecycle.");
        ui.label("Restart after editing configuration. Invalid configuration is preserved and defaults are used.");
    }

    fn detail(&mut self, ctx: &egui::Context, s: &Snapshot) {
        let Some(id) = self.selected else {
            return;
        };
        let mut open = true;
        egui::Window::new("Process details").open(&mut open).default_width(620.0).show(ctx, |ui| {
            let p = s.processes.value().and_then(|rows| rows.iter().find(|p| p.identity == Some(id)));
            if let Some(p) = p {
                ui.heading(&p.name);
                ui.label(format!("PID {} · parent PID {}", p.pid, p.parent_pid));
                ui.label(format!("CPU {} · working set {}", percent(&p.cpu_percent), memory_value(&p.working_set_bytes)));
                ui.label(format!("Creation identity: {} Windows FILETIME ticks", id.creation_ticks));
                ui.label("Executable path");
                ui.label(p.path.value().map(String::as_str).unwrap_or_else(|| p.path.reason()));
                ui.label(format!("CPU status: {}", p.cpu_percent.reason()));
                ui.label(format!("Memory status: {}", p.working_set_bytes.reason()));
            } else { ui.label("This process exited or is no longer accessible. Its PID has not been matched to a different process."); }
        });
        if !open {
            self.selected = None;
        }
    }
}

fn reading_ratio(used: &Reading<u64>, total: &Reading<u64>) -> String {
    match (used, total) {
        (Reading::Value(used), Reading::Value(total)) if *total > 0 => {
            format!("{:.1}%", *used as f64 / *total as f64 * 100.0)
        }
        (Reading::Value(_), Reading::Value(_)) => "Unavailable".into(),
        (Reading::WarmingUp, _) | (_, Reading::WarmingUp) => "Sampling…".into(),
        (Reading::Unsupported(_), _) | (_, Reading::Unsupported(_)) => "Unsupported".into(),
        (Reading::Unavailable(_), _) | (_, Reading::Unavailable(_)) => "Unavailable".into(),
    }
}

#[cfg(test)]
mod compact_dashboard_tests {
    use super::*;

    #[test]
    fn memory_percentage_uses_measured_capacity_and_preserves_missing_states() {
        assert_eq!(
            reading_ratio(&Reading::Value(0), &Reading::Value(100)),
            "0.0%"
        );
        assert_eq!(
            reading_ratio(&Reading::Value(25), &Reading::Value(100)),
            "25.0%"
        );
        assert_eq!(
            reading_ratio(&Reading::Value(25), &Reading::Value(0)),
            "Unavailable"
        );
        assert_eq!(
            reading_ratio(&Reading::WarmingUp, &Reading::Value(100)),
            "Sampling…"
        );
        assert_eq!(
            reading_ratio(
                &Reading::Unavailable("counter access denied".into()),
                &Reading::Value(100)
            ),
            "Unavailable"
        );
        assert_eq!(percent(&Reading::Value(0.0)), "0.0%");
        assert_eq!(
            percent(&Reading::Unavailable("counter access denied".into())),
            "Unavailable"
        );
        assert_eq!(adapter_status(&Reading::Value(Vec::new())), "Unavailable");
    }

    #[test]
    fn graph_low_range_scale_is_smooth_monotonic_and_display_only() {
        assert_eq!(graph_y_fraction(0.0), 0.0);
        assert!((graph_y_fraction(5.0) - 0.149).abs() < 0.01);
        assert!((graph_y_fraction(10.0) - 0.246).abs() < 0.01);
        assert!((graph_y_fraction(20.0) - 0.402).abs() < 0.01);
        assert!((graph_y_fraction(50.0) - 0.722).abs() < 0.01);
        assert_eq!(graph_y_fraction(100.0), 1.0);
        let samples: Vec<f64> = (0..=1000).map(|value| value as f64 / 10.0).collect();
        assert!(
            samples
                .windows(2)
                .all(|pair| graph_y_fraction(pair[0]) < graph_y_fraction(pair[1]))
        );
        assert_eq!(percent(&Reading::Value(20.0)), "20.0%");
    }

    #[test]
    fn graph_data_clearance_separates_zero_from_both_boundaries() {
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        assert_eq!(graph_data_y(rect, 0.0), 97.0);
        assert_eq!(graph_data_y(rect, 100.0), 3.0);
        assert!(graph_data_y(rect, 0.0) < rect.bottom());
        assert!(graph_data_y(rect, 100.0) > rect.top());
    }
}

fn gpu_memory_history(
    history: &[GpuHistoryPoint],
    gpu: Option<&Gpu>,
    shared: bool,
) -> Vec<HistoryPoint> {
    history
        .iter()
        .map(|point| {
            let value = gpu
                .and_then(|gpu| point.adapters.iter().find(|adapter| adapter.id == gpu.id))
                .and_then(|adapter| {
                    let (used, total) = if shared {
                        (&adapter.shared_used_bytes, &adapter.shared_limit_bytes)
                    } else {
                        (
                            &adapter.dedicated_used_bytes,
                            &adapter.dedicated_total_bytes,
                        )
                    };
                    match (used.value(), total.value()) {
                        (Some(used), Some(total)) if *total > 0 => {
                            Some(*used as f64 / *total as f64 * 100.0)
                        }
                        _ => None,
                    }
                });
            HistoryPoint {
                unix_ms: point.unix_ms,
                cpu_percent: value,
                memory_percent: None,
            }
        })
        .collect()
}

fn dashboard_metrics(
    s: &Snapshot,
    history: &[HistoryPoint],
    gpu_history: &[GpuHistoryPoint],
) -> [DashboardMetric; 7] {
    let gpu = s.gpus.value().and_then(|gpus| gpus.first());
    let ram_detail = s.memory.value().map_or_else(
        || reading_status(&s.memory).to_owned(),
        |m| format!("{} / {}", bytes(m.used_bytes()), bytes(m.total_bytes)),
    );
    let ram_history: Vec<_> = history
        .iter()
        .map(|p| HistoryPoint {
            unix_ms: p.unix_ms,
            cpu_percent: p.memory_percent,
            memory_percent: None,
        })
        .collect();
    let gpu_mem_metric = |shared: bool| {
        let (used, total) = if shared {
            (
                gpu.map(|g| &g.shared_used_bytes),
                gpu.map(|g| &g.shared_limit_bytes),
            )
        } else {
            (
                gpu.map(|g| &g.dedicated_used_bytes),
                gpu.map(|g| &g.dedicated_total_bytes),
            )
        };
        let (value, percent_value, detail) = match used.zip(total) {
            Some((used, total)) => {
                let p = match (used.value(), total.value()) {
                    (Some(u), Some(t)) if *t > 0 => Some(*u as f64 / *t as f64 * 100.0),
                    _ => None,
                };
                (
                    reading_ratio(used, total),
                    p,
                    format!("{} / {}", memory_value(used), memory_value(total)),
                )
            }
            None => (
                adapter_status(&s.gpus).to_owned(),
                None,
                adapter_status(&s.gpus).to_owned(),
            ),
        };
        DashboardMetric {
            label: if shared {
                "GPU shared"
            } else {
                "GPU dedicated"
            },
            value,
            detail,
            percent: percent_value,
            history: gpu_memory_history(gpu_history, gpu, shared),
            color: BLUE,
        }
    };
    let engine_metric = |label: &'static str, filter: fn(&GpuEngine) -> bool| {
        let activity = gpu.map_or_else(
            || match &s.gpus {
                Reading::WarmingUp => Reading::WarmingUp,
                Reading::Unsupported(reason) => Reading::Unsupported(reason.clone()),
                Reading::Unavailable(reason) => Reading::Unavailable(reason.clone()),
                Reading::Value(_) => {
                    Reading::Unavailable("No hardware GPU adapters detected".into())
                }
            },
            |g| g.activity(filter),
        );
        let detail = gpu
            .and_then(|g| {
                g.engines
                    .value()
                    .and_then(|engines| busiest_engine(engines, filter))
            })
            .map_or_else(
                || activity.reason().to_owned(),
                |engine| engine.label.clone(),
            );
        let points = gpu_history
            .iter()
            .map(|p| {
                let value = gpu
                    .and_then(|g| p.adapters.iter().find(|adapter| adapter.id == g.id))
                    .and_then(|adapter| adapter.activity(filter).value().copied());
                HistoryPoint {
                    unix_ms: p.unix_ms,
                    cpu_percent: value,
                    memory_percent: None,
                }
            })
            .collect();
        DashboardMetric {
            label,
            value: percent(&activity),
            detail,
            percent: activity.value().copied(),
            history: points,
            color: ACCENT,
        }
    };
    [
        DashboardMetric {
            label: "CPU",
            value: percent(&s.cpu_percent),
            detail: String::new(),
            percent: s.cpu_percent.value().copied(),
            history: history.to_vec(),
            color: ACCENT,
        },
        DashboardMetric {
            label: "RAM",
            value: s.memory.value().map_or_else(
                || reading_status(&s.memory).to_owned(),
                |m| format!("{:.1}%", m.percent()),
            ),
            detail: ram_detail,
            percent: s.memory.value().map(|m| m.percent()),
            history: ram_history,
            color: BLUE,
        },
        gpu_mem_metric(false),
        gpu_mem_metric(true),
        engine_metric("GPU overall", |_: &GpuEngine| true),
        engine_metric("Compute", compute_engine),
        engine_metric("3D", three_d_engine),
    ]
}

fn paint_brassworks_gauge(painter: &egui::Painter, rect: egui::Rect, value: Option<f64>) {
    let painter = painter.with_clip_rect(rect);
    let center = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.53);
    let rx = rect.width() * 0.43;
    let ry = rect.height() * 0.43;
    painter.add(egui::Shape::ellipse_filled(
        center,
        egui::vec2(rx, ry),
        Color32::from_rgb(238, 208, 151),
    ));
    painter.add(egui::Shape::ellipse_stroke(
        center,
        egui::vec2(rx, ry),
        egui::Stroke::new(1.0_f32, Color32::from_rgb(106, 76, 40)),
    ));
    let start = std::f32::consts::PI * 1.25;
    let sweep = std::f32::consts::PI * 1.5;
    for tick in 0..=20 {
        let f = tick as f32 / 20.0;
        let angle = start + sweep * f;
        let outer = center + egui::vec2(angle.cos() * rx * 0.88, angle.sin() * ry * 0.88);
        let major = tick % 2 == 0;
        let inner = center
            + egui::vec2(
                angle.cos() * rx * if major { 0.70 } else { 0.78 },
                angle.sin() * ry * if major { 0.70 } else { 0.78 },
            );
        let color = if f < 0.62 {
            Color32::from_rgb(48, 117, 68)
        } else if f < 0.82 {
            Color32::from_rgb(194, 126, 39)
        } else {
            Color32::from_rgb(178, 47, 33)
        };
        painter.line_segment(
            [inner, outer],
            egui::Stroke::new(if major { 1.1_f32 } else { 0.65_f32 }, color),
        );
        if major {
            let label_pos = center + egui::vec2(angle.cos() * rx * 0.59, angle.sin() * ry * 0.59);
            painter.text(
                label_pos,
                egui::Align2::CENTER_CENTER,
                format!("{}", tick * 5),
                egui::FontId::proportional(6.3),
                Color32::from_rgb(30, 27, 22),
            );
        }
    }
    if let Some(value) = value {
        let angle = start + sweep * (value.clamp(0.0, 100.0) as f32 / 100.0);
        let tip = center + egui::vec2(angle.cos() * rx * 0.74, angle.sin() * ry * 0.74);
        painter.line_segment(
            [center, tip],
            egui::Stroke::new(1.8_f32, Color32::from_rgb(34, 29, 23)),
        );
        painter.circle_filled(center, 2.2, Color32::from_rgb(48, 39, 27));
    } else {
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            "—",
            egui::FontId::proportional(9.0),
            Color32::from_rgb(67, 59, 47),
        );
    }
}

fn paint_brassworks_glow(painter: &egui::Painter, canvas: egui::Rect, seconds: f32) {
    let pulse = (0.5 + 0.5 * (seconds * std::f32::consts::TAU / 3.4).sin()).clamp(0.0, 1.0);
    let alpha = (3.0 + pulse * 7.0) as u8;
    for (x, y, radius) in [
        (1372.0, 74.0, 25.0),
        (29.0, 308.0, 15.0),
        (2150.0, 308.0, 15.0),
    ] {
        let center = egui::pos2(
            canvas.left() + canvas.width() * x / skin::BRASSWORKS_SOURCE_SIZE[0],
            canvas.top() + canvas.height() * y / skin::BRASSWORKS_SOURCE_SIZE[1],
        );
        let scale = canvas.width() / skin::BRASSWORKS_SOURCE_SIZE[0];
        for (factor, opacity) in [(1.0_f32, 1.0_f32), (0.72, 1.45), (0.42, 2.0)] {
            painter.circle_filled(
                center,
                radius * scale * factor,
                Color32::from_rgba_unmultiplied(255, 151, 40, (alpha as f32 * opacity) as u8),
            );
        }
    }
}

fn fit_skin_canvas(bounds: egui::Rect) -> egui::Rect {
    let aspect = skin::BRASSWORKS_SOURCE_SIZE[0] / skin::BRASSWORKS_SOURCE_SIZE[1];
    let size = if bounds.width() / bounds.height().max(1.0) > aspect {
        egui::vec2(bounds.height() * aspect, bounds.height())
    } else {
        egui::vec2(bounds.width(), bounds.width() / aspect)
    };
    egui::Rect::from_center_size(bounds.center(), size)
}

fn paint_brassworks_readout(painter: &egui::Painter, rect: egui::Rect, metric: &DashboardMetric) {
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(5.0, 3.0),
        egui::pos2(rect.right() - 5.0, rect.top() + rect.height() * 0.43),
    );
    for i in 1..4 {
        let y = plot.top() + plot.height() * i as f32 / 4.0;
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            egui::Stroke::new(0.45_f32, Color32::from_rgba_unmultiplied(27, 123, 127, 110)),
        );
    }
    for i in 1..8 {
        let x = plot.left() + plot.width() * i as f32 / 8.0;
        painter.line_segment(
            [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            egui::Stroke::new(0.35_f32, Color32::from_rgba_unmultiplied(27, 123, 127, 75)),
        );
    }
    let points: Vec<_> = metric
        .history
        .iter()
        .rev()
        .take(90)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter_map(|p| p.cpu_percent)
        .collect();
    if points.len() >= 2 {
        let line: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let x = egui::lerp(
                    plot.left()..=plot.right(),
                    i as f32 / (points.len() - 1) as f32,
                );
                egui::pos2(x, graph_data_y(plot, *value))
            })
            .collect();
        painter.add(egui::Shape::line(
            line,
            egui::Stroke::new(1.65_f32, metric.color),
        ));
    }
    let value_y = rect.top() + rect.height() * 0.66;
    painter.text(
        egui::pos2(rect.center().x, value_y),
        egui::Align2::CENTER_CENTER,
        &metric.value,
        egui::FontId::proportional(13.0),
        Color32::from_rgb(49, 234, 222),
    );
    if !metric.detail.is_empty() {
        painter.text(
            egui::pos2(rect.center().x, rect.bottom() - 8.0),
            egui::Align2::CENTER_CENTER,
            shorten_status(&metric.detail, 29),
            egui::FontId::proportional(8.2),
            Color32::from_rgb(231, 231, 224),
        );
    }
}

fn shorten_status(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut shortened: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    shortened.push('…');
    shortened
}

#[derive(Clone, Copy)]
struct GraphWindow {
    interval_ms: u64,
    end_ms: u64,
    has_current_value: bool,
}

fn compact_metric(
    ui: &mut egui::Ui,
    title: &str,
    value: &str,
    detail: &str,
    history: &[HistoryPoint],
    color: Color32,
    graph_window: GraphWindow,
) {
    let width = ui.available_width();
    chart_height(ui, history, true, color, 116.0, graph_window);
    ui.add(egui::Label::new(RichText::new(title).size(10.0).strong()).truncate())
        .on_hover_text(title);
    ui.add(egui::Label::new(RichText::new(value).size(11.0).color(color)).truncate())
        .on_hover_text(value);
    if !detail.is_empty() {
        ui.add(egui::Label::new(RichText::new(detail).size(9.0).color(MUTED)).truncate())
            .on_hover_text(detail);
    }
    ui.allocate_space(egui::vec2(width, 0.0));
}

fn chart_height(
    ui: &mut egui::Ui,
    history: &[HistoryPoint],
    cpu: bool,
    color: Color32,
    height: f32,
    graph_window: GraphWindow,
) {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let plot_rect = rect.shrink2(egui::vec2(0.0, 1.0));
    let painter = ui.painter_at(plot_rect);
    let boundary_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(58, 70, 84));
    for percent in [25.0, 50.0, 75.0] {
        let y = graph_data_y(plot_rect, percent);
        painter.line_segment(
            [
                egui::pos2(plot_rect.left(), y),
                egui::pos2(plot_rect.right(), y),
            ],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(40, 53, 68)),
        );
    }
    let top_boundary_y = plot_rect.top() + 0.5;
    let bottom_boundary_y = plot_rect.bottom() - 0.5;
    painter.line_segment(
        [
            egui::pos2(plot_rect.left(), top_boundary_y),
            egui::pos2(plot_rect.right(), top_boundary_y),
        ],
        boundary_stroke,
    );
    painter.line_segment(
        [
            egui::pos2(plot_rect.left(), bottom_boundary_y),
            egui::pos2(plot_rect.right(), bottom_boundary_y),
        ],
        boundary_stroke,
    );
    let ten_percent_y = graph_data_y(plot_rect, 10.0);
    let guide_color = Color32::from_rgb(45, 59, 74);
    let mut guide_x = plot_rect.left();
    while guide_x < plot_rect.right() {
        let dash_end = (guide_x + 2.0).min(plot_rect.right());
        painter.line_segment(
            [
                egui::pos2(guide_x, ten_percent_y),
                egui::pos2(dash_end, ten_percent_y),
            ],
            egui::Stroke::new(1.0_f32, guide_color),
        );
        guide_x += 5.0;
    }
    if !history.is_empty() {
        let start = graph_window.end_ms.saturating_sub(90_000);
        let mut previous: Option<(u64, egui::Pos2)> = None;
        for p in history
            .iter()
            .filter(|p| p.unix_ms >= start && p.unix_ms <= graph_window.end_ms)
        {
            let value = if cpu { p.cpu_percent } else { p.memory_percent };
            if let Some(v) = value {
                let point = egui::pos2(
                    plot_rect.left() + (p.unix_ms - start) as f32 / 90000.0 * plot_rect.width(),
                    graph_data_y(plot_rect, v),
                );
                if let Some((time, old)) = previous
                    && p.unix_ms >= time
                    && p.unix_ms.saturating_sub(time) <= graph_window.interval_ms * 3
                {
                    painter.line_segment([old, point], egui::Stroke::new(2.0_f32, color));
                }
                painter.circle_filled(point, if v == 0.0 || v >= 100.0 { 1.0 } else { 1.6 }, color);
                previous = Some((p.unix_ms, point));
            } else {
                previous = None;
            }
        }
    }
    if !graph_window.has_current_value {
        let center = plot_rect.center();
        let glyph_color = Color32::from_rgb(112, 126, 143);
        painter.circle_filled(center, 7.0, Color32::from_rgb(16, 23, 32));
        painter.circle_stroke(center, 4.5, egui::Stroke::new(1.0_f32, glyph_color));
        painter.line_segment(
            [
                center + egui::vec2(-4.0, 4.0),
                center + egui::vec2(4.0, -4.0),
            ],
            egui::Stroke::new(1.2_f32, glyph_color),
        );
    }
    response.on_hover_text(
        "Last 90 seconds · true values 0–100% · display curve: 5% → 15%, 10% → 25%, 20% → 40%, 50% → 72% · gaps mean unavailable readings",
    );
}

fn graph_y_fraction(percent: f64) -> f64 {
    let x = percent.clamp(0.0, 100.0) / 100.0;
    x.powf(0.75) * (1.0 - 0.30 * x) / 0.70
}

fn graph_data_y(plot_rect: egui::Rect, percent: f64) -> f32 {
    const EDGE_CLEARANCE: f32 = 3.0;
    let drawable_height = (plot_rect.height() - EDGE_CLEARANCE * 2.0).max(0.0);
    plot_rect.bottom() - EDGE_CLEARANCE - graph_y_fraction(percent) as f32 * drawable_height
}

impl eframe::App for MachineGlass {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        config::log("Window framework entered on_exit; renderer cleanup follows");
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(topmost) = window_is_topmost(self.window_handle) {
            self.always_on_top = topmost;
        }
        self.storage_manager.poll();
        let selected_index = self.storage_root.as_ref().and_then(|root| {
            self.storage_manager
                .drives()
                .iter()
                .position(|drive| &drive.root == root)
        });
        if let Some(index) = selected_index {
            self.drive_index = Some(index);
        } else if let Some((index, drive)) = self.storage_manager.drives().iter().enumerate().next()
        {
            self.drive_index = Some(index);
            self.storage_root = Some(drive.root.clone());
            self.storage_selected = Some(drive.root.clone());
        } else {
            self.drive_index = None;
            self.storage_root = None;
            self.storage_selected = None;
        }
        if !self.quit_observed && self.tray.as_ref().is_some_and(Tray::quitting) {
            self.quit_observed = true;
            config::log("UI observed tray Quit request");
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            config::log(if self.tray.as_ref().is_some_and(Tray::quitting) {
                "UI received close event; tray Quit permits shutdown"
            } else {
                "UI received close event without tray Quit"
            });
        }
        if ctx.input(|i| i.viewport().close_requested())
            && self.tray.as_ref().is_some_and(|tray| !tray.quitting())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            config::log("Window closed to tray; collection continues");
        }
        let (latest, history, gpu_history, age, error) = {
            let state = self.engine.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.latest.clone(),
                state.history.iter().cloned().collect::<Vec<_>>(),
                state.gpu_history.iter().cloned().collect::<Vec<_>>(),
                state.last_arrival.map(|i| i.elapsed()),
                state.error.clone(),
            )
        };
        let overlay_mode =
            self.page == Page::Overview && self.config.amber_skin && self.skin.is_some();
        if !overlay_mode {
            egui::TopBottomPanel::top("header").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("MACHINEGLASS")
                            .size(16.0)
                            .strong()
                            .color(ACCENT),
                    );
                    let selected = match self.page {
                        Page::Overview => "Overview",
                        Page::Processes => "Processes",
                        Page::Instrument => "The instrument",
                        Page::Storage => "Storage",
                    };
                    egui::ComboBox::from_id_salt("navigation")
                        .selected_text(selected)
                        .width(125.0)
                        .show_ui(ui, |ui| {
                            for (page, label) in [
                                (Page::Overview, "System overview"),
                                (Page::Processes, "Processes"),
                                (Page::Instrument, "The instrument"),
                                (Page::Storage, "Storage"),
                            ] {
                                if ui.selectable_label(self.page == page, label).clicked() {
                                    self.set_page(page, ctx);
                                }
                            }
                        });
                    let pin = ui
                        .selectable_label(
                            self.always_on_top,
                            RichText::new("📌").color(if self.always_on_top {
                                PIN_GOLD
                            } else {
                                ACCENT
                            }),
                        )
                        .on_hover_text(
                            "Keep MachineGlass above other windows; applies for this session.",
                        );
                    if pin.clicked() {
                        self.always_on_top = !self.always_on_top;
                        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                            if self.always_on_top {
                                egui::WindowLevel::AlwaysOnTop
                            } else {
                                egui::WindowLevel::Normal
                            },
                        ));
                    }
                    if ui
                        .button("⚙")
                        .on_hover_text("MachineGlass settings")
                        .clicked()
                    {
                        self.settings_open = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let fresh = error.is_none()
                            && age.is_some_and(|a| {
                                a.as_millis() < (self.config.sample_interval_ms * 3) as u128
                            });
                        ui.colored_label(
                            if fresh { ACCENT } else { Color32::YELLOW },
                            if fresh {
                                "● LIVE · READ ONLY"
                            } else {
                                "● WAITING / STALE"
                            },
                        );
                    });
                });
            });
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Win32 · read only").color(MUTED));
                    ui.label(format!("{} ms", self.config.sample_interval_ms));
                    if let Some(gpu) = latest
                        .as_ref()
                        .and_then(|snapshot| snapshot.gpus.value())
                        .and_then(|gpus| gpus.first())
                    {
                        ui.add(egui::Label::new(format!("GPU · {}", gpu.name)).truncate())
                            .on_hover_text(&gpu.name);
                    }
                    if let Some(a) = age {
                        ui.label(format!("{:.1}s", a.as_secs_f64()));
                    }
                    if let Some(e) = &error {
                        ui.colored_label(Color32::YELLOW, e);
                    }
                    if self.tray.is_none() {
                        ui.colored_label(Color32::YELLOW, "Tray unavailable · closing exits");
                    }
                });
            });
        }
        let central_frame = if overlay_mode {
            egui::Frame::NONE
        } else {
            egui::Frame::central_panel(&ctx.style())
        };
        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                if overlay_mode {
                    self.brassworks_overview(
                        ui,
                        latest.as_ref().map(|s| s.as_ref()),
                        &history,
                        &gpu_history,
                        age,
                        error.as_deref(),
                    );
                    return;
                }
                ui.add_space(2.0);
                if let Some(s) = &latest {
                    if self.page == Page::Processes {
                        self.processes(ui, s);
                    } else {
                        egui::ScrollArea::vertical().show(ui, |ui| match self.page {
                            Page::Overview => self.overview(ui, s, &history, &gpu_history),
                            Page::Instrument => self.instrument(ui, s, &history),
                            Page::Storage => self.storage(ui),
                            Page::Processes => (),
                        });
                    }
                } else {
                    ui.spinner();
                    ui.label("Acquiring the first Windows snapshot…");
                }
            });
        if let Some(s) = &latest {
            self.detail(ctx, s);
        }
        self.settings(ctx);
        // Optional local UI verification: capture the actual native framebuffer.
        if self.capture.is_some()
            && !self.capture_requested
            && history.len() >= 4
            && self
                .capture_after_ms
                .is_none_or(|ms| self.storage_manager.elapsed_ms() >= u128::from(ms))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            self.capture_requested = true;
        }
        if let Some(path) = &self.capture {
            ctx.input(|i| {
                for event in &i.events {
                    if let egui::Event::Screenshot { image, .. } = event
                        && let Err(e) = save_bmp(path, image)
                    {
                        config::log(&format!("Screenshot failed: {e}"));
                    }
                }
            });
        }
        // Repainting only on samples/input; periodic check exposes a stalled provider.
        ctx.request_repaint_after(if overlay_mode {
            Duration::from_millis(100)
        } else if self
            .storage_manager
            .drives()
            .iter()
            .any(|drive| self.storage_manager.is_refreshing(&drive.root))
        {
            Duration::from_millis(150)
        } else {
            Duration::from_secs(1)
        });
    }
}

impl Drop for MachineGlass {
    fn drop(&mut self) {
        config::log("App dropping; collector and tray cleanup follow");
    }
}

fn save_bmp(path: &std::path::Path, image: &egui::ColorImage) -> std::io::Result<()> {
    use std::io::Write;
    let [w, h] = image.size;
    let pixel_bytes = w * h * 4;
    let mut f = std::fs::File::create(path)?;
    f.write_all(b"BM")?;
    f.write_all(&((54 + pixel_bytes) as u32).to_le_bytes())?;
    f.write_all(&[0; 4])?;
    f.write_all(&54u32.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&(w as i32).to_le_bytes())?;
    f.write_all(&(-(h as i32)).to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(&[0; 24])?;
    let mut pixels = Vec::with_capacity(pixel_bytes);
    for p in &image.pixels {
        pixels.extend_from_slice(&[p.b(), p.g(), p.r(), 255]);
    }
    f.write_all(&pixels)
}

fn main() -> eframe::Result {
    std::panic::set_hook(Box::new(|info| config::log(&format!("Panic: {info}"))));
    let args: Vec<_> = std::env::args_os().collect();
    let capture = args
        .windows(2)
        .find(|w| w[0] == "--capture")
        .map(|w| PathBuf::from(&w[1]));
    let page = args
        .windows(2)
        .find(|w| w[0] == "--view")
        .map(|w| w[1].to_string_lossy())
        .map_or(Page::Overview, |v| match v.as_ref() {
            "processes" => Page::Processes,
            "instrument" => Page::Instrument,
            "storage" => Page::Storage,
            _ => Page::Overview,
        });
    let config = Config::load();
    let query = args
        .windows(2)
        .find(|w| w[0] == "--search")
        .map(|w| w[1].to_string_lossy().into_owned())
        .unwrap_or_default();
    let storage_drive = args
        .windows(2)
        .find(|w| w[0] == "--storage-drive")
        .map(|w| w[1].to_string_lossy().into_owned());
    let capture_after_ms = args
        .windows(2)
        .find(|w| w[0] == "--capture-after-ms")
        .and_then(|w| w[1].to_string_lossy().parse().ok());
    let overlay_mode = page == Page::Overview && config.amber_skin;
    let initial_size = if overlay_mode {
        [780.0, 259.13]
    } else if page == Page::Overview {
        [780.0, 228.0]
    } else {
        [780.0, 720.0]
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MachineGlass")
            .with_icon(tray::window_icon())
            .with_inner_size(initial_size)
            .with_decorations(!overlay_mode)
            .with_resizable(!overlay_mode)
            .with_min_inner_size(if overlay_mode {
                initial_size
            } else {
                [760.0, 210.0]
            })
            .with_max_inner_size([780.0, 1200.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let result = eframe::run_native(
        "MachineGlass",
        options,
        Box::new(move |cc| {
            Ok(Box::new(MachineGlass::new(
                cc,
                capture,
                page,
                query,
                storage_drive,
                capture_after_ms,
                config,
            )))
        }),
    );
    if let Err(e) = &result {
        config::log(&format!("Native window failed: {e}"));
    }
    config::log("Native event loop returned; main exiting");
    result
}

#[cfg(test)]
mod storage_layout_tests {
    use super::*;

    #[test]
    fn squarified_layout_preserves_area_weights_and_bounds() {
        let entries = [500, 300, 200]
            .into_iter()
            .enumerate()
            .map(|(index, size)| Entry {
                path: PathBuf::from(format!("F:\\{index}")),
                parent: PathBuf::from("F:\\"),
                name: index.to_string(),
                is_dir: false,
                size,
                aggregate_count: 0,
                aggregate: false,
                unmapped: false,
            })
            .collect::<Vec<_>>();
        let bounds = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
        let pieces = squarified_layout(&entries, bounds);
        assert_eq!(pieces.len(), entries.len());
        for piece in &pieces {
            assert!(piece.is_positive());
            assert!(bounds.contains_rect(*piece));
        }
        let areas: Vec<_> = pieces
            .iter()
            .map(|piece| f64::from(piece.width()) * f64::from(piece.height()))
            .collect();
        assert!((areas[0] / areas[1] - 500.0 / 300.0).abs() < 0.02);
        assert!((areas[1] / areas[2] - 300.0 / 200.0).abs() < 0.02);
    }
}
