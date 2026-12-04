use owo_colors::OwoColorize;
use std::sync::LazyLock;
use supports_color::Stream;

/// Probed once — terminal color support does not change over a process's lifetime,
/// so re-detecting on every styled fragment is wasted work.
static COLOR_ENABLED: LazyLock<bool> =
    LazyLock::new(|| supports_color::on(Stream::Stdout).is_some());

macro_rules! style_fn {
    ($name:ident, $($method:ident).+) => {
        pub fn $name(text: &str) -> String {
            if *COLOR_ENABLED {
                text.$($method()).+.to_string()
            } else {
                text.to_string()
            }
        }
    };
}

style_fn!(success, green);
style_fn!(error, red.bold);
style_fn!(warning, yellow);
style_fn!(bold, bold);
style_fn!(dimmed, dimmed);
style_fn!(cyan, cyan);
style_fn!(green, green);
style_fn!(magenta, magenta);
style_fn!(yellow, yellow);
style_fn!(red, red);
style_fn!(diff_add, green);
style_fn!(diff_del, red);
