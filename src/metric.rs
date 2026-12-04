//! Native-unit quality metrics. All inputs are compared by decoded frame index.
//! See `docs/explanation/quality-metrics.md` for user-facing behavior.
//!
//! VMAF runs through FFmpeg's libvmaf. CVVDP, Butteraugli and SSIMULACRA2 run
//! on the GPU through FFVship, the command-line front end of Vship
//! (https://codeberg.org/Line-fr/Vship), which decodes both inputs with FFMS2
//! (including x265's raw HEVC; FFVship takes CVVDP's frame rate from the
//! reference) and converts YUV to linear RGB itself. Each trial writes
//! FFVship's per-frame JSON into its own work directory; see upstream
//! src/FFVship.cpp for the format.
//!
//! Work that depends only on the reference runs once per scene in
//! `prepare_reference`: its stream headers are probed for size and color tags,
//! and its frame count is the number of frames the scene writer stored, so it
//! is never decoded just to be counted. Each trial then only demuxes to count
//! its packets.
//!
//! Aggregation, in native units:
//! - CVVDP is temporal: FFVship reports a cumulative score per frame and the
//!   final entry is the whole-clip JOD.
//! - Butteraugli is the arithmetic mean of per-frame max-norm (INF-norm)
//!   distances. This is the same norm as libjxl's butteraugli_main, but the
//!   backend's values differ.
//! - SSIMULACRA2 is the arithmetic mean of per-frame scores.
//!
//! Sav1n tags the FFV1 scene references and the encoder commands with the
//! input's primaries, transfer and matrix and the processed Y4M's range,
//! limited to what the encoder can signal, so a reference and its trials carry
//! matching tags. FFVship has no flags for this; it reads tags from the files
//! it opens. For untagged video FFVship interprets video with defaults chosen
//! from the frame height: BT.709 above 650 lines, otherwise BT.470BG (BT.601
//! matrix, PAL primaries, gamma 2.8). Pairs that Vship would convert
//! differently, and tags it cannot convert, are rejected rather than scored
//! (`vship_color`).

use crate::shutdown::TrackedChild;
use serde_json::Value;
use std::path::Path;
use std::process::{Output, Stdio};
use tokio::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MetricKind {
    Vmaf,
    Cvvdp,
    Butteraugli,
    Ssimulacra2,
}

impl MetricKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vmaf => "vmaf",
            Self::Cvvdp => "cvvdp",
            Self::Butteraugli => "butteraugli",
            Self::Ssimulacra2 => "ssimulacra2",
        }
    }

    /// Search always maximizes quality; reporting retains the native units.
    pub fn search_score(self, native: f64) -> f64 {
        match self {
            Self::Butteraugli => -native,
            _ => native,
        }
    }

    /// FFVship's `--metric` value, for metrics computed by Vship.
    fn vship_metric(self) -> Option<&'static str> {
        match self {
            Self::Vmaf => None,
            Self::Cvvdp => Some("CVVDP"),
            Self::Butteraugli => Some("Butteraugli"),
            Self::Ssimulacra2 => Some("SSIMULACRA2"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum VshipBackend {
    #[default]
    Vulkan,
    Cuda,
    Hip,
}

impl VshipBackend {
    fn executable(self) -> &'static str {
        match self {
            Self::Vulkan => "FFVship",
            Self::Cuda => "FFVship-cuda",
            Self::Hip => "FFVship-hip",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan",
            Self::Cuda => "CUDA",
            Self::Hip => "HIP",
        }
    }

    fn device_hint(self) -> &'static str {
        match self {
            Self::Vulkan => {
                "check that a Vulkan driver for the GPU is installed and visible (in Docker: --gpus all for NVIDIA, --device /dev/dri for AMD and Intel)"
            }
            Self::Cuda => {
                "check that an NVIDIA GPU is visible (in Docker: --gpus all) and that its driver supports the GPU and is compatible with Vship; otherwise use --metric-backend vulkan"
            }
            Self::Hip => {
                "check that an AMD GPU is visible and that the user can open /dev/kfd and /dev/dri (in Docker: --device /dev/kfd --device /dev/dri)"
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct MetricConfig {
    pub kind: MetricKind,
    pub target: f64,
    pub tolerance: f64,
    /// CVVDP display model key (e.g. standard_fhd, standard_hdr_pq).
    pub display: String,
    /// GPU index within the selected backend (see `FFVship`, `FFVship-cuda`, or `FFVship-hip --list-gpu`).
    pub gpu: u32,
    pub backend: VshipBackend,
}

/// Reference facts shared by every trial of one scene.
#[derive(Debug)]
pub struct PreparedReference {
    path: String,
    info: VideoInfo,
}

/// Requested concurrent GPU frames per FFVship process. Several trials can
/// run at once, so keep each process's VRAM use modest. FFVship may override
/// this for CVVDP, whose temporal model needs frames in order.
const VSHIP_GPU_THREADS: &str = "2";

impl MetricConfig {
    pub fn search_target(&self) -> f64 {
        self.kind.search_score(self.target)
    }

    pub fn search_tolerance(&self) -> f64 {
        self.tolerance
    }

    fn validate(&self) -> Result<(), String> {
        if !self.target.is_finite() || !self.tolerance.is_finite() || self.tolerance < 0.0 {
            return Err(
                "metric target must be finite and tolerance must be finite and nonnegative".into(),
            );
        }
        if self.kind == MetricKind::Cvvdp && self.display.is_empty() {
            return Err("CVVDP requires a display model (default: standard_fhd)".into());
        }
        Ok(())
    }

    pub async fn check_device(&self) -> Result<(), String> {
        if self.kind.vship_metric().is_none() {
            return Ok(());
        }
        let executable = self.backend.executable();
        let mut command = Command::new(executable);
        captured(&mut command).arg("--list-gpu");
        let output = run(
            command,
            &format!(
                "{executable} --list-gpu (install the {} build of Vship)",
                self.backend.name()
            ),
        )
        .await
        .map_err(|e| format!("{e}; {}", self.backend.device_hint()))?;
        let gpus = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| line.starts_with("GPU "))
            .count();
        if self.gpu as usize >= gpus {
            return Err(format!(
                "--metric-gpu {} is out of range: {executable} --list-gpu found {gpus} GPU(s); {}",
                self.gpu,
                self.backend.device_hint()
            ));
        }
        Ok(())
    }

    /// Probe the reference's stream headers once per scene, rejecting color
    /// tags Vship cannot convert. `frames` is the number of frames written to
    /// the reference scene; trials must match it.
    pub async fn prepare_reference(
        &self,
        reference: &str,
        frames: u64,
    ) -> Result<PreparedReference, String> {
        self.validate()?;
        if frames == 0 {
            return Err(format!("reference {reference:?} has no frames"));
        }
        let info = probe(reference, Frames::Known(frames)).await?;
        if self.kind.vship_metric().is_some() {
            vship_color(&info).map_err(|e| format!("reference {reference:?}: {e}"))?;
        }
        Ok(PreparedReference {
            path: reference.into(),
            info,
        })
    }

    /// Return VMAF points, CVVDP JODs, the arithmetic mean of per-frame
    /// Butteraugli distances, or the mean per-frame SSIMULACRA2 score. The
    /// caller owns and cleans the unique work_dir.
    pub async fn evaluate(
        &self,
        reference: &PreparedReference,
        distorted: &str,
        work_dir: &Path,
    ) -> Result<f64, String> {
        self.validate()?;
        let reference_info = &reference.info;
        let distorted_info = probe(distorted, Frames::CountPackets).await?;
        validate_pair(reference_info, &distorted_info)?;
        tokio::fs::create_dir_all(work_dir)
            .await
            .map_err(|e| format!("create metric work directory {}: {e}", work_dir.display()))?;
        let score = match self.kind.vship_metric() {
            None => {
                let output = run(
                    vmaf_command(&reference.path, distorted),
                    "FFmpeg libvmaf (requires /usr/local/share/model/vmaf_v0.6.1.json)",
                )
                .await?;
                parse_vmaf(&String::from_utf8_lossy(&output.stderr))?
            }
            Some(metric) => {
                validate_vship_color(reference_info, &distorted_info)?;
                let result = work_dir.join("vship.json");
                // Do not accept a stale result from an earlier invocation.
                match tokio::fs::remove_file(&result).await {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(format!("remove stale FFVship result: {e}")),
                }
                let output = run(
                    vship_command(self, metric, &reference.path, distorted, &result),
                    &format!(
                        "{} (install the {} build of Vship)",
                        self.backend.executable(),
                        self.backend.name()
                    ),
                )
                .await?;
                let json = tokio::fs::read_to_string(&result).await.map_err(|e| {
                    format!(
                        "{} did not produce readable {}: {e}; {}",
                        self.backend.executable(),
                        result.display(),
                        diagnostics(&output)
                    )
                })?;
                parse_vship_scores(self.kind, &json, reference_info.frames)
                    .map_err(|e| format!("{e}; {}", diagnostics(&output)))?
            }
        };
        finite_score(score, self.kind.name())
    }
}

// Integration tests scope mock executables to their own async task without
// changing the process-wide environment used by other tests.
#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_METRIC_ENV: (std::path::PathBuf, String);
}

fn captured(command: &mut Command) -> &mut Command {
    #[cfg(test)]
    let _ = TEST_METRIC_ENV.try_with(|(path, scenario)| {
        command.env("PATH", path).env("MOCK_SCENARIO", scenario);
    });
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
}

/// Threads for decoding the FFV1 reference, matching the encoder input decoder.
const REFERENCE_DECODE_THREADS: &str = "4";

pub(crate) fn vmaf_command(reference: &str, distorted: &str) -> Command {
    let mut command = Command::new("ffmpeg");
    // Keep the decoders threaded so they do not add to libvmaf's own
    // single-threaded (default n_threads=0) frame time.
    captured(&mut command).args([
        "-hide_banner",
        "-nostdin",
        "-y",
        "-xerror",
        "-i",
        distorted,
        "-threads",
        REFERENCE_DECODE_THREADS,
        "-i",
        reference,
        "-lavfi",
        // Matroska timestamps are rounded; do not match frames by timestamps.
        concat!(
            "[0:v:0]settb=AVTB,setpts=N[distorted];",
            "[1:v:0]settb=AVTB,setpts=N[reference];",
            "[distorted][reference]libvmaf=model='path=/usr/local/share/model/vmaf_v0.6.1.json'"
        ),
        "-an",
        "-f",
        "null",
        "-",
    ]);
    command
}

fn vship_command(
    config: &MetricConfig,
    metric: &str,
    reference: &str,
    distorted: &str,
    result: &Path,
) -> Command {
    let mut command = Command::new(config.backend.executable());
    captured(&mut command).args([
        "--source",
        reference,
        "--encoded",
        distorted,
        "--metric",
        metric,
        "--gpu-id",
        &config.gpu.to_string(),
        // One decoder per process: trials of other scenes run concurrently.
        "--threads",
        "1",
        "--gpu-threads",
        VSHIP_GPU_THREADS,
    ]);
    if config.kind == MetricKind::Cvvdp {
        command.args(["--displayModel", &config.display]);
    }
    command.arg("--json").arg(result);
    command
}

/// Aggregate FFVship's per-frame JSON (`[[s], ...]`, or `[[qnorm, 3norm,
/// infnorm], ...]` for Butteraugli) after checking every frame was scored.
fn parse_vship_scores(kind: MetricKind, json: &str, frames: u64) -> Result<f64, String> {
    let label = kind.name();
    // FFVship prints non-finite values as bare nan/inf, which is not JSON.
    let rows: Vec<Vec<f64>> = serde_json::from_str(json)
        .map_err(|e| format!("invalid FFVship {label} JSON (non-finite score?): {e}"))?;
    if rows.len() as u64 != frames {
        return Err(format!(
            "FFVship scored {} frames, expected {frames}; refusing to score a truncated pair",
            rows.len()
        ));
    }
    let (width, column) = match kind {
        MetricKind::Butteraugli => (3, 2),
        _ => (1, 0),
    };
    let mut scores = Vec::with_capacity(rows.len());
    for (frame, row) in rows.iter().enumerate() {
        if row.len() != width {
            return Err(format!(
                "FFVship {label} frame {frame} has {} values, expected {width}",
                row.len()
            ));
        }
        let score = finite_score(row[column], label)?;
        if kind == MetricKind::Butteraugli && score < 0.0 {
            return Err(format!("Butteraugli returned a negative distance: {score}"));
        }
        scores.push(score);
    }
    let last = *scores.last().ok_or("FFVship returned no frame scores")?;
    Ok(match kind {
        // Cumulative per-frame scores; the final one covers the whole clip.
        MetricKind::Cvvdp => last,
        _ => scores.iter().sum::<f64>() / scores.len() as f64,
    })
}

async fn run(command: Command, label: &str) -> Result<Output, String> {
    let output = TrackedChild::spawn(command)
        .map_err(|e| format!("start {label}: {e}; check that the executable is installed on PATH"))?
        .wait_with_output()
        .await
        .map_err(|e| format!("wait for {label}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{label} failed ({}): {}",
            output.status,
            diagnostics(&output)
        ));
    }
    Ok(output)
}

fn diagnostics(output: &Output) -> String {
    format!(
        "stderr: {}; stdout: {}",
        tail(&output.stderr),
        tail(&output.stdout)
    )
}

fn tail(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(8192)..])
        .trim()
        .to_owned()
}

fn finite_score(score: f64, label: &str) -> Result<f64, String> {
    if score.is_finite() {
        Ok(score)
    } else {
        Err(format!("{label} returned a non-finite score: {score}"))
    }
}

fn parse_number(text: &str, label: &str) -> Result<f64, String> {
    let score = text
        .trim()
        .parse::<f64>()
        .map_err(|e| format!("invalid {label} score {text:?}: {e}"))?;
    finite_score(score, label)
}

fn parse_vmaf(stderr: &str) -> Result<f64, String> {
    let values: Vec<_> = stderr
        .lines()
        .filter_map(|line| line.split_once("VMAF score:").map(|(_, value)| value))
        .collect();
    if values.len() != 1 {
        return Err(format!(
            "expected one FFmpeg VMAF score, found {}; {}",
            values.len(),
            tail(stderr.as_bytes())
        ));
    }
    parse_number(values[0], "VMAF")
}

#[derive(Debug)]
struct VideoInfo {
    width: u64,
    height: u64,
    frames: u64,
    primaries: String,
    transfer: String,
    matrix: String,
    range: String,
}

#[derive(Clone, Copy, Debug)]
enum Frames {
    /// Already known: the reference scene's writer counted the frames it
    /// stored, so only the stream headers are read.
    Known(u64),
    /// Demux only. IVF holds one temporal unit or superframe per shown frame,
    /// raw HEVC is parsed into access units, and FFV1 stores frames
    /// individually. The metric's own decoding (FFmpeg with -xerror, or
    /// FFVship's per-frame score count) catches undecodable trials.
    CountPackets,
}

const PACKET_COUNT_KEY: &str = "nb_read_packets";

impl Frames {
    fn flag(self) -> Option<&'static str> {
        match self {
            Self::Known(_) => None,
            Self::CountPackets => Some("-count_packets"),
        }
    }
}

async fn probe(path: &str, frames: Frames) -> Result<VideoInfo, String> {
    let mut command = Command::new("ffprobe");
    let count_entry = match frames {
        Frames::Known(_) => String::new(),
        Frames::CountPackets => format!("{PACKET_COUNT_KEY},"),
    };
    let entries = format!(
        "stream=width,height,{count_entry}color_primaries,color_transfer,color_space,color_range"
    );
    captured(&mut command).args(["-v", "error", "-select_streams", "v:0"]);
    command.args(frames.flag());
    command.args(["-show_entries", &entries, "-of", "json", "-i", path]);
    let output = run(command, &format!("ffprobe for {path:?}")).await?;
    // ffprobe can report decoding errors but still exit successfully.
    if !output.stderr.is_empty() {
        return Err(format!(
            "ffprobe could not cleanly read {path:?}: {}",
            tail(&output.stderr)
        ));
    }
    parse_probe(&output.stdout, frames).map_err(|e| format!("invalid video {path:?}: {e}"))
}

fn parse_probe(bytes: &[u8], frames: Frames) -> Result<VideoInfo, String> {
    let json: Value = serde_json::from_slice(bytes).map_err(|e| format!("ffprobe JSON: {e}"))?;
    let streams = json["streams"]
        .as_array()
        .ok_or("ffprobe has no streams array")?;
    if streams.len() != 1 {
        return Err("expected exactly one selected video stream".into());
    }
    let stream = &streams[0];
    let integer = |key: &str| -> Result<u64, String> {
        stream[key]
            .as_u64()
            .or_else(|| stream[key].as_str()?.parse().ok())
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("missing/zero {key}; a complete decodable video is required"))
    };
    let text = |key: &str| stream[key].as_str().unwrap_or("unknown").to_owned();
    Ok(VideoInfo {
        width: integer("width")?,
        height: integer("height")?,
        frames: match frames {
            Frames::Known(frames) => frames,
            Frames::CountPackets => integer(PACKET_COUNT_KEY)?,
        },
        primaries: text("color_primaries"),
        transfer: text("color_transfer"),
        matrix: text("color_space"),
        range: text("color_range"),
    })
}

fn validate_pair(reference: &VideoInfo, distorted: &VideoInfo) -> Result<(), String> {
    if (reference.width, reference.height) != (distorted.width, distorted.height) {
        return Err(format!("metric dimension mismatch: reference {}x{}, distorted {}x{}; inputs must not be resized", reference.width, reference.height, distorted.width, distorted.height));
    }
    if reference.frames != distorted.frames {
        return Err(format!("metric frame count mismatch: reference {}, distorted {}; refusing to score a truncated pair", reference.frames, distorted.frames));
    }
    Ok(())
}

fn unspecified(tag: &str) -> bool {
    matches!(tag, "unknown" | "unspecified" | "")
}

/// How FFVship converts a stream to linear RGB, resolved from its ffprobe tags
/// exactly as upstream src/ffvship_utility/ffmpegToVshipColorFormat.hpp
/// (v5.1.2) does. Values name Vship's math, so tags Vship computes
/// identically compare equal.
#[derive(Debug, PartialEq)]
struct VshipColor {
    matrix: &'static str,
    transfer: &'static str,
    primaries: &'static str,
    range: &'static str,
}

/// Matrix tags FFVship converts.
const VSHIP_MATRICES: [&str; 9] = [
    "gbr",
    "bt709",
    "bt470bg",
    "smpte170m",
    "ycgco",
    "bt2020nc",
    "bt2020c",
    "ycgco-re",
    "ycgco-ro",
];

fn vship_color(info: &VideoInfo) -> Result<VshipColor, String> {
    let unsupported = |key: &str, tag: &str| {
        format!("Vship does not support {key} {tag:?}; FFVship would reject it")
    };
    // An untagged matrix is guessed from the height. The matrix then chooses
    // the defaults for untagged transfer and primaries: BT.470BG (PAL, gamma
    // 2.8) or BT.2020/PQ, otherwise BT.709. Note SMPTE 170M has BT.470BG's
    // coefficients but does not select the PAL defaults.
    let matrix_tag = match info.matrix.as_str() {
        tag if unspecified(tag) && info.height > 650 => "bt709",
        tag if unspecified(tag) => "bt470bg",
        tag => *VSHIP_MATRICES
            .iter()
            .find(|matrix| **matrix == tag)
            .ok_or_else(|| unsupported("matrix", tag))?,
    };
    let (default_transfer, default_primaries) = match matrix_tag {
        "bt470bg" => ("gamma2.8", "bt470bg"),
        "bt2020nc" | "bt2020c" => ("pq", "bt2020"),
        _ => ("bt709", "bt709"),
    };
    let transfer = match info.transfer.as_str() {
        tag if unspecified(tag) => default_transfer,
        // Vship's BT.709 curve is a pure 2.4 gamma, used for BT.2020 too.
        "bt709" | "bt2020-10" | "bt2020-12" => "bt709",
        "bt470m" => "gamma2.2",
        // BT.601 (SMPTE 170M) is implemented as gamma 2.8, like BT.470BG.
        "bt470bg" | "smpte170m" => "gamma2.8",
        "smpte240m" => "smpte240m",
        "linear" => "linear",
        "iec61966-2-1" => "srgb",
        "smpte2084" => "pq",
        "smpte428" => "smpte428",
        "arib-std-b67" => "hlg",
        tag => return Err(unsupported("transfer", tag)),
    };
    let primaries = match info.primaries.as_str() {
        tag if unspecified(tag) => default_primaries,
        "bt709" => "bt709",
        "bt470m" => "bt470m",
        "bt470bg" => "bt470bg",
        // Vship treats SMPTE 240M primaries as SMPTE 170M.
        "smpte170m" | "smpte240m" => "smpte170m",
        "bt2020" => "bt2020",
        "smpte432" => "display-p3",
        tag => return Err(unsupported("primaries", tag)),
    };
    let range = match info.range.as_str() {
        tag if unspecified(tag) => "limited",
        "tv" => "limited",
        "pc" => "full",
        tag => return Err(unsupported("range", tag)),
    };
    let matrix = match matrix_tag {
        "gbr" => "rgb",
        "smpte170m" => "bt470bg",
        tag => tag,
    };
    Ok(VshipColor {
        matrix,
        transfer,
        primaries,
        range,
    })
}

fn validate_vship_color(reference: &VideoInfo, distorted: &VideoInfo) -> Result<(), String> {
    let reference = vship_color(reference).map_err(|e| format!("reference: {e}"))?;
    let distorted = vship_color(distorted).map_err(|e| format!("trial: {e}"))?;
    if reference != distorted {
        return Err(format!(
            "Vship would interpret the reference and trial colors differently (reference {reference:?}, trial {distorted:?}). The scene reference and the trial are given the same color tags, so the trial's encoder did not signal them as given."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KINDS: [MetricKind; 4] = [
        MetricKind::Vmaf,
        MetricKind::Cvvdp,
        MetricKind::Butteraugli,
        MetricKind::Ssimulacra2,
    ];

    fn config(kind: MetricKind) -> MetricConfig {
        MetricConfig {
            kind,
            target: 1.5,
            tolerance: 0.1,
            display: "standard_fhd".into(),
            gpu: 0,
            backend: VshipBackend::Vulkan,
        }
    }

    fn args(command: &Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn info() -> VideoInfo {
        parse_probe(br#"{"streams":[{"width":64,"height":48,"nb_read_frames":"3","avg_frame_rate":"24/1","color_primaries":"bt709","color_transfer":"bt709","color_space":"bt709","color_range":"tv"}]}"#, Frames::Known(3)).unwrap()
    }

    #[test]
    fn frame_counts_need_no_decoding() {
        let packets = br#"{"streams":[{"width":64,"height":48,"nb_read_packets":"3","avg_frame_rate":"24/1"}]}"#;
        assert_eq!(
            parse_probe(packets, Frames::CountPackets).unwrap().frames,
            3
        );
        // The reference's count comes from its writer, not from ffprobe.
        let headers = br#"{"streams":[{"width":64,"height":48,"avg_frame_rate":"24/1"}]}"#;
        assert!(parse_probe(headers, Frames::CountPackets).is_err());
        assert_eq!(parse_probe(headers, Frames::Known(5)).unwrap().frames, 5);
        assert_eq!(Frames::CountPackets.flag(), Some("-count_packets"));
        assert_eq!(Frames::Known(5).flag(), None);
    }

    #[test]
    fn native_units_and_search_direction() {
        for kind in ALL_KINDS {
            let c = config(kind);
            assert_eq!(
                c.search_target(),
                if kind == MetricKind::Butteraugli {
                    -1.5
                } else {
                    1.5
                }
            );
            assert_eq!(c.search_tolerance(), 0.1);
            assert!(!kind.name().is_empty());
            assert_eq!(kind.vship_metric().is_none(), kind == MetricKind::Vmaf);
        }
        assert_eq!(MetricKind::Ssimulacra2.name(), "ssimulacra2");
        assert_eq!(
            parse_vmaf("[libvmaf] VMAF score: 95.125000\n").unwrap(),
            95.125
        );
    }

    #[test]
    fn pairs_vmaf_frames_by_index() {
        let command = vmaf_command("ref with spaces.mkv", "trial.ivf");
        assert_eq!(command.as_std().get_program(), "ffmpeg");
        let args = args(&command);
        assert!(args.windows(2).any(|a| a == ["-xerror", "-i"]));
        assert!(args.windows(2).any(|a| a == ["-i", "trial.ivf"]));
        assert!(args
            .windows(4)
            .any(|a| a == ["-threads", "4", "-i", "ref with spaces.mkv"]));
        assert!(!args.iter().any(|a| a == "-filter_complex_threads"));
        let graph = &args[args.iter().position(|a| a == "-lavfi").unwrap() + 1];
        assert_eq!(graph, "[0:v:0]settb=AVTB,setpts=N[distorted];[1:v:0]settb=AVTB,setpts=N[reference];[distorted][reference]libvmaf=model='path=/usr/local/share/model/vmaf_v0.6.1.json'");
    }

    #[test]
    fn ffvship_receives_backend_metric_gpu_and_display() {
        for (kind, metric) in [
            (MetricKind::Cvvdp, "CVVDP"),
            (MetricKind::Butteraugli, "Butteraugli"),
            (MetricKind::Ssimulacra2, "SSIMULACRA2"),
        ] {
            for (backend, executable) in [
                (VshipBackend::Vulkan, "FFVship"),
                (VshipBackend::Cuda, "FFVship-cuda"),
                (VshipBackend::Hip, "FFVship-hip"),
            ] {
                let mut c = config(kind);
                c.gpu = 3;
                c.display = "standard_hdr_pq".into();
                c.backend = backend;
                assert_eq!(kind.vship_metric(), Some(metric));
                let command = vship_command(
                    &c,
                    metric,
                    "ref.mkv",
                    "trial dir/trial.ivf",
                    Path::new("out.json"),
                );
                assert_eq!(command.as_std().get_program(), executable);
                let a = args(&command);
                for pair in [
                    ["--source", "ref.mkv"],
                    ["--encoded", "trial dir/trial.ivf"],
                    ["--metric", metric],
                    ["--gpu-id", "3"],
                    ["--threads", "1"],
                    ["--gpu-threads", VSHIP_GPU_THREADS],
                    ["--json", "out.json"],
                ] {
                    assert!(a.windows(2).any(|a| a == pair), "{kind:?} {pair:?}");
                }
                assert_eq!(
                    a.windows(2)
                        .any(|a| a == ["--displayModel", "standard_hdr_pq"]),
                    kind == MetricKind::Cvvdp
                );
            }
        }
    }

    #[test]
    fn vship_scores_aggregate_per_metric() {
        let single = "[[90], [80.5], [69.5]]";
        assert_eq!(
            parse_vship_scores(MetricKind::Ssimulacra2, single, 3).unwrap(),
            80.0
        );
        // CVVDP scores are cumulative; the last frame covers the whole clip.
        assert_eq!(
            parse_vship_scores(MetricKind::Cvvdp, single, 3).unwrap(),
            69.5
        );
        // Butteraugli reports [QNorm, 3-Norm, INF-Norm]; average the max norm.
        let butter = "[[0.5, 0.75, 1.0], [0.5, 0.75, 2.0], [0.5, 0.75, 6.0]]";
        assert_eq!(
            parse_vship_scores(MetricKind::Butteraugli, butter, 3).unwrap(),
            3.0
        );
        assert_eq!(
            parse_vship_scores(MetricKind::Ssimulacra2, "[[-12.5]]", 1).unwrap(),
            -12.5
        );
    }

    #[test]
    fn vship_scores_reject_truncated_malformed_and_nonfinite_results() {
        for (kind, json, frames, message) in [
            (MetricKind::Ssimulacra2, "[[1], [2]]", 3, "scored 2 frames"),
            (MetricKind::Cvvdp, "[]", 1, "scored 0 frames"),
            (MetricKind::Ssimulacra2, "[[1, 2]]", 1, "expected 1"),
            (MetricKind::Butteraugli, "[[1]]", 1, "expected 3"),
            (MetricKind::Ssimulacra2, "[[nan]]", 1, "invalid FFVship"),
            (MetricKind::Cvvdp, "[[inf]]", 1, "invalid FFVship"),
            (MetricKind::Ssimulacra2, "", 1, "invalid FFVship"),
            (MetricKind::Ssimulacra2, "{}", 1, "invalid FFVship"),
            (MetricKind::Ssimulacra2, "[[\"1\"]]", 1, "invalid FFVship"),
            (MetricKind::Ssimulacra2, "[[1e999]]", 1, "invalid FFVship"),
            (
                MetricKind::Butteraugli,
                "[[0, 0, -1]]",
                1,
                "negative distance",
            ),
        ] {
            let error = parse_vship_scores(kind, json, frames).unwrap_err();
            assert!(error.contains(message), "{json}: {error}");
        }
    }

    #[test]
    fn vmaf_parser_rejects_missing_ambiguous_and_nonfinite_scores() {
        for text in [
            "",
            "VMAF score: NaN",
            "VMAF score: inf",
            "VMAF score: 1\nVMAF score: 2",
            "VMAF score: nonsense",
        ] {
            assert!(parse_vmaf(text).is_err(), "{text}");
        }
    }

    fn color(height: u64, matrix: &str, transfer: &str, primaries: &str, range: &str) -> VideoInfo {
        let mut video = info();
        video.height = height;
        video.matrix = matrix.into();
        video.transfer = transfer.into();
        video.primaries = primaries.into();
        video.range = range.into();
        video
    }

    #[test]
    fn vship_color_follows_upstream_defaults() {
        let resolved = |v: &VideoInfo| {
            let c = vship_color(v).unwrap();
            (c.matrix, c.transfer, c.primaries, c.range)
        };
        // Untagged HD is BT.709; untagged SD is BT.470BG with PAL defaults.
        assert_eq!(
            resolved(&color(1080, "unknown", "unknown", "unknown", "unknown")),
            ("bt709", "bt709", "bt709", "limited")
        );
        assert_eq!(
            resolved(&color(576, "unknown", "", "unspecified", "tv")),
            ("bt470bg", "gamma2.8", "bt470bg", "limited")
        );
        // An explicit BT.470BG matrix picks the same defaults at any height.
        assert_eq!(
            resolved(&color(1080, "bt470bg", "unknown", "unknown", "pc")),
            ("bt470bg", "gamma2.8", "bt470bg", "full")
        );
        // SMPTE 170M has BT.470BG coefficients but keeps BT.709 defaults.
        assert_eq!(
            resolved(&color(480, "smpte170m", "unknown", "unknown", "tv")),
            ("bt470bg", "bt709", "bt709", "limited")
        );
        // BT.2020 matrices default to PQ and BT.2020 primaries.
        assert_eq!(
            resolved(&color(2160, "bt2020nc", "unknown", "unknown", "tv")),
            ("bt2020nc", "pq", "bt2020", "limited")
        );
        // Tag aliases that Vship computes identically.
        assert_eq!(
            resolved(&color(1080, "bt709", "bt2020-12", "smpte240m", "tv")),
            ("bt709", "bt709", "smpte170m", "limited")
        );
        assert_eq!(
            resolved(&color(1080, "bt709", "smpte170m", "bt709", "tv")).1,
            "gamma2.8"
        );
        for (video, message) in [
            (
                color(1080, "ictcp", "bt709", "bt709", "tv"),
                "matrix \"ictcp\"",
            ),
            (
                color(1080, "reserved", "bt709", "bt709", "tv"),
                "matrix \"reserved\"",
            ),
            (
                color(1080, "bt709", "log100", "bt709", "tv"),
                "transfer \"log100\"",
            ),
            (
                color(1080, "bt709", "bt709", "film", "tv"),
                "primaries \"film\"",
            ),
            (
                color(1080, "bt709", "bt709", "bt709", "bogus"),
                "range \"bogus\"",
            ),
        ] {
            let error = vship_color(&video).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn vship_color_pairs_must_convert_identically() {
        let untagged_sd = color(160, "unknown", "unknown", "unknown", "tv");
        // sav1n's pipeline: neither side carries matrix/transfer/primaries.
        validate_vship_color(&untagged_sd, &untagged_sd).unwrap();
        validate_vship_color(
            &untagged_sd,
            &color(160, "bt470bg", "bt470bg", "bt470bg", ""),
        )
        .unwrap();
        // SMPTE 170M looks equivalent but Vship then assumes BT.709 primaries
        // and transfer, unlike the untagged SD reference.
        let error = validate_vship_color(
            &untagged_sd,
            &color(160, "smpte170m", "unknown", "unknown", "tv"),
        )
        .unwrap_err();
        assert!(error.contains("differently"), "{error}");
        let untagged_hd = color(1080, "unknown", "unknown", "unknown", "unknown");
        validate_vship_color(&color(1080, "bt709", "bt709", "bt709", "tv"), &untagged_hd).unwrap();
        assert!(
            validate_vship_color(&color(1080, "bt709", "bt709", "bt709", "pc"), &untagged_hd)
                .is_err()
        );
        let hdr = color(2160, "bt2020nc", "smpte2084", "bt2020", "tv");
        validate_vship_color(&hdr, &color(2160, "bt2020nc", "unknown", "unknown", "tv")).unwrap();
        assert!(
            validate_vship_color(&hdr, &color(2160, "unknown", "unknown", "unknown", "tv"))
                .is_err()
        );
        let error = validate_vship_color(&hdr, &color(2160, "bt2020nc", "log100", "bt2020", "tv"))
            .unwrap_err();
        assert!(error.starts_with("trial: "), "{error}");
    }

    #[test]
    fn validates_dimensions_counts_and_probe_errors() {
        let mut test = info();
        assert!(validate_pair(&info(), &test).is_ok());
        test.frames = 2;
        assert!(validate_pair(&info(), &test)
            .unwrap_err()
            .contains("frame count"));
        test.width = 32;
        assert!(validate_pair(&info(), &test)
            .unwrap_err()
            .contains("dimension"));
        for text in [
            b"{}".as_slice(),
            br#"{"streams":[]}"#,
            br#"{"streams":[{"nb_read_packets":"N/A"}]}"#,
        ] {
            assert!(parse_probe(text, Frames::CountPackets).is_err());
        }
    }

    #[test]
    fn config_validation() {
        for kind in ALL_KINDS {
            let c = config(kind);
            assert!(c.validate().is_ok());
            for (target, tolerance) in [
                (f64::NAN, 0.1),
                (f64::INFINITY, 0.1),
                (1.0, f64::NEG_INFINITY),
                (1.0, f64::NAN),
                (1.0, -0.1),
            ] {
                let mut invalid = c.clone();
                invalid.target = target;
                invalid.tolerance = tolerance;
                assert!(invalid
                    .validate()
                    .unwrap_err()
                    .contains("finite and nonnegative"));
            }
            let mut zero = c.clone();
            zero.tolerance = 0.0;
            assert!(zero.validate().is_ok());
            let mut no_display = c.clone();
            no_display.display.clear();
            assert_eq!(
                no_display.validate().is_err(),
                kind == MetricKind::Cvvdp,
                "{kind:?}"
            );
        }
    }

    #[tokio::test]
    async fn invalid_config_fails_before_reference_probe() {
        let mut c = config(MetricKind::Vmaf);
        c.target = f64::NAN;
        let error = c.prepare_reference("does-not-exist", 3).await.unwrap_err();
        assert!(error.contains("metric target must be finite"));
        let prepared = PreparedReference {
            path: "unused".into(),
            info: info(),
        };
        let error = c
            .evaluate(&prepared, "does-not-exist", Path::new("unused"))
            .await
            .unwrap_err();
        assert!(error.contains("metric target must be finite"));
    }

    #[tokio::test]
    async fn empty_reference_fails_before_probe() {
        let error = config(MetricKind::Vmaf)
            .prepare_reference("does-not-exist", 0)
            .await
            .unwrap_err();
        assert!(error.contains("has no frames"), "{error}");
    }

    #[test]
    fn probe_parses_fields_and_reports_invalid_ones() {
        let data = br#"{"streams":[{"width":"64","height":48,"nb_read_packets":3}]}"#;
        let video = parse_probe(data, Frames::CountPackets).unwrap();
        assert_eq!((video.width, video.height, video.frames), (64, 48, 3));
        assert_eq!(video.primaries, "unknown");
        assert_eq!(video.transfer, "unknown");
        assert_eq!(video.matrix, "unknown");
        assert_eq!(video.range, "unknown");

        for (json, message) in [
            ("not json", "ffprobe JSON"),
            (r#"{"streams":{}}"#, "no streams array"),
            (r#"{"streams":[{},{}]}"#, "exactly one"),
            (
                r#"{"streams":[{"width":0,"height":48,"nb_read_packets":3,"avg_frame_rate":"24/1"}]}"#,
                "missing/zero width",
            ),
            (
                r#"{"streams":[{"width":64,"height":"0","nb_read_packets":3,"avg_frame_rate":"24/1"}]}"#,
                "missing/zero height",
            ),
            (
                r#"{"streams":[{"width":64,"height":48,"nb_read_packets":"N/A","avg_frame_rate":"24/1"}]}"#,
                "missing/zero nb_read_packets",
            ),
        ] {
            let error = parse_probe(json.as_bytes(), Frames::CountPackets).unwrap_err();
            assert!(error.contains(message), "{json}: {error}");
        }
    }

    #[test]
    fn diagnostic_tails_are_bounded() {
        let bytes = [vec![b'x'; 100], vec![b'y'; 8192]].concat();
        assert_eq!(tail(&bytes), "y".repeat(8192));
        assert_eq!(tail(b"  diagnostic \n"), "diagnostic");
        assert_eq!(tail(b"\xff"), "\u{fffd}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subprocess_success_captures_stdout_and_stderr() {
        let mut command = Command::new("sh");
        captured(&mut command).args(["-c", "printf 'score'; printf ' warning ' >&2"]);
        let output = run(command, "test metric").await.unwrap();
        assert_eq!(output.stdout, b"score");
        assert_eq!(diagnostics(&output), "stderr: warning; stdout: score");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subprocess_failure_is_not_a_score() {
        let mut command = Command::new("sh");
        captured(&mut command).args(["-c", "echo actionable-error >&2; exit 7"]);
        let error = run(command, "test metric").await.unwrap_err();
        assert!(error.contains("actionable-error"));
        assert!(error.contains('7'));
        assert!(run(
            Command::new("sav1n-nonexistent-metric-test"),
            "missing metric"
        )
        .await
        .unwrap_err()
        .contains("PATH"));
    }

    // Each scenario scopes its mock environment to this task. No process-wide
    // environment is changed, so these tests can run alongside real subprocesses.
    #[cfg(unix)]
    #[tokio::test]
    async fn mock_backends_cover_preparation_and_evaluation() {
        use std::os::unix::fs::PermissionsExt;

        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let root = std::env::temp_dir().join(format!("sav1n-metric-mocks-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let _cleanup = Cleanup(root.clone());
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let install = |name: &str, script: &str| {
            let path = bin.join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        install(
            "ffprobe",
            r##"#!/bin/sh
for arg do last=$arg; done
case "$MOCK_SCENARIO" in
  probe_failure) printf 'probe failed' >&2; exit 3 ;;
  probe_stderr) printf 'decode warning' >&2; exit 0 ;;
  probe_bad_json) printf '{'; exit 0 ;;
esac
width=64 height=48 frames=3 rate=24/1 primaries=bt709 matrix=bt709
case "$MOCK_SCENARIO" in reference_color_*) matrix=ictcp ;; esac
case "$MOCK_SCENARIO" in
  smoke_*)
    width=128; height=128; frames=8; rate=24000/1001
    case "$last" in *short.mkv) frames=7 ;; esac ;;
esac
case "$MOCK_SCENARIO:$last" in
  dimension_mismatch:*trial*) width=32 ;;
  frame_mismatch:*trial*) frames=2 ;;
  color_mismatch:*trial*) primaries=bt2020 ;;
esac
printf '{"streams":[{"width":%s,"height":%s,"nb_read_frames":"%s","nb_read_packets":"%s","avg_frame_rate":"%s","color_primaries":"%s","color_transfer":"bt709","color_space":"%s","color_range":"tv"}]}' "$width" "$height" "$frames" "$frames" "$rate" "$primaries" "$matrix"
"##,
        );
        install(
            "ffmpeg",
            r##"#!/bin/sh
first_input= prev= last=
for arg do
  if [ "$prev" = -i ] && [ -z "$first_input" ]; then first_input=$arg; fi
  prev=$arg; last=$arg
done
case "$MOCK_SCENARIO:$last" in
  vmaf_failure:-) printf 'vmaf failed' >&2; exit 6 ;;
  vmaf_invalid:-) printf 'VMAF score: NaN\n' >&2; exit 0 ;;
esac
if [ "$last" = - ]; then
  score=94.5
  case "$first_input" in *degraded.mkv) score=50 ;; esac
  printf '[libvmaf] VMAF score: %s\n' "$score" >&2
else
  printf 'generated %s' "$first_input" > "$last"
fi
"##,
        );
        let ffvship_mock = r##"#!/bin/sh
while [ "$#" -gt 0 ]; do
  case "$1" in
    --source) source=$2; shift 2 ;;
    --encoded) encoded=$2; shift 2 ;;
    --metric) metric=$2; shift 2 ;;
    --gpu-id) gpu=$2; shift 2 ;;
    --displayModel) display=$2; shift 2 ;;
    --json) json=$2; shift 2 ;;
    *) shift ;;
  esac
done
printf 'Metric Processing Progress (Frames)\n'
case "$MOCK_SCENARIO" in
  vship_failure) printf 'Vulkan device lost' >&2; exit 1 ;;
  vship_missing_result) exit 0 ;;
  vship_bad_result) printf '[[nan], [1], [2]]' > "$json"; exit 0 ;;
  vship_truncated) printf '[[1], [2]]' > "$json"; exit 0 ;;
  vship_gpu) [ "$gpu" = 2 ] || { printf 'wrong gpu %s' "$gpu" >&2; exit 2; } ;;
  vship_cuda) [ "${0##*/}" = FFVship-cuda ] || { printf 'wrong executable %s' "$0" >&2; exit 2; } ;;
  vship_hip) [ "${0##*/}" = FFVship-hip ] || { printf 'wrong executable %s' "$0" >&2; exit 2; } ;;
  # FFMS2 reads x265's raw HEVC directly; no remux is needed.
  vship_hevc) [ "$encoded" = trial.hevc ] || { printf 'raw HEVC was not passed through' >&2; exit 2; } ;;
esac
[ "$source" = ref.mkv ] || [ "${source##*/}" = ref.mkv ] || { printf 'wrong source' >&2; exit 2; }
[ -n "$gpu" ] || { printf 'missing gpu' >&2; exit 2; }
frames=3
case "$MOCK_SCENARIO" in smoke_*) frames=8 ;; esac
base=2
case "$encoded" in *degraded.mkv) base=5 ;; esac
case "$metric" in
  CVVDP)
    [ "$display" = standard_fhd ] || { printf 'wrong display' >&2; exit 2; }
    # Cumulative scores; only the last is the clip score.
    out= i=0
    while [ "$i" -lt "$frames" ]; do out="$out[$((10 - base - frames + i + 1))], "; i=$((i + 1)); done ;;
  Butteraugli)
    [ -z "$display" ] || { printf 'unexpected display' >&2; exit 2; }
    out= i=1
    while [ "$i" -le "$frames" ]; do out="$out[0.1, 0.2, $((base + i - 2))], "; i=$((i + 1)); done ;;
  SSIMULACRA2)
    out= i=1
    while [ "$i" -le "$frames" ]; do out="$out[$((100 - 10 * base + i - 2))], "; i=$((i + 1)); done ;;
  *) printf 'unknown metric %s' "$metric" >&2; exit 2 ;;
esac
printf '[%s]' "${out%, }" > "$json"
"##;
        for name in ["FFVship", "FFVship-cuda", "FFVship-hip"] {
            install(name, ffvship_mock);
        }
        let bin_no_vship = root.join("bin_no_vship");
        std::fs::create_dir(&bin_no_vship).unwrap();
        std::fs::copy(bin.join("ffprobe"), bin_no_vship.join("ffprobe")).unwrap();
        let scenarios = [
            ("probe_failure", MetricKind::Ssimulacra2),
            ("probe_stderr", MetricKind::Butteraugli),
            ("probe_bad_json", MetricKind::Cvvdp),
            ("reference_color_unsupported", MetricKind::Butteraugli),
            ("reference_color_ignored_by_vmaf", MetricKind::Vmaf),
            ("vmaf_success", MetricKind::Vmaf),
            ("vmaf_failure", MetricKind::Vmaf),
            ("vmaf_invalid", MetricKind::Vmaf),
            ("dimension_mismatch", MetricKind::Ssimulacra2),
            ("frame_mismatch", MetricKind::Cvvdp),
            ("color_mismatch", MetricKind::Butteraugli),
            ("evaluate_workdir_error", MetricKind::Ssimulacra2),
            ("stale_result_remove_error", MetricKind::Ssimulacra2),
            ("cvvdp_success", MetricKind::Cvvdp),
            ("butter_success", MetricKind::Butteraugli),
            ("ssimulacra2_success", MetricKind::Ssimulacra2),
            ("vship_gpu", MetricKind::Ssimulacra2),
            ("vship_cuda", MetricKind::Ssimulacra2),
            ("vship_hip", MetricKind::Ssimulacra2),
            ("vship_cuda_missing", MetricKind::Ssimulacra2),
            ("vship_hip_missing", MetricKind::Ssimulacra2),
            ("vship_hevc", MetricKind::Ssimulacra2),
            ("vship_failure", MetricKind::Cvvdp),
            ("vship_missing_result", MetricKind::Butteraugli),
            ("vship_bad_result", MetricKind::Ssimulacra2),
            ("vship_truncated", MetricKind::Ssimulacra2),
        ];
        for (scenario, kind) in scenarios {
            let work = root.join(scenario);
            std::fs::create_dir(&work).unwrap();
            let env_bin = match scenario {
                "vship_cuda_missing" | "vship_hip_missing" => bin_no_vship.clone(),
                _ => bin.clone(),
            };
            TEST_METRIC_ENV
                .scope((env_bin, scenario.into()), async {
                    mock_metric_scenario(scenario, kind, &work).await;
                })
                .await;
        }
        // Exercise the smoke-test orchestration with fakes; these runs do not
        // validate metric quality. The ignored real-tool tests below do.
        for kind in ALL_KINDS {
            TEST_METRIC_ENV
                .scope((bin.clone(), format!("smoke_{}", kind.name())), async {
                    real_metric_smoke(kind).await;
                })
                .await;
        }
    }

    #[cfg(unix)]
    async fn mock_metric_scenario(scenario: &str, kind: MetricKind, work: &Path) {
        let mut c = config(kind);
        match scenario {
            "vship_gpu" => c.gpu = 2,
            "vship_cuda" | "vship_cuda_missing" => c.backend = VshipBackend::Cuda,
            "vship_hip" | "vship_hip_missing" => c.backend = VshipBackend::Hip,
            _ => (),
        }
        let prepared = c.prepare_reference("ref.mkv", 3).await;
        let expected_prepare_error = match scenario {
            "probe_failure" => Some("probe failed"),
            "probe_stderr" => Some("could not cleanly read"),
            "probe_bad_json" => Some("ffprobe JSON"),
            "reference_color_unsupported" => Some("matrix \"ictcp\""),
            _ => None,
        };
        if let Some(message) = expected_prepare_error {
            let error = prepared.unwrap_err();
            assert!(error.contains(message), "{scenario}: {error}");
            return;
        }
        let prepared = prepared.unwrap();
        let eval_work = work.join("evaluation");
        match scenario {
            "evaluate_workdir_error" => std::fs::write(&eval_work, b"file").unwrap(),
            "stale_result_remove_error" => {
                std::fs::create_dir_all(eval_work.join("vship.json")).unwrap()
            }
            "ssimulacra2_success" | "vship_missing_result" => {
                std::fs::create_dir_all(&eval_work).unwrap();
                std::fs::write(eval_work.join("vship.json"), b"[[0], [0], [0]]").unwrap();
            }
            _ => (),
        }
        let trial = match scenario {
            "vship_hevc" => "trial.hevc",
            _ => "trial.mkv",
        };
        let result = c.evaluate(&prepared, trial, &eval_work).await;
        let expected_error = match scenario {
            "vmaf_failure" => Some("vmaf failed"),
            "vmaf_invalid" => Some("non-finite score"),
            "dimension_mismatch" => Some("dimension mismatch"),
            "frame_mismatch" => Some("frame count mismatch"),
            "color_mismatch" => Some("primaries: \"bt2020\""),
            "evaluate_workdir_error" => Some("create metric work directory"),
            "stale_result_remove_error" => Some("remove stale FFVship result"),
            "vship_failure" => Some("Vulkan device lost"),
            "vship_cuda_missing" => Some("FFVship-cuda (install the CUDA build of Vship)"),
            "vship_hip_missing" => Some("FFVship-hip (install the HIP build of Vship)"),
            "vship_missing_result" => Some("FFVship did not produce readable"),
            "vship_bad_result" => Some("invalid FFVship"),
            "vship_truncated" => Some("scored 2 frames, expected 3"),
            _ => None,
        };
        if let Some(message) = expected_error {
            let error = result.unwrap_err();
            assert!(error.contains(message), "{scenario}: {error}");
        } else {
            let expected = match scenario {
                "vmaf_success" | "reference_color_ignored_by_vmaf" => 94.5,
                // Cumulative 6, 7, 8: the last frame is the clip score.
                "cvvdp_success" => 8.0,
                // Per-frame INF-norm distances 1, 2 and 3.
                "butter_success" => 2.0,
                // Per-frame scores 79, 80 and 81; a stale result is ignored.
                "ssimulacra2_success" | "vship_gpu" | "vship_cuda" | "vship_hip" | "vship_hevc" => {
                    80.0
                }
                _ => panic!("unknown scenario: {scenario}"),
            };
            assert_eq!(result.unwrap(), expected, "{scenario}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn device_check_lists_the_selected_backend_gpus() {
        use std::os::unix::fs::PermissionsExt;

        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let bin = std::env::temp_dir().join(format!("sav1n-device-check-{}", std::process::id()));
        std::fs::create_dir(&bin).unwrap();
        let _cleanup = Cleanup(bin.clone());
        let mock = r#"#!/bin/sh
[ "$*" = --list-gpu ] || { printf 'unexpected arguments %s' "$*" >&2; exit 2; }
case "$MOCK_SCENARIO" in
  # What FFVship-cuda reports when the driver predates its CUDA runtime.
  no_driver) printf 'VshipException\nDeviceCountError: Vship was unable to verify the number of GPU\n' >&2; exit 1 ;;
  two) printf 'GPU 0: First\nGPU 1: Second\n' ;;
esac
"#;
        // FFVship-hip is deliberately not installed.
        for name in ["FFVship", "FFVship-cuda"] {
            let path = bin.join(name);
            std::fs::write(&path, mock).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let check = |kind: MetricKind, backend: VshipBackend, gpu: u32, scenario: &str| {
            let mut c = config(kind);
            c.backend = backend;
            c.gpu = gpu;
            TEST_METRIC_ENV.scope((bin.clone(), scenario.into()), async move {
                c.check_device().await
            })
        };

        // VMAF does not use Vship, so no executable is needed.
        check(MetricKind::Vmaf, VshipBackend::Hip, 7, "none")
            .await
            .unwrap();
        check(MetricKind::Cvvdp, VshipBackend::Cuda, 1, "two")
            .await
            .unwrap();
        check(MetricKind::Ssimulacra2, VshipBackend::Vulkan, 0, "two")
            .await
            .unwrap();

        let error = check(MetricKind::Cvvdp, VshipBackend::Cuda, 2, "two")
            .await
            .unwrap_err();
        assert!(
            error.contains("--metric-gpu 2 is out of range") && error.contains("found 2 GPU(s)"),
            "{error}"
        );
        let error = check(MetricKind::Butteraugli, VshipBackend::Vulkan, 0, "empty")
            .await
            .unwrap_err();
        assert!(error.contains("found 0 GPU(s)"), "{error}");
        let error = check(MetricKind::Cvvdp, VshipBackend::Cuda, 0, "no_driver")
            .await
            .unwrap_err();
        assert!(
            error.contains("FFVship-cuda --list-gpu")
                && error.contains("DeviceCountError")
                && error.contains("--gpus all")
                && error.contains("driver supports the GPU and is compatible with Vship"),
            "{error}"
        );
        let error = check(MetricKind::Ssimulacra2, VshipBackend::Hip, 0, "two")
            .await
            .unwrap_err();
        assert!(
            error.contains("start FFVship-hip --list-gpu") && error.contains("/dev/kfd"),
            "{error}"
        );
    }

    fn smoke_dir(name: &str) -> std::path::PathBuf {
        let variant = TEST_METRIC_ENV
            .try_with(|(_, scenario)| scenario.clone())
            .unwrap_or_else(|_| "real".into());
        std::env::temp_dir().join(format!("sav1n-{name}-{}-{variant}", std::process::id()))
    }

    /// Run e.g. `cargo test real_ssimulacra2_smoke -- --ignored --nocapture`.
    async fn real_metric_smoke(kind: MetricKind) {
        let dir = smoke_dir(&format!("metric-smoke-{}", kind.name()));
        tokio::fs::create_dir(&dir).await.unwrap();
        let reference = dir.join("ref.mkv");
        let degraded = dir.join("degraded.mkv");
        let short = dir.join("short.mkv");
        // 128x128 exceeds VMAF's minimum and leaves SSIMULACRA2 several scales;
        // 8 frames exercise CVVDP's temporal behavior.
        for (path, frames, filter) in [
            (&reference, "8", "testsrc2=size=128x128:rate=24000/1001"),
            (
                &degraded,
                "8",
                "testsrc2=size=128x128:rate=24000/1001,boxblur=5:2",
            ),
            (&short, "7", "testsrc2=size=128x128:rate=24000/1001"),
        ] {
            let mut command = Command::new("ffmpeg");
            captured(&mut command)
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    filter,
                    "-frames:v",
                    frames,
                    "-pix_fmt",
                    "yuv420p",
                    "-c:v",
                    "ffv1",
                    "-threads",
                    "1",
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-colorspace",
                    "bt709",
                    "-color_range",
                    "tv",
                ])
                .arg(path);
            run(command, "generate metric smoke fixture").await.unwrap();
        }
        let reference = reference.to_str().unwrap();
        let degraded = degraded.to_str().unwrap();
        let short = short.to_str().unwrap();
        let same_dir = dir.join("identical");
        let degraded_dir = dir.join("degraded");
        let short_dir = dir.join("short");
        let c = config(kind);
        let prepared = c.prepare_reference(reference, 8).await;
        let (identical, different, mismatch) = match &prepared {
            Ok(prepared) => tokio::join!(
                c.evaluate(prepared, reference, &same_dir),
                c.evaluate(prepared, degraded, &degraded_dir),
                c.evaluate(prepared, short, &short_dir),
            ),
            Err(e) => (Err(e.clone()), Err(e.clone()), Err(e.clone())),
        };
        tokio::fs::remove_dir_all(&dir).await.unwrap();
        let identical = identical.expect("score identical frames");
        let different = different.expect("score degraded frames");
        assert!(identical.is_finite() && different.is_finite());
        assert!(
            kind.search_score(identical) > kind.search_score(different),
            "{} identical={identical}, degraded={different}",
            kind.name()
        );
        assert!(mismatch.unwrap_err().contains("frame count mismatch"));
    }

    #[tokio::test]
    #[ignore = "requires FFmpeg libvmaf and the fixed VMAF model path"]
    async fn real_vmaf_smoke() {
        real_metric_smoke(MetricKind::Vmaf).await;
    }

    #[tokio::test]
    #[ignore = "requires FFVship (Vship), a Vulkan-capable GPU, FFmpeg and ffprobe"]
    async fn real_cvvdp_smoke() {
        real_metric_smoke(MetricKind::Cvvdp).await;
    }

    #[tokio::test]
    #[ignore = "requires FFVship (Vship), a Vulkan-capable GPU, FFmpeg and ffprobe"]
    async fn real_butteraugli_smoke() {
        real_metric_smoke(MetricKind::Butteraugli).await;
    }

    #[tokio::test]
    #[ignore = "requires FFVship (Vship), a Vulkan-capable GPU, FFmpeg and ffprobe"]
    async fn real_ssimulacra2_smoke() {
        real_metric_smoke(MetricKind::Ssimulacra2).await;
    }
}
