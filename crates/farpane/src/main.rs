#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// What talks to the system by its own interfaces is marked below, and nothing else may
// need `unsafe`.
#![deny(unsafe_code)]

mod auto;
#[cfg(any(test, not(windows)))]
mod block_on;
#[allow(unsafe_code)]
mod clock;
mod connection_link;
mod desktop;
#[cfg_attr(windows, allow(unsafe_code))]
mod diagnostics;
#[cfg(target_os = "linux")]
mod displays;
mod drop_down;
mod folders;
mod frame;
mod hint;
mod home;
mod icons;
mod instance;
#[cfg_attr(windows, allow(unsafe_code))]
#[cfg_attr(not(windows), path = "no_jump_list.rs")]
mod jump_list;
mod launch;
mod link;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
mod linux_memory;
#[cfg_attr(windows, allow(unsafe_code))]
mod logbook;
mod macs;
#[cfg_attr(windows, allow(unsafe_code))]
mod message_box;
mod monitor_names;
mod motion;
#[cfg_attr(windows, allow(unsafe_code))]
mod move_file;
mod nearby;
mod overlay;
mod own_names;
mod parts;
mod portable;
mod running;
mod settings;
mod speaker;
mod stage_layout;
mod stats_file;
#[cfg(windows)]
#[allow(unsafe_code)]
mod subclass;
#[cfg(all(test, not(windows)))]
mod test_bus;
mod theme;
mod update;
#[cfg_attr(windows, path = "windows_folders.rs", allow(unsafe_code))]
#[cfg_attr(not(windows), path = "linux_folders.rs")]
mod user_folders;
mod vault;
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod wayland;
#[cfg_attr(windows, allow(unsafe_code))]
#[cfg_attr(not(windows), path = "no_system_keys.rs")]
mod windows_keys;
mod words;

/// RivaTuner Statistics Server, which comes with MSI Afterburner, rewrites
/// Windows' graphics code in every program to draw its overlay. It does so while
/// that code runs, and Farpane draws from two threads, so it crashed there. It
/// looks for this name in a program, and stays out if it finds 0. `build.rs` has
/// the linker show it.
#[cfg(windows)]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
#[used]
#[allow(non_upper_case_globals, reason = "RivaTuner looks for this name")]
pub static RTSSHooksCompatibility: u32 = 0;

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    linux_memory::share_pools();
    let (given, root) = home::Given::read();
    if std::env::var_os(home::ONLY_HERE).is_some_and(|set| set == "1") {
        farpane_session::address::stay_here();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(requests) = instance::first(&root, &args) else {
        return;
    };
    // An earlier version may be open on the folder that it had the Macs in. Then this one
    // must not take them from there, and hands over to it instead.
    let former = folders::former::left_by_an_earlier_version(&root);
    let mut others = vec![requests];
    if let Some(former) = &former {
        let Some(requests) = instance::first(former, &args) else {
            return;
        };
        others.push(requests);
    }
    let (kept, notes) = folders::former::take_over(root, former.as_deref());
    logbook::start(&kept.logs());
    for note in notes {
        log::info!("{note}");
    }
    stats_file::tidy(&kept.statistics());
    let settings = kept.settings().to_owned();
    let updates = updates_for(&given, settings.clone());
    folders::keep_in(kept);
    let passwords = given.passwords();
    instance::show_running();
    let (later, place) = (others.clone(), given.place());
    application(&given)
        .with_assets(icons::Icons)
        // `running.rs` ends it. GPUI would do so with the last window, before a session that
        // still closes has said whether the Mac is locked.
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx| {
            // Wayland or X11. The name has nothing of the display's address.
            #[cfg(target_os = "linux")]
            log::info!("display: {}", cx.compositor_name());
            // Without them it goes on with the system's own.
            let _ = cx.text_system().add_fonts(icons::fonts());
            gpui_component::init(cx);
            motion::start(cx);
            speaker::look(cx);
            running::start(settings, passwords, place.is_listed(), cx);
            if let Some(updates) = updates {
                running::here(cx).update(cx, |running, cx| running.set_up_updates(updates, cx));
            }
            home::follow_news(place.clone(), cx);
            home::open(given, cx);
            for requests in later {
                home::take_requests(requests, place.clone(), cx);
            }
        });
    // Nothing writes the settings any more, so the next one may.
    others.iter().for_each(instance::end);
    // A session can still close if Windows itself ends Farpane. Wait for that.
    farpane_session::wait_for_closes();
    // The AppImage that took this one's place. It becomes the one that runs once this one
    // is gone, or once it asks for the folder and hears that nobody serves it any more.
    if let Some(mut next) = update::restart_waiting()
        && let Err(error) = next.spawn()
    {
        log::error!("the new Farpane did not start: {}", error.kind());
    }
}

/// What this Farpane can do about its updates, if its build knows where they are. The
/// Microsoft Store updates its own copy.
fn updates_for(given: &home::Given, settings: std::path::PathBuf) -> Option<running::Setup> {
    if home::is_from_store() {
        return None;
    }
    Some(running::Setup {
        source: update::source(home::is_test_edition())?,
        settings,
        restart: given.restart(),
        place: update::place,
        install: std::rc::Rc::new(update::install),
        automatic: !cfg!(debug_assertions),
    })
}

#[cfg(not(target_os = "linux"))]
fn application(_: &home::Given) -> gpui::Application {
    gpui_platform::application()
}

/// Wayland where the desktop offers it, and X11 otherwise or when asked to. GPUI would
/// start without any display, with windows that nobody sees, so that ends here instead.
#[cfg(target_os = "linux")]
fn application(given: &home::Given) -> gpui::Application {
    use gpui::WindowingModes;

    // GPUI ends with a panic where a display server does not answer.
    let modes = match displays::choose(&displays::Environment::here(), given.x11()) {
        displays::Open::Either if !given.x11() => WindowingModes::WAYLAND | WindowingModes::X11,
        displays::Open::Either => WindowingModes::X11,
        displays::Open::X11 { silent } => {
            if silent {
                log::warn!("display: X11, as Wayland did not answer");
            }
            WindowingModes::X11
        }
        displays::Open::Nothing => {
            log::error!("there is no display to open a window on");
            eprintln!("Farpane found no display to open a window on.");
            std::process::exit(1);
        }
    };
    gpui_platform::linux(modes)
}
