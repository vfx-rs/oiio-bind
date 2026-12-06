//! OpenImageIO fills its plugin lists one format at a time, the first time
//! anything needs a plugin, and its attribute query hands out whatever is
//! there so far. A thread asking for the format list while another thread's
//! first open is still registering formats used to get a truncated list, as
//! short as `openexr` alone. That only happens once per process, so the test
//! runs the race in fresh child processes of itself.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Barrier;
use std::time::{Duration, Instant};

use oiio::ImageInput;

const CHILD: &str = "OIIO_BIND_PLUGIN_CATALOG_CHILD";
const READERS: u32 = 80;
const SPACING: Duration = Duration::from_micros(100);

/// One race. Runs only inside a child process, where nothing has touched the
/// plugin catalogue yet: readers start at staggered moments across the first
/// eight milliseconds while this thread opens an image, which is what
/// registers the formats.
#[test]
fn child_race() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/images/test16.png");
    let barrier = Barrier::new(READERS as usize + 1);
    let go = AtomicBool::new(false);
    let lists = std::thread::scope(|scope| {
        let readers: Vec<_> = (0..READERS)
            .map(|index| {
                let barrier = &barrier;
                let go = &go;
                scope.spawn(move || {
                    barrier.wait();
                    while !go.load(Ordering::Acquire) {
                        std::hint::spin_loop();
                    }
                    let start = Instant::now();
                    while start.elapsed() < SPACING * index {
                        std::hint::spin_loop();
                    }
                    oiio::config::format_names()
                })
            })
            .collect();
        barrier.wait();
        std::thread::sleep(Duration::from_millis(50));
        go.store(true, Ordering::Release);
        ImageInput::from_path(&image).expect("the fixture opens");
        readers
            .into_iter()
            .map(|reader| reader.join().expect("a reader panicked"))
            .collect::<Vec<_>>()
    });

    let full = oiio::config::format_names();
    let truncated: Vec<String> = lists
        .iter()
        .filter(|list| list.len() != full.len())
        .map(|list| list.join(","))
        .collect();
    assert!(
        truncated.is_empty(),
        "{} of {READERS} readers saw a partial list (full list has {}), e.g. {:?}",
        truncated.len(),
        full.len(),
        truncated.first()
    );
}

#[test]
fn the_format_list_is_complete_while_plugins_are_registering() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let exe = std::env::current_exe().expect("the test binary has a path");
    let runs = 30;
    let mut failures = Vec::new();
    for _ in 0..runs {
        let output = Command::new(&exe)
            .args(["child_race", "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .expect("the child process starts");
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr
                .lines()
                .find(|line| line.contains("partial list"))
                .unwrap_or("the child failed without a partial-list message");
            failures.push(detail.to_owned());
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {runs} processes saw a truncated format list; first: {}",
        failures.len(),
        failures[0]
    );
}
