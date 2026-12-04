//! Native Linux GTK4 Bench Notes application in pure Rust (zero external crates).

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr;

#[link(name = "gtk-4")]
#[link(name = "gio-2.0")]
#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn gtk_application_new(application_id: *const c_char, flags: c_int) -> *mut c_void;
    fn g_application_run(app: *mut c_void, argc: c_int, argv: *mut *mut c_char) -> c_int;
    fn g_object_unref(obj: *mut c_void);
    fn g_signal_connect_data(
        instance: *mut c_void,
        detailed_signal: *const c_char,
        c_handler: *const c_void,
        data: *mut c_void,
        destroy_data: *const c_void,
        connect_flags: c_int,
    ) -> usize;

    fn gdk_display_get_default() -> *mut c_void;
    fn gtk_css_provider_new() -> *mut c_void;
    fn gtk_css_provider_load_from_string(provider: *mut c_void, data: *const c_char);
    fn gtk_style_context_add_provider_for_display(
        display: *mut c_void,
        provider: *mut c_void,
        priority: c_uint,
    );

    fn gtk_application_window_new(app: *mut c_void) -> *mut c_void;
    fn gtk_window_set_title(window: *mut c_void, title: *const c_char);
    fn gtk_window_set_default_size(window: *mut c_void, width: c_int, height: c_int);
    fn gtk_window_set_child(window: *mut c_void, child: *mut c_void);
    fn gtk_window_present(window: *mut c_void);

    fn gtk_box_new(orientation: c_int, spacing: c_int) -> *mut c_void;
    fn gtk_box_append(box_w: *mut c_void, child: *mut c_void);
    fn gtk_widget_set_hexpand(widget: *mut c_void, expand: c_int);
    fn gtk_widget_set_vexpand(widget: *mut c_void, expand: c_int);
    fn gtk_widget_set_sensitive(widget: *mut c_void, sensitive: c_int);
    fn gtk_widget_set_visible(widget: *mut c_void, visible: c_int);
    fn gtk_widget_add_css_class(widget: *mut c_void, css_class: *const c_char);

    fn gtk_label_new(str_: *const c_char) -> *mut c_void;
    fn gtk_label_set_text(label: *mut c_void, str_: *const c_char);
    fn gtk_label_set_xalign(label: *mut c_void, xalign: f32);
    fn gtk_label_set_wrap(label: *mut c_void, wrap: c_int);
    fn gtk_entry_new() -> *mut c_void;
    fn gtk_entry_set_placeholder_text(entry: *mut c_void, text: *const c_char);
    fn gtk_editable_get_text(editable: *mut c_void) -> *const c_char;
    fn gtk_editable_set_text(editable: *mut c_void, text: *const c_char);
    fn gtk_button_new_with_label(label: *const c_char) -> *mut c_void;
    fn gtk_list_box_new() -> *mut c_void;
    fn gtk_list_box_set_selection_mode(box_w: *mut c_void, mode: c_int);
    fn gtk_list_box_append(box_w: *mut c_void, child: *mut c_void);
    fn gtk_list_box_remove_all(box_w: *mut c_void);
    fn gtk_scrolled_window_new() -> *mut c_void;
    fn gtk_scrolled_window_set_child(scrolled: *mut c_void, child: *mut c_void);
}

const GTK_ORIENTATION_HORIZONTAL: c_int = 0;
const GTK_ORIENTATION_VERTICAL: c_int = 1;
const GTK_SELECTION_NONE: c_int = 0;
const GTK_STYLE_PROVIDER_PRIORITY_APPLICATION: c_uint = 600;
const G_APPLICATION_NON_UNIQUE: c_int = 32;
const WINDOW_WIDTH: c_int = 640;
const WINDOW_HEIGHT: c_int = 480;

const WORKBENCH_CSS: &str = r"
window {
    background-color: #f6f4f0;
    color: #1d1b18;
    font-family: 'Inter', 'Cantarell', sans-serif;
}

.bench-root {
    padding: 24px;
}

.bench-title {
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.01em;
    color: #1d1b18;
}

.bench-count {
    font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace;
    font-size: 12px;
    font-weight: 500;
    color: #6b655c;
    background-color: #ebe7df;
    border-radius: 4px;
    padding: 3px 8px;
}

.field-label {
    font-size: 12px;
    font-weight: 600;
    color: #57524a;
}

entry.bench-entry {
    background-color: #fbfaf7;
    color: #1d1b18;
    border: 1px solid #d5d0c7;
    border-radius: 4px;
    padding: 8px 10px;
    min-height: 20px;
    box-shadow: none;
}

entry.bench-entry:focus-within {
    border-color: #c24518;
    outline: none;
}

button.bench-primary {
    background-image: none;
    background-color: #c24518;
    color: #fbfaf7;
    border: 1px solid #a83a13;
    border-radius: 4px;
    padding: 8px 14px;
    font-weight: 600;
    box-shadow: none;
}

button.bench-primary:hover {
    background-color: #a83a13;
}

button.bench-primary:active {
    background-color: #8f300f;
}

button.bench-secondary {
    background-image: none;
    background-color: transparent;
    color: #57524a;
    border: 1px solid #d5d0c7;
    border-radius: 4px;
    padding: 6px 12px;
    font-weight: 500;
    box-shadow: none;
}

button.bench-secondary:hover {
    background-color: #ebe7df;
    color: #1d1b18;
}

button.bench-secondary:disabled {
    opacity: 0.45;
}

scrolledwindow.bench-sheet {
    background-color: #fbfaf7;
    border: 1px solid #dedad2;
    border-radius: 6px;
}

list.bench-list {
    background-color: transparent;
}

list.bench-list > row {
    padding: 12px 14px;
    border-bottom: 1px solid #ece8e0;
}

list.bench-list > row:last-child {
    border-bottom: none;
}

.note-index {
    font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace;
    font-size: 12px;
    color: #8c857b;
    min-width: 24px;
}

.note-body {
    font-size: 14px;
    color: #1d1b18;
}

.note-meta {
    font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace;
    font-size: 11px;
    color: #8c857b;
}

.bench-empty {
    font-size: 13px;
    color: #6b655c;
    padding: 20px 14px;
}
";

const INITIAL_NOTES: &[(&str, &str)] = &[
    ("09:14", "Calibrate 2x HiDPI scale factor on Xvfb before recording"),
    ("09:28", "Verify AT-SPI bus isolation does not read host desktop"),
    ("10:05", "Check landscape cutout bounds on Pixel 8 and Redmi Note"),
    ("10:42", "Trim static tail frames when compositor goes idle"),
];

struct AppState {
    entry: *mut c_void,
    listbox: *mut c_void,
    counter: *mut c_void,
    clear_btn: *mut c_void,
    empty_label: *mut c_void,
    count: usize,
}

fn c(s: &str) -> CString {
    CString::new(s).expect("valid C string")
}

unsafe fn append_note_row(listbox: *mut c_void, index: usize, time: &str, text: &str) {
    unsafe {
        let row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 12);

        let idx = gtk_label_new(c(&format!("{index:02}")).as_ptr());
        gtk_label_set_xalign(idx, 0.0);
        gtk_widget_add_css_class(idx, c("note-index").as_ptr());

        let body = gtk_label_new(c(text).as_ptr());
        gtk_label_set_xalign(body, 0.0);
        gtk_label_set_wrap(body, 1);
        gtk_widget_set_hexpand(body, 1);
        gtk_widget_add_css_class(body, c("note-body").as_ptr());

        let meta = gtk_label_new(c(time).as_ptr());
        gtk_label_set_xalign(meta, 1.0);
        gtk_widget_add_css_class(meta, c("note-meta").as_ptr());

        gtk_box_append(row, idx);
        gtk_box_append(row, body);
        gtk_box_append(row, meta);
        gtk_list_box_append(listbox, row);
    }
}

unsafe fn sync_counter(state: &AppState) {
    unsafe {
        let label = if state.count == 1 {
            "1 note".to_owned()
        } else {
            format!("{} notes", state.count)
        };
        gtk_label_set_text(state.counter, c(&label).as_ptr());
        gtk_widget_set_sensitive(state.clear_btn, c_int::from(state.count > 0));
        gtk_widget_set_visible(state.empty_label, c_int::from(state.count == 0));
    }
}

unsafe extern "C" fn on_save(_widget: *mut c_void, user_data: *mut c_void) {
    unsafe {
        let state = &mut *user_data.cast::<AppState>();
        let raw = gtk_editable_get_text(state.entry);
        if raw.is_null() {
            return;
        }
        let text = CStr::from_ptr(raw).to_string_lossy().trim().to_owned();
        if text.is_empty() {
            return;
        }
        state.count += 1;
        append_note_row(state.listbox, state.count, "now", &text);
        gtk_editable_set_text(state.entry, c("").as_ptr());
        sync_counter(state);
    }
}

unsafe extern "C" fn on_clear(_widget: *mut c_void, user_data: *mut c_void) {
    unsafe {
        let state = &mut *user_data.cast::<AppState>();
        gtk_list_box_remove_all(state.listbox);
        state.count = 0;
        sync_counter(state);
    }
}

unsafe extern "C" fn on_activate(app: *mut c_void, _user_data: *mut c_void) {
    unsafe {
        let provider = gtk_css_provider_new();
        gtk_css_provider_load_from_string(provider, c(WORKBENCH_CSS).as_ptr());
        let display = gdk_display_get_default();
        if !display.is_null() {
            gtk_style_context_add_provider_for_display(
                display,
                provider,
                GTK_STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let win = gtk_application_window_new(app);
        gtk_window_set_title(win, c("Bench notes").as_ptr());
        gtk_window_set_default_size(win, WINDOW_WIDTH, WINDOW_HEIGHT);

        let root = gtk_box_new(GTK_ORIENTATION_VERTICAL, 16);
        gtk_widget_add_css_class(root, c("bench-root").as_ptr());
        gtk_window_set_child(win, root);

        let header = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
        let title = gtk_label_new(c("Bench notes").as_ptr());
        gtk_label_set_xalign(title, 0.0);
        gtk_widget_set_hexpand(title, 1);
        gtk_widget_add_css_class(title, c("bench-title").as_ptr());
        let counter = gtk_label_new(c("").as_ptr());
        gtk_widget_add_css_class(counter, c("bench-count").as_ptr());
        gtk_box_append(header, title);
        gtk_box_append(header, counter);
        gtk_box_append(root, header);

        let composer = gtk_box_new(GTK_ORIENTATION_VERTICAL, 6);
        let field_label = gtk_label_new(c("New note").as_ptr());
        gtk_label_set_xalign(field_label, 0.0);
        gtk_widget_add_css_class(field_label, c("field-label").as_ptr());
        gtk_box_append(composer, field_label);

        let input_row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
        let entry = gtk_entry_new();
        gtk_entry_set_placeholder_text(entry, c("e.g. Check 2x scale on Wayland").as_ptr());
        gtk_widget_set_hexpand(entry, 1);
        gtk_widget_add_css_class(entry, c("bench-entry").as_ptr());
        let save_btn = gtk_button_new_with_label(c("Save note").as_ptr());
        gtk_widget_add_css_class(save_btn, c("bench-primary").as_ptr());
        gtk_box_append(input_row, entry);
        gtk_box_append(input_row, save_btn);
        gtk_box_append(composer, input_row);
        gtk_box_append(root, composer);

        let sheet_box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
        let scrolled = gtk_scrolled_window_new();
        gtk_widget_set_vexpand(scrolled, 1);
        gtk_widget_add_css_class(scrolled, c("bench-sheet").as_ptr());
        let listbox = gtk_list_box_new();
        gtk_list_box_set_selection_mode(listbox, GTK_SELECTION_NONE);
        gtk_widget_add_css_class(listbox, c("bench-list").as_ptr());
        for (idx, (time, note)) in INITIAL_NOTES.iter().enumerate() {
            append_note_row(listbox, idx + 1, time, note);
        }
        let empty_label = gtk_label_new(c("No notes yet.").as_ptr());
        gtk_label_set_xalign(empty_label, 0.0);
        gtk_widget_add_css_class(empty_label, c("bench-empty").as_ptr());
        gtk_box_append(sheet_box, listbox);
        gtk_box_append(sheet_box, empty_label);
        gtk_scrolled_window_set_child(scrolled, sheet_box);
        gtk_box_append(root, scrolled);

        let footer = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
        let spacer = gtk_label_new(c("").as_ptr());
        gtk_widget_set_hexpand(spacer, 1);
        let clear_btn = gtk_button_new_with_label(c("Clear notes").as_ptr());
        gtk_widget_add_css_class(clear_btn, c("bench-secondary").as_ptr());
        gtk_box_append(footer, spacer);
        gtk_box_append(footer, clear_btn);
        gtk_box_append(root, footer);

        let state = Box::into_raw(Box::new(AppState {
            entry,
            listbox,
            counter,
            clear_btn,
            empty_label,
            count: INITIAL_NOTES.len(),
        }));
        sync_counter(&*state);

        g_signal_connect_data(
            save_btn,
            c("clicked").as_ptr(),
            on_save as *const c_void,
            state.cast(),
            ptr::null(),
            0,
        );
        g_signal_connect_data(
            entry,
            c("activate").as_ptr(),
            on_save as *const c_void,
            state.cast(),
            ptr::null(),
            0,
        );
        g_signal_connect_data(
            clear_btn,
            c("clicked").as_ptr(),
            on_clear as *const c_void,
            state.cast(),
            ptr::null(),
            0,
        );

        gtk_window_present(win);
    }
}

fn main() {
    unsafe {
        let app = gtk_application_new(
            c("dev.rupicola.example.Gtk4Notes").as_ptr(),
            G_APPLICATION_NON_UNIQUE,
        );
        g_signal_connect_data(
            app,
            c("activate").as_ptr(),
            on_activate as *const c_void,
            ptr::null_mut(),
            ptr::null(),
            0,
        );
        let status = g_application_run(app, 0, ptr::null_mut());
        g_object_unref(app);
        std::process::exit(status);
    }
}
