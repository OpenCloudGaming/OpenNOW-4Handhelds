//! Runtime-loaded system SDL2. It drives the panel through KMSDRM and the Mali
//! EGL driver, so no window manager is involved. `OPENNOW_SDL2` can point at
//! another build. Controller mappings come from PortMaster's `get_controls`.

use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};

static GL_RESOLVER: AtomicUsize = AtomicUsize::new(0);

pub fn gl_resolver() -> Option<unsafe extern "C" fn(*const c_char) -> *mut c_void> {
    let pointer = GL_RESOLVER.load(Ordering::Acquire);
    if pointer == 0 {
        None
    } else {
        Some(unsafe { std::mem::transmute(pointer) })
    }
}

const INIT_VIDEO: u32 = 0x20;
const INIT_JOYSTICK: u32 = 0x200;
const INIT_GAMECONTROLLER: u32 = 0x2000;
const INIT_EVENTS: u32 = 0x4000;

const WINDOW_FULLSCREEN: u32 = 0x1;
const WINDOW_OPENGL: u32 = 0x2;
const WINDOW_SHOWN: u32 = 0x4;
const WINDOW_RESIZABLE: u32 = 0x20;
const WINDOWPOS_CENTERED: c_int = 0x2FFF_0000;

const GL_DOUBLEBUFFER: c_int = 5;
const GL_CONTEXT_MAJOR_VERSION: c_int = 17;
const GL_CONTEXT_MINOR_VERSION: c_int = 18;
const GL_CONTEXT_PROFILE_MASK: c_int = 21;
const GL_CONTEXT_PROFILE_COMPATIBILITY: c_int = 2;
const GL_CONTEXT_PROFILE_ES: c_int = 4;

const EVENT_QUIT: u32 = 0x100;
const EVENT_KEYDOWN: u32 = 0x300;
const EVENT_JOYAXISMOTION: u32 = 0x600;
const EVENT_JOYHATMOTION: u32 = 0x602;
const EVENT_JOYBUTTONDOWN: u32 = 0x603;
const EVENT_JOYBUTTONUP: u32 = 0x604;
const EVENT_JOYDEVICEADDED: u32 = 0x605;
const EVENT_CONTROLLERAXISMOTION: u32 = 0x650;
const EVENT_CONTROLLERBUTTONDOWN: u32 = 0x651;
const EVENT_CONTROLLERBUTTONUP: u32 = 0x652;

#[repr(C)]
#[derive(Default)]
struct DisplayMode {
    format: u32,
    w: c_int,
    h: c_int,
    refresh_rate: c_int,
    driver_data: usize,
}

#[repr(C, align(8))]
struct RawEvent {
    bytes: [u8; 56],
}

impl RawEvent {
    fn u32_at(&self, offset: usize) -> u32 {
        u32::from_ne_bytes(self.bytes[offset..offset + 4].try_into().unwrap())
    }
    fn i32_at(&self, offset: usize) -> i32 {
        self.u32_at(offset) as i32
    }
    fn i16_at(&self, offset: usize) -> i16 {
        i16::from_ne_bytes(self.bytes[offset..offset + 2].try_into().unwrap())
    }
}

pub enum Event {
    Quit,
    Key(i32),
    ControllerButton {
        button: u8,
        pressed: bool,
    },
    ControllerAxis {
        axis: u8,
        value: i16,
    },
    JoyButton {
        which: i32,
        button: u8,
        pressed: bool,
    },
    JoyHat {
        which: i32,
        value: u8,
    },
    JoyAxis {
        which: i32,
        axis: u8,
        value: i16,
    },
    Other,
}

pub struct Sdl {
    init: unsafe extern "C" fn(u32) -> c_int,
    quit: unsafe extern "C" fn(),
    get_error: unsafe extern "C" fn() -> *const c_char,
    current_video_driver: unsafe extern "C" fn() -> *const c_char,
    desktop_display_mode: unsafe extern "C" fn(c_int, *mut DisplayMode) -> c_int,
    gl_set_attribute: unsafe extern "C" fn(c_int, c_int) -> c_int,
    create_window:
        unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, c_int, u32) -> *mut c_void,
    destroy_window: unsafe extern "C" fn(*mut c_void),
    show_cursor: unsafe extern "C" fn(c_int) -> c_int,
    gl_create_context: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    gl_delete_context: unsafe extern "C" fn(*mut c_void),
    gl_make_current: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    gl_set_swap_interval: unsafe extern "C" fn(c_int) -> c_int,
    gl_swap_window: unsafe extern "C" fn(*mut c_void),
    gl_get_proc_address: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    gl_get_drawable_size: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int),
    poll_event: unsafe extern "C" fn(*mut RawEvent) -> c_int,
    is_game_controller: unsafe extern "C" fn(c_int) -> c_int,
    game_controller_open: unsafe extern "C" fn(c_int) -> *mut c_void,
    game_controller_name: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    game_controller_joystick: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    joystick_open: unsafe extern "C" fn(c_int) -> *mut c_void,
    joystick_name: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    joystick_num_buttons: unsafe extern "C" fn(*mut c_void) -> c_int,
    joystick_instance_id: unsafe extern "C" fn(*mut c_void) -> i32,
    game_controller_mapping: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_char>,
    sdl_free: Option<unsafe extern "C" fn(*mut c_void)>,
    mapped_pads: Vec<MappedPad>,
    _library: Library,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
struct MappedButtons {
    back: Option<u8>,
    start: Option<u8>,
    guide: Option<u8>,
    leftstick: Option<u8>,
    rightstick: Option<u8>,
    /// Raw joystick buttons (0..64) bound to any SDL controller output.
    bound_mask: u64,
}

impl MappedButtons {
    fn is_bound(&self, button: u8) -> bool {
        button < 64 && (self.bound_mask & (1u64 << button)) != 0
    }
}

struct MappedPad {
    instance: i32,
    num_buttons: i32,
    /// Parsed bindings from `SDL_GameControllerMapping`, or `None` if unavailable.
    mapped: Option<MappedButtons>,
}

pub struct Window {
    window: *mut c_void,
    context: *mut c_void,
    pub width: i32,
    pub height: i32,
}

fn symbol<T: Copy>(library: &Library, name: &str) -> Result<T, String> {
    unsafe { library.get::<T>(name.as_bytes()) }
        .map(|symbol| *symbol)
        .map_err(|error| format!("SDL2 is missing {name}: {error}"))
}

fn optional_symbol<T: Copy>(library: &Library, name: &str) -> Option<T> {
    unsafe { library.get::<T>(name.as_bytes()) }
        .ok()
        .map(|symbol| *symbol)
}

fn parse_mapped_buttons(mapping: &str) -> MappedButtons {
    let mut parsed = MappedButtons::default();
    for part in mapping.split(',') {
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        let Some(button) = value
            .strip_prefix('b')
            .and_then(|text| text.parse::<u8>().ok())
        else {
            continue;
        };
        if button < 64 {
            parsed.bound_mask |= 1u64 << button;
        }
        match name {
            "back" => parsed.back = Some(button),
            "start" => parsed.start = Some(button),
            "guide" => parsed.guide = Some(button),
            "leftstick" => parsed.leftstick = Some(button),
            "rightstick" => parsed.rightstick = Some(button),
            _ => {}
        }
    }
    parsed
}

fn raw_button_should_forward(pad: &MappedPad, button: u8) -> bool {
    if pad.num_buttons <= 16 || !matches!(button, 12..=16) {
        return false;
    }
    match pad.mapped {
        Some(mapped) => !mapped.is_bound(button),
        None => true,
    }
}

fn controller_button_should_drop(pad: &MappedPad, button: u8) -> bool {
    matches!(button, 4 | 6) && pad.mapped.is_none() && pad.num_buttons > 16
}

fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

impl Sdl {
    pub fn load() -> Result<Self, String> {
        let mut names = Vec::new();
        if let Ok(path) = std::env::var("OPENNOW_SDL2") {
            names.push(path);
        }
        if cfg!(windows) {
            names.push("SDL2.dll".into());
        } else if cfg!(target_os = "macos") {
            names.extend([
                "libSDL2-2.0.0.dylib".into(),
                "libSDL2.dylib".into(),
                "/opt/homebrew/lib/libSDL2-2.0.0.dylib".into(),
                "/usr/local/lib/libSDL2-2.0.0.dylib".into(),
            ]);
        } else {
            names.extend([
                "libSDL2-2.0.so.0".into(),
                "libSDL2-2.0.so".into(),
                "libSDL2.so".into(),
            ]);
        }
        let mut failures = Vec::new();
        let library = names
            .iter()
            .find_map(|name| match unsafe { Library::new(name) } {
                Ok(library) => Some(library),
                Err(error) => {
                    failures.push(format!("{name}: {error}"));
                    None
                }
            })
            .ok_or_else(|| format!("could not load SDL2 ({})", failures.join("; ")))?;
        Ok(Self {
            init: symbol(&library, "SDL_Init")?,
            quit: symbol(&library, "SDL_Quit")?,
            get_error: symbol(&library, "SDL_GetError")?,
            current_video_driver: symbol(&library, "SDL_GetCurrentVideoDriver")?,
            desktop_display_mode: symbol(&library, "SDL_GetDesktopDisplayMode")?,
            gl_set_attribute: symbol(&library, "SDL_GL_SetAttribute")?,
            create_window: symbol(&library, "SDL_CreateWindow")?,
            destroy_window: symbol(&library, "SDL_DestroyWindow")?,
            show_cursor: symbol(&library, "SDL_ShowCursor")?,
            gl_create_context: symbol(&library, "SDL_GL_CreateContext")?,
            gl_delete_context: symbol(&library, "SDL_GL_DeleteContext")?,
            gl_make_current: symbol(&library, "SDL_GL_MakeCurrent")?,
            gl_set_swap_interval: symbol(&library, "SDL_GL_SetSwapInterval")?,
            gl_swap_window: symbol(&library, "SDL_GL_SwapWindow")?,
            gl_get_proc_address: {
                let resolver = symbol(&library, "SDL_GL_GetProcAddress")?;
                GL_RESOLVER.store(resolver as usize, Ordering::Release);
                resolver
            },
            gl_get_drawable_size: symbol(&library, "SDL_GL_GetDrawableSize")?,
            poll_event: symbol(&library, "SDL_PollEvent")?,
            is_game_controller: symbol(&library, "SDL_IsGameController")?,
            game_controller_open: symbol(&library, "SDL_GameControllerOpen")?,
            game_controller_name: symbol(&library, "SDL_GameControllerName")?,
            game_controller_joystick: symbol(&library, "SDL_GameControllerGetJoystick")?,
            joystick_open: symbol(&library, "SDL_JoystickOpen")?,
            joystick_name: symbol(&library, "SDL_JoystickName")?,
            joystick_num_buttons: symbol(&library, "SDL_JoystickNumButtons")?,
            joystick_instance_id: symbol(&library, "SDL_JoystickInstanceID")?,
            game_controller_mapping: optional_symbol(&library, "SDL_GameControllerMapping"),
            sdl_free: optional_symbol(&library, "SDL_free"),
            mapped_pads: Vec::new(),
            _library: library,
        })
    }

    pub fn error(&self) -> String {
        text(unsafe { (self.get_error)() })
    }

    pub fn init(&self) -> Result<(), String> {
        // Face buttons stay in Xbox positions (A south, B east). The Nintendo
        // layout then swaps them onto the labels printed on the handheld.
        // SDL's label hint would swap them first and undo that default.
        // Called once on this thread before SDL or any other thread starts.
        unsafe { std::env::set_var("SDL_GAMECONTROLLER_USE_BUTTON_LABELS", "0") };
        let flags = INIT_VIDEO | INIT_JOYSTICK | INIT_GAMECONTROLLER | INIT_EVENTS;
        if unsafe { (self.init)(flags) } != 0 {
            return Err(format!("SDL_Init failed: {}", self.error()));
        }
        Ok(())
    }

    pub fn video_driver(&self) -> String {
        text(unsafe { (self.current_video_driver)() })
    }

    /// Creates the window and an OpenGL ES 3 context, which the video
    /// presenter needs. ES 2, then desktop OpenGL 2.1, are the fallbacks; the
    /// interface shaders run on all three.
    pub fn create_gl_window(
        &self,
        title: &CStr,
        windowed: Option<(i32, i32)>,
    ) -> Result<Window, String> {
        let mut mode = DisplayMode::default();
        if unsafe { (self.desktop_display_mode)(0, &mut mode) } != 0 {
            return Err(format!("no display mode: {}", self.error()));
        }
        let (width, height, flags) = match windowed {
            Some((width, height)) => (
                width,
                height,
                WINDOW_OPENGL | WINDOW_SHOWN | WINDOW_RESIZABLE,
            ),
            None => (
                mode.w,
                mode.h,
                WINDOW_FULLSCREEN | WINDOW_OPENGL | WINDOW_SHOWN,
            ),
        };
        let mut use_desktop_gl = cfg!(target_os = "macos");
        unsafe {
            if use_desktop_gl {
                (self.gl_set_attribute)(GL_CONTEXT_PROFILE_MASK, GL_CONTEXT_PROFILE_COMPATIBILITY);
                (self.gl_set_attribute)(GL_CONTEXT_MAJOR_VERSION, 2);
                (self.gl_set_attribute)(GL_CONTEXT_MINOR_VERSION, 1);
            } else {
                (self.gl_set_attribute)(GL_CONTEXT_PROFILE_MASK, GL_CONTEXT_PROFILE_ES);
                (self.gl_set_attribute)(GL_CONTEXT_MAJOR_VERSION, 3);
                (self.gl_set_attribute)(GL_CONTEXT_MINOR_VERSION, 0);
            }
            (self.gl_set_attribute)(GL_DOUBLEBUFFER, 1);
        }
        let mut window = unsafe {
            (self.create_window)(
                title.as_ptr(),
                WINDOWPOS_CENTERED,
                WINDOWPOS_CENTERED,
                width,
                height,
                flags,
            )
        };
        if window.is_null() && !use_desktop_gl {
            let es_error = self.error();
            eprintln!("OpenGL ES window failed ({es_error}); trying OpenGL 2.1");
            use_desktop_gl = true;
            unsafe {
                (self.gl_set_attribute)(GL_CONTEXT_PROFILE_MASK, GL_CONTEXT_PROFILE_COMPATIBILITY);
                (self.gl_set_attribute)(GL_CONTEXT_MAJOR_VERSION, 2);
                (self.gl_set_attribute)(GL_CONTEXT_MINOR_VERSION, 1);
                window = (self.create_window)(
                    title.as_ptr(),
                    WINDOWPOS_CENTERED,
                    WINDOWPOS_CENTERED,
                    width,
                    height,
                    flags,
                );
            }
        }
        if window.is_null() {
            return Err(format!("SDL_CreateWindow failed: {}", self.error()));
        }
        let mut context = unsafe { (self.gl_create_context)(window) };
        if context.is_null() && !use_desktop_gl {
            let es3_error = self.error();
            eprintln!("OpenGL ES 3 context failed ({es3_error}); trying OpenGL ES 2");
            unsafe {
                (self.gl_set_attribute)(GL_CONTEXT_MAJOR_VERSION, 2);
                (self.gl_set_attribute)(GL_CONTEXT_MINOR_VERSION, 0);
                context = (self.gl_create_context)(window);
            }
        }
        if context.is_null() && !use_desktop_gl {
            let es_error = self.error();
            eprintln!("OpenGL ES 2 context failed ({es_error}); trying OpenGL 2.1");
            unsafe {
                (self.gl_set_attribute)(GL_CONTEXT_PROFILE_MASK, GL_CONTEXT_PROFILE_COMPATIBILITY);
                (self.gl_set_attribute)(GL_CONTEXT_MAJOR_VERSION, 2);
                (self.gl_set_attribute)(GL_CONTEXT_MINOR_VERSION, 1);
                context = (self.gl_create_context)(window);
            }
        }
        if context.is_null() {
            let error = self.error();
            unsafe { (self.destroy_window)(window) };
            return Err(format!("OpenGL context failed: {error}"));
        }
        unsafe {
            (self.gl_make_current)(window, context);
            (self.show_cursor)(0);
        }
        let (mut width, mut height) = (0, 0);
        unsafe { (self.gl_get_drawable_size)(window, &mut width, &mut height) };
        if width <= 0 || height <= 0 {
            (width, height) = (mode.w, mode.h);
        }
        eprintln!(
            "display: {}x{} @ {} Hz, drawable {width}x{height}",
            mode.w, mode.h, mode.refresh_rate
        );
        Ok(Window {
            window,
            context,
            width,
            height,
        })
    }

    pub fn set_vsync(&self, enabled: bool) -> bool {
        let interval = if enabled { 1 } else { 0 };
        unsafe { (self.gl_set_swap_interval)(interval) == 0 && enabled }
    }

    pub fn refresh_drawable_size(&self, window: &mut Window) -> bool {
        let (mut width, mut height) = (0, 0);
        unsafe { (self.gl_get_drawable_size)(window.window, &mut width, &mut height) };
        if width <= 0 || height <= 0 || (width, height) == (window.width, window.height) {
            return false;
        }
        window.width = width;
        window.height = height;
        true
    }

    pub fn swap(&self, window: &Window) {
        unsafe { (self.gl_swap_window)(window.window) };
    }

    /// DRM file descriptor for the KMSDRM window, shared with the streamer's
    /// overlay plane. Other video drivers have no plane to borrow.
    pub fn drm_fd(&self, window: &Window) -> Option<i32> {
        #[repr(C)]
        struct Version {
            major: u8,
            minor: u8,
            patch: u8,
        }
        #[repr(C)]
        struct WmInfo {
            major: u8,
            minor: u8,
            patch: u8,
            _pad: u8,
            subsystem: i32,
            dev_index: i32,
            drm_fd: i32,
            _rest: [u8; 192],
        }
        const KMSDRM: i32 = 13;
        let get_version = unsafe {
            self._library
                .get::<unsafe extern "C" fn(*mut Version)>(b"SDL_GetVersion\0")
                .ok()?
        };
        let get_wm = unsafe {
            self._library
                .get::<unsafe extern "C" fn(*mut c_void, *mut WmInfo) -> c_int>(
                    b"SDL_GetWindowWMInfo\0",
                )
                .ok()?
        };
        let mut info = WmInfo {
            major: 0,
            minor: 0,
            patch: 0,
            _pad: 0,
            subsystem: 0,
            dev_index: 0,
            drm_fd: -1,
            _rest: [0; 192],
        };
        let mut version = Version {
            major: 0,
            minor: 0,
            patch: 0,
        };
        unsafe { get_version(&mut version) };
        info.major = version.major;
        info.minor = version.minor;
        info.patch = version.patch;
        let ok = unsafe { get_wm(window.window, &mut info) };
        if ok == 0 || info.subsystem != KMSDRM || info.drm_fd < 0 {
            None
        } else {
            Some(info.drm_fd)
        }
    }

    pub fn gl_proc(&self, name: &str) -> *mut c_void {
        debug_assert!(name.ends_with('\0'));
        unsafe { (self.gl_get_proc_address)(name.as_ptr().cast()) }
    }

    pub fn destroy(&self, window: Window) {
        unsafe {
            (self.gl_delete_context)(window.context);
            (self.destroy_window)(window.window);
        }
    }

    /// Opens a newly attached device as a game controller when SDL has a
    /// mapping for it, otherwise as a raw joystick. The bool is whether
    /// physical button 16 (FN) exists on that pad.
    pub fn open_device(&mut self, index: i32) -> (String, bool) {
        unsafe {
            if (self.is_game_controller)(index) != 0 {
                let controller = (self.game_controller_open)(index);
                if !controller.is_null() {
                    let joystick = (self.game_controller_joystick)(controller);
                    let instance = (self.joystick_instance_id)(joystick);
                    let mapping = self.controller_mapping(controller);
                    let mapped = mapping.as_deref().map(parse_mapped_buttons);
                    let name = text((self.game_controller_name)(controller));
                    eprintln!(
                        "pad: {name} config {}",
                        mapping.as_deref().unwrap_or("none")
                    );
                    let buttons = (self.joystick_num_buttons)(joystick);
                    self.mapped_pads.push(MappedPad {
                        instance,
                        num_buttons: buttons,
                        mapped,
                    });
                    return (name, buttons > 16 || mapped.is_some_and(|m| m.guide.is_some()));
                }
            }
            let joystick = (self.joystick_open)(index);
            if joystick.is_null() {
                return (format!("device {index} failed: {}", self.error()), false);
            }
            let buttons = (self.joystick_num_buttons)(joystick);
            let name = text((self.joystick_name)(joystick));
            eprintln!("pad: {name} config none");
            (format!("{name} (no SDL mapping)"), buttons > 16)
        }
    }

    fn is_mapped(&self, which: i32) -> bool {
        self.mapped_pads.iter().any(|pad| pad.instance == which)
    }

    /// Face buttons, D-pad, and bound sticks already arrive through the controller API.
    /// When a mapping could not be read on an RK3326-style 17+ button pad, Select,
    /// Start, stick clicks, and FN stay on raw joystick buttons 12..=16. When an
    /// SDL mapping is present, only unbound buttons among 12..=16 (such as R36S FN
    /// on button 16) are forwarded raw so mapped pads keep Select/Start/sticks via
    /// the controller API without double-pressing.
    fn forward_raw_button(&self, which: i32, button: u8) -> bool {
        let Some(pad) = self.mapped_pads.iter().find(|pad| pad.instance == which) else {
            return true;
        };
        raw_button_should_forward(pad, button)
    }

    fn drop_controller_button(&self, which: i32, button: u8) -> bool {
        let Some(pad) = self.mapped_pads.iter().find(|pad| pad.instance == which) else {
            return false;
        };
        controller_button_should_drop(pad, button)
    }

    fn controller_mapping(&self, controller: *mut c_void) -> Option<String> {
        let (Some(mapping), Some(free)) = (self.game_controller_mapping, self.sdl_free) else {
            return None;
        };
        let pointer = unsafe { mapping(controller) };
        if pointer.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned();
        unsafe { free(pointer.cast()) };
        Some(text)
    }

    pub fn poll(&self) -> Option<(Event, Option<i32>)> {
        let mut event = RawEvent { bytes: [0; 56] };
        if unsafe { (self.poll_event)(&mut event) } == 0 {
            return None;
        }
        let kind = event.u32_at(0);
        let which = event.i32_at(8);
        let parsed = match kind {
            EVENT_QUIT => Event::Quit,
            EVENT_JOYDEVICEADDED => return Some((Event::Other, Some(which))),
            EVENT_KEYDOWN if event.bytes[13] == 0 => Event::Key(event.i32_at(20)),
            EVENT_CONTROLLERAXISMOTION => Event::ControllerAxis {
                axis: event.bytes[12],
                value: event.i16_at(16),
            },
            // Only suppress controller Select/Start on RK3326-style 17+ button
            // pads whose mapping string could not be inspected, where they arrive
            // as raw joystick buttons 12 and 13 instead.
            EVENT_CONTROLLERBUTTONDOWN | EVENT_CONTROLLERBUTTONUP
                if self.drop_controller_button(which, event.bytes[12]) =>
            {
                Event::Other
            }
            EVENT_CONTROLLERBUTTONDOWN | EVENT_CONTROLLERBUTTONUP => Event::ControllerButton {
                button: event.bytes[12],
                pressed: kind == EVENT_CONTROLLERBUTTONDOWN,
            },
            EVENT_JOYBUTTONDOWN | EVENT_JOYBUTTONUP
                if self.forward_raw_button(which, event.bytes[12]) =>
            {
                Event::JoyButton {
                    which,
                    button: event.bytes[12],
                    pressed: kind == EVENT_JOYBUTTONDOWN,
                }
            }
            EVENT_JOYHATMOTION if !self.is_mapped(which) => Event::JoyHat {
                which,
                value: event.bytes[13],
            },
            EVENT_JOYAXISMOTION if !self.is_mapped(which) => Event::JoyAxis {
                which,
                axis: event.bytes[12],
                value: event.i16_at(16),
            },
            _ if self.is_mapped(which) => Event::Other,
            _ => Event::Other,
        };
        Some((parsed, None))
    }
}

impl Drop for Sdl {
    fn drop(&mut self) {
        unsafe { (self.quit)() };
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MappedPad, controller_button_should_drop, parse_mapped_buttons, raw_button_should_forward,
    };

    #[test]
    fn parses_mapped_buttons_and_bound_mask() {
        let trimui = "0300a3845e0400008e02000014010000,TRIMUI Player1,a:b1,b:b0,back:b6,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,guide:b8,leftshoulder:b4,leftstick:b9,lefttrigger:a2,leftx:a0,lefty:a1,rightshoulder:b5,rightstick:b10,righttrigger:a5,rightx:a3,righty:a4,start:b7,x:b3,y:b2,platform:Linux";
        let parsed = parse_mapped_buttons(trimui);
        assert_eq!(parsed.back, Some(6));
        assert_eq!(parsed.start, Some(7));
        assert_eq!(parsed.guide, Some(8));
        assert_eq!(parsed.leftstick, Some(9));
        assert_eq!(parsed.rightstick, Some(10));
        assert!(parsed.is_bound(6));
        assert!(parsed.is_bound(7));
        assert!(parsed.is_bound(8));
        assert!(!parsed.is_bound(12));
    }

    #[test]
    fn trimui_keeps_controller_select_start_guide_without_raw_forwarding() {
        let trimui = "0300a3845e0400008e02000014010000,TRIMUI Player1,a:b1,b:b0,back:b6,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,guide:b8,leftshoulder:b4,leftstick:b9,lefttrigger:a2,leftx:a0,lefty:a1,rightshoulder:b5,rightstick:b10,righttrigger:a5,rightx:a3,righty:a4,start:b7,x:b3,y:b2,platform:Linux";
        let pad = MappedPad {
            instance: 0,
            num_buttons: 11,
            mapped: Some(parse_mapped_buttons(trimui)),
        };
        assert!(pad.mapped.is_some_and(|m| m.guide.is_some()));
        for btn in [4, 5, 6] {
            assert!(!controller_button_should_drop(&pad, btn));
        }
        for raw in [6, 7, 8, 12, 13, 14, 15, 16] {
            assert!(!raw_button_should_forward(&pad, raw));
        }
    }

    #[test]
    fn r36s_portmaster_avoids_double_presses_and_keeps_fn_raw() {
        let portmaster = "a:b0,b:b1,back:b12,start:b13,leftstick:b14,rightstick:b15,platform:Linux";
        let pad = MappedPad {
            instance: 0,
            num_buttons: 17,
            mapped: Some(parse_mapped_buttons(portmaster)),
        };
        assert!(!controller_button_should_drop(&pad, 4));
        assert!(!controller_button_should_drop(&pad, 6));
        for raw in 12..=15 {
            assert!(!raw_button_should_forward(&pad, raw));
        }
        assert!(raw_button_should_forward(&pad, 16));
    }

    #[test]
    fn r36s_system_sdl_keeps_raw_select_start_sticks_and_fn() {
        let sys_sdl = "GO-Super Gamepad,a:b1,b:b0,leftstick:b10,rightstick:b11,dpup:h0.1,platform:Linux";
        let pad = MappedPad {
            instance: 0,
            num_buttons: 17,
            mapped: Some(parse_mapped_buttons(sys_sdl)),
        };
        for raw in 12..=16 {
            assert!(raw_button_should_forward(&pad, raw));
        }
        assert!(!controller_button_should_drop(&pad, 4));
        assert!(!controller_button_should_drop(&pad, 6));
    }

    #[test]
    fn unmapped_17_button_pad_keeps_raw_fallback_and_drops_controller_select_start() {
        let pad = MappedPad {
            instance: 0,
            num_buttons: 17,
            mapped: None,
        };
        assert!(controller_button_should_drop(&pad, 4));
        assert!(controller_button_should_drop(&pad, 6));
        for raw in 12..=16 {
            assert!(raw_button_should_forward(&pad, raw));
        }
    }

    #[test]
    fn pc_dualsense_drops_raw_dpad_buttons_and_keeps_controller_select_start() {
        let dualsense = "a:b1,b:b2,back:b8,start:b9,dpup:b11,dpdown:b12,dpleft:b13,dpright:b14,leftstick:b10,rightstick:b11,platform:Linux";
        let pad = MappedPad {
            instance: 0,
            num_buttons: 14,
            mapped: Some(parse_mapped_buttons(dualsense)),
        };
        assert!(!raw_button_should_forward(&pad, 12));
        assert!(!raw_button_should_forward(&pad, 13));
        assert!(!controller_button_should_drop(&pad, 4));
        assert!(!controller_button_should_drop(&pad, 6));
    }
}
