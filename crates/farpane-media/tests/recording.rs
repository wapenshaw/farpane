//! Decodes recordings from a real Mac. Recordings show someone's screen, so they
//! are not in the repository, and these tests run only where there is one. Name
//! the folders in `FARPANE_FFMPEG` (the libraries) and `FARPANE_RECORDINGS`.

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use farpane_media::{Chroma, FFmpeg, Plan, Route, Sound, Video, VideoFrame, adapter_index};

/// Enough to tell, as comparing thousands takes a debug build minutes.
const PICTURES: usize = 80;

fn local(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn ffmpeg() -> FFmpeg {
    let folder = std::env::var_os("FARPANE_FFMPEG")
        .map(PathBuf::from)
        .unwrap_or_else(|| local("target/release/ffmpeg"));
    FFmpeg::load_from(&folder).unwrap()
}

fn recording(name: &str) -> Vec<u8> {
    let folder = std::env::var_os("FARPANE_RECORDINGS")
        .map(PathBuf::from)
        .unwrap_or_else(|| local("probe-output"));
    fs::read(folder.join(name)).unwrap()
}

/// Where each picture starts: at its first part, or the settings before it.
fn pictures(stream: &[u8]) -> Vec<&[u8]> {
    let mut pictures = all_pictures(stream);
    pictures.truncate(PICTURES);
    pictures
}

fn all_pictures(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut settings = false;
    let mut at = 0;
    while let Some(next) = stream[at..]
        .windows(4)
        .position(|code| code == [0, 0, 0, 1])
    {
        at += next + 4;
        let Some(&[kind, _, first]) = stream[at..].first_chunk() else {
            break;
        };
        let kind = kind >> 1 & 0x3f;
        let begins = kind >= 32 || first & 0x80 != 0;
        if begins && !settings {
            starts.push(at - 4);
        }
        settings = kind >= 32;
    }
    starts.push(stream.len());
    starts
        .windows(2)
        .map(|ends| &stream[ends[0]..ends[1]])
        .collect()
}

/// Whether two pictures have the same pixels, whatever their row lengths.
fn same_pixels(a: &VideoFrame, b: &VideoFrame) -> bool {
    if a.size() != b.size() || a.chroma() != b.chroma() {
        return false;
    }
    (0..3).all(|plane| a.rows(plane).eq(b.rows(plane)))
}

struct Report {
    /// Pictures that were compared, one for one.
    compared: usize,
    /// Calls on which the first decoder gave a picture.
    first_outputs: usize,
    /// The first call that gave a picture.
    first_call: Option<usize>,
}

/// Decodes the same pictures with two decoders and checks that they give the
/// same pixels, in order. The second may lag behind the first.
fn compare(first: &mut Video, second: &mut Video, pictures: &[&[u8]]) -> Report {
    let (mut queue_first, mut queue_second) = (VecDeque::new(), VecDeque::new());
    let mut report = Report {
        compared: 0,
        first_outputs: 0,
        first_call: None,
    };
    for (call, picture) in pictures.iter().enumerate() {
        if let Some(frame) = first.decode(picture).unwrap() {
            report.first_outputs += 1;
            report.first_call.get_or_insert(call);
            queue_first.push_back(frame);
        }
        if let Some(frame) = second.decode(picture).unwrap() {
            queue_second.push_back(frame);
        }
        while !queue_first.is_empty() && !queue_second.is_empty() {
            let (a, b) = (
                queue_first.pop_front().unwrap(),
                queue_second.pop_front().unwrap(),
            );
            assert!(same_pixels(&a, &b), "picture {} differs", report.compared);
            report.compared += 1;
        }
    }
    report
}

#[test]
#[ignore = "needs a recording and FFmpeg"]
fn nvidia_and_software_give_the_same_pixels() {
    let ffmpeg = ffmpeg();
    let stream = recording("gate-d.hevc");
    let pictures = pictures(&stream);
    let mut nvidia = Video::on_route(&ffmpeg, Route::Nvidia).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let report = compare(&mut nvidia, &mut software, &pictures);
    println!(
        "nvidia: {} pictures out of {PICTURES}, first on call {:?}, {} compared",
        report.first_outputs, report.first_call, report.compared
    );
    assert_eq!(nvidia.route(), Route::Nvidia);
    assert!(report.compared > PICTURES - 10);
}

#[test]
#[ignore = "needs a recording and FFmpeg"]
fn intel_4_4_4_gives_the_same_pixels_as_software_one_for_one() {
    let ffmpeg = ffmpeg();
    let stream = recording("gate-d.hevc");
    let pictures = pictures(&stream);
    let mut intel = Video::on_route(&ffmpeg, Route::Intel).unwrap();
    assert!(intel.route().is_card());
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let report = compare(&mut intel, &mut software, &pictures);
    println!(
        "intel 4:4:4: {} pictures out of {PICTURES}, first on call {:?}, {} compared",
        report.first_outputs, report.first_call, report.compared
    );
    // Every picture comes out on the call that takes it in.
    assert_eq!(report.first_call, Some(0));
    assert_eq!(report.first_outputs, PICTURES);
    assert!(report.compared > PICTURES - 10);
    // No fallback happened during the comparison.
    assert_eq!(intel.route(), Route::Intel);
}

#[test]
#[ignore = "needs a recording, Intel and FFmpeg"]
fn intel_catches_up_without_losing_references_or_the_last_picture() {
    let ffmpeg = ffmpeg();
    let stream = recording("gate-d.hevc");
    let pictures = pictures(&stream);
    let mut intel = Video::on_route(&ffmpeg, Route::Intel).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let tagged: Vec<_> = pictures.iter().copied().zip(0_i64..).collect();
    let mut pending = VecDeque::new();
    for batch in tagged.chunks(3) {
        let newest = intel.decode_latest(batch).unwrap();
        assert_eq!(newest.len(), 1);
        assert_eq!(newest[0].0, batch.last().unwrap().1);
        pending.extend(newest);
        for &(bytes, tag) in batch {
            for (at, reference) in software.decode_tagged(bytes, tag).unwrap() {
                if pending.front().is_some_and(|(want, _)| *want == at) {
                    let (_, frame) = pending.pop_front().unwrap();
                    assert!(same_pixels(&frame, &reference), "frame {at}");
                }
            }
        }
    }
    let tail = software.push_out().unwrap();
    for (tag, frame) in pending {
        let (_, reference) = tail.iter().find(|(at, _)| *at == tag).unwrap();
        assert!(same_pixels(&frame, reference), "frame {tag}");
    }
    assert_eq!(intel.route(), Route::Intel);
}

#[test]
#[ignore = "needs a recording and FFmpeg"]
fn intel_4_2_0_gives_the_same_pixels_as_software() {
    let ffmpeg = ffmpeg();
    let stream = recording("main420.hevc");
    let pictures = pictures(&stream);
    let mut intel = Video::on_route(&ffmpeg, Route::Intel).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let count = pictures.len();
    let report = compare(&mut intel, &mut software, &pictures[..count]);
    println!(
        "intel 4:2:0: {} pictures out of {count}, first on call {:?}, {} compared",
        report.first_outputs, report.first_call, report.compared
    );
    assert_eq!(intel.route(), Route::Intel);
    assert_eq!(report.first_outputs, count);
    assert!(report.compared > count - 10);
}

#[test]
#[ignore = "needs FFmpeg and a graphics card"]
fn what_the_user_wants_comes_first_if_it_works() {
    let ffmpeg = ffmpeg();
    let choices = Route::CARDS.into_iter().chain([Route::Software]).map(Some);
    let mut plans = Vec::new();
    for wanted in [None].into_iter().chain(choices) {
        let began = Instant::now();
        let plan = Plan::new(&ffmpeg, wanted);
        println!("{wanted:?}: {plan:?} in {:.0?}", began.elapsed());
        // The decoder starts there, and does not fall back.
        let mut video = Video::new(&ffmpeg, plan.route).unwrap();
        let sample = match plan.chroma {
            Chroma::Full => &include_bytes!("../src/sample_444.hevc")[..],
            Chroma::Half => &include_bytes!("../src/sample_420.hevc")[..],
        };
        let mut frames: Vec<_> = (0..2).flat_map(|_| video.decode(sample).unwrap()).collect();
        frames.extend(
            video
                .push_out()
                .unwrap()
                .into_iter()
                .map(|(_, frame)| frame),
        );
        assert!(frames.iter().all(|frame| frame.chroma() == plan.chroma));
        assert!(!frames.is_empty() && video.route() == plan.route);
        plans.push((wanted, plan));
    }
    // One that does not work here gives what no choice gives.
    let automatic = plans[0].1;
    for (wanted, plan) in &plans[1..] {
        assert!(Some(plan.route) == *wanted || *plan == automatic);
    }
    assert_eq!(plans[Route::CARDS.len() + 1].1.route, Route::Software);
    // The others do better on their own route.
    if cfg!(windows) && Route::D3D11.card().is_none() {
        assert_eq!(plans[3], (Some(Route::D3D11), automatic));
    }
}

#[test]
#[ignore = "needs a recording and FFmpeg"]
fn speed_of_each_route_on_the_recording() {
    let ffmpeg = ffmpeg();
    let stream = recording("gate-d.hevc");
    let pictures = pictures(&stream);
    // `FARPANE_ROUTE` (nvidia, intel or software) times one route, for measuring its CPU.
    let only = std::env::var("FARPANE_ROUTE").ok();
    for route in [Route::Nvidia, Route::Intel, Route::Software] {
        if only
            .as_deref()
            .is_some_and(|name| !format!("{route:?}").eq_ignore_ascii_case(name))
        {
            continue;
        }
        let mut video = Video::on_route(&ffmpeg, route).unwrap();
        let (mut outputs, mut first_ten, mut steady, mut longest) = (0, 0.0_f64, 0.0_f64, 0.0_f64);
        let began = Instant::now();
        for (call, picture) in pictures.iter().enumerate() {
            let at = Instant::now();
            let frame = video.decode(picture).unwrap();
            let took = at.elapsed().as_secs_f64() * 1000.0;
            outputs += usize::from(frame.is_some());
            if call < 10 {
                first_ten += took;
            } else {
                steady += took;
                longest = longest.max(took);
            }
        }
        let total = began.elapsed().as_secs_f64();
        println!(
            "{route:?}: {outputs} of {PICTURES} pictures out, {:.2} ms each over all, {:.2} ms each after the first 10 (longest {longest:.1} ms), first 10 took {first_ten:.0} ms in all, route kept: {}",
            total * 1000.0 / PICTURES as f64,
            steady / (PICTURES - 10) as f64,
            video.route() == route,
        );
    }
}

#[test]
#[ignore = "needs a recording and FFmpeg"]
fn the_macs_sound_is_not_silence() {
    let ffmpeg = ffmpeg();
    // Each unit after its length.
    let units = recording("gate-d.units");
    let mut sound = Sound::new(&ffmpeg, &[0xf8, 0xe6, 0x50, 0x00]).unwrap();
    let (mut rest, mut samples, mut count) = (&units[..], Vec::new(), 0);
    while let Some((&len, after)) = rest.split_first_chunk() {
        let (unit, after) = after.split_at(u16::from_be_bytes(len).into());
        samples.extend(sound.decode(unit).unwrap());
        (rest, count) = (after, count + 1);
    }
    let peak = samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    println!("{count} units, {} samples, peak {peak:.3}", samples.len());
    // 480 for each side.
    assert!(samples.len() >= (count - 2) * 960);
    assert!(peak > 0.01 && peak <= 1.5);
}

/// Software works on several pictures at a time. When the Mac's screen stands
/// still, nothing follows that would bring out the last ones.
#[test]
#[ignore = "needs FFmpeg"]
fn no_picture_is_held_back_when_none_follows() {
    let ffmpeg = ffmpeg();
    // 20 strips of 5120 x 720 pixels, four for each frame.
    let stream = include_bytes!("../../farpane-session/tests/strips.hevc");
    let pictures = all_pictures(stream);
    let mut unbroken = Video::in_software(&ffmpeg).unwrap();
    let mut expected = Vec::new();
    for (tag, picture) in (0..).zip(&pictures) {
        expected.extend(unbroken.decode_tagged(picture, tag).unwrap());
    }
    expected.extend(unbroken.push_out().unwrap());
    assert_eq!(expected.len(), pictures.len());
    for route in [Route::Nvidia, Route::Intel, Route::Software] {
        for pause in [1, 2, 4, 5] {
            // Not every PC has all of them.
            let Ok(mut video) = Video::on_route(&ffmpeg, route) else {
                continue;
            };
            let mut out = Vec::new();
            for (tag, picture) in (0..).zip(&pictures) {
                out.extend(video.decode_tagged(picture, tag).unwrap());
                assert_eq!(video.route(), route);
                let count = tag as usize + 1;
                if count.is_multiple_of(pause) {
                    if video.holds_back() {
                        out.extend(video.push_out().unwrap());
                    }
                    assert_eq!(out.len(), count, "{route:?}, a pause every {pause}");
                    assert!(!video.holds_back());
                }
            }
            for ((tag, picture), (expected_tag, expected)) in out.iter().zip(&expected) {
                assert_eq!(tag, expected_tag, "{route:?}");
                assert!(same_pixels(picture, expected), "{route:?}, picture {tag}");
            }
        }
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn the_synthetic_4_4_4_sample_decodes_as_full_colour() {
    let ffmpeg = ffmpeg();
    let sample = include_bytes!("../src/sample_444.hevc");
    for route in [Route::Nvidia, Route::Intel, Route::Software] {
        let mut video = Video::on_route(&ffmpeg, route).unwrap();
        // Software holds pictures back by its threads, so feed the sample a few times.
        let frames: Vec<_> = (0..8)
            .filter_map(|_| video.decode(sample).unwrap())
            .collect();
        println!("{route:?}: {} pictures from the sample", frames.len());
        for frame in &frames {
            assert_eq!(frame.chroma(), Chroma::Full);
            assert_eq!(frame.size(), (256, 256));
        }
        assert!(!frames.is_empty(), "{route:?} gave no picture");
    }
}

#[test]
#[ignore = "needs a recording and FFmpeg"]
fn nvidia_4_2_0_gives_the_same_pixels_as_software() {
    let ffmpeg = ffmpeg();
    let stream = recording("main420.hevc");
    let pictures = pictures(&stream);
    let mut nvidia = Video::on_route(&ffmpeg, Route::Nvidia).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let count = pictures.len();
    let report = compare(&mut nvidia, &mut software, &pictures[..count]);
    println!(
        "nvidia 4:2:0: {} pictures out of {count}, first on call {:?}, {} compared",
        report.first_outputs, report.first_call, report.compared
    );
    assert_eq!(nvidia.route(), Route::Nvidia);
    assert_eq!(report.first_outputs, count);
    assert!(report.compared > count - 10);
}

/// Decodes the same tagged inputs with two decoders, and checks that every picture
/// comes back with the tag of its input, in order, with the same pixels. Returns
/// how many pictures the first decoder gave, and how many were compared.
fn compare_tagged(first: &mut Video, second: &mut Video, pictures: &[&[u8]]) -> (usize, usize) {
    let (mut queue_first, mut queue_second) = (VecDeque::new(), VecDeque::new());
    let (mut outputs, mut compared, mut last) = (0, 0, None::<i64>);
    for (number, picture) in pictures.iter().enumerate() {
        let tag = number as i64;
        for (pts, frame) in first.decode_tagged(picture, tag).unwrap() {
            assert!(pts >= 0 && pts <= tag, "tag {pts} came back on input {tag}");
            assert!(
                last.is_none_or(|last| pts > last),
                "tag {pts} is out of order"
            );
            last = Some(pts);
            queue_first.push_back((pts, frame));
            outputs += 1;
        }
        for (pts, frame) in second.decode_tagged(picture, tag).unwrap() {
            queue_second.push_back((pts, frame));
        }
        while !queue_first.is_empty() && !queue_second.is_empty() {
            let ((a_tag, a), (b_tag, b)) = (
                queue_first.pop_front().unwrap(),
                queue_second.pop_front().unwrap(),
            );
            assert_eq!(a_tag, b_tag, "tags differ at picture {compared}");
            assert!(same_pixels(&a, &b), "picture with tag {a_tag} differs");
            compared += 1;
        }
    }
    (outputs, compared)
}

#[test]
#[ignore = "needs the strips recording and FFmpeg"]
fn strips_come_back_with_their_tags_on_each_route() {
    let ffmpeg = ffmpeg();
    let stream = recording("strips.hevc");
    let pictures = pictures(&stream);
    println!("{} strips", pictures.len());
    for route in [Route::Nvidia, Route::Intel] {
        let mut video = Video::on_route(&ffmpeg, route).unwrap();
        // A fresh software decoder each time, since the first pass leaves pictures in it.
        let mut software = Video::in_software(&ffmpeg).unwrap();
        let (outputs, compared) = compare_tagged(&mut video, &mut software, &pictures);
        println!(
            "{route:?}: {outputs} of {} strips came back tagged, {compared} compared with software, route kept: {}",
            pictures.len(),
            video.route() == route
        );
        assert_eq!(video.route(), route);
        assert!(compared > pictures.len() - 10);
    }
}

/// NVIDIA's decoder takes a whole frame's strips at once, and the others one by one.
#[test]
#[ignore = "needs the strip recording and FFmpeg"]
fn strips_decoded_together_are_the_same() {
    let ffmpeg = ffmpeg();
    let stream = recording("strips.hevc");
    let pictures = pictures(&stream);
    for route in [Route::Nvidia, Route::Intel] {
        let mut together = Video::on_route(&ffmpeg, route).unwrap();
        let mut single = Video::on_route(&ffmpeg, Route::Nvidia).unwrap();
        for (at, some) in pictures.chunks(4).enumerate() {
            let tagged: Vec<(&[u8], i64)> = (at as i64 * 4..)
                .zip(some)
                .map(|(tag, &picture)| (picture, tag))
                .collect();
            let decoded = together.decode_waiting(&tagged).unwrap();
            assert_eq!(decoded.len(), some.len());
            for ((tag, frame), &(picture, expected)) in decoded.iter().zip(&tagged) {
                assert_eq!(*tag, expected);
                let alone = single.decode(picture).unwrap().expect("one for each");
                assert!(same_pixels(frame, &alone), "{route:?}, strip {tag}");
            }
        }
    }
}

#[test]
#[ignore = "needs the 4:2:0 recording and FFmpeg"]
fn d3d11_4_2_0_matches_software_on_nvidia_and_intel_adapters() {
    let ffmpeg = ffmpeg();
    let stream = recording("main420.hevc");
    let pictures = pictures(&stream);
    let count = pictures.len();
    for vendor in [0x10DE, 0x8086] {
        let index = adapter_index(vendor).expect("this PC has the adapter");
        let mut d3d11 = Video::on_d3d11_adapter(&ffmpeg, index).unwrap();
        let mut software = Video::in_software(&ffmpeg).unwrap();
        let report = compare(&mut d3d11, &mut software, &pictures[..count]);
        println!(
            "d3d11 adapter {index} (vendor {vendor:#x}): {} of {count} pictures out, first on call {:?}, {} compared, route kept: {}",
            report.first_outputs,
            report.first_call,
            report.compared,
            d3d11.route() == Route::D3D11
        );
        assert_eq!(d3d11.route(), Route::D3D11);
        assert_eq!(report.first_outputs, count);
        assert!(report.compared > count - 10);
    }
}

#[test]
#[ignore = "needs the 4:4:4 recording and FFmpeg"]
fn d3d11_gives_way_to_a_faster_card_for_4_4_4() {
    let ffmpeg = ffmpeg();
    let stream = recording("gate-d.hevc");
    let pictures = pictures(&stream);
    let index = adapter_index(0x10DE).expect("this PC has the NVIDIA adapter");
    let mut d3d11 = Video::on_d3d11_adapter(&ffmpeg, index).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let report = compare(&mut d3d11, &mut software, &pictures[..60]);
    println!(
        "d3d11 with 4:4:4: {} pictures out, {} compared, route now {:?}",
        report.first_outputs,
        report.compared,
        d3d11.route()
    );
    assert_eq!(d3d11.route(), Route::Nvidia);
    assert!(report.compared > 40);
}

#[test]
#[ignore = "needs the strips recording and FFmpeg"]
fn strips_come_back_with_their_tags_on_d3d11() {
    let ffmpeg = ffmpeg();
    let stream = recording("strips.hevc");
    let pictures = pictures(&stream);
    let index = adapter_index(0x10DE).expect("this PC has the NVIDIA adapter");
    let mut d3d11 = Video::on_d3d11_adapter(&ffmpeg, index).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let (outputs, compared) = compare_tagged(&mut d3d11, &mut software, &pictures);
    println!(
        "d3d11 strips: {outputs} of {} came back tagged, {compared} compared with software, route now {:?}",
        pictures.len(),
        d3d11.route()
    );
    // The strips are 4:4:4, which D3D11VA does not take, so the NVIDIA card's own decoder steps in.
    let mut probe = Video::in_software(&ffmpeg).unwrap();
    let chroma = pictures
        .iter()
        .take(8)
        .find_map(|picture| probe.decode(picture).unwrap().map(|frame| frame.chroma()));
    println!("strips chroma: {chroma:?}");
    assert_eq!(chroma, Some(Chroma::Full));
    assert_eq!(d3d11.route(), Route::Nvidia);
    assert!(compared > pictures.len() - 10);
}

#[test]
#[ignore = "needs the 4:2:0 recording and FFmpeg"]
fn d3d11_4_2_0_comes_back_with_its_tags() {
    let ffmpeg = ffmpeg();
    let stream = recording("main420.hevc");
    let pictures = pictures(&stream);
    let index = adapter_index(0x10DE).expect("this PC has the NVIDIA adapter");
    let mut d3d11 = Video::on_d3d11_adapter(&ffmpeg, index).unwrap();
    let mut software = Video::in_software(&ffmpeg).unwrap();
    let (outputs, compared) = compare_tagged(&mut d3d11, &mut software, &pictures);
    println!(
        "d3d11 4:2:0 tagged: {outputs} of {} came back tagged, {compared} compared, route kept: {}",
        pictures.len(),
        d3d11.route() == Route::D3D11
    );
    assert_eq!(d3d11.route(), Route::D3D11);
    assert!(compared > pictures.len() - 10);
}
