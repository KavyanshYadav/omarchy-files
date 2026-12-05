mod activity;
mod browser;
mod browser_host;
mod commands;
mod dashboard;
mod details;
mod downloads;
mod editor;
mod keymap;
mod lan;
mod locations;
mod media;
mod palette;
mod preferences;
mod recovery;
mod selection;
mod session;
mod settings;
mod split;
mod terminal;
mod theme;
mod tray;
mod utilities;
mod view;

use std::{env, ffi::OsStr, io, path::PathBuf};

use browser::Browser;
use file_engine::Engine;
use gpui::{
    App, AppContext, Application, Bounds, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use tray::Action;

fn main() -> io::Result<()> {
    let arg = env::args_os().nth(1);
    let initial = match arg.as_deref() {
        Some(value) if value == OsStr::new("--downloads-worker") => return downloads::run_worker(),
        Some(value) if value == OsStr::new("--browser-host") => return browser_host::run(),
        Some(value) if value == OsStr::new("--browser-download-prompt") => {
            return downloads::capture::run();
        }
        Some(value) if value == OsStr::new("--open-downloads") => Action::Downloads,
        Some(value) if value == OsStr::new("--tray") => Action::Hidden,
        _ => Action::Open(arg.map(PathBuf::from).map(|path| {
            if path.is_absolute() {
                path
            } else {
                env::current_dir().map_or_else(|_| path.clone(), |directory| directory.join(&path))
            }
        })),
    };
    let (send, receive) = async_channel::bounded(32);
    let _instance = match tray::single_instance(&initial, send.clone()) {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => return Ok(()),
        Err(error) => {
            eprintln!("Files window activation unavailable: {error}");
            None
        }
    };
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let prefs = preferences::Preferences::load();

    Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(gpuikit::assets())
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx: &mut App| {
            gpuikit::init(cx);
            theme::start(cx, prefs.theme_mode, prefs.system_icons);
            Browser::bind_keys(cx);
            keymap::remember_defaults(cx);
            keymap::apply(&prefs.shortcuts, cx);

            let tray = tray::start(send);
            let tray_available = tray.is_some();
            let mut window = match initial {
                Action::Hidden if tray_available => None,
                action => open_window(cx, &home, action),
            };
            if !tray_available {
                cx.on_window_closed(|cx, _| {
                    if cx.windows().is_empty() {
                        cx.quit();
                    }
                })
                .detach();
                if window.is_none() {
                    cx.quit();
                    return;
                }
            }
            cx.spawn(async move |cx| {
                let _tray = tray;
                while let Ok(action) = receive.recv().await {
                    let keep_going = cx.update(|cx| {
                        if matches!(action, Action::Quit) {
                            let close = window
                                .as_ref()
                                .and_then(|window| {
                                    window
                                        .update(cx, |browser, window, cx| {
                                            browser.allow_editor_window_close(window, cx)
                                        })
                                        .ok()
                                })
                                .unwrap_or(true);
                            if close {
                                cx.quit();
                                return false;
                            }
                            return true;
                        }
                        if matches!(action, Action::Hidden) {
                            return true;
                        }
                        if let Some(existing) = window
                            && existing
                                .update(cx, |browser, window, cx| {
                                    activate(browser, window, cx, &action);
                                    window.activate_window();
                                })
                                .is_ok()
                        {
                            cx.activate(true);
                        } else {
                            window = open_window(cx, &home, action);
                        }
                        true
                    });
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        });
    Ok(())
}

fn activate(
    browser: &mut Browser,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Browser>,
    action: &Action,
) {
    match action {
        Action::Downloads => browser.open_downloads(false, window, cx),
        Action::Open(Some(path)) => browser.dashboard_go(path.clone(), window, cx),
        _ => {}
    }
}

fn open_window(
    cx: &mut App,
    home: &std::path::Path,
    action: Action,
) -> Option<WindowHandle<Browser>> {
    let requested = match &action {
        Action::Open(path) => path.clone(),
        _ => None,
    };
    let restore = requested.is_none();
    let path = requested.unwrap_or_else(|| home.to_owned());
    let prefs = preferences::Preferences::load();
    let start_dashboard = restore && prefs.start_dashboard;
    let engine = Engine::new()
        .map_err(|error| eprintln!("Could not start Files: {error}"))
        .ok()?;
    let home = home.to_owned();
    let bounds = Bounds::centered(None, size(px(1120.), px(720.)), cx);
    let window = cx
        .open_window(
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
                    let mut browser = Browser::new(engine, home, path, restore, prefs, window, cx);
                    if matches!(action, Action::Downloads) {
                        browser.open_downloads(false, window, cx);
                    } else if start_dashboard {
                        browser.open_dashboard(window, cx);
                    }
                    browser
                });
                let weak = browser.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |browser, cx| {
                        browser.allow_editor_window_close(window, cx)
                    })
                    .unwrap_or(true)
                });
                browser
            },
        )
        .map_err(|error| eprintln!("Could not open Files: {error:#}"))
        .ok()?;
    cx.activate(true);
    Some(window)
}
