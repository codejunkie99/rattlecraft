//! Tests of the commands, the project data and the files.

use serde_json::{Value, json};

use super::audio::{self, Format, Sound};
use super::codec::anim::Kind;
use super::model::Timeline;
use super::render::{At, Renderer, render_frame, render_frames};
use super::time::{FrameRate, SECOND};
use super::{COMMANDS, Module, State, export, items};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::session::StudioSession;
use crate::studio5::params::Params;
use crate::studio5::{Area, AreaState};

/// A document with a white background and a red box that a test can move.
fn session(w: u32, h: u32) -> (StudioSession, u32) {
    let mut s = StudioSession::new_blank("Test", w, h, Rgba8::white());
    let mut l = Layer::new_raster(0, b"Box", w.min(4), h.min(4), Rgba8::new(200, 10, 20, 255));
    l.has_pixels = true;
    let i = s.doc.add_layer(l);
    s.doc.active_layer = i;
    let id = s.doc.layers[i].id;
    (s, id)
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// Three frames. The box moves to the right.
fn animation(w: u32, h: u32) -> StudioSession {
    let (mut s, _) = session(w, h);
    run(&mut s, "timeline.createFrames", json!({"delay": 0.05}));
    for x in [3, 9] {
        run(&mut s, "timeline.addFrame", json!({"delay": 0.12}));
        let i = s.doc.active_layer;
        s.doc.layers[i].offset_x = x;
    }
    s
}

fn state(s: &StudioSession) -> State {
    s.v5.motion.synced(s)
}

#[test]
fn a_session_can_be_shared_between_threads() {
    fn shared<T: Sync + Send>() {}
    shared::<StudioSession>();
}

#[test]
fn frames_keep_their_layers_when_the_stack_changes() {
    let mut s = animation(24, 8);
    let before: Vec<_> = (0..3).map(|i| render_frame(&s, At::Index(i), 1.0).unwrap().data).collect();
    assert!(before[0] != before[1] && before[1] != before[2]);
    s.doc.layers.insert(0, Layer::new_raster(77, b"Low", 24, 8, Rgba8::white()));
    s.doc.active_layer += 1;
    let after: Vec<_> = (0..3).map(|i| render_frame(&s, At::Index(i), 1.0).unwrap().data).collect();
    assert!(before == after, "the frames refer to the layer id");
}

#[test]
fn the_order_of_the_frames_does_not_change_the_result() {
    let mut s = animation(24, 8);
    run(&mut s, "timeline.tween", json!({"index": 0, "count": 4}));
    let list: Vec<At> = (0..7).map(At::Index).collect();
    let mut all = Vec::new();
    render_frames(&s, &list, None, |_, f| Ok(all.push(f.data))).unwrap();
    let mut r = Renderer::new(&s);
    for i in [6, 0, 3, 5, 1, 4, 2, 6] {
        assert!(r.frame(&s, At::Index(i)).unwrap().data == all[i], "frame {i}");
    }
    let pixels: u64 = s.doc.layers.iter().map(|l| l.pixels.data.len() as u64).sum();
    assert!(r.copied <= pixels, "a renderer copies each layer one time");
}

#[test]
fn a_command_is_one_undo_step_and_an_error_changes_nothing() {
    let (mut s, id) = session(16, 8);
    let past = s.history_labels.len();
    assert!(s.dispatch("timeline.deleteFrame", &json!({})).is_err());
    assert!(s.dispatch("timeline.addKeyframe", &json!({"layer": id})).is_err());
    assert!(s.v5.motion.timeline == Timeline::None && s.history_labels.len() == past);
    run(&mut s, "timeline.createVideo", json!({"fps": 25, "duration": 2}));
    assert_eq!(s.history_labels.len(), past + 1);
    run(&mut s, "timeline.addKeyframe", json!({"layer": id, "property": "position", "time": 0, "value": [0, 0]}));
    run(&mut s, "timeline.addKeyframe", json!({"layer": id, "property": "position", "time": 1, "value": [10, 0]}));
    let r = run(&mut s, "timeline.seek", json!({"time": 0.4}));
    assert_eq!(r["frame"], 10);
    let i = s.doc.find_layer_index(id).unwrap();
    assert_eq!(s.doc.layers[i].offset_x, 4, "the document shows the playhead");
    let keys = items(&s).iter().filter(|v| v["type"] == "keyframe").count();
    assert_eq!(keys, 2);
    for bad in [json!({"time": "x"}), json!({"layer": id, "property": "color"}), json!({"layer": id, "property": "opacity", "value": 101})] {
        let old = s.history_labels.len();
        assert!(s.dispatch("timeline.addKeyframe", &bad).is_err(), "{bad}");
        assert_eq!(s.history_labels.len(), old);
    }
}

#[test]
fn every_command_works_without_parameters_or_gives_an_error() {
    let folder = std::env::temp_dir().join(format!("motion_test_{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for kind in ["", "timeline.createFrames", "timeline.createVideo"] {
        for c in COMMANDS.iter().map(|c| c.id).chain(Module.overrides().iter().copied()) {
            // This test has no external program.
            if c == "file.export.exportVideo" {
                continue;
            }
            let (mut s, _) = session(6, 5);
            s.io = crate::io_policy::IoPolicy::confined(&folder, &folder).unwrap();
            if !kind.is_empty() {
                run(&mut s, kind, json!({}));
            }
            let (past, old) = (s.history_labels.len(), s.v5.motion.timeline.clone());
            match s.dispatch(c, &json!({})) {
                Ok(v) => assert!(v.as_object().is_some_and(|o| o.keys().any(|k| k != "ok")), "{c} gives data: {v}"),
                Err(e) => {
                    assert!(!e.is_empty() && s.history_labels.len() == past && s.v5.motion.timeline == old, "{c} after {kind}: {e}");
                }
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_parameter_list_belongs_to_the_command() {
    let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), COMMANDS.len(), "each id is unique");
    for id in ids.iter().chain(Module.overrides()) {
        let mut keys: Vec<&str> = Module.params(id).iter().map(|p| p.key).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "{id}");
    }
}

#[test]
fn animated_files_give_the_same_frames_back() {
    for (w, h) in [(24, 8), (1, 1), (7, 3)] {
        let mut s = animation(w, h);
        run(&mut s, "timeline.setLoop", json!({"plays": 3}));
        let state = state(&s);
        let frames: Vec<Vec<u8>> = (0..3).map(|i| render_frame(&s, At::Index(i), 1.0).unwrap().data).collect();
        let p = json!({});
        let files = [
            export::gif_bytes(&s, &state, Params(&p)).unwrap().0,
            export::anim_bytes(&s, &state, Params(&p), Kind::Apng).unwrap().0,
            export::anim_bytes(&s, &state, Params(&p), Kind::WebP).unwrap().0,
        ];
        for (n, f) in files.iter().enumerate() {
            let (back, plays) = export::read_animation(f).unwrap_or_else(|e| panic!("file {n}: {e}"));
            assert_eq!(plays, 3, "file {n}");
            let total: i64 = back.iter().map(|b| b.1).sum();
            assert_eq!(total, SECOND * 29 / 100, "file {n}: the duration");
            assert!(back[0].0.data == frames[0], "file {n} with {w} x {h}: the first frame");
            assert!(back.last().unwrap().0.data == frames[2], "file {n} with {w} x {h}: the last frame");
            for cut in 0..f.len().min(400) {
                let _ = export::read_animation(&f[..cut]);
            }
        }
    }
}

#[test]
fn an_animation_opens_as_frames() {
    let s = animation(24, 8);
    let p = json!({});
    let file = export::anim_bytes(&s, &state(&s), Params(&p), Kind::Apng).unwrap().0;
    let mut t = StudioSession::new_blank("New", 2, 2, Rgba8::white());
    Module.open(&mut t, "a.png", &file).unwrap().unwrap();
    assert_eq!((t.doc.w, t.doc.h, t.doc.layers.len()), (24, 8, 3));
    for i in 0..3 {
        assert!(render_frame(&t, At::Index(i), 1.0).unwrap().data == render_frame(&s, At::Index(i), 1.0).unwrap().data);
    }
}

#[test]
fn both_timeline_types_change_into_each_other() {
    let mut s = animation(24, 8);
    let frames: Vec<Vec<u8>> = (0..3).map(|i| render_frame(&s, At::Index(i), 1.0).unwrap().data).collect();
    assert_eq!(run(&mut s, "timeline.convert", json!({}))["type"], "video");
    for (t, f) in [(0.0, 0), (0.049, 0), (0.05, 1), (0.169, 1), (0.17, 2), (0.28, 2)] {
        let at = At::Time((t * SECOND as f64) as i64);
        assert!(render_frame(&s, at, 1.0).unwrap().data == frames[f], "{t}");
    }
    let back = run(&mut s, "timeline.convert", json!({}));
    assert_eq!((back["type"].clone(), back["frames"].clone()), (json!("frames"), json!(3)));
    for (i, f) in frames.iter().enumerate() {
        assert!(render_frame(&s, At::Index(i), 1.0).unwrap().data == *f);
    }
}

#[test]
fn the_project_data_comes_back() {
    let (mut s, id) = session(16, 8);
    run(&mut s, "timeline.createVideo", json!({"fps": 29.97, "duration": 3}));
    for (prop, value) in [("position", json!([1.1, 2.0])), ("rotation", json!(33.3)), ("opacity", json!(70)), ("style", Value::Null)] {
        run(&mut s, "timeline.addKeyframe", json!({"layer": id, "property": prop, "time": 1, "value": value, "interp": "spring"}));
    }
    run(&mut s, "timeline.addMarker", json!({"name": "A", "comment": "ü"}));
    let motion = &mut s.v5.motion;
    let samples: Vec<f32> = (0..4000).map(|i| (i as f32 * 0.05).sin() * 0.7).collect();
    motion.sounds.insert(90, std::sync::Arc::new(Sound { name: "Tone".into(), rate: 8000, channels: 2, samples: samples.clone() }));
    let clip = audio::AudioClip {
        id: 91,
        name: "Tone".into(),
        sound: 90,
        start: 5,
        offset: 0,
        duration: SECOND / 4,
        gain_db: -3.3,
        pan: 0.1,
        fade_in: 1,
        fade_out: 2,
        mute: false,
    };
    motion.audio.push(clip);
    let chunks = motion.save_chunks();
    let mut back = State::default();
    back.load_chunks(&chunks).unwrap();
    assert!(back.timeline == motion.timeline && back.audio == motion.audio);
    assert!(back.sounds[&90].samples == samples);
    let sound = chunks.iter().find(|c| c.name == "sound/90").unwrap();
    assert!(sound.data.len() < samples.len() * 4, "the sound is compressed");
    // Damaged data gives an error or a valid state, and an error keeps the old state.
    for i in 0..chunks.len() {
        let step = (chunks[i].data.len() / 60).max(1);
        for at in (0..chunks[i].data.len()).step_by(step) {
            let mut bad = chunks.clone();
            bad[i].data[at] ^= 0x55;
            let _ = State::default().load_chunks(&bad);
            bad[i].data.truncate(at);
            let mut same = back.clone();
            if same.load_chunks(&bad).is_err() {
                assert!(same.timeline == back.timeline);
            }
        }
    }
    assert!(State::default().save_chunks().is_empty());
}

#[test]
fn the_frames_of_the_older_timeline_become_an_animation() {
    let (mut s, id) = session(16, 8);
    assert!(state(&s).timeline == Timeline::None, "the example of a new document is no data");
    s.timeline.frames[1].offset_y = -2;
    s.timeline.frames[1].duration_ms = 250;
    s.timeline.active_frame = 0;
    let new = state(&s);
    let a = new.frames().unwrap();
    assert_eq!((a.frames.len(), a.frames[1].delay), (3, SECOND / 4));
    assert_eq!(a.frames[1].layers[&id].y, -2);
}

#[test]
fn wave_files_and_resampling() {
    let tone = |rate: u32, n: usize| -> Vec<f32> {
        (0..n).flat_map(|i| [(i as f64 * 440.0 * std::f64::consts::TAU / rate as f64).sin() as f32 * 0.5, 0.25]).collect()
    };
    let samples = tone(44_100, 4410);
    for (format, error) in [(Format::I16, 1.6 / 32_768.0), (Format::I24, 1.6 / 8_388_608.0), (Format::F32, 0.0)] {
        let file = audio::write_wav(&samples, 44_100, 2, format, true).unwrap();
        let back = audio::read_wav("a", &file).unwrap();
        assert_eq!((back.rate, back.channels, back.frames()), (44_100, 2, 4410));
        assert!(back.samples.iter().zip(&samples).all(|(a, b)| (a - b).abs() <= error + 1e-7), "{format:?}");
        for i in 0..60 {
            let _ = audio::read_wav("a", &file[..i]);
            let mut bad = file.clone();
            bad[i] ^= 0xff;
            let _ = audio::read_wav("a", &bad);
        }
    }
    let new = audio::resample(&samples, 2, 44_100, 48_000);
    let want = tone(48_000, 4800);
    assert_eq!(new.len(), want.len());
    let worst = (100..4700).map(|i| (new[i * 2] - want[i * 2]).abs()).fold(0.0, f32::max);
    assert!(worst < 0.001, "the error is {worst}");
    assert!(new.chunks(2).all(|f| (f[1] - 0.25).abs() < 1e-5), "a constant signal stays constant");
    let mut loud: Vec<f32> = samples.iter().map(|s| s * 4.0).collect();
    audio::limit(&mut loud, 2, 44_100, 0.9);
    assert!(loud.iter().all(|s| s.abs() <= 0.9));
}

#[test]
fn playback_counts_dropped_frames_and_time_has_no_drift() {
    let (mut s, _) = session(8, 8);
    run(&mut s, "timeline.createVideo", json!({"fps": 29.97, "duration": 3600}));
    run(&mut s, "timeline.play", json!({"clock": 10}));
    let r = run(&mut s, "timeline.tick", json!({"clock": 10.0 + 5.5 / 29.97}));
    assert_eq!((r["frame"].clone(), r["dropped"].clone()), (json!(5), json!(4)));
    assert_eq!(run(&mut s, "timeline.stop", json!({}))["playing"], false);
    let r = FrameRate::NTSC;
    let hour = r.frame_start(107_892);
    assert_eq!(r.frame_at(hour), 107_892);
    assert_eq!(r.frame_at(hour - 1), 107_891);
}
