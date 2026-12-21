//! Tests of the scripts, the batch, the data sets and the layer comps through the session.

use serde_json::{Value, json};

use super::builtin;
use super::tests::{TempDir, fail, print, run, sample};
use crate::io_policy::IoPolicy;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::geom::Rect;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::AreaState;

fn confined(s: &mut StudioSession, dir: &TempDir) {
    s.io = IoPolicy::confined(&dir.0, &dir.0).unwrap();
}

fn largest_difference(a: &Surface, b: &Surface) -> i32 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    a.data.iter().zip(&b.data).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap_or(0)
}

fn open(path: &str) -> StudioSession {
    let mut s = StudioSession::new_blank("x", 1, 1, Rgba8::transparent());
    s.open_path(path).unwrap();
    s
}

fn folder(dir: &TempDir, name: &str) {
    std::fs::create_dir_all(dir.0.join(name)).unwrap();
}

/// Writes images with different colors and sizes: in/a00.png, in/a01.png and so on.
fn image_files(dir: &TempDir, n: u32) {
    folder(dir, "in");
    for i in 0..n {
        let s = sample(40 + i * 3, 30, i);
        s.save_path(dir.path(&format!("in/a{i:02}.png")), &json!({})).unwrap();
    }
}

#[test]
fn every_built_in_action_runs_without_an_error_or_a_missing_command() {
    let dir = TempDir::new("builtin");
    let library = builtin::library();
    let mut count = 0;
    for set in &library.sets {
        for action in &set.actions {
            let mut s = sample(96, 64, 2);
            confined(&mut s, &dir);
            let r = run(&mut s, "actions.play", json!({"action": action.name, "set": set.name, "stops": "skip"}));
            assert_eq!((&r["ok"], &r["finished"], &r["skipped"]), (&json!(true), &json!(true), &json!([])), "{}: {r}", action.name);
            count += 1;
        }
    }
    assert!(count >= 25, "{count} actions");
}

#[test]
fn frequency_separation_keeps_the_image() {
    let mut s = sample(120, 90, 5);
    let before = s.composite_output();
    run(&mut s, "actions.play", json!({"action": "Frequency Separation"}));
    assert!(s.doc.layers.len() > 2);
    assert!(largest_difference(&before, &s.composite_output()) <= 2);
}

#[test]
fn a_batch_goes_on_after_a_damaged_file_and_parallel_is_the_same_as_serial() {
    let dir = TempDir::new("batch");
    image_files(&dir, 7);
    std::fs::write(dir.path("in/a03x.png"), b"\x89PNG\r\n\x1a\nthis is not an image").unwrap();
    std::fs::write(dir.path("in/empty.jpg"), b"").unwrap();
    std::fs::write(dir.path("in/notes.txt"), b"no image").unwrap();
    let steps = json!([{"id": "image.adjustments.invert", "params": {"direct": true}}, {"id": "image.imageRotation.90CW", "params": {}}]);
    let mut all = Vec::new();
    for (name, workers) in [("one", 1), ("many", 6)] {
        let mut s = sample(8, 8, 0);
        let old = print(&s);
        let r = run(
            &mut s,
            "file.automate.batch",
            json!({"input": dir.path("in"), "output": dir.path(name), "steps": steps, "parallel": workers, "format": "png", "width": 20,
                "pattern": "{index:03}_{name}_{width}x{height}_{date}", "date": "2030-01-02", "log": dir.path(&format!("{name}.log"))}),
        );
        assert_eq!((&r["total"], &r["done"], &r["failed"], &r["ok"]), (&json!(9), &json!(7), &json!(2), &json!(false)), "{r}");
        assert_eq!(r["errors"].as_array().unwrap().len(), 2);
        assert_eq!(print(&s), old, "the open document does not change");
        assert_eq!(s.v5.automate.progress.counts(), (9, 2, 9));
        let log = std::fs::read_to_string(dir.path(&format!("{name}.log"))).unwrap();
        assert!(log.contains("a03x.png") && log.contains("empty.jpg"), "{log}");
        let files: Vec<(String, Vec<u8>)> = dir
            .files()
            .into_iter()
            .filter(|f| f.starts_with(&format!("{name}/")))
            .map(|f| (f[name.len()..].to_string(), std::fs::read(dir.path(&f)).unwrap()))
            .collect();
        all.push(files);
    }
    assert_eq!(all[0].len(), 7);
    assert_eq!(all[0][0].0, "/001_a00_20x27_2030-01-02.png");
    assert!(all[0] == all[1], "the number of workers changes the result");
    let first = open(&dir.path("one/001_a00_20x27_2030-01-02.png"));
    assert_eq!((first.doc.w, first.doc.h), (20, 27));
}

#[test]
fn a_batch_protects_the_sources_and_can_only_test() {
    let dir = TempDir::new("batch_safe");
    image_files(&dir, 2);
    let mut s = sample(8, 8, 0);
    let before = std::fs::read(dir.path("in/a00.png")).unwrap();
    let r = run(&mut s, "file.automate.batch", json!({"input": dir.path("in"), "output": dir.path("in"), "format": "png", "conflict": "overwrite"}));
    assert_eq!(r["failed"], json!(2), "{r}");
    assert!(r["errors"][0]["message"].as_str().unwrap().contains("input file"));
    assert_eq!(std::fs::read(dir.path("in/a00.png")).unwrap(), before);
    let r = run(&mut s, "file.automate.batch", json!({"input": dir.path("in"), "output": dir.path("in"), "format": "png"}));
    assert_eq!(r["files"][0]["outputs"][0]["path"], json!(dir.path("in/a00_2.png")));
    let r = run(&mut s, "file.automate.batch", json!({"files": [dir.path("in/a00.png")], "output": dir.path("dry"), "dryRun": true}));
    assert_eq!((&r["done"], &r["outputs"]), (&json!(1), &json!(0)));
    assert!(!dir.files().iter().any(|f| f.starts_with("dry")));
    let steps = json!([{"id": "image.trim", "params": {}}, {"id": "file.open", "params": {"path": "/no/such/file.png"}}]);
    let r = run(&mut s, "file.automate.batch", json!({"files": [dir.path("in/a00.png")], "output": dir.path("bad"), "steps": steps}));
    assert!(r["errors"][0]["message"].as_str().unwrap().contains("Step 2"), "{r}");
    assert!(!dir.files().iter().any(|f| f.starts_with("bad")));
    for p in [
        json!({}),
        json!({"input": dir.path("in"), "pattern": "../{name}"}),
        json!({"input": dir.path("in"), "action": "No Such Action"}),
        json!({"input": dir.path("missing")}),
    ] {
        assert!(fail(&mut s, "file.automate.batch", p).len() > 8);
    }
}

#[test]
fn the_image_processor_and_a_droplet_write_all_formats() {
    let dir = TempDir::new("processor");
    image_files(&dir, 3);
    let mut s = sample(8, 8, 0);
    let r = run(
        &mut s,
        "file.automate.imageProcessor",
        json!({"input": dir.path("in"), "output": dir.path("out"), "jpegWidth": 16, "psd": true, "tiff": true, "tiffHeight": 10, "png": true}),
    );
    assert_eq!((&r["ok"], &r["outputs"]), (&json!(true), &json!(12)), "{r}");
    for (f, size) in [("JPEG/a01.jpg", (16, 11)), ("PSD/a01.psd", (43, 30)), ("TIFF/a01.tiff", (14, 10)), ("PNG/a01.png", (43, 30))] {
        let o = open(&dir.path(&format!("out/{f}")));
        assert_eq!((o.doc.w, o.doc.h), size, "{f}");
    }
    let steps = json!([{"id": "image.adjustments.invert", "params": {"direct": true}}]);
    let d = run(
        &mut s,
        "file.automate.createDroplet",
        json!({"path": dir.path("d.json"), "steps": steps, "output": dir.path("drop"), "format": "png", "pattern": "{name}_{action}"}),
    );
    assert!(d["cli"].as_str().unwrap().contains("file.automate.runDroplet"));
    // The droplet does not need the action list of the program that made it.
    let mut other = StudioSession::new_blank("n", 4, 4, Rgba8::white());
    let r = run(&mut other, "file.automate.runDroplet", json!({"path": dir.path("d.json"), "input": dir.path("in")}));
    assert_eq!(r["outputs"], json!(3), "{r}");
    assert!(dir.files().contains(&"drop/a00_Batch.png".to_string()), "{:?}", dir.files());
    assert!(fail(&mut other, "file.automate.runDroplet", json!({"path": dir.path("in/a00.png")})).len() > 5);
}

#[test]
fn export_copy_changes_only_the_file() {
    let dir = TempDir::new("copy");
    let mut s = sample(80, 40, 3);
    confined(&mut s, &dir);
    let old = print(&s);
    for (p, size) in [
        (json!({"width": 40}), (40, 20)),
        (json!({"width": 30, "height": 30, "mode": "fill", "format": "png"}), (30, 30)),
        (json!({"width": 20, "format": "psd"}), (20, 10)),
    ] {
        let r = run(&mut s, "file.automate.exportCopy", p);
        let o = open(r["path"].as_str().unwrap());
        assert_eq!((o.doc.w, o.doc.h), size, "{r}");
        assert_eq!(print(&s), old);
    }
    fail(&mut s, "file.automate.exportCopy", json!({"dir": "/etc"}));
    assert_eq!(print(&s), old);
}

#[test]
fn a_copy_inside_an_action_keeps_the_steps_before_it() {
    let dir = TempDir::new("copy_in_action");
    folder(&dir, "o");
    let mut s = sample(40, 20, 3);
    confined(&mut s, &dir);
    let old = s.composite_output();
    let steps = json!([
        {"id": "image.adjustments.invert", "params": {"direct": true}},
        {"id": "file.automate.exportCopy", "params": {"dir": dir.path("o"), "pattern": "small", "width": 20, "format": "png"}},
        {"id": "file.automate.exportCopy", "params": {"dir": dir.path("o"), "pattern": "large", "format": "png"}},
    ]);
    run(&mut s, "actions.new", json!({"name": "Invert and Export", "steps": steps}));
    let past = s.past.len();
    run(&mut s, "actions.play", json!({}));
    let now = s.composite_output();
    assert!(largest_difference(&now, &old) > 0, "the first step is still there");
    assert_eq!(open(&dir.path("o/small.png")).doc.w, 20);
    assert_eq!(largest_difference(&open(&dir.path("o/large.png")).composite_output(), &now), 0, "the copy has the result of the step before it");
    assert_eq!((s.past.len(), s.history_labels.last().map(String::as_str)), (past + 1, Some("Invert and Export")));
    s.undo();
    assert_eq!(largest_difference(&s.composite_output(), &old), 0);
}

#[test]
fn sizes_and_modes() {
    let mut s = sample(200, 100, 1);
    let r = run(&mut s, "file.scripts.fitImage", json!({"width": 50, "height": 50}));
    assert_eq!((&r["width"], &r["height"], s.past.len()), (&json!(50), &json!(25), 1));
    run(&mut s, "file.scripts.fitImage", json!({"width": 500, "height": 500}));
    assert_eq!((s.doc.w, s.past.len()), (50, 1), "a small image stays, and the history too");
    run(&mut s, "file.scripts.fitImage", json!({"width": 40, "height": 40, "mode": "fill"}));
    assert_eq!((s.doc.w, s.doc.h, s.past.len()), (40, 40, 2));
    s.undo();
    assert_eq!((s.doc.w, s.doc.h), (50, 25));
    let old = print(&s);
    assert!(fail(&mut s, "file.scripts.conditionalModeChange", json!({"to": "RGBX"})).contains("RGBX"));
    assert_eq!(print(&s), old);
}

#[test]
fn layers_get_names_and_a_filter_selects_them() {
    let mut s = sample(20, 20, 1);
    for i in 0..3 {
        run(&mut s, "layer.new.layer", json!({}));
        let at = s.doc.active_layer;
        s.doc.layers[at].name = format!("Größe {i}").into_bytes();
    }
    let n = s.doc.layers.len();
    let r = run(&mut s, "file.scripts.renameLayers", json!({"pattern": "{index:02} {layer.name}", "start": 10, "step": 5}));
    assert_eq!(r["renamed"], json!(n));
    assert!((0..n).any(|i| s.layer_name(i).ends_with(" Größe 0")));
    s.undo();
    assert!((0..n).any(|i| s.layer_name(i) == "Größe 0"));
    let r = run(&mut s, "file.scripts.selectLayers", json!({"name": "größe*"}));
    assert_eq!(r["selected"], json!(3), "{r}");
    s.doc.layers[n - 1].flags.locked_all = true;
    let r = run(&mut s, "file.scripts.selectLayers", json!({"locked": "yes", "action": "subtract"}));
    assert_eq!(r["selected"], json!(2), "{r}");
}

#[test]
fn empty_layers_and_groups_go_away() {
    let mut s = sample(16, 16, 1);
    run(&mut s, "layer.new.layer", json!({}));
    let mut g = Layer::new_raster(0, b"Group", 16, 16, Rgba8::transparent());
    g.kind = LayerKind::Group;
    g.has_pixels = false;
    s.doc.add_layer(g);
    let group = s.doc.layers.last().unwrap().id;
    let mut inside = Layer::new_raster(0, b"Inside", 16, 16, Rgba8::transparent());
    inside.parent_id = group;
    s.doc.add_layer(inside);
    let past = s.past.len();
    let r = run(&mut s, "file.scripts.deleteAllEmptyLayers", json!({}));
    assert_eq!((&r["removed"], s.doc.layers.len()), (&json!(3), 2), "{r}");
    assert_eq!(s.past.len(), past + 1);
    let r = run(&mut s, "file.scripts.deleteAllEmptyLayers", json!({}));
    assert_eq!((&r["removed"], s.past.len()), (&json!(0), past + 1), "no change, no undo step");
}

#[test]
fn flat_masks_and_effects_give_the_same_image() {
    let mut s = sample(60, 40, 4);
    let mut m = Mask8::new(60, 40, 255);
    for y in 0..40 {
        for x in 0..60 {
            m.set(x, y, (x * 4) as u8);
        }
    }
    let l = &mut s.doc.layers[1];
    l.has_mask = true;
    l.mask = m;
    (l.offset_x, l.offset_y) = (5, -3);
    let before = s.composite_output();
    let r = run(&mut s, "file.scripts.flattenAllMasks", json!({}));
    assert_eq!((&r["flattened"], s.doc.layers[1].has_mask), (&json!(1), false), "{r}");
    assert!(largest_difference(&before, &s.composite_output()) <= 1, "the mask uses document coordinates");

    let l = &mut s.doc.layers[1];
    l.effects.effects_enabled = true;
    l.effects.drop_shadow_on = true;
    l.effects.stroke_on = true;
    l.opacity = 180;
    let before = s.composite_output();
    let r = run(&mut s, "file.scripts.flattenAllLayerEffects", json!({}));
    assert_eq!(r["flattened"], json!(1), "{r}");
    assert!(!s.doc.layers[1].effects.has_any());
    let d = largest_difference(&before, &s.composite_output());
    assert!(d <= 3, "difference {d}");
}

#[test]
fn layers_and_tiles_go_to_files() {
    let dir = TempDir::new("layers");
    let mut s = sample(40, 40, 2);
    s.doc.layers[1].name = "a/b: ü".as_bytes().to_vec();
    s.doc.layers[0].flags.visible = false;
    let old = print(&s);
    let r = run(&mut s, "file.scripts.exportLayers", json!({"dir": dir.path("l"), "trim": true, "scope": "visible", "prefix": "p-"}));
    assert_eq!((&r["count"], &r["files"][0]["x"], &r["files"][0]["width"]), (&json!(1), &json!(10), &json!(13)), "{r}");
    assert_eq!(dir.files().len(), 1, "a name with a separator stays in the folder: {:?}", dir.files());
    assert_eq!(print(&s), old);
    s.doc.layers[0].flags.visible = true;
    let flat = s.composite_output();
    let r = run(&mut s, "file.scripts.splitTiles", json!({"dir": dir.path("t"), "tileWidth": 15, "rows": 3}));
    assert_eq!((&r["columns"], &r["rows"], &r["count"]), (&json!(3), &json!(3), &json!(9)), "{r}");
    let mut whole = Surface::new(40, 40, Rgba8::transparent());
    for f in r["files"].as_array().unwrap() {
        let tile = open(f["path"].as_str().unwrap()).composite_output();
        super::images::draw(&mut whole, &tile, f["x"].as_i64().unwrap() as i32, f["y"].as_i64().unwrap() as i32);
    }
    assert!(whole.data == flat.data, "the tiles give the complete image");
}

/// A white document with a blue box of 40 x 20 at 10, 10 and a text layer.
fn template(dir: &TempDir) -> (StudioSession, u32, u32) {
    let mut s = StudioSession::new_blank("card.rcraft", 100, 60, Rgba8::white());
    s.path = Some(dir.path("card.rcraft").into());
    let mut l = Layer::new_raster(0, b"Photo", 100, 60, Rgba8::transparent());
    l.pixels.fill_rect(Rect::new(10, 10, 40, 20), Rgba8::new(0, 0, 255, 255));
    s.doc.add_layer(l);
    let photo = s.doc.layers[1].id;
    let text = s.add_type_layer("Name".into(), 10, 35, 14.0);
    s.past.clear();
    (s, photo, text)
}

#[test]
fn data_sets_from_a_table_fill_a_template() {
    let dir = TempDir::new("data");
    folder(&dir, "data");
    for (name, w, h, c) in [("red.png", 80, 80, [255, 0, 0]), ("green.png", 20, 5, [0, 200, 0])] {
        let s = StudioSession::new_blank("i", w, h, Rgba8::new(c[0], c[1], c[2], 255));
        s.save_path(dir.path(&format!("data/{name}")), &json!({})).unwrap();
    }
    std::fs::write(
        dir.path("data/list.csv"),
        "\u{feff}who;photo;show\r\nÄnne;red.png;yes\r\n\"Bob \"\"B\"\"\";green.png;no\r\nCara;missing.png;maybe\r\n",
    )
    .unwrap();
    let (mut s, photo, text) = template(&dir);
    run(&mut s, "image.variables.define", json!({"name": "photo", "layer": photo}));
    run(&mut s, "image.variables.define", json!({"name": "who", "kind": "text", "layer": text}));
    run(&mut s, "image.variables.define", json!({"name": "show", "kind": "visibility", "layer": text}));
    let r = run(&mut s, "image.variables.importDataSets", json!({"path": dir.path("data/list.csv")}));
    assert_eq!(r["count"], json!(3), "{r}");
    let c = run(&mut s, "image.variables.check", json!({}));
    assert_eq!(c["problems"], json!(2), "{c}");
    assert!(c.to_string().contains("Row 4, column 2") && c.to_string().contains("missing.png"), "{c}");

    let (old, steps) = (print(&s), s.past.len());
    run(&mut s, "image.variables.preview", json!({"index": 0}));
    assert_eq!((s.type_specs[&text].text.as_str(), s.past.len()), ("Änne", steps + 1));
    // A second preview takes the place of the first one.
    run(&mut s, "image.variables.preview", json!({"index": 1}));
    assert_eq!((s.type_specs[&text].text.as_str(), s.past.len()), ("Bob \"B\"", steps + 1));
    run(&mut s, "image.variables.endPreview", json!({}));
    assert_eq!(print(&s), old, "a preview leaves nothing");
    // A save during a preview writes the document and not the data set.
    let original = s.type_specs[&text].text.clone();
    run(&mut s, "image.variables.preview", json!({"index": 0}));
    assert_ne!(s.type_specs[&text].text, original);
    run(&mut s, "file.save", json!({"path": dir.path("template.rcraft")}));
    let mut saved = StudioSession::new_blank("x", 1, 1, Rgba8::white());
    saved.open_path(dir.path("template.rcraft")).unwrap();
    assert_eq!((&saved.type_specs[&text].text, &s.type_specs[&text].text), (&original, &original));
    assert_eq!((s.dirty, s.past.len()), (false, steps));

    run(&mut s, "image.variables.applyDataSet", json!({"index": 0}));
    assert_eq!((s.type_specs[&text].text.as_str(), s.past.len()), ("Änne", steps + 1));
    let b = s.doc.layers[1].pixels.opaque_bounds();
    assert_eq!((b.x, b.y, b.w, b.h), (20, 10, 20, 20), "the picture is inside the box and in its center");
    // The second picture uses the first box, not the smaller box of the first picture.
    run(&mut s, "image.variables.nextDataSet", json!({}));
    let b = s.doc.layers[1].pixels.opaque_bounds();
    assert_eq!((b.x, b.y, b.w, b.h), (10, 15, 40, 10));
    assert_eq!((s.type_specs[&text].text.as_str(), s.doc.layers[2].flags.visible), ("Bob \"B\"", false));
    let now = print(&s);
    let e = fail(&mut s, "image.variables.applyDataSet", json!({"index": 2}));
    assert!(e.contains("Row 4"), "{e}");
    assert_eq!(print(&s), now, "an error changes nothing");

    let r = run(&mut s, "image.variables.exportAll", json!({"dir": dir.path("out"), "continueOnError": true}));
    assert_eq!((&r["count"], r["errors"].as_array().unwrap().len()), (&json!(2), 1), "{r}");
    assert_eq!(print(&s), now);
}

#[test]
fn wrong_tables_name_the_row() {
    let dir = TempDir::new("tables");
    let (mut s, _, text) = template(&dir);
    run(&mut s, "image.variables.define", json!({"name": "who", "kind": "text", "layer": text}));
    for (body, message) in [("who,x\na\n", "Row 2"), ("who,,x\n", "column 2"), ("who,x,who\n", "column 3"), ("who\n\"a\n", "Row 2"), ("", "empty")] {
        std::fs::write(dir.path("t.csv"), body).unwrap();
        let e = fail(&mut s, "image.variables.importDataSets", json!({"path": dir.path("t.csv")}));
        assert!(e.contains(message), "{e}");
    }
    let bytes: Vec<u8> = [0xff, 0xfe].into_iter().chain("who\tn\r\n日本\t1\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    std::fs::write(dir.path("t.tsv"), bytes).unwrap();
    run(&mut s, "image.variables.importDataSets", json!({"path": dir.path("t.tsv")}));
    assert_eq!(s.v5.automate.data_sets[0].values["who"], "日本");
}

#[test]
fn variables_stay_with_their_layer_and_old_calls_work() {
    let dir = TempDir::new("old_vars");
    let (mut s, photo, text) = template(&dir);
    s.doc.active_layer = 2;
    assert_eq!(run(&mut s, "image.variables.define", json!({"name": "title"}))["count"], json!(1));
    s.doc.active_layer = 1;
    assert_eq!(run(&mut s, "image.variables.define", json!({"name": "seen", "visibility": true}))["count"], json!(2));
    assert_eq!(run(&mut s, "image.variables.addDataSet", json!({"name": "true"}))["count"], json!(1));
    assert_eq!(run(&mut s, "image.variables.addDataSet", json!({}))["count"], json!(2));
    // The layer order does not matter.
    s.doc.layers.swap(1, 2);
    run(&mut s, "image.variables.applyDataSet", json!({"index": 1}));
    assert_eq!(s.type_specs[&text].text, "Set 2");
    assert!(!s.doc.layers[s.doc.find_layer_index(photo).unwrap()].flags.visible);
    let r = run(&mut s, "image.variables.exportAll", json!({"dir": dir.path("o")}));
    assert_eq!(dir.files(), ["o/set_2.png", "o/true.png"], "{r}");
    let mut empty = sample(4, 4, 0);
    assert_eq!(fail(&mut empty, "image.variables.exportAll", json!({})), "No Data Sets defined");
}

#[test]
fn comps_find_their_layers_after_a_reorder_and_a_delete() {
    let dir = TempDir::new("comps");
    let (mut s, photo, text) = template(&dir);
    let first = s.composite_output();
    run(&mut s, "layer.comps.new", json!({"name": "One", "comment": "first"}));
    let p = s.doc.find_layer_index(photo).unwrap();
    s.doc.layers[p].opacity = 90;
    s.doc.layers[p].blend = BlendMode::Multiply;
    s.doc.layers[p].offset_x = 25;
    s.doc.layers[2].flags.visible = false;
    let second = s.composite_output();
    run(&mut s, "layer.comps.new", json!({"name": "Two"}));
    s.doc.layers.swap(1, 2);
    let r = run(&mut s, "layer.comps.apply", json!({"comp": "One"}));
    assert_eq!(r["warnings"], json!([]), "{r}");
    assert!(s.composite_output().data == first.data);
    run(&mut s, "layer.comps.next", json!({}));
    assert!(s.composite_output().data == second.data);
    run(&mut s, "layer.comps.next", json!({}));
    assert!(s.composite_output().data == first.data, "the list starts again");
    run(&mut s, "layer.comps.restoreLast", json!({}));
    assert!(s.composite_output().data == second.data, "the state before the first comp");
    let r = run(&mut s, "layer.comps.export", json!({"dir": dir.path("c")}));
    assert_eq!((&r["count"], dir.files().len()), (&json!(2), 2), "{r}");

    s.doc.layers.retain(|l| l.id != text);
    s.doc.active_layer = 0;
    let r = run(&mut s, "layer.comps.apply", json!({"index": 0}));
    assert!(!r["warnings"].as_array().unwrap().is_empty(), "a missing layer gives a warning: {r}");
    run(&mut s, "layer.comps.setOptions", json!({"comp": "One", "name": "Eins"}));
    assert_eq!(run(&mut s, "layer.comps.list", json!({}))["comps"][0]["name"], json!("Eins"));
    run(&mut s, "layer.comps.delete", json!({"comp": "Two"}));
    assert_eq!(s.v5.automate.comps.list.len(), 1);
    assert!(fail(&mut s, "layer.comps.apply", json!({"comp": "Two"})).contains("Two"));
}

#[test]
fn the_project_file_keeps_comps_variables_and_data_sets() {
    let dir = TempDir::new("chunks");
    let (mut s, photo, text) = template(&dir);
    run(&mut s, "layer.comps.new", json!({"name": "日本", "comment": "c"}));
    run(&mut s, "image.variables.define", json!({"name": "p", "layer": photo, "method": "fill"}));
    run(&mut s, "image.variables.define", json!({"name": "t", "layer": text}));
    run(&mut s, "image.variables.addDataSet", json!({"name": "A", "values": {"t": "x"}}));
    let state = &s.v5.automate;
    let chunks = state.save_chunks();
    assert_eq!(chunks.len(), 2);
    let mut back = super::State::default();
    back.load_chunks(&chunks).unwrap();
    assert_eq!(back.variables, state.variables);
    assert_eq!(super::comps::to_json(&back.comps), super::comps::to_json(&state.comps));
    // Damaged data gives an error, and the old state stays.
    for c in &chunks {
        for n in (0..c.data.len()).step_by(7) {
            let mut x = super::State::default();
            assert!(x.load_chunks(&[super::Chunk::new(c.name.clone(), c.data[..n].to_vec())]).is_err());
            assert!(x.variables.is_empty() && x.comps.list.is_empty());
        }
    }
    let mut fresh = super::State::default();
    fresh.load_application(&state.save_application()).unwrap();
    assert_eq!(fresh.library, state.library);
}

#[test]
fn a_new_document_has_no_comps_and_keeps_the_actions() {
    let dir = TempDir::new("newdoc");
    let (mut s, photo, _) = template(&dir);
    run(&mut s, "layer.comps.new", json!({}));
    run(&mut s, "image.variables.define", json!({"layer": photo}));
    let library = s.v5.automate.library.clone();
    s.replace_document(crate::rt_core::doc::Document::new(5, 5, Rgba8::white()), "n", None);
    assert!(s.v5.automate.comps.list.is_empty() && s.v5.automate.variables.is_empty());
    assert_eq!(s.v5.automate.library, library);
}

#[test]
fn a_watermark_is_one_layer_and_one_undo_step() {
    let mut s = sample(400, 300, 1);
    let r = run(&mut s, "file.automate.watermark", json!({"text": "© {doc.name}", "size": 6}));
    assert_eq!((s.doc.layers.len(), s.past.len()), (3, 1), "{r}");
    run(&mut s, "file.automate.watermark", json!({"text": "PROOF", "tile": true, "angle": -30}));
    let now = print(&s);
    for p in [json!({"text": "{doc.nothing}"}), json!({"position": "nowhere"}), json!({"image": "/no/file.png"})] {
        fail(&mut s, "file.automate.watermark", p);
        assert_eq!(print(&s), now);
    }
}

#[test]
fn many_images_on_pages_in_layers_and_as_statistics() {
    let dir = TempDir::new("sheets");
    image_files(&dir, 5);
    let mut s = sample(8, 8, 0);
    let r = run(
        &mut s,
        "file.scripts.contactSheet",
        json!({"input": dir.path("in"), "columns": 2, "rows": 2, "paper": "custom", "width": 300, "height": 200, "ppi": 72, "margin": 2, "page": 2}),
    );
    assert_eq!((&r["pages"], &r["images"], s.doc.w, s.doc.h), (&json!(2), &json!(5), 300, 200), "{r}");
    assert!(s.composite_output().data.chunks_exact(4).any(|p| p[0] != 255));
    let r = run(&mut s, "file.scripts.loadFilesIntoStack", json!({"input": dir.path("in")}));
    assert_eq!((&r["layers"], s.layer_name(4), s.layer_name(0)), (&json!(5), "a00.png".into(), "a04.png".into()), "{r}");
    // The median of three equal images and two different ones is the equal image.
    folder(&dir, "med");
    for (n, v) in [("m0", 90u8), ("m1", 90), ("m2", 90), ("m3", 0), ("m4", 255)] {
        let x = StudioSession::new_blank("b", 6, 6, Rgba8::new(v, v, v, 255));
        x.save_path(dir.path(&format!("med/{n}.png")), &json!({})).unwrap();
    }
    run(&mut s, "file.scripts.statistics", json!({"input": dir.path("med"), "statistic": "median"}));
    assert!(s.composite_output().data.chunks_exact(4).all(|p| p == [90, 90, 90, 255]));
    let r = run(&mut s, "file.scripts.picturePackage", json!({"path": dir.path("in/a00.png"), "ppi": 50, "layout": "4 of 4 x 5"}));
    assert_eq!((&r["pictures"], s.doc.w, s.doc.h), (&json!(4), 400, 500));
    // Each new document is one undo step, so the old document is not lost.
    assert_eq!((s.past.len(), s.path.is_none(), s.dirty), (4, true, true));
    s.undo();
    assert_eq!((s.doc.w, s.doc.h), (6, 6));
    while s.undo() {}
    assert_eq!((s.doc.w, s.doc.h, s.doc.layers.len()), (8, 8, 2));
}

#[test]
fn commands_work_or_name_the_missing_parameter() {
    use crate::studio5::Area;
    for id in super::Module.commands().iter().map(|c| c.id).chain(super::Module.overrides().iter().copied()) {
        let dir = TempDir::new("defaults");
        let mut s = sample(24, 24, 1);
        confined(&mut s, &dir);
        let old = print(&s);
        if let Err(e) = s.dispatch(id, &Value::Null) {
            assert!(e.len() > 8 && !e.contains("Unknown command"), "{id}: {e}");
            assert_eq!(print(&s), old, "{id} failed and changed the document");
        }
    }
}
