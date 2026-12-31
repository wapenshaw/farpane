//! Statistics over the picture, and the same in a file.

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::macs::{Decoder, Picture, card_name};
use crate::stats_file::StatsFile;
use farpane_session::stats::{SoundStats, Stats};
use farpane_session::{Mode, Route};

const COLUMNS: &str = "seconds,updates_per_s,drawn_per_s,longest_gap_ms,mbit_per_s,\
    kb_per_update,megapixels_per_s,waiting_percent,receiving_percent,decoding_percent,\
    ms_per_drawing,pauses,picture,desktop,window,mode,lost,\
    sound_units,sound_lost,sound_gaps,sound_wait_ms,sound_peak_db,draw_wait_ms,\
    limit_bits,decoder,sound_video_mbit_per_s,connected_seconds,decode_wait_ms,color\n";

/// How many readings of the delay to show.
pub const READINGS: usize = 60;

pub struct Overlay {
    /// How many pictures and how much of the network a second, in words.
    pub pictures: String,
    pub mbit: String,
    /// What the video takes that comes with the sound and is not seen, in words. Only
    /// where the sound has a connection of its own.
    pub unseen: Option<String>,
    /// The size of the picture, and the kind of color if it is video.
    pub picture: String,
    /// What decodes the video, and that in words. To find a card's name takes a while.
    decoder: Option<(Route, String)>,
    /// The quality, and the size of the Mac's desktop if the picture has another.
    source: String,
    /// The network's round trips in milliseconds, the newest last.
    pub delays: VecDeque<f32>,
    began: Instant,
    log: io::Result<StatsFile>,
}

/// The sizes behind the numbers, in pixels.
pub struct Sizes {
    pub picture: (u16, u16),
    pub desktop: (u16, u16),
    pub window: (u32, u32),
    /// Whether one sample of color stands for four pixels, if it is video.
    pub half_color: Option<bool>,
}

/// The kind of color of a video, as its makers write it.
pub fn color(half: bool) -> &'static str {
    match half {
        true => "4:2:0",
        false => "4:4:4",
    }
}

impl Overlay {
    /// Its file goes into `folder`.
    pub fn new(folder: &Path) -> Self {
        Self {
            pictures: "Measuring…".into(),
            mbit: String::new(),
            unseen: None,
            picture: String::new(),
            decoder: None,
            source: String::new(),
            delays: VecDeque::new(),
            began: Instant::now(),
            log: start_log(folder),
        }
    }

    /// `beside` is what the connection for the sound counted, if there is one. Its
    /// video is not seen, so its rate is on its own. The file also has both
    /// times: since the statistics were opened, and since there is a connection.
    pub fn add(
        &mut self,
        stats: &Stats,
        beside: Option<&Stats>,
        (round_trip, connected): (Option<Duration>, Option<Duration>),
        sizes: &Sizes,
        mode: Mode,
    ) {
        let seconds = stats.over.as_secs_f64();
        let share = |time: Duration| (time.as_secs_f64() / seconds * 100.0).min(100.0);
        let each = |total: f64, count: u32| total / f64::from(count.max(1));
        let (updates, drawn) = (
            f64::from(stats.updates) / seconds,
            f64::from(stats.drawn) / seconds,
        );
        let gap = stats.longest_gap.as_millis();
        let draw_wait = stats.draw_wait.as_millis();
        let mbit = stats.bytes as f64 * 8.0 / 1e6 / seconds;
        if let Some(round_trip) = round_trip {
            if self.delays.len() == READINGS {
                self.delays.pop_front();
            }
            self.delays.push_back(round_trip.as_secs_f32() * 1e3);
        }
        let size = each(stats.bytes as f64 / 1e3, stats.updates);
        let pixels = stats.pixels as f64 / 1e6 / seconds;
        let (receiving, decoding) = (share(stats.receiving), share(stats.decoding));
        let waiting = (100.0 - receiving - decoding).max(0.0);
        let drawing = each(stats.drawing.as_secs_f64() * 1e3, stats.drawn);
        let Sizes {
            picture,
            desktop,
            window,
            half_color,
        } = sizes;
        let color = half_color.map(color);

        let sound = sound_of(stats, beside);
        let hidden = beside.map_or(0.0, |beside| {
            beside.bytes as f64 * 8.0 / 1e6 / beside.over.as_secs_f64()
        });
        // Silence has no level. Nothing audible is as quiet as this.
        let loudest = (20.0 * sound.peak.log10()).max(-120.0);
        let decoder = stats.decoder.map(|route| Decoder::from(route).label());
        let row = format!(
            "{:.1},{updates:.1},{drawn:.1},{gap},{mbit:.1},{size:.0},{pixels:.1},{waiting:.0},\
             {receiving:.0},{decoding:.0},{drawing:.1},{},{}x{},{}x{},{}x{},{},{},\
             {},{},{},{},{loudest:.0},{draw_wait},{},{},{hidden:.1},{},{},{}\n",
            self.began.elapsed().as_secs_f64(),
            stats.pauses,
            picture.0,
            picture.1,
            desktop.0,
            desktop.1,
            window.0,
            window.1,
            mode.name(),
            stats.lost,
            sound.units,
            sound.lost,
            sound.gaps,
            sound.waiting.as_millis(),
            stats.limit,
            decoder.unwrap_or_default(),
            connected.map_or(String::new(), |time| time.as_secs().to_string()),
            stats.decode_wait.as_millis(),
            color.unwrap_or_default(),
        );
        if let Ok(file) = &mut self.log
            && let Err(error) = file.write(&row)
        {
            self.log = Err(error);
        }
        // Not before any of it has come, as a rate of nothing says nothing.
        let came = beside.is_some_and(|beside| beside.bytes > 0);
        self.unseen = came.then(|| format!("and {} Mbit/s for sound", rounded(hidden)));
        let mbit = rounded(mbit);
        self.mbit = match stats.limit / 1_000_000 {
            0 => format!("{mbit} Mbit/s"),
            limit => format!("{mbit} of {limit} Mbit/s"),
        };
        self.pictures = format!("{updates:.0} fps");
        let quality = Picture::from(mode).label();
        self.source = if picture.0 == 0 || picture == desktop {
            quality.into()
        } else {
            format!("{quality}, made smaller from {} × {}", desktop.0, desktop.1)
        };
        self.picture = match (picture, color) {
            ((0, _), _) => String::new(),
            ((width, height), Some(color)) => format!("{width} × {height}, {color}"),
            ((width, height), None) => format!("{width} × {height}"),
        };
        if self.decoder.as_ref().map(|(route, _)| *route) != stats.decoder {
            self.decoder = stats.decoder.map(|route| (route, decoded_by(route)));
        }
    }

    /// What decodes the video, in words, once some was.
    pub fn decoder(&self) -> Option<String> {
        self.decoder.as_ref().map(|(_, words)| words.clone())
    }

    /// What is shown, and where all the numbers go.
    pub fn note(&self) -> String {
        let source = match &*self.source {
            "" => String::new(),
            source => format!("{source}. "),
        };
        match &self.log {
            Ok(file) => format!("{source}More numbers are in {}", file.path().display()),
            Err(error) => format!("{source}More numbers could not be written to a file: {error}"),
        }
    }
}

/// One digit after the point for what would otherwise say little.
fn rounded(mbit: f64) -> String {
    match mbit {
        mbit if mbit < 9.95 => format!("{mbit:.1}"),
        mbit => format!("{mbit:.0}"),
    }
}

/// The name of the card is all that fits on a line.
fn decoded_by(route: Route) -> String {
    match route {
        Route::Software => "Decoded by the processor".into(),
        card => card_name(card),
    }
}

/// The sound comes from one session only.
fn sound_of<'a>(stats: &'a Stats, beside: Option<&'a Stats>) -> &'a SoundStats {
    &beside.unwrap_or(stats).sound
}

fn start_log(folder: &Path) -> io::Result<StatsFile> {
    let mut file = StatsFile::create(folder)?;
    file.write(COLUMNS)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Trial;

    #[test]
    fn video_says_its_kind_of_color_and_what_decodes_it() {
        let trial = Trial::new();
        let mut overlay = Overlay::new(&trial.0);
        let path = overlay.log.as_ref().unwrap().path().to_owned();
        let mut shows = |half_color, decoder| {
            let stats = Stats {
                over: Duration::from_secs(1),
                decoder,
                ..Stats::default()
            };
            let sizes = Sizes {
                picture: (3840, 2160),
                desktop: (3840, 2160),
                window: (1920, 1080),
                half_color,
            };
            overlay.add(&stats, None, (None, None), &sizes, Mode::Standard);
            (overlay.picture.clone(), overlay.decoder())
        };
        let software = Some(Route::Software);
        let processor = Some("Decoded by the processor".to_owned());
        for (half, decoder, picture, words) in [
            (None, None, "3840 × 2160", None),
            (Some(false), None, "3840 × 2160, 4:4:4", None),
            (Some(true), software, "3840 × 2160, 4:2:0", processor),
        ] {
            assert_eq!(shows(half, decoder), (picture.into(), words));
        }
        let rows = std::fs::read_to_string(&path).unwrap();
        let color = |row: &str| row.rsplit(',').next().unwrap().to_owned();
        let colors: Vec<_> = rows.lines().map(color).collect();
        assert_eq!(colors, ["color", "", "4:4:4", "4:2:0"]);
    }

    #[test]
    fn the_file_has_the_time_connected_beside_its_own() {
        let trial = Trial::new();
        let mut overlay = Overlay::new(&trial.0);
        let path = overlay.log.as_ref().unwrap().path().to_owned();
        let stats = Stats {
            over: Duration::from_secs(1),
            decode_wait: Duration::from_millis(40),
            ..Stats::default()
        };
        let sizes = Sizes {
            picture: (1, 1),
            desktop: (1, 1),
            window: (1, 1),
            half_color: None,
        };
        let connected = Some(Duration::from_secs(300));
        overlay.add(&stats, None, (None, connected), &sizes, Mode::Standard);
        overlay.add(&stats, None, (None, None), &sizes, Mode::Standard);
        drop(overlay);
        let rows = std::fs::read_to_string(&path).unwrap();
        let rows: Vec<Vec<_>> = rows.lines().map(|row| row.split(',').collect()).collect();
        let columns = COLUMNS.split(',').count();
        assert!(rows.iter().all(|row| row.len() == columns));
        assert_eq!(rows[0].join(",") + "\n", COLUMNS);
        let cell = |row: usize, name| {
            let column = rows[0].iter().position(|column| *column == name);
            rows[row][column.expect(name)]
        };
        assert_eq!(
            (cell(1, "seconds"), cell(1, "decode_wait_ms")),
            ("0.0", "40")
        );
        assert_eq!(
            (cell(1, "connected_seconds"), cell(2, "connected_seconds")),
            ("300", "")
        );
    }

    #[test]
    fn the_video_that_comes_with_the_sound_has_a_rate_of_its_own() {
        let trial = Trial::new();
        let mut overlay = Overlay::new(&trial.0);
        let counted = |bytes| Stats {
            over: Duration::from_secs(1),
            bytes,
            ..Stats::default()
        };
        let sizes = Sizes {
            picture: (1, 1),
            desktop: (1, 1),
            window: (1, 1),
            half_color: None,
        };
        let (picture, sound) = (counted(1_000_000), counted(3_000_000));
        overlay.add(&picture, Some(&sound), (None, None), &sizes, Mode::Standard);
        assert_eq!(overlay.mbit, "8.0 Mbit/s", "the picture's own");
        assert_eq!(overlay.unseen.as_deref(), Some("and 24 Mbit/s for sound"));
        overlay.add(
            &picture,
            Some(&counted(0)),
            (None, None),
            &sizes,
            Mode::Standard,
        );
        assert_eq!(overlay.unseen, None, "nothing has come");
        // Smooth has no second connection, and so no such video.
        overlay.add(&picture, None, (None, None), &sizes, Mode::Standard);
        assert_eq!(overlay.unseen, None);
    }

    #[test]
    fn the_sound_is_counted_where_it_plays() {
        let counted = |units| Stats {
            updates: 7,
            sound: SoundStats {
                units,
                ..SoundStats::default()
            },
            ..Stats::default()
        };
        let (smooth, standard, beside) = (counted(100), counted(0), counted(99));
        assert_eq!(sound_of(&smooth, None).units, 100);
        assert_eq!(sound_of(&standard, None).units, 0);
        assert_eq!(sound_of(&standard, Some(&beside)).units, 99);
    }
}
