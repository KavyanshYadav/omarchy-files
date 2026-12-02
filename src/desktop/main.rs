mod activity;
mod browser;
mod commands;
mod dashboard;
mod lan;
mod locations;
mod palette;
mod preferences;
mod recovery;
mod selection;
mod session;
mod split;
mod theme;
mod utilities;
mod view;

use std::{env, io, path::PathBuf};

use browser::Browser;
use file_engine::Engine;
use gpui::{App, AppContext, Application, Bounds, WindowBounds, WindowOptions, px, size};

fn main() -> io::Result<()> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let requested = env::args_os().nth(1).map(PathBuf::from);
    let start_on_dashboard = requested.is_none();
    let initial = requested.unwrap_or_else(|| home.clone());
    let engine = Engine::new()?;

    Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(gpuikit::assets())
        .run(move |cx: &mut App| {
            gpuikit::init(cx);
            theme::start(cx);
            Browser::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1120.), px(720.)), cx);
            let window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(460.), px(360.))),
                    titlebar: None,
                    ..Default::default()
                },
                |window, cx| {
                    window.set_app_id("dev.filemanager.Files");
                    window.set_window_title("Files");
                    let browser = cx.new(|cx| {
                        let mut browser =
                            Browser::new(engine, home, initial, start_on_dashboard, window, cx);
                        if start_on_dashboard {
                            browser.open_dashboard(window, cx);
                        }
                        browser
                    });
                    let weak = browser.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        let _ = weak.update(cx, |browser, _| browser.save_session());
                        true
                    });
                    browser
                },
            );
            match window {
                Ok(_) => {
                    cx.on_window_closed(|cx, _| {
                        if cx.windows().is_empty() {
                            cx.quit();
                        }
                    })
                    .detach();
                    cx.activate(true);
                }
                Err(error) => {
                    eprintln!("Could not open Files: {error:#}");
                    cx.quit();
                }
            }
        });
    Ok(())
}
