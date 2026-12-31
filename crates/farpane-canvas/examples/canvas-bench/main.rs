//! Can a GPUI window show the Mac's picture exactly, and fast enough?
//!
//! Two ways to show it are compared. `image` gives GPUI the picture as image
//! tiles. `layer` draws it beneath GPUI from another thread.
//!
//! With `--live`, a real session with a scripted Mac is drawn on the layer as the app does,
//! and what its pictures, its data and its input wait for is measured. See `live.rs`.

#[cfg(windows)]
mod live;
#[cfg(windows)]
mod screen;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    bench::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This checks Windows only.");
}

#[cfg(windows)]
mod bench {
    use std::fs;
    use std::io::BufWriter;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, anyhow, bail};
    use clap::{Parser, ValueEnum};
    use fake_mac::page::Page;
    use farpane_canvas::layer::Layer;
    use farpane_canvas::tiles::Tiles;
    use farpane_canvas::view::View;
    use farpane_protocol::frame::Rect;
    use gpui::{
        AnyWindowHandle, App, AsyncApp, Bounds, MouseButton, MouseDownEvent, Pixels, Task, Window,
        WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, canvas, div,
        prelude::*, px, rgb, size,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;

    use crate::{live, screen};

    const BAR: (f32, f32, f32) = (8.0, 360.0, 36.0);
    const BAR_COLOR: u32 = 0x2b5c9e;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
    enum Route {
        Image,
        Layer,
    }

    /// Compare ways to show the Mac's picture in a GPUI window.
    #[derive(Parser)]
    struct Args {
        #[arg(long, default_value = "layer")]
        route: Route,
        /// The picture's size
        #[arg(long, default_value = "3840x2160", value_parser = parse_size)]
        picture: (u32, u32),
        /// The window's size in physical pixels
        #[arg(long, default_value = "1600x900", value_parser = parse_size)]
        window: (u32, u32),
        /// How many pictures a second the pretend Mac sends
        #[arg(long, default_value_t = 60)]
        rate: u32,
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        /// Compare the screen with the picture instead of measuring speed
        #[arg(long)]
        check: bool,
        /// Measure a session instead, for `--samples` times `--seconds`
        #[arg(long)]
        live: bool,
        #[command(flatten)]
        how: live::How,
        /// Where --check saves what it saw
        #[arg(long, default_value = "probe-output")]
        out: String,
    }

    fn parse_size(text: &str) -> anyhow::Result<(u32, u32)> {
        let (width, height) = text.split_once('x').context("write it as 3840x2160")?;
        let (width, height) = (width.parse()?, height.parse()?);
        if !(320..=16_384).contains(&width) || !(200..=16_384).contains(&height) {
            bail!("the size must be from 320x200 to 16384x16384");
        }
        Ok((width, height))
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Zoom {
        Fit,
        Actual((u32, u32)),
    }

    #[derive(Clone, Copy, PartialEq)]
    struct Placed {
        window: (u32, u32),
        view: View,
        scale_factor: f32,
    }

    struct Prepared {
        number: u64,
        took: Duration,
        tiles: Tiles,
    }

    #[derive(Default)]
    struct Stats {
        numbers: Vec<u64>,
        /// Copying each picture into images, off GPUI's thread.
        prepare: Vec<Duration>,
        /// Handing each picture to the graphics driver.
        upload: Vec<Duration>,
    }

    struct Shared {
        route: Route,
        page: Page,
        rate: u32,
        /// Always the first picture, so that the screen can be compared with it.
        still: bool,
        stop: AtomicBool,
        zoom: Mutex<Zoom>,
        placed: Mutex<Option<Placed>>,
        latest: Mutex<Option<Prepared>>,
        stats: Mutex<Stats>,
        /// What the clicks hit: a pixel of the picture, or the bar.
        clicks: Mutex<Vec<Option<(u32, u32)>>>,
        failure: Mutex<Option<String>>,
    }

    impl Shared {
        fn due(&self, start: Instant) -> u64 {
            if self.still {
                0
            } else {
                (start.elapsed().as_secs_f64() * f64::from(self.rate)) as u64
            }
        }

        fn running(&self) -> bool {
            !self.stop.load(Ordering::Relaxed)
        }

        fn whole(&self) -> Rect {
            Rect {
                x: 0,
                y: 0,
                width: self.page.size.0 as u16,
                height: self.page.size.1 as u16,
            }
        }

        /// Keeps the newest picture ready as images.
        fn prepare_images(&self) {
            let (start, mut last) = (Instant::now(), None);
            while self.running() {
                let number = self.due(start);
                if last.replace(number) == Some(number) {
                    thread::sleep(Duration::from_micros(500));
                    continue;
                }
                let began = Instant::now();
                let mut tiles = Tiles::default();
                let whole = self.whole();
                tiles.update(
                    (whole.width, whole.height),
                    false,
                    self.page.frame(number),
                    &[whole],
                );
                let prepared = Prepared {
                    number,
                    took: began.elapsed(),
                    tiles,
                };
                *self.latest.lock().unwrap() = Some(prepared);
            }
        }

        /// Draws the newest picture on its own layer.
        fn draw_layer(&self, hwnd: isize) -> windows::core::Result<()> {
            let mut layer = Layer::new(HWND(hwnd as _))?;
            let whole = self.whole();
            let size = (whole.width, whole.height);
            let (start, mut last, mut shown) = (Instant::now(), None, None);
            while self.running() {
                let number = self.due(start);
                let placed = *self.placed.lock().unwrap();
                let (Some(place), false) = (placed, (last, shown) == (Some(number), placed)) else {
                    thread::sleep(Duration::from_micros(500));
                    continue;
                };
                let new = last.replace(number) != Some(number);
                if new {
                    let began = Instant::now();
                    layer.upload(size, self.page.frame(number), &[whole])?;
                    self.stats.lock().unwrap().upload.push(began.elapsed());
                }
                layer.show(place.window, &place.view, 0.0)?;
                shown = placed;
                if new {
                    self.stats.lock().unwrap().numbers.push(number);
                }
            }
            Ok(())
        }
    }

    struct Desktop {
        shared: Arc<Shared>,
        tiles: Tiles,
    }

    impl Desktop {
        fn image_canvas(&mut self, window: &mut Window) -> impl IntoElement + use<> {
            let mut fresh = false;
            if let Some(new) = self.shared.latest.lock().unwrap().take() {
                self.tiles.replace(new.tiles, window);
                let mut stats = self.shared.stats.lock().unwrap();
                stats.numbers.push(new.number);
                stats.prepare.push(new.took);
                fresh = true;
            }
            window.request_animation_frame();
            let (tiles, shared) = (self.tiles.clone(), Arc::clone(&self.shared));
            let paint = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                let place = shared.placed.lock().unwrap().expect("set while rendering");
                let began = Instant::now();
                if let Err(error) = tiles.paint(&place.view, window) {
                    *shared.failure.lock().unwrap() = Some(error.to_string());
                }
                if fresh {
                    shared.stats.lock().unwrap().upload.push(began.elapsed());
                }
            };
            canvas(|_, _, _| (), paint).absolute().size_full()
        }
    }

    impl Render for Desktop {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let scale_factor = window.scale_factor();
            let viewport = window.viewport_size();
            let physical = |length: Pixels| (f32::from(length) * scale_factor).round() as u32;
            let area = (physical(viewport.width), physical(viewport.height));
            let picture = self.shared.page.size;
            let view = match *self.shared.zoom.lock().unwrap() {
                Zoom::Fit => View::fit(area, picture),
                Zoom::Actual(pan) => View::actual(area, picture, pan),
            };
            *self.shared.placed.lock().unwrap() = Some(Placed {
                window: area,
                view,
                scale_factor,
            });
            let (on_picture, on_bar) = (Arc::clone(&self.shared), Arc::clone(&self.shared));
            let (top, width, height) = BAR;
            let bar = div()
                .absolute()
                .top(px(top))
                .left((viewport.width - px(width)) / 2.0)
                .w(px(width))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .rounded_lg()
                .bg(rgb(BAR_COLOR))
                .text_color(rgb(0xffffff))
                .child("Farpane canvas check")
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    on_bar.clicks.lock().unwrap().push(None);
                });
            div()
                .size_full()
                .relative()
                .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, _| {
                    let at = |length: Pixels| (f32::from(length) * scale_factor).round() as u32;
                    let position = (at(event.position.x), at(event.position.y));
                    let hit = view.picture_pixel(position);
                    on_picture.clicks.lock().unwrap().extend(hit.map(Some));
                })
                .when(self.shared.route == Route::Image, |root| {
                    root.bg(rgb(0x000000)).child(self.image_canvas(window))
                })
                .child(bar)
        }
    }

    pub fn run() -> anyhow::Result<()> {
        let args = Args::parse();
        if args.live {
            return live::run(args.how, args.picture, args.window, args.rate, args.seconds);
        }
        let zoom = if args.check {
            Zoom::Actual((0, 0))
        } else {
            Zoom::Fit
        };
        let shared = Arc::new(Shared {
            route: args.route,
            page: Page::new(args.picture),
            rate: args.rate,
            still: args.check,
            stop: AtomicBool::new(false),
            zoom: Mutex::new(zoom),
            placed: Mutex::default(),
            latest: Mutex::default(),
            stats: Mutex::default(),
            clicks: Mutex::default(),
            failure: Mutex::default(),
        });
        let result = Arc::new(Mutex::new(Err(anyhow!("the window did not open"))));
        gpui_platform::application().run({
            let result = Arc::clone(&result);
            move |cx: &mut App| {
                let opened = open(&shared, cx);
                cx.spawn(async move |cx| {
                    let done = match opened.await {
                        Ok(window) if args.check => check(&shared, &args, window.into(), cx).await,
                        Ok(window) => measure(&shared, &args, window.into(), cx).await,
                        Err(error) => Err(error),
                    };
                    let failure = shared.failure.lock().unwrap().take();
                    *result.lock().unwrap() = failure.map_or(done, |why| Err(anyhow!(why)));
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
        std::mem::replace(&mut *result.lock().unwrap(), Ok(()))
    }

    fn open(shared: &Arc<Shared>, cx: &mut App) -> Task<anyhow::Result<WindowHandle<Desktop>>> {
        let bounds = Bounds::centered(None, size(px(800.0), px(450.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: false,
            // GPUI otherwise halves the rate of a window without the keyboard.
            inactive_frame_interval: None,
            window_background: match shared.route {
                Route::Image => WindowBackgroundAppearance::Opaque,
                Route::Layer => WindowBackgroundAppearance::Transparent,
            },
            ..Default::default()
        };
        let desktop = Desktop {
            shared: Arc::clone(shared),
            tiles: Tiles::default(),
        };
        cx.open_window(options, |_, cx| cx.new(|_| desktop))
    }

    fn handle(window: AnyWindowHandle, cx: &mut AsyncApp) -> anyhow::Result<HWND> {
        cx.update(|cx| {
            window.update(cx, |_, window, _| {
                match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
                    Ok(RawWindowHandle::Win32(handle)) => Ok(HWND(handle.hwnd.get() as _)),
                    other => Err(anyhow!("no window handle: {other:?}")),
                }
            })
        })?
    }

    /// Starts the thread that supplies the pictures.
    fn start(shared: &Arc<Shared>, hwnd: HWND) -> thread::JoinHandle<()> {
        let (shared, hwnd) = (Arc::clone(shared), hwnd.0 as isize);
        thread::spawn(move || match shared.route {
            Route::Image => shared.prepare_images(),
            Route::Layer => {
                if let Err(error) = shared.draw_layer(hwnd) {
                    *shared.failure.lock().unwrap() = Some(error.to_string());
                }
            }
        })
    }

    async fn pause(milliseconds: u64, cx: &AsyncApp) {
        cx.background_executor()
            .timer(Duration::from_millis(milliseconds))
            .await;
    }

    async fn measure(
        shared: &Arc<Shared>,
        args: &Args,
        window: AnyWindowHandle,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        let hwnd = handle(window, cx)?;
        screen::place(hwnd, None, args.window)?;
        let pictures = start(shared, hwnd);
        pause(1000, cx).await;
        *shared.stats.lock().unwrap() = Stats::default();
        let (began, (cpu, _)) = (Instant::now(), screen::used()?);
        pause(args.seconds * 1000, cx).await;
        let stats = std::mem::take(&mut *shared.stats.lock().unwrap());
        let (elapsed, (cpu_after, memory)) = (began.elapsed().as_secs_f64(), screen::used()?);
        shared.stop.store(true, Ordering::Relaxed);
        pictures.join().expect("the picture thread");

        let shown = stats.numbers.len();
        let sent = match stats.numbers[..] {
            [first, .., last] => last - first + 1,
            _ => bail!("no pictures were shown"),
        };
        println!(
            "{:?} on {}, {}x{}: {:.1} of {} pictures a second shown, {} of {sent} skipped, {:.0}% of one processor core, {memory} MiB",
            args.route,
            screen::graphics()?,
            args.picture.0,
            args.picture.1,
            shown as f64 / elapsed,
            args.rate,
            sent - shown as u64,
            (cpu_after - cpu) / elapsed * 100.0,
        );
        for (what, mut times) in [("prepare", stats.prepare), ("upload", stats.upload)] {
            times.sort();
            if let Some(longest) = times.last() {
                let at = |percent: usize| times[(times.len() - 1) * percent / 100].as_secs_f64();
                println!(
                    "  {what}: {:.1} ms usually, {:.1} ms at 95%, {:.1} ms at most",
                    at(50) * 1000.0,
                    at(95) * 1000.0,
                    longest.as_secs_f64() * 1000.0,
                );
            }
        }
        Ok(())
    }

    async fn check(
        shared: &Arc<Shared>,
        args: &Args,
        window: AnyWindowHandle,
        cx: &mut AsyncApp,
    ) -> anyhow::Result<()> {
        let hwnd = handle(window, cx)?;
        screen::square_corners(hwnd)?;
        screen::place(hwnd, None, args.window)?;
        let pictures = start(shared, hwnd);
        let larger = (args.window.0 + 163, args.window.1 + 91);
        let mut good = true;
        for step in ["actual size", "panned", "resized", "other display"] {
            match step {
                "panned" => *shared.zoom.lock().unwrap() = Zoom::Actual((501, 303)),
                "resized" => screen::place(hwnd, None, larger)?,
                "other display" => match screen::other_display(hwnd) {
                    Some(corner) => {
                        screen::place(hwnd, Some(corner), args.window)?;
                        pause(500, cx).await;
                        // Windows resizes the window for the new display's scaling.
                        screen::place(hwnd, None, args.window)?;
                    }
                    None => continue,
                },
                _ => {}
            }
            cx.refresh();
            pause(1000, cx).await;
            let shot = screen::capture(hwnd)?;
            let place = (*shared.placed.lock().unwrap()).context("nothing was drawn")?;
            save(&shot, &args.out, &format!("{:?}-{step}", args.route))?;
            good &= compare(&shot, &place, &shared.page, step);

            shared.clicks.lock().unwrap().clear();
            let on_picture = (place.window.0 / 3, place.window.1 / 2);
            let bar = bar(&place);
            let on_bar = ((bar.0.0 + bar.1.0) / 2, (bar.0.1 + bar.1.1) / 2);
            let reached = screen::click(hwnd, on_picture)?;
            pause(200, cx).await;
            let reached = screen::click(hwnd, on_bar)? && reached;
            pause(200, cx).await;
            let clicks = std::mem::take(&mut *shared.clicks.lock().unwrap());
            let right = reached && clicks == [place.view.picture_pixel(on_picture), None];
            println!(
                "  {} clicks: {clicks:?}, sent to this window: {reached}",
                verdict(right)
            );
            good &= right;
        }
        *shared.zoom.lock().unwrap() = Zoom::Fit;
        cx.refresh();
        pause(500, cx).await;
        let name = format!("{:?}-fit", args.route);
        save(&screen::capture(hwnd)?, &args.out, &name)?;
        shared.stop.store(true, Ordering::Relaxed);
        pictures.join().expect("the picture thread");
        if !good {
            bail!("the screen did not match");
        }
        Ok(())
    }

    fn verdict(good: bool) -> &'static str {
        if good { "PASS" } else { "FAIL" }
    }

    /// The bar's corners in physical pixels, with a margin for its soft edges.
    fn bar(place: &Placed) -> ((u32, u32), (u32, u32)) {
        let (top, width, height) = BAR;
        let physical = |length: f32| length * place.scale_factor;
        let left = (place.window.0 as f32 - physical(width)) / 2.0;
        (
            ((left - 2.0) as u32, (physical(top) - 2.0) as u32),
            (
                (left + physical(width) + 2.0).ceil() as u32,
                (physical(top + height) + 2.0).ceil() as u32,
            ),
        )
    }

    /// Whether every pixel outside the bar is the picture's own.
    fn compare(shot: &screen::Shot, place: &Placed, page: &Page, step: &str) -> bool {
        let ((left, top), (right, bottom)) = bar(place);
        let (frame, row) = (page.frame(0), page.size.0 as usize);
        let (mut wrong, mut most, mut compared) = (0_u64, 0, 0_u64);
        for (index, seen) in shot.bgra.as_chunks::<4>().0.iter().enumerate() {
            let at = (index as u32 % shot.size.0, index as u32 / shot.size.0);
            if (left..right).contains(&at.0) && (top..bottom).contains(&at.1) {
                continue;
            }
            let wanted = place.view.picture_pixel(at).map_or(&[0; 4][..], |(x, y)| {
                &frame[(y as usize * row + x as usize) * 4..][..4]
            });
            let apart = (0..3).map(|i| seen[i].abs_diff(wanted[i])).max();
            compared += 1;
            wrong += u64::from(apart > Some(0));
            most = most.max(apart.unwrap_or_default());
        }
        let inside = (left + 12, (top + bottom) / 2);
        let at = (inside.1 * shot.size.0 + inside.0) as usize * 4;
        let [blue, green, red] = [shot.bgra[at], shot.bgra[at + 1], shot.bgra[at + 2]];
        let bar_shown =
            rgb(BAR_COLOR) == rgb(u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue));
        let good = wrong == 0 && bar_shown && shot.size == place.window;
        println!(
            "{} {step}: {}x{} at {:.0}%, {wrong} of {compared} pixels differ, by up to {most}, bar on top: {bar_shown}",
            verdict(good),
            shot.size.0,
            shot.size.1,
            place.scale_factor * 100.0,
        );
        good
    }

    fn save(shot: &screen::Shot, folder: &str, name: &str) -> anyhow::Result<()> {
        fs::create_dir_all(folder)?;
        let name = format!("canvas-{}.png", name.to_lowercase().replace(' ', "-"));
        let file = BufWriter::new(fs::File::create(Path::new(folder).join(name))?);
        let mut encoder = png::Encoder::new(file, shot.size.0, shot.size.1);
        encoder.set_color(png::ColorType::Rgb);
        let rgb: Vec<u8> = shot
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[blue, green, red, _]| [red, green, blue])
            .collect();
        encoder.write_header()?.write_image_data(&rgb)?;
        Ok(())
    }
}
