//! Native Linux GTK4 Counter application in pure Rust (zero external crates).

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr;

#[link(name = "gtk-4")]
#[link(name = "gio-2.0")]
#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn gtk_application_new(id: *const c_char, flags: c_int) -> *mut c_void;
    fn g_application_run(app: *mut c_void, argc: c_int, argv: *mut *mut c_char) -> c_int;
    fn g_object_unref(object: *mut c_void);
    fn g_signal_connect_data(
        instance: *mut c_void,
        signal: *const c_char,
        handler: *const c_void,
        data: *mut c_void,
        destroy: *const c_void,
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
    fn gtk_box_append(container: *mut c_void, child: *mut c_void);
    fn gtk_widget_set_hexpand(widget: *mut c_void, expand: c_int);
    fn gtk_widget_set_vexpand(widget: *mut c_void, expand: c_int);
    fn gtk_widget_set_sensitive(widget: *mut c_void, sensitive: c_int);
    fn gtk_widget_add_css_class(widget: *mut c_void, css_class: *const c_char);

    fn gtk_label_new(text: *const c_char) -> *mut c_void;
    fn gtk_label_get_text(label: *mut c_void) -> *const c_char;
    fn gtk_label_set_text(label: *mut c_void, text: *const c_char);
    fn gtk_label_set_xalign(label: *mut c_void, xalign: f32);
    fn gtk_button_new_with_label(text: *const c_char) -> *mut c_void;
}

const GTK_ORIENTATION_HORIZONTAL: c_int = 0;
const GTK_ORIENTATION_VERTICAL: c_int = 1;
const GTK_STYLE_PROVIDER_PRIORITY_APPLICATION: c_uint = 600;
const G_APPLICATION_NON_UNIQUE: c_int = 32;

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
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
    color: #1d1b18;
}

.bench-badge {
    font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace;
    font-size: 11px;
    font-weight: 500;
    color: #6b655c;
    background-color: #ebe7df;
    border-radius: 4px;
    padding: 3px 8px;
}

.bench-sheet {
    background-color: #fbfaf7;
    border: 1px solid #dedad2;
    border-radius: 6px;
    padding: 20px;
}

.counter-kicker {
    font-size: 11px;
    font-weight: 600;
    color: #6b655c;
}

.counter-value {
    font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace;
    font-size: 40px;
    font-weight: 600;
    color: #1d1b18;
}

button.bench-primary {
    background-image: none;
    background-color: #c24518;
    color: #fbfaf7;
    border: 1px solid #a83a13;
    border-radius: 4px;
    padding: 9px 14px;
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
    padding: 9px 14px;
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
";

struct CounterState {
    label: *mut c_void,
    reset_btn: *mut c_void,
    badge: *mut c_void,
}

unsafe fn gtk_count_get(label: *mut c_void) -> i32 {
    unsafe {
        CStr::from_ptr(gtk_label_get_text(label))
            .to_string_lossy()
            .parse()
            .unwrap_or(0)
    }
}

unsafe fn gtk_count_set(state: &CounterState, value: i32) {
    let text = CString::new(value.to_string()).expect("valid count");
    let badge = CString::new(if value == 0 { "idle" } else { "active" }).expect("valid badge");
    unsafe {
        gtk_label_set_text(state.label, text.as_ptr());
        gtk_label_set_text(state.badge, badge.as_ptr());
        gtk_widget_set_sensitive(state.reset_btn, c_int::from(value != 0));
    }
}

unsafe extern "C" fn increment(_: *mut c_void, data: *mut c_void) {
    unsafe {
        let state = &*(data as *const CounterState);
        let value = gtk_count_get(state.label).saturating_add(1);
        gtk_count_set(state, value);
    }
}

unsafe extern "C" fn reset(_: *mut c_void, data: *mut c_void) {
    unsafe {
        let state = &*(data as *const CounterState);
        gtk_count_set(state, 0);
    }
}

unsafe fn install_css() {
    unsafe {
        let display = gdk_display_get_default();
        if display.is_null() {
            return;
        }
        let provider = gtk_css_provider_new();
        let css = CString::new(WORKBENCH_CSS).expect("valid CSS");
        gtk_css_provider_load_from_string(provider, css.as_ptr());
        gtk_style_context_add_provider_for_display(
            display,
            provider,
            GTK_STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        g_object_unref(provider);
    }
}

unsafe extern "C" fn activate(app: *mut c_void, _: *mut c_void) {
    unsafe {
        install_css();

        let window = gtk_application_window_new(app);
        gtk_window_set_title(window, c"Counter".as_ptr());
        gtk_window_set_default_size(window, 360, 250);

        let root = gtk_box_new(GTK_ORIENTATION_VERTICAL, 16);
        gtk_widget_add_css_class(root, c"bench-root".as_ptr());

        let header = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
        let title = gtk_label_new(c"Counter".as_ptr());
        gtk_label_set_xalign(title, 0.0);
        gtk_widget_set_hexpand(title, 1);
        gtk_widget_add_css_class(title, c"bench-title".as_ptr());

        let badge = gtk_label_new(c"idle".as_ptr());
        gtk_widget_add_css_class(badge, c"bench-badge".as_ptr());
        gtk_box_append(header, title);
        gtk_box_append(header, badge);

        let sheet = gtk_box_new(GTK_ORIENTATION_VERTICAL, 6);
        gtk_widget_set_vexpand(sheet, 1);
        gtk_widget_add_css_class(sheet, c"bench-sheet".as_ptr());

        let kicker = gtk_label_new(c"Current count".as_ptr());
        gtk_label_set_xalign(kicker, 0.0);
        gtk_widget_add_css_class(kicker, c"counter-kicker".as_ptr());

        let label = gtk_label_new(c"0".as_ptr());
        gtk_label_set_xalign(label, 0.0);
        gtk_widget_add_css_class(label, c"counter-value".as_ptr());

        gtk_box_append(sheet, kicker);
        gtk_box_append(sheet, label);

        let actions = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 10);
        let add = gtk_button_new_with_label(c"Increment".as_ptr());
        gtk_widget_set_hexpand(add, 1);
        gtk_widget_add_css_class(add, c"bench-primary".as_ptr());

        let clear = gtk_button_new_with_label(c"Reset".as_ptr());
        gtk_widget_set_sensitive(clear, 0);
        gtk_widget_add_css_class(clear, c"bench-secondary".as_ptr());

        gtk_box_append(actions, add);
        gtk_box_append(actions, clear);

        gtk_box_append(root, header);
        gtk_box_append(root, sheet);
        gtk_box_append(root, actions);

        let state = Box::into_raw(Box::new(CounterState {
            label,
            reset_btn: clear,
            badge,
        }));

        g_signal_connect_data(
            add,
            c"clicked".as_ptr(),
            increment as *const c_void,
            state.cast(),
            ptr::null(),
            0,
        );
        g_signal_connect_data(
            clear,
            c"clicked".as_ptr(),
            reset as *const c_void,
            state.cast(),
            ptr::null(),
            0,
        );

        gtk_window_set_child(window, root);
        gtk_window_present(window);
    }
}

fn main() {
    unsafe {
        let app = gtk_application_new(
            c"org.rupicola.example.counter".as_ptr(),
            G_APPLICATION_NON_UNIQUE,
        );
        g_signal_connect_data(
            app,
            c"activate".as_ptr(),
            activate as *const c_void,
            ptr::null_mut(),
            ptr::null(),
            0,
        );
        let status = g_application_run(app, 0, ptr::null_mut());
        g_object_unref(app);
        std::process::exit(status);
    }
}
