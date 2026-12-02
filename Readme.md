[![codecov](https://codecov.io/gh/cogman/sav1n/branch/main/graph/badge.svg?token=GGPZGZQPO3)](https://codecov.io/gh/cogman/sav1n)
![rust build](https://github.com/cogman/sav1n/actions/workflows/rust.yml/badge.svg)
![docker build](https://github.com/cogman/sav1n/actions/workflows/docker-image.yml/badge.svg)

# Sav1n

A progressive Vapoursynth encoding system.

Sav1n attempts to do a single Vapoursynth pass over encoded media. This allows for aggressively slow vapoursynth actions.
You can use QTGMC or KNLMeans while keeping your encoder CPU hot.

Sav1n applies scene detection and perceptual quality estimation to give automatic per-scene quality adjustments. Choose VMAF (the default), ColorVideoVDP (CVVDP), Butteraugli, or SSIMULACRA2 as the quality target.

## Usage

The easiest way to start using sav1n is through docker:

```bash
docker run -v `pwd`:/video -it --rm cogman/sav1n:latest -i test.mkv -v test.vpy
```

The image runs as an unprivileged user, so files written to `/video` are owned by that user instead of root.
The UID and GID default to `1000`. To match a different host user, override them at runtime:

```bash
docker run --user $(id -u):$(id -g) -v `pwd`:/video -it --rm cogman/sav1n:latest -i test.mkv -v test.vpy
```

or when building the image:

```bash
docker build --build-arg UID=$(id -u) --build-arg GID=$(id -g) -t sav1n .
```

Sending `SIGINT` (Ctrl-C) or `SIGTERM` stops all child encoders, gives them a short grace period, and removes temporary folders before exiting.

## Quality metrics

VMAF runs on the CPU through FFmpeg's `libvmaf`. CVVDP, Butteraugli and SSIMULACRA2 run on the GPU through [Vship](https://codeberg.org/Line-fr/Vship)'s `FFVship` command-line tool. The Docker image includes the Vulkan build of Vship, which works with NVIDIA, AMD and Intel GPUs. Outside Docker, install FFmpeg/ffprobe (with `libvmaf` for VMAF) and, for the GPU metrics, Vship with `FFVship` on `PATH`. The VMAF model is expected at `/usr/local/share/model/vmaf_v0.6.1.json`.

The GPU metrics need a GPU visible inside the container:

```bash
# NVIDIA (requires the NVIDIA Container Toolkit; the image requests the
# "graphics" driver capability, which provides the Vulkan driver).
docker run --gpus all -v `pwd`:/video -it --rm cogman/sav1n:latest \
  -i test.mkv -v test.vpy --metric ssimulacra2 --target 80

# AMD or Intel (Mesa Vulkan drivers are included in the image).
# If /dev/dri/renderD* is not world-accessible on the host, also pass
# --group-add with the host's render group ID.
docker run --device /dev/dri -v `pwd`:/video -it --rm cogman/sav1n:latest \
  -i test.mkv -v test.vpy --metric ssimulacra2 --target 80
```

Use `FFVship --list-gpu` to list device indices.

```bash
# Existing VMAF behavior: default target 95, tolerance 0.5 VMAF points.
sav1n -i input.mkv -v script.vpy --metric vmaf --target 95

# CVVDP target in JOD; higher is better.
sav1n -i input.mkv -v script.vpy --metric cvvdp --target 8 \
  --cvvdp-display standard_fhd --metric-gpu 0

# Mean per-frame Butteraugli (max-norm) distance; lower is better.
sav1n -i input.mkv -v script.vpy --metric butteraugli --target 5

# Mean per-frame SSIMULACRA2 score (up to 100); higher is better.
sav1n -i input.mkv -v script.vpy --metric ssimulacra2 --target 80
```

These targets are examples, **not equivalent quality levels**. CVVDP, Butteraugli and SSIMULACRA2 require an explicit `--target`. The search chooses the highest CQ/CRF that meets the selected metric's threshold; if no tested value qualifies, it falls back to the minimum CQ. Search convergence alone does not guarantee the target was met.

- `--tolerance` is in native metric units: defaults are `0.5` for VMAF and SSIMULACRA2, and `0.05` for CVVDP and Butteraugli. Use `0` to fully resolve the CQ bracket within the evaluation budget.
- `--trial-cpu-used` controls the trial **encoder's speed**, not metric CPU usage. It defaults to `3` and applies to every trial, including the two initial probes. `--cpu_used` controls final encoding speed.
- Existing `-t`, `--vmaf_target`, and `--vmaf_cpu_used` remain supported. The long VMAF-specific names are aliases for the generic settings.
- `--metric-gpu` selects the Vship GPU index (default `0`). `--cvvdp-device` is accepted as an alias, but `cpu` is no longer valid: pass a Vulkan device index. Without a supported GPU, Mesa's llvmpipe software device (also listed by `FFVship --list-gpu`) works on the CPU, but slowly.
- CVVDP is temporal. Its score covers the whole scene, and it uses the reference frame rate. It defaults to the `standard_fhd` display model. Viewing conditions affect its predictions, so choose a matching model (`standard_4k`, `standard_fhd`, `standard_hdr_pq`, `standard_hdr_hlg`, `standard_hdr_dark`, `standard_hdr_linear_zoom`), especially for HDR.
- Butteraugli scores every frame pair and takes the arithmetic mean of the per-frame max-norm distances. It is a spatial image metric, not a temporal one. Vship's results and its default 203-nit intensity target differ from the libjxl `butteraugli_main` tool used previously: on the same encodes, Vship reported roughly 1.4–1.7× the old distances, so re-check Butteraugli targets tuned for the old backend. Very small distances such as 1.5 may be unreachable at any CQ, in which case the search falls back to the minimum CQ.
- SSIMULACRA2 scores every frame pair and takes the arithmetic mean.
- Vship converts YUV to RGB itself, based on the color tags. The encoders are not given the reference's color tags, and the VapourSynth Y4M-to-FFV1 path usually drops all but the range, so Vship typically uses its defaults for untagged video on both sides: BT.709 (matrix, primaries and transfer) above 650 lines, and BT.470BG at or below 650 lines (BT.601 matrix, PAL primaries and a 2.8 gamma). Limited range is assumed unless tagged. If the reference and a trial would be converted differently (for example an HDR, BT.2020 or full-range tagged reference against an untagged trial), or carry tags Vship cannot convert, sav1n stops with an error instead of scoring them. Make sure the processed output matches these defaults.

All metrics compare trial encodes against the **VapourSynth-processed reference scene**. Trial output and backend artifacts use isolated temporary workspaces, which require additional disk space. The final scene is encoded again at the selected CQ and final speed; its quality is not separately measured.
