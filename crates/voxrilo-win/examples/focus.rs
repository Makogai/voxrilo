//! Times how long the focused app takes to describe its text field.

#[cfg(windows)]
fn main() {
    use std::time::{Duration, Instant};
    use voxrilo_win::{FieldWatcher, HiddenWindow, prepare_process};

    prepare_process();
    let window = HiddenWindow::new().expect("window");
    let watcher = FieldWatcher::new(window.waker()).expect("watcher");
    for ticket in 0..8 {
        let asked = Instant::now();
        watcher.ask(ticket);
        let field = loop {
            if let Some((_, field)) = watcher.reply() {
                break field;
            }
            std::thread::sleep(Duration::from_micros(200));
        };
        let known = field.is_some();
        println!(
            "{:.1} ms, described: {known}",
            asked.elapsed().as_secs_f64() * 1000.0
        );
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(not(windows))]
fn main() {}
