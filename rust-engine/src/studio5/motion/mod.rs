//! Keyframe timeline, animated images, video files and sound.

pub mod audio;
pub mod codec;
mod commands;
pub mod eval;
pub mod export;
pub mod follow;
pub mod frames;
pub mod h264;
pub mod interp;
pub mod media;
pub mod model;
pub mod render;
pub mod state;
mod store;
pub mod style;
pub mod textwarp;
pub mod time;
pub mod transform;
pub mod video;

#[cfg(test)]
mod tests;

use serde_json::Value;

use super::params::{ParamSpec, Params, Unit};
use super::{Area, SaveRequest};
use crate::session::{CommandSpec, StudioSession};

pub use commands::{items, playback_frame};
pub use follow::{prepare, transform_document, transform_layer};
pub use render::{At, render_frame, render_frames};
pub use state::State;

macro_rules! commands {
    ($($menu:literal $id:literal $label:literal $text:literal;)+) => {
        pub const COMMANDS: &[CommandSpec] = &[$(CommandSpec { id: $id, label: $label, menu: $menu, shortcut: None, description: $text }),+];
    };
}

commands! {
    "Window" "timeline.createFrames" "Timeline: Create Frame Animation" "Starts a frame animation with the current state of all layers";
    "Window" "timeline.createVideo" "Timeline: Create Video Timeline…" "Starts a video timeline with a clip for each layer";
    "Window" "timeline.delete" "Timeline: Delete Timeline" "Removes the timeline and its sound and keeps the layers";
    "Window" "timeline.convert" "Timeline: Convert Timeline" "Changes a frame animation into a video timeline, or back";
    "Window" "timeline.list" "Timeline: List Items" "Returns all frames, clips, keyframes, markers and sounds";
    "Window" "timeline.deleteFrame" "Timeline: Delete Frame" "Removes a frame";
    "Window" "timeline.selectFrame" "Timeline: Select Frame…" "Shows another frame in the document";
    "Window" "timeline.moveFrame" "Timeline: Move Frame…" "Changes the place of a frame";
    "Window" "timeline.setFrame" "Timeline: Frame Settings…" "Sets the delay, the disposal, the opacity and the name of a frame";
    "Window" "timeline.setLoop" "Timeline: Loop Count…" "Sets how often the animation plays";
    "Window" "timeline.tween" "Timeline: Tween…" "Adds frames between a frame and the next frame";
    "Window" "timeline.reverse" "Timeline: Reverse Frames" "Reverses the order of the frames";
    "Window" "timeline.optimize" "Timeline: Optimize Animation" "Merges equal frames that follow each other";
    "Window" "timeline.unify" "Timeline: Match Layer Across Frames…" "Gives a layer in all frames the values of the active frame";
    "Window" "timeline.framesFromLayers" "Timeline: Make Frames From Layers…" "Makes one frame for each layer";
    "Window" "timeline.framesToLayers" "Timeline: Flatten Frames Into Layers" "Makes one layer for each frame";
    "Window" "timeline.settings" "Timeline: Settings…" "Sets the frame rate, the duration and the options of a video timeline";
    "Window" "timeline.setWorkArea" "Timeline: Set Work Area…" "Sets the range for playback and export";
    "Window" "timeline.seek" "Timeline: Go to Time…" "Moves the playhead";
    "Window" "timeline.setClip" "Timeline: Clip Settings…" "Sets the start, the duration, the source offset and the speed of a clip";
    "Window" "timeline.trimClip" "Timeline: Trim Clip…" "Moves the start or the end of a clip to a time";
    "Window" "timeline.splitClip" "Timeline: Split Clip" "Cuts a clip into two clips";
    "Window" "timeline.addKeyframe" "Timeline: Add Keyframe…" "Adds or replaces a keyframe";
    "Window" "timeline.deleteKeyframe" "Timeline: Delete Keyframe…" "Removes a keyframe or all keyframes of a property";
    "Window" "timeline.addMarker" "Timeline: Add Marker…" "Adds a marker with a comment";
    "Window" "timeline.deleteMarker" "Timeline: Delete Marker…" "Removes a marker";
    "Window" "timeline.onionSkin" "Timeline: Onion Skin…" "Shows the frames before and after the playhead";
    "Window" "timeline.createGroup" "Timeline: New Video Group…" "Puts clips one after the other";
    "Window" "timeline.deleteGroup" "Timeline: Delete Video Group…" "Removes a video group and keeps its clips";
    "Window" "timeline.setTransition" "Timeline: Transition…" "Sets or removes a fade at the start or the end of a clip";
    "Window" "timeline.importAudio" "Timeline: Add Audio…" "Reads a WAV file and puts it on the timeline";
    "Window" "timeline.setAudioClip" "Timeline: Audio Clip Settings…" "Sets the time, the gain, the pan and the fades of a sound";
    "Window" "timeline.deleteAudioClip" "Timeline: Delete Audio Clip…" "Removes a sound from the timeline";
    "Window" "timeline.waveform" "Timeline: Waveform Data…" "Returns peak and RMS values of a sound";
    "Window" "timeline.renderFrame" "Timeline: Save Frame as PNG…" "Draws one frame and writes it as a PNG file";
    "Window" "timeline.play" "Timeline: Play" "Starts the playback at the playhead";
    "Window" "timeline.tick" "Timeline: Playback Position" "Returns the frame for a clock time and counts dropped frames";
    "Window" "timeline.stop" "Timeline: Stop" "Stops the playback";
    "File" "file.export.exportApng" "Export Animated PNG…" "Writes the timeline as APNG";
    "File" "file.export.exportWebpAnimation" "Export Animated WebP…" "Writes the timeline as lossless animated WebP";
    "File" "file.export.exportAvi" "Export AVI Video…" "Writes the timeline as AVI with JPEG frames and sound";
    "File" "file.export.exportMov" "Export QuickTime Video…" "Writes the timeline as MOV with JPEG or PNG frames and sound";
    "File" "file.export.exportY4m" "Export Y4M Video…" "Writes the timeline as uncompressed Y4M";
    "File" "file.export.exportImageSequence" "Export Image Sequence…" "Writes one PNG or JPEG file for each frame";
    "File" "file.export.exportSpriteSheet" "Export Sprite Sheet…" "Writes all frames into one PNG file with JSON data";
    "File" "file.export.exportVideo" "Export Video…" "Writes MP4 with H.264, or WebM or ProRes with the program ffmpeg";
    "File" "file.export.exportAudio" "Export Audio…" "Writes the mix of all sounds as a WAV file";
    "File" "file.import.animation" "Import Animation…" "Opens an animated GIF, APNG or WebP with one layer for each frame";
    "File" "file.import.imageSequence" "Import Image Sequence…" "Opens numbered pictures with one layer for each picture";
    "File" "file.import.video" "Import Video (ffmpeg)…" "Adds a video layer from a video file with the program ffmpeg";
}

const FPS: ParamSpec = ParamSpec::float("fps", "Frame rate", Unit::None, 1.0, 120.0, 30.0);
const TIME: ParamSpec = ParamSpec::float("time", "Time in seconds", Unit::None, 0.0, 360_000.0, 0.0);
const INDEX: ParamSpec = ParamSpec::int("index", "Frame number from 0", Unit::None, 0, 19_999, 0);
const DELAY: ParamSpec = ParamSpec::float("delay", "Delay in seconds", Unit::None, 0.0, 3600.0, 0.1);
const LAYER: ParamSpec = ParamSpec::int("layer", "Layer id, 0 for the active layer", Unit::None, 0, i32::MAX, 0);
const ID: ParamSpec = ParamSpec::int("id", "Id", Unit::None, 0, i32::MAX, 0);
const SCALE: ParamSpec = ParamSpec::float("scale", "Scale", Unit::Percent, 1.0, 1600.0, 100.0);
const MAX_WIDTH: ParamSpec = ParamSpec::int("maxWidth", "Largest width, 0 for no limit", Unit::None, 0, 16_384, 0);
const QUALITY: ParamSpec = ParamSpec::int("quality", "Quality", Unit::Percent, 1, 100, 90);
const MATTE: ParamSpec = ParamSpec::color("matte", "Matte", [255, 255, 255]);
const SOUND: ParamSpec = ParamSpec::bool("sound", "Sound", true);

/// The parameter lists are constants, so that they live as long as the program.
macro_rules! specs {
    ($($spec:expr),+ $(,)?) => {{
        const LIST: &[ParamSpec] = &[$($spec),+];
        LIST
    }};
}

const fn save(ext: &'static [&'static str]) -> ParamSpec {
    ParamSpec::file("path", "File", ext, true)
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "motion"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &["file.export.exportGif", "timeline.addFrame", "timeline.dupFrame"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "timeline.createFrames" | "timeline.addFrame" => specs![DELAY],
            "timeline.createVideo" => specs![FPS, ParamSpec::float("duration", "Duration in seconds", Unit::None, 0.01, 360_000.0, 5.0)],
            "timeline.convert" => specs![FPS],
            "timeline.dupFrame" | "timeline.deleteFrame" => specs![INDEX],
            "timeline.selectFrame" => specs![INDEX, ParamSpec::choice("which", "Frame", commands::WHICH, 0)],
            "timeline.moveFrame" => {
                specs![ParamSpec::int("from", "From", Unit::None, 0, 19_999, 0), ParamSpec::int("to", "To", Unit::None, 0, 19_999, 0)]
            }
            "timeline.setFrame" => specs![
                INDEX,
                ParamSpec::bool("all", "All frames", false),
                DELAY,
                ParamSpec::choice("dispose", "Disposal", model::DISPOSE_NAMES, 0),
                ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::text("name", "Name", ""),
            ],
            "timeline.setLoop" => specs![ParamSpec::int("plays", "Number of plays, 0 for forever", Unit::None, 0, 65_535, 0)],
            "timeline.tween" => specs![
                INDEX,
                ParamSpec::int("count", "Frames to add", Unit::None, 1, 999, 5),
                ParamSpec::bool("position", "Position", true),
                ParamSpec::bool("opacity", "Opacity", true),
                ParamSpec::bool("effects", "Effects", true),
                ParamSpec::bool("allLayers", "All layers", true),
                ParamSpec::choice("interp", "Movement", interp::INTERP_NAMES, 1),
            ],
            "timeline.unify" => specs![
                LAYER,
                ParamSpec::bool("allLayers", "All layers", false),
                ParamSpec::bool("position", "Position", true),
                ParamSpec::bool("opacity", "Opacity", true),
                ParamSpec::bool("visibility", "Visibility", true),
                ParamSpec::bool("style", "Style", true),
            ],
            "timeline.framesFromLayers" => specs![DELAY, ParamSpec::bool("keepBackground", "Show the lowest layer in all frames", false)],
            "timeline.settings" => specs![
                FPS,
                ParamSpec::float("duration", "Duration in seconds", Unit::None, 0.01, 360_000.0, 5.0),
                ParamSpec::bool("dropFrame", "Drop-frame timecode", false),
                ParamSpec::bool("subpixel", "Move layers in fractions of a pixel", false),
            ],
            "timeline.setWorkArea" => specs![
                ParamSpec::float("start", "Start in seconds", Unit::None, 0.0, 360_000.0, 0.0),
                ParamSpec::float("end", "End in seconds", Unit::None, 0.0, 360_000.0, 5.0),
            ],
            "timeline.seek" => specs![TIME],
            "timeline.setClip" => specs![
                LAYER,
                ParamSpec::float("start", "Start in seconds", Unit::None, 0.0, 360_000.0, 0.0),
                ParamSpec::float("duration", "Duration in seconds", Unit::None, 0.01, 360_000.0, 5.0),
                ParamSpec::float("offset", "Source offset in seconds", Unit::None, -360_000.0, 360_000.0, 0.0),
                ParamSpec::float("speed", "Speed", Unit::Percent, 1.0, 10_000.0, 100.0),
                ParamSpec::bool("linkMask", "Mask moves with the layer", false),
            ],
            "timeline.trimClip" => specs![LAYER, ParamSpec::choice("edge", "Edge", commands::EDGES, 1), TIME],
            "timeline.splitClip" => specs![LAYER, TIME],
            "timeline.addKeyframe" => specs![
                LAYER,
                ParamSpec::choice("property", "Property", model::PROP_NAMES, 0),
                TIME,
                ParamSpec::choice("interp", "Movement", interp::INTERP_NAMES, 1),
            ],
            "timeline.deleteKeyframe" => specs![
                LAYER,
                ParamSpec::choice("property", "Property", model::PROP_NAMES, 0),
                TIME,
                ParamSpec::bool("all", "All keyframes of the property", false),
            ],
            "timeline.addMarker" => specs![
                TIME,
                ParamSpec::text("name", "Name", "Marker"),
                ParamSpec::text("comment", "Comment", ""),
                ParamSpec::color("color", "Color", [255, 160, 0]),
            ],
            "timeline.deleteMarker" | "timeline.deleteGroup" | "timeline.deleteAudioClip" => specs![ID],
            "timeline.onionSkin" => specs![
                ParamSpec::bool("enabled", "Show", true),
                ParamSpec::int("before", "Frames before", Unit::None, 0, 8, 1),
                ParamSpec::int("after", "Frames after", Unit::None, 0, 8, 1),
                ParamSpec::int("step", "Distance in frames", Unit::None, 1, 1000, 1),
                ParamSpec::int("maxOpacity", "Largest opacity", Unit::Percent, 1, 100, 50),
                ParamSpec::int("minOpacity", "Smallest opacity", Unit::Percent, 1, 100, 25),
            ],
            "timeline.createGroup" => specs![ParamSpec::text("name", "Name", "Video Group")],
            "timeline.setTransition" => specs![
                LAYER,
                ParamSpec::choice("edge", "Edge", commands::EDGES, 0),
                ParamSpec::choice("kind", "Kind", commands::TRANSITIONS, 0),
                ParamSpec::float("duration", "Duration in seconds", Unit::None, 0.0, 3600.0, 1.0),
                ParamSpec::color("color", "Color", [0, 0, 0]),
            ],
            "timeline.importAudio" => specs![
                ParamSpec::file("path", "Sound", &["wav"], false),
                ParamSpec::float("start", "Start in seconds", Unit::None, 0.0, 360_000.0, 0.0)
            ],
            "timeline.setAudioClip" => specs![
                ID,
                ParamSpec::float("start", "Start in seconds", Unit::None, 0.0, 360_000.0, 0.0),
                ParamSpec::float("offset", "Source offset in seconds", Unit::None, 0.0, 360_000.0, 0.0),
                ParamSpec::float("duration", "Duration in seconds", Unit::None, 0.001, 360_000.0, 5.0),
                ParamSpec::float("gain", "Gain in dB", Unit::None, -96.0, 24.0, 0.0),
                ParamSpec::float("pan", "Pan", Unit::Percent, -100.0, 100.0, 0.0),
                ParamSpec::float("fadeIn", "Fade in in seconds", Unit::None, 0.0, 3600.0, 0.0),
                ParamSpec::float("fadeOut", "Fade out in seconds", Unit::None, 0.0, 3600.0, 0.0),
                ParamSpec::bool("mute", "Mute", false),
            ],
            "timeline.waveform" => specs![ID, ParamSpec::int("columns", "Columns", Unit::None, 1, 16_384, 1000)],
            "timeline.renderFrame" => specs![save(&["png"]), TIME, SCALE],
            "timeline.play" | "timeline.tick" => specs![ParamSpec::float("clock", "Clock in seconds", Unit::None, 0.0, 1.0e9, 0.0)],
            "file.export.exportGif" => specs![
                save(&["gif"]),
                MAX_WIDTH,
                SCALE,
                ParamSpec::int("colors", "Colors", Unit::None, 2, 256, 256),
                ParamSpec::choice("dither", "Dither", export::DITHERS, 0),
                ParamSpec::float("ditherAmount", "Dither amount", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::choice("palette", "Palette", export::PALETTES, 0),
                ParamSpec::bool("transparency", "Transparency", true),
                ParamSpec::int("lossy", "Lossy", Unit::None, 0, 100, 0),
            ],
            "file.export.exportApng" => specs![save(&["png", "apng"]), MAX_WIDTH, SCALE],
            "file.export.exportWebpAnimation" => specs![save(&["webp"]), MAX_WIDTH, SCALE],
            "file.export.exportAvi" => specs![save(&["avi"]), MAX_WIDTH, SCALE, QUALITY, MATTE, SOUND],
            "file.export.exportMov" => {
                specs![save(&["mov"]), MAX_WIDTH, SCALE, ParamSpec::choice("codec", "Codec", &["jpeg", "png"], 0), QUALITY, MATTE, SOUND]
            }
            "file.export.exportY4m" => specs![save(&["y4m"]), MAX_WIDTH, SCALE, ParamSpec::choice("chroma", "Chroma", &["420", "444"], 0), MATTE],
            "file.export.exportImageSequence" => {
                specs![save(&["png", "jpg"]), MAX_WIDTH, SCALE, ParamSpec::int("start", "First number", Unit::None, 0, 1_000_000, 1), QUALITY, MATTE]
            }
            "file.export.exportSpriteSheet" => specs![
                save(&["png"]),
                MAX_WIDTH,
                SCALE,
                ParamSpec::int("columns", "Columns, 0 for automatic", Unit::None, 0, 1000, 0),
                ParamSpec::int("padding", "Padding", Unit::Pixels, 0, 256, 0),
            ],
            "file.export.exportVideo" => specs![
                save(&["mp4", "webm", "mov"]),
                ParamSpec::choice("format", "Format", export::VIDEO_FORMATS, 0),
                ParamSpec::choice("encoder", "Encoder", export::ENCODERS, 0),
                MAX_WIDTH,
                SCALE,
                ParamSpec::int("quality", "Quality", Unit::Percent, 1, 100, 80),
                MATTE,
                SOUND,
                ParamSpec::int("timeLimit", "Time limit in seconds", Unit::None, 1, 86_400, 1800),
            ],
            "file.export.exportAudio" => specs![
                save(&["wav"]),
                ParamSpec::int("sampleRate", "Sample rate", Unit::None, 8_000, 192_000, 48_000),
                ParamSpec::choice("format", "Bits", &["16", "24", "float"], 0),
                ParamSpec::bool("dither", "Dither", true),
                ParamSpec::bool("limiter", "Limiter", true),
            ],
            "file.import.animation" => specs![ParamSpec::file("path", "Animation", &["gif", "png", "apng", "webp"], false)],
            "file.import.imageSequence" => {
                specs![
                    ParamSpec::file("path", "First picture or pattern", &["png", "jpg", "jpeg", "bmp", "tif", "tiff", "webp", "tga"], false),
                    DELAY
                ]
            }
            "file.import.video" => specs![
                ParamSpec::file("path", "Video", &["mp4", "mov", "webm", "mkv", "avi", "m4v"], false),
                ParamSpec::int("maxFrames", "Largest number of frames", Unit::None, 1, 20_000, 600),
            ],
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, Params(params))
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        let animated = bytes.starts_with(b"GIF8") || bytes.starts_with(&codec::png::SIGNATURE) || bytes.starts_with(b"RIFF");
        // A file with one picture is not an animation. The base reads it.
        let (frames, plays) = animated.then(|| export::read_animation(bytes).ok()).flatten().filter(|(f, _)| f.len() > 1)?;
        commands::open_pictures(session, name, frames, plays);
        Some(Ok(()))
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        let state = session.v5.motion.synced(session);
        let animated = state.timeline != model::Timeline::None;
        let p = Params(request.params);
        let result = match request.ext {
            // A document without an animation gives a file with one picture.
            "gif" => export::gif_bytes(session, &state, p),
            "webp" if animated => export::anim_bytes(session, &state, p, codec::anim::Kind::WebP),
            "apng" => export::anim_bytes(session, &state, p, codec::anim::Kind::Apng),
            "avi" => export::avi_bytes(session, &state, p),
            "mov" => export::mov_bytes(session, &state, p),
            "y4m" => export::y4m_bytes(session, &state, p),
            _ => return None,
        };
        Some(result.map(|r| r.0))
    }
}
