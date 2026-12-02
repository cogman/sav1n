# The encoding pipeline

Sav1n is designed to run a VapourSynth script once per input, even when a scene needs several quality-search trials. This makes expensive filters such as QTGMC or KNLMeans more practical. The processed video, not the original input, is the reference for quality measurements.

## From input to output

1. Sav1n uses `ffprobe` to inspect streams, including the video stream's color tags, and `ffmpeg` to encode audio to Opus at 42 kbit/s per channel. Non-video streams are mapped; subtitles are copied unless the input path ends with lowercase `mp4`, in which case they are converted to SRT.
2. `vspipe` runs the script and emits Y4M frames and optional timecodes. An AOM first pass supplies statistics for scene detection. Both run under `nice -20`, which lowers them to the lowest scheduling priority (niceness 19), so they yield the CPU to encoders and metrics when it is fully used.
3. Each processed scene is stored as lossless FFV1 in Matroska. Sav1n decodes it back to Y4M for trial and final encodes, rather than running the script again.
4. A [quality search](quality-metrics.md) tries CQ/CRF values for each scene. VP9 and AV1 use a two-pass encoder flow; x265 uses single-pass CRF. Trials and metric artifacts have isolated `{scene}.probe-{cq}` workspaces.
5. The selected value is used to encode the final scene at the configured final speed. `mkvmerge` concatenates the scenes with the audio track and optional timestamps into the final Matroska file.

Temporary scene and trial files require additional disk space. On SIGINT or SIGTERM, Sav1n stops child processes, allows a short grace period, and removes tracked temporary folders. A failure in any part of the pipeline, such as a metric error or a crashed encoder, prints its error and then shuts down the same way, exiting with status 1; the remaining scenes and files are not encoded. Abrupt termination can leave these folders behind; check them before removing them manually.

## Implementation overview

`src/main.rs` parses the CLI and orchestrates the pipeline on Tokio. Semaphores budget work across scene searches, final encodes, and audio and coordinate scene processing; they do not limit every child process. The main modules are:

- `src/encoder.rs` defines the `Encoder` trait; `src/vp9_encoder.rs`, `src/av1_encoder.rs`, and `src/x265_encoder.rs` wrap the external encoders.
- `src/cq_search.rs` implements the metric-independent, Brent-style integer search. Lower-is-better scores and targets are negated at the integration boundary.
- `src/metric.rs` implements VMAF and Vship backends, score parsing, and frame-count and color validation.
- `src/color_tags.rs` maps the input's color tags to what each encoder can signal, for the FFV1 scene references and the encoder commands.
- `src/frame.rs`, `src/frame_buffer.rs`, and `src/video_header.rs` handle Y4M frames, buffering, and headers.
- `src/aom_firstpass.rs` parses AOM first-pass logs for scene detection.
- `src/shutdown.rs` tracks child processes and temporary folders for shutdown.

See the [development guide](../how-to/development.md) for build and verification commands and the [CLI reference](../reference/cli.md) for external dependencies.
