# Command-line reference

```text
sav1n -i <INPUT>... -v <SCRIPT> [OPTIONS]
```

Run `sav1n --help` for the built-in help. Input arguments can be file paths or glob patterns; quote a pattern to let Sav1n expand it. A path or pattern with no matches is silently omitted; if none match, Sav1n reports `Encoding 0 files` and exits successfully. The script receives `file` and `tmp_folder` arguments through `vspipe` and must set an output clip. Each input produces a file with its extension replaced by `.new.mkv` in the current working directory. Inputs from different directories with the same basename therefore share an output name; encode them separately in different working directories. Move or back up an existing output before running: muxing can overwrite it, and a failed mux can remove the output path.

| Option | Values and default | Description |
| --- | --- | --- |
| `-i`, `--input` | One or more paths or glob patterns; required | Input files. |
| `-v`, `--vpy` | Path; required | VapourSynth script. |
| `-e`, `--encoders` | Integer at least 2; default `12` | Concurrency permits: a scene uses two during search and one for the final encode; audio uses one. This does not cap all child processes or CPU threads. |
| `--metric` | `vmaf` (default), `cvvdp`, `butteraugli`, `ssimulacra2` | Metric used for per-scene quality search. |
| `-t`, `--target` | Finite number; default `95` for VMAF; required for other metrics | Target in native metric units. `--vmaf_target` is an alias. |
| `--tolerance` | Finite nonnegative number; default `0.5` for VMAF and SSIMULACRA2, `0.05` for CVVDP and Butteraugli | Acceptable distance from the target. `0` resolves the CQ bracket within the evaluation budget. |
| `--cvvdp-display` | Default `standard_fhd` | CVVDP display model. Examples include `standard_4k`, `standard_fhd`, `standard_hdr_pq`, `standard_hdr_hlg`, `standard_hdr_dark`, and `standard_hdr_linear_zoom`. |
| `--metric-backend` | `vulkan` (default), `cuda`, `hip` | Vship backend for CVVDP, Butteraugli, and SSIMULACRA2. CUDA requires an NVIDIA GPU; HIP requires an AMD GPU; Vulkan supports NVIDIA, AMD, and Intel GPUs with a suitable driver. |
| `--metric-gpu` | Nonnegative GPU index; default `0` | Device index within the selected Vship backend. `--cvvdp-device` is an alias; `cpu` is not accepted. |
| `-c`, `--cpu_used` | Nonnegative integer; default `0` | Final encoder speed. |
| `--trial-cpu-used` | Nonnegative integer; default `3` | Trial encoder speed. `--vmaf_cpu_used` is an alias. |
| `-o`, `--codec` | `vpx` (default), `av1`, `x265` | Video codec: VP9, AV1, or HEVC. |
| `-h`, `--help` | | Print help. |
| `-V`, `--version` | | Print version. |

## Y4M input from the script

Sav1n's Y4M header parser accepts `C410`, `C411`, `C420`, `C420p10`, `C422`, `C440`, and `C444`. If the colorspace tag is omitted, its frame sizing defaults to `C420p10`; unsupported tags are rejected. Each frame must start with exactly `FRAME` followed by a newline, without per-frame tags. Parser acceptance alone does not guarantee that the downstream FFmpeg and selected encoder support a format.

## Encoder speeds

Sav1n requests 10-bit output for all three codecs; x265 produces 10-bit HEVC. For VP9 and AV1, the speed values are passed to `vpxenc` or `aomenc` as `--cpu-used`; supported values depend on the encoder. For x265, both speed options select a preset:

| Value | x265 preset |
| --- | --- |
| 0 | `veryslow` |
| 1 | `slower` |
| 2 | `slow` |
| 3 | `medium` |
| 4 | `fast` |
| 5 | `faster` |
| 6 | `veryfast` |
| 7 | `superfast` |
| 8 | `ultrafast` |
| 9 and above | `ultrafast` |

## Requirements

The Docker image provides Sav1n and its external tools. A local installation needs `nice`, `ffprobe`, `ffmpeg`, `mkvmerge`, `aomenc`, `vspipe`, and the selected encoder (`vpxenc`, `aomenc`, or `x265`) on `PATH`, as well as the plugins used by the VapourSynth script. FFmpeg must support FFV1 and Opus. VMAF requires FFmpeg's `libvmaf` and `/usr/local/share/model/vmaf_v0.6.1.json`. CVVDP, Butteraugli, and SSIMULACRA2 require Vship: `FFVship` for Vulkan, `FFVship-cuda` for CUDA, or `FFVship-hip` for HIP, together with the matching GPU driver and runtime; see [GPU setup](../how-to/configure-encoding.md#use-gpu-metrics).

Sav1n creates numbered temporary folders at fixed paths such as `/tmp/0` (it does not use `TMPDIR`) and needs space for lossless scenes, trial encodes, and metric artifacts. Existing folders with those names, including folders from another concurrent Sav1n process or a prior interrupted run, prevent creation. The processed reference and final scene have separate encoding passes. See [the pipeline](../explanation/pipeline.md) for details.
