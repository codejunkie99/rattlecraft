# Timeline, animation and sound (`motion`)

## Purpose

This area adds two timeline types to a document: a frame animation and a video timeline. It draws the frames, mixes the sound, and reads and writes animated files. All data refers to a layer by `layer.id`. Thus a frame stays correct when a layer moves in the stack.

- A frame animation is a list of frames. Each frame has a delay, a disposal, an opacity, and the visibility, position, opacity and style of each layer.
- A video timeline has one clip for each layer. A clip has a start, a duration, a source offset, a speed, transitions and keyframe tracks.

The document always shows the active frame or the playhead. The next timeline command reads the changes that the user made in the document. If a property has keyframes, a change in the document becomes a keyframe at the playhead.

## Commands

The value in parentheses is the default value. Times are in seconds. Indexes start at 0. `layer` 0 is the active layer. "Timeline data" is `type`, `frames`, `duration`, and `active` or `time`, `frame`, `timecode`, `fps`, `rate`.

| Command | Parameters | Result |
|---|---|---|
| `timeline.createFrames` | `delay`: 0 to 3600 (0.1) | timeline data |
| `timeline.createVideo` | `fps`: 1 to 120 (30); `duration`: 0.01 to 360000 (5) | timeline data |
| `timeline.delete` | none | timeline data |
| `timeline.convert` | `fps`: 1 to 120 (30) | timeline data, `exact` |
| `timeline.list` | none | `items`: the flat list |
| `timeline.deleteFrame` | `index`: 0 to 19999 (0) | timeline data |
| `timeline.selectFrame` | `index`: 0 to 19999 (0); `which`: index, next, previous, first, last (index) | timeline data |
| `timeline.moveFrame` | `from`: 0 to 19999 (0); `to`: 0 to 19999 (0) | timeline data |
| `timeline.setFrame` | `index`: 0 to 19999 (0); `all`: true or false (false); `delay`: 0 to 3600 (0.1); `dispose`: auto, keep, background, previous (auto); `opacity`: 0 to 100 (100); `name`: text ("") | timeline data |
| `timeline.setLoop` | `plays`: 0 to 65535 (0) | `plays` |
| `timeline.tween` | `index`: 0 to 19999 (0); `count`: 1 to 999 (5); `position`: true or false (true); `opacity`: true or false (true); `effects`: true or false (true); `allLayers`: true or false (true); `interp`: hold, linear, easeIn, easeOut, easeInOut, bezier, spring (linear); also `handles`, `stiffness`, `damping`, `mass`, `layer` | timeline data |
| `timeline.reverse` | none | timeline data |
| `timeline.optimize` | none | frame data, `removed` |
| `timeline.unify` | `layer`: 0 to 2147483647 (0); `allLayers`: true or false (false); `position`: true or false (true); `opacity`: true or false (true); `visibility`: true or false (true); `style`: true or false (true) | timeline data |
| `timeline.framesFromLayers` | `delay`: 0 to 3600 (0.1); `keepBackground`: true or false (false) | timeline data |
| `timeline.framesToLayers` | none | timeline data |
| `timeline.settings` | `fps`: 1 to 120 (30); `duration`: 0.01 to 360000 (5); `dropFrame`: true or false (false); `subpixel`: true or false (false) | timeline data |
| `timeline.setWorkArea` | `start`: 0 to 360000 (0); `end`: 0 to 360000 (5) | `start`, `end` |
| `timeline.seek` | `time`: 0 to 360000 (0); also `frame` | timeline data |
| `timeline.setClip` | `layer`: 0 to 2147483647 (0); `start`: 0 to 360000 (0); `duration`: 0.01 to 360000 (5); `offset`: -360000 to 360000 (0); `speed`: 1 to 10000 (100); `linkMask`: true or false (false) | clip data |
| `timeline.trimClip` | `layer`: 0 to 2147483647 (0); `edge`: start, end (end); `time`: 0 to 360000 (0) | clip data |
| `timeline.splitClip` | `layer`: 0 to 2147483647 (0); `time`: 0 to 360000 (0) | clip data |
| `timeline.addKeyframe` | `layer`: 0 to 2147483647 (0); `property`: position, scale, rotation, opacity, visible, maskPosition, maskEnabled, style, textWarp, globalLight (position); `time`: 0 to 360000 (0); `interp`: hold, linear, easeIn, easeOut, easeInOut, bezier, spring (linear); also `value`, `frame`, `handles`, `stiffness`, `damping`, `mass` | `layer`, `property`, `index`, `time`, `interp` |
| `timeline.deleteKeyframe` | `layer`: 0 to 2147483647 (0); `property`: position, scale, rotation, opacity, visible, maskPosition, maskEnabled, style, textWarp, globalLight (position); `time`: 0 to 360000 (0); `all`: true or false (false) | `keyframes` that stay |
| `timeline.addMarker` | `time`: 0 to 360000 (0); `name`: text ("Marker"); `comment`: text (""); `color`: color (#ffa000); also `duration`, `frame` | `id`, `time` |
| `timeline.deleteMarker` | `id`: 0 to 2147483647 (0) | `id`, `left` |
| `timeline.onionSkin` | `enabled`: true or false (true); `before`: 0 to 8 (1); `after`: 0 to 8 (1); `step`: 1 to 1000 (1); `maxOpacity`: 1 to 100 (50); `minOpacity`: 1 to 100 (25); also `blend` | the settings |
| `timeline.createGroup` | `name`: text ("Video Group"); also `layers`: list of layer ids (necessary) | timeline data |
| `timeline.deleteGroup` | `id`: 0 to 2147483647 (0) | `id`, `left` |
| `timeline.setTransition` | `layer`: 0 to 2147483647 (0); `edge`: start, end (start); `kind`: fade, crossFade, black, white, color, none (fade); `duration`: 0 to 3600 (1); `color`: color (#000000) | clip data |
| `timeline.importAudio` | `path`: file (wav); `start`: 0 to 360000 (0); also `gain` | `id`, `duration`, `sampleRate`, `channels` |
| `timeline.setAudioClip` | `id`: 0 to 2147483647 (0); `start`: 0 to 360000 (0); `offset`: 0 to 360000 (0); `duration`: 0.001 to 360000 (5); `gain`: -96 to 24 (0); `pan`: -100 to 100 (0); `fadeIn`: 0 to 3600 (0); `fadeOut`: 0 to 3600 (0); `mute`: true or false (false) | timeline data |
| `timeline.deleteAudioClip` | `id`: 0 to 2147483647 (0) | `id`, `left` |
| `timeline.waveform` | `id`: 0 to 2147483647 (0); `columns`: 1 to 16384 (1000) | `min`, `max`, `rms`, `sampleRate`, `duration` |
| `timeline.renderFrame` | `path`: file (png); `time`: 0 to 360000 (0); `scale`: 1 to 1600 (100); also `index` (it has priority) | `path`, `width`, `height` |
| `timeline.play` | `clock`: 0 to 1000000000 (0) | timeline data |
| `timeline.tick` | `clock`: 0 to 1000000000 (0) | timeline data, `playing`, `shown`, `dropped`, `time` |
| `timeline.stop` | none | timeline data |
| `file.export.exportApng` | `path`: file (png, apng); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100) | `path`, `bytes`, `frames` |
| `file.export.exportWebpAnimation` | `path`: file (webp); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100) | `path`, `bytes`, `frames` |
| `file.export.exportAvi` | `path`: file (avi); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `quality`: 1 to 100 (90); `matte`: color (#ffffff); `sound`: true or false (true) | `path`, `bytes`, `frames` |
| `file.export.exportMov` | `path`: file (mov); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `codec`: jpeg, png (jpeg); `quality`: 1 to 100 (90); `matte`: color (#ffffff); `sound`: true or false (true) | `path`, `bytes`, `frames` |
| `file.export.exportY4m` | `path`: file (y4m); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `chroma`: 420, 444 (420); `matte`: color (#ffffff) | `path`, `bytes`, `frames` |
| `file.export.exportImageSequence` | `path`: file (png, jpg); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `start`: 0 to 1000000 (1); `quality`: 1 to 100 (90); `matte`: color (#ffffff) | `files`, `first`, `last`, `bytes` |
| `file.export.exportSpriteSheet` | `path`: file (png); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `columns`: 0 to 1000 (0); `padding`: 0 to 256 (0) | `path`, `data` (JSON file), `columns`, `rows` |
| `file.export.exportVideo` | `path`: file (mp4, webm, mov); `format`: mp4, webm, prores (mp4); `encoder`: internal, ffmpeg (internal); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `quality`: 1 to 100 (80); `matte`: color (#ffffff); `sound`: true or false (true); `timeLimit`: 1 to 86400 (1800) | `path`, `bytes`, `frames`, `encoder`, `fps`, `duration` |
| `file.export.exportAudio` | `path`: file (wav); `sampleRate`: 8000 to 192000 (48000); `format`: 16, 24, float (16); `dither`: true or false (true); `limiter`: true or false (true) | `path`, `bytes`, `sampleRate`, `duration` |
| `file.import.animation` | `path`: file (gif, png, apng, webp) | timeline data |
| `file.import.imageSequence` | `path`: file (png, jpg, jpeg, bmp, tif, tiff, webp, tga); `delay`: 0 to 3600 (0.1) | timeline data |
| `file.import.video` | `path`: file (mp4, mov, webm, mkv, avi, m4v); `maxFrames`: 1 to 20000 (600); also `fps`, `start`, `timeLimit` | `layer`, `frames`, `width`, `height`, `fps`, `duration` |
| `timeline.addFrame` | `delay`: 0 to 3600 (0.1) | timeline data |
| `timeline.dupFrame` | `index`: 0 to 19999 (0) | timeline data |
| `file.export.exportGif` | `path`: file (gif); `maxWidth`: 0 to 16384 (0); `scale`: 1 to 1600 (100); `colors`: 2 to 256 (256); `dither`: floydSteinberg, ordered, none (floydSteinberg); `ditherAmount`: 0 to 100 (100); `palette`: local, global (local); `transparency`: true or false (true); `lossy`: 0 to 100 (0); also `fps`, `allFrames`, `plays`, `matte`, `minDelay`, `max_w` (old name) | `path`, `bytes`, `frames` |

The last three commands replace commands of the base.

All export commands of pictures also accept `fps`, `allFrames` (ignore the work area) and `plays` (0 to 65535, 0 is forever). `fps` accepts a number, or a text such as `"30000/1001"`. The values 23.976 and 29.97 become exact fractions. `time`, `start` and `end` also accept a timecode text on a video timeline.

The type of `value` for `timeline.addKeyframe`:

| Property | Value |
|---|---|
| `position`, `maskPosition` | `[x, y]` in pixels |
| `scale` | `[x, y]` or one number, in percent |
| `rotation` | degrees |
| `opacity` | 0 to 100 |
| `visible`, `maskEnabled` | `true` or `false` |
| `style` | the current style of the layer; `value` has no effect |
| `textWarp` | `{"kind", "bend", "horizontal", "vertical"}`; the kinds are none, arc, wave, flag, bulge; -100 to 100 |
| `globalLight` | `[angle, altitude]` in degrees |

Without `value`, the command uses the current value.

## Session state

`session.v5.motion` is the state (`motion::State`). A user interface uses these functions:

- `motion::items(&session) -> Vec<Value>`: all frames, clips, keyframes, groups, markers and sounds in one flat list. The field `type` is `frame`, `clip`, `keyframe`, `group`, `marker` or `audio`.
- `motion::playback_frame(&session, scale) -> Result<Arc<Surface>, String>`: the picture at the playhead with the onion skin, from the frame cache.
- `motion::render_frame(&session, At::Index(n) | At::Time(t), scale) -> Result<Surface, String>`.
- `motion::render_frames(&session, &[At], size, sink)`: draws many frames in parallel and gives them in their order.
- `motion::audio::mix(&state, from, to, rate) -> Result<Vec<f32>, String>`: the mixed sound between two times, as stereo samples (left, right, left, …) without a limiter. Parts that follow each other have no gap.
- `motion::export::snapshot(&session) -> StudioSession` and `motion::export::run_job(session, params, &mut progress) -> Result<Value, String>`: an export on another thread. `params` has the parameters of the export command, and `path` or `command` selects the command. `progress(done, total)` cancels the export with `false`. A cancelled export of one file leaves no file. A cancelled picture sequence keeps the files that are complete.
- `motion::prepare(&mut session)`, `motion::transform_layer(&mut session, id, &matrix)` and `motion::transform_document(&mut session, &matrix)`: the transform area calls them, so frames and keyframes follow crop, canvas size, image size, turns, mirrors and the transform of a layer.
- `State::playback`: `playing`, `shown`, `dropped`. `State::cache.usage()`: the number of frames and bytes.

The range of a clip, scale, rotation, text warp, transitions and video frames show only in these functions. They do not change the layers of the document.

The state supplies `restore_from`, `save_chunks` and `load_chunks`. The history of the session and the project file must call them. The base history does not store `session.v5`: with it, undo restores the layers but not the timeline. The frame cache and the playback state are not a part of undo.

## File formats

| Format | Write | Read |
|---|---|---|
| GIF89a | local or global palette, median cut with k-means steps, Floyd-Steinberg or ordered dither, frame differences | yes, with the `image` crate |
| APNG | changed box only, palette up to 256 colors, "source" and "over" | yes, with the `image` crate |
| Animated WebP | lossless frames, changed box only | yes, with the `image` crate |
| AVI | MJPEG, 16-bit PCM, `idx1` index | with ffmpeg |
| MOV | JPEG or PNG frames, 16-bit PCM, `co64` for large files | with ffmpeg |
| Y4M | 4:2:0 or 4:4:4, BT.601 | no |
| WAV | 16-bit, 24-bit, 32-bit float, dither | PCM 8, 16, 24, 32 bits; float 32 and 64 bits; extensible |
| Sprite sheet | PNG and JSON | no |
| Image sequence | PNG or JPEG with a name pattern (`####` or `%04d`) | yes |
| MP4 | H.264 Constrained Baseline from `motion/h264`, without sound. With `encoder: ffmpeg`: H.264 and AAC from ffmpeg | with ffmpeg |
| WebM, ProRes | only with ffmpeg | only with ffmpeg |

The program ffmpeg starts without a shell, with a time limit, and only when the file policy of the session permits other programs.

For the project file, the area supplies the chunks `timeline` (compressed JSON), `tile/<n>` (pattern pixels), `sound/<id>` (compressed samples) and `media/<id>` (PNG frames of a video layer).

## Checks

- The modules `time`, `interp`, `style`, `model`, `eval`, `transform`, `textwarp`, `media` and `codec/png`: 53 unit tests passed.
- The other modules and the tests in `tests.rs` are written, but these tests did not run when this page was written.
- The other file formats have no check with ffprobe, Pillow or the Python module `wave`.
- The directory `h264` was compiled as a separate program with the option `-O`, and its 3 unit tests passed. ffmpeg decoded the files below without an error message. The PSNR is the mean value of ffmpeg for all planes, at the quality 80:

| Test picture | Frames | Rate | Bytes | PSNR | Time |
| --- | --- | --- | --- | --- | --- |
| `testsrc2`, 320 x 240 | 30 | 30 | 127 285 | 46.4 dB | 0.36 s |
| `mandelbrot`, 1280 x 720 | 48 | 24000/1001 | 3 946 223 | 45.5 dB | 0.75 s |
| `testsrc2` with slanted lines, 351 x 197 | 198 | 30000/1001 | 5 004 345 | 43.1 dB | 0.68 s |

- The command `file.export.exportVideo` with the own encoder was not compiled and did not run when this page was written.

## Performance

Not measured.

## Limits

- An animation has a maximum of 20 000 frames. An export has a maximum of 200 000 frames.
- Frames that become layers can use a maximum of 3 GB. The frame cache uses a maximum of 512 MB.
- The MP4 file of the own encoder has no sound. The result of the command then has the field `warning`. MOV and AVI files have sound.
- The H.264 encoder uses 16 x 16 blocks for the prediction, one picture as the reference and one quantization for all frames. The filter for the edges of the blocks is off. The prediction of 4 x 4 blocks is written but off, because one compiler option gave wrong pictures.
- An H.264 video always has an even width and height. An odd size gets one more column or row.
- An AVI file has a maximum of 3.7 GB. OpenDML is not available.
- `lossy` of the GIF export keeps pixels that change only a little. It does not change the LZW data.
- The GIF encoder has no octree method.
- The APNG and WebP encoders do not use the disposal "background" or "previous" of the file format. The pictures are correct without them.
- One layer has one clip. `timeline.splitClip` makes a copy of the layer.
- A track of sound has no own gain. Each sound clip has a gain and a pan.
- A fill layer does not turn or scale.
- A move of a layer changes only the active frame or the playhead. After a scale or a turn of a layer, all frames show the new pixels at their old center.
- After a scale of the image that is not equal on both axes, the rotation keyframes keep their angles.
- An image size change scales the effects of the active frame only. Other frames and style keyframes keep their effects.
- The camera of a 3D scene has no keyframes. The style of a layer and the position of its mask have keyframes.
