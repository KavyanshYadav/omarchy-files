use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, SyncSender},
    },
    time::Duration,
};

use gpui::RenderImage;
use libloading::Library;

use super::player::{Command, Update};

type Handle = *mut c_void;
type Wakeup = unsafe extern "C" fn(*mut c_void);

#[repr(C)]
struct RenderParam {
    name: c_int,
    value: *mut c_void,
}

const END: RenderParam = RenderParam {
    name: 0,
    value: ptr::null_mut(),
};

// Values from mpv's stable client.h and render.h ABI.
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const END_FILE_ERROR: c_int = 4;
const UPDATE_FRAME: u64 = 1;

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

struct Api {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate: unsafe extern "C" fn(Handle),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    set_option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *const Event,
    create_render: unsafe extern "C" fn(*mut Handle, Handle, *mut RenderParam) -> c_int,
    free_render: unsafe extern "C" fn(Handle),
    update_callback: unsafe extern "C" fn(Handle, Option<Wakeup>, *mut c_void),
    render_updates: unsafe extern "C" fn(Handle) -> u64,
    render: unsafe extern "C" fn(Handle, *mut RenderParam) -> c_int,
    _library: Library,
}

impl Api {
    fn load() -> Result<Self, String> {
        let library = unsafe { Library::new("libmpv.so.2") }
            .map_err(|_| "Install libmpv to play video inside Files.".to_owned())?;
        macro_rules! symbol {
            ($name:literal) => {
                *unsafe { library.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|error| format!("Could not load libmpv's `{}` API. {error}", $name))?
            };
        }
        Ok(Self {
            create: symbol!("mpv_create"),
            initialize: symbol!("mpv_initialize"),
            terminate: symbol!("mpv_terminate_destroy"),
            error_string: symbol!("mpv_error_string"),
            set_option: symbol!("mpv_set_option_string"),
            set_property: symbol!("mpv_set_property_string"),
            get_property: symbol!("mpv_get_property"),
            command: symbol!("mpv_command_async"),
            wait_event: symbol!("mpv_wait_event"),
            create_render: symbol!("mpv_render_context_create"),
            free_render: symbol!("mpv_render_context_free"),
            update_callback: symbol!("mpv_render_context_set_update_callback"),
            render_updates: symbol!("mpv_render_context_update"),
            render: symbol!("mpv_render_context_render"),
            _library: library,
        })
    }

    fn check(&self, code: c_int) -> Result<(), String> {
        if code >= 0 {
            return Ok(());
        }
        let details = unsafe { CStr::from_ptr((self.error_string)(code)) }.to_string_lossy();
        Err(format!("mpv could not play this file. {details}"))
    }
}

struct Playback {
    api: Api,
    core: Handle,
    context: Handle,
    wake: Box<SyncSender<Command>>,
}

impl Playback {
    fn new(path: &Path, wake: SyncSender<Command>) -> Result<Self, String> {
        let api = Api::load()?;
        let core = unsafe { (api.create)() };
        if core.is_null() {
            return Err("Could not initialize mpv.".into());
        }
        let mut player = Self {
            api,
            core,
            context: ptr::null_mut(),
            wake: Box::new(wake),
        };
        for (key, value) in [
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"vo", c"libmpv"),
            (c"pause", c"yes"),
            (c"keep-open", c"yes"),
            (c"access-references", c"no"),
        ] {
            player
                .api
                .check(unsafe { (player.api.set_option)(core, key.as_ptr(), value.as_ptr()) })?;
        }
        player.api.check(unsafe { (player.api.initialize)(core) })?;
        let mut params = [
            RenderParam {
                name: 1,
                value: c"sw".as_ptr().cast_mut().cast(),
            },
            END,
        ];
        player.api.check(unsafe {
            (player.api.create_render)(&mut player.context, core, params.as_mut_ptr())
        })?;
        // The context is freed before the boxed callback state can be dropped.
        unsafe {
            (player.api.update_callback)(
                player.context,
                Some(wake_render),
                ptr::from_mut(player.wake.as_mut()).cast(),
            );
        }
        let source = CString::new(path.as_os_str().as_bytes()).map_err(|_| "Invalid media path")?;
        player.command(&[c"loadfile", &source])?;
        Ok(player)
    }

    fn command(&self, args: &[&CStr]) -> Result<(), String> {
        let args: Vec<_> = args
            .iter()
            .map(|arg| arg.as_ptr())
            .chain([ptr::null()])
            .collect();
        self.api
            .check(unsafe { (self.api.command)(self.core, 0, args.as_ptr()) })
    }

    fn property<T: Default>(&self, name: &CStr, format: c_int) -> T {
        let mut value = T::default();
        // Each caller pairs the property format with its corresponding ABI type.
        unsafe {
            (self.api.get_property)(
                self.core,
                name.as_ptr(),
                format,
                ptr::from_mut(&mut value).cast(),
            )
        };
        value
    }

    fn set(&self, name: &CStr, value: &CStr) {
        unsafe { (self.api.set_property)(self.core, name.as_ptr(), value.as_ptr()) };
    }

    fn update_state(&self, update: &mut Update) {
        update.time = self.property(c"time-pos", FORMAT_DOUBLE);
        update.duration = self.property(c"duration", FORMAT_DOUBLE);
        update.paused = self.property::<c_int>(c"pause", FORMAT_FLAG) != 0;
        update.muted = self.property::<c_int>(c"mute", FORMAT_FLAG) != 0;
    }

    fn drain_events(&self) -> Result<(), String> {
        loop {
            let event = unsafe { &*(self.api.wait_event)(self.core, 0.0) };
            if event.id == 0 {
                return Ok(());
            }
            if event.id == EVENT_END_FILE && !event.data.is_null() {
                let details = unsafe { &*event.data.cast::<EndFile>() };
                if details.reason == END_FILE_ERROR {
                    return self.api.check(details.error);
                }
            }
        }
    }

    fn make_frame(&self, buffer: &mut Vec<u8>, limit: i32) -> Result<Arc<RenderImage>, String> {
        let width: i64 = self.property(c"dwidth", FORMAT_INT64);
        let height: i64 = self.property(c"dheight", FORMAT_INT64);
        let (width, height) = if width > 0 && height > 0 {
            (width as f64, height as f64)
        } else {
            (640., 360.)
        };
        let scale = (f64::from(limit) / width)
            .min(f64::from(limit) * 9. / 16. / height)
            .min(1.);
        let mut size = [
            (width * scale).round().max(1.) as i32,
            (height * scale).round().max(1.) as i32,
        ];
        let line = size[0] as usize * 4;
        let mut stride = line.next_multiple_of(64);
        let height = size[1] as usize;
        buffer.resize(stride * height + 63, 0);
        let offset = buffer.as_ptr().align_offset(64);
        let mut blocking = 0;
        let mut params = [
            RenderParam {
                name: 17,
                value: size.as_mut_ptr().cast(),
            },
            RenderParam {
                name: 18,
                value: c"bgr0".as_ptr().cast_mut().cast(),
            },
            RenderParam {
                name: 19,
                value: ptr::from_mut(&mut stride).cast(),
            },
            RenderParam {
                name: 20,
                value: buffer[offset..].as_mut_ptr().cast(),
            },
            RenderParam {
                name: 12,
                value: ptr::from_mut(&mut blocking).cast(),
            },
            END,
        ];
        self.api
            .check(unsafe { (self.api.render)(self.context, params.as_mut_ptr()) })?;
        let mut bytes = Vec::with_capacity(line * height);
        for row in buffer[offset..offset + stride * height].chunks_exact_mut(stride) {
            for pixel in row[..line].chunks_exact_mut(4) {
                pixel[3] = 255;
            }
            bytes.extend_from_slice(&row[..line]);
        }
        let frame = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, bytes)
            .ok_or_else(|| "mpv returned an invalid frame size".to_owned())?;
        Ok(Arc::new(RenderImage::new([image::Frame::new(frame)])))
    }
}

unsafe extern "C" fn wake_render(context: *mut c_void) {
    let wake = unsafe { &*context.cast::<SyncSender<Command>>() };
    let _ = wake.try_send(Command::Wake);
}

impl Drop for Playback {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                (self.api.update_callback)(self.context, None, ptr::null_mut());
                (self.api.free_render)(self.context);
            }
            (self.api.terminate)(self.core);
        }
    }
}

pub(super) fn run(
    path: &Path,
    commands: Receiver<Command>,
    wake: SyncSender<Command>,
    stopped: &std::sync::atomic::AtomicBool,
    output: &Mutex<Update>,
    notify: &async_channel::Sender<()>,
) -> Result<(), String> {
    let playback = Playback::new(path, wake)?;
    let mut state = Update::default();
    let mut buffer = Vec::new();
    let mut limit = 640;
    let mut force_frame = false;
    while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
        let command = commands
            .recv_timeout(Duration::from_millis(if state.paused { 120 } else { 32 }))
            .ok();
        match command {
            Some(Command::Toggle) => {
                if playback.property::<c_int>(c"eof-reached", FORMAT_FLAG) != 0 {
                    playback.command(&[c"seek", c"0", c"absolute"])?;
                }
                let playing = playback.property::<c_int>(c"pause", FORMAT_FLAG) == 0;
                playback.set(c"pause", if playing { c"yes" } else { c"no" });
            }
            Some(Command::Mute) => {
                playback.command(&[c"cycle", c"mute"])?;
            }
            Some(Command::Seek(value, absolute)) => {
                let value = CString::new(format!("{value:.3}")).unwrap();
                playback.command(&[
                    c"seek",
                    &value,
                    if absolute { c"absolute" } else { c"relative" },
                ])?;
            }
            Some(Command::Limit(value)) => {
                limit = value;
                force_frame = true;
            }
            _ => {}
        }
        playback.drain_events()?;
        let flags = unsafe { (playback.api.render_updates)(playback.context) };
        let has_video = playback.property::<i64>(c"dwidth", FORMAT_INT64) > 0;
        if has_video && (flags & UPDATE_FRAME != 0 || force_frame) {
            state.frame = Some(playback.make_frame(&mut buffer, limit)?);
            force_frame = false;
        }
        playback.update_state(&mut state);
        if let Ok(mut output) = output.lock() {
            let changed = state.frame.is_some()
                || (output.time - state.time).abs() > 0.01
                || output.duration != state.duration
                || output.paused != state.paused
                || output.muted != state.muted;
            if changed {
                output.time = state.time;
                output.duration = state.duration;
                output.paused = state.paused;
                output.muted = state.muted;
                if let Some(frame) = state.frame.take() {
                    output.frame = Some(frame);
                }
                let _ = notify.try_send(());
            }
        }
    }
    Ok(())
}
