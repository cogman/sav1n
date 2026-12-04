# Configure an encode

For a first complete example, follow [Encode your first video](../tutorials/first-encode.md). This guide assumes you have an input file and a VapourSynth script that reads the `file` argument supplied by Sav1n and sets an output clip. Sav1n also passes a `tmp_folder` argument to the script. The repository's [`test.vpy`](../../test.vpy) is a simple example; it converts the reference to 10-bit YUV 4:2:0 to match the encoded video for VMAF.

## Run with Docker

The image is built for x86-64-v3 CPUs (including AVX2). Mount a directory containing the input and script, and run from that directory:

```bash
docker run --rm -v "$(pwd):/video" -it cogman/sav1n:latest \
  -i input.mkv -v script.vpy
```

The image runs as an unprivileged user with UID and GID `1000` by default. Make the mounted directory writable by that user, or match your host user at runtime:

```bash
docker run --rm --user "$(id -u):$(id -g)" -v "$(pwd):/video" -it \
  cogman/sav1n:latest -i input.mkv -v script.vpy
```

Alternatively, set the IDs when building the image:

```bash
docker build --build-arg UID="$(id -u)" --build-arg GID="$(id -g)" -t sav1n .
```

Use `sav1n` as the image name in the run commands when using that local build.

The output is named after the input with the extension replaced by `.new.mkv` and is written to the working directory (`/video` in the container). Check for an existing output with that name before running. Sending SIGINT (Ctrl-C) or SIGTERM stops child encoders, gives them a short grace period, and removes temporary folders before exiting.

## Select a codec and tune the search

```bash
sav1n -i input.mkv -v script.vpy -o av1 --metric vmaf --target 95
```

Replace `sav1n` with the Docker invocation above to run inside the image. Choose `vpx` (VP9), `av1`, or `x265` with `--codec`. Control the concurrency budget with `--encoders`, final encoding speed with `--cpu_used`, and trial encoding speed with `--trial-cpu-used`. The latter controls the encoder, not metric CPU usage, and applies to both initial probes as well as later trials. See the [CLI reference](../reference/cli.md) for defaults and aliases.

The target and tolerance are in the chosen metric's native units. The search aims for the highest CQ/CRF meeting the target; convergence does not by itself mean the target was met. Check the `target met` field in the scene output. Set `--tolerance 0` to resolve the CQ bracket within the evaluation budget. See [quality metrics and the search](../explanation/quality-metrics.md) for interpretation and limitations.

## Use GPU metrics

CVVDP, Butteraugli, and SSIMULACRA2 require an explicit target and use Vship. Select the backend with `--metric-backend`:

| Backend | GPU support | FFVship executable |
| --- | --- | --- |
| `vulkan` (default) | NVIDIA, AMD, or Intel with a Vulkan driver | `FFVship` |
| `cuda` | NVIDIA | `FFVship-cuda` |
| `hip` | AMD | `FFVship-hip` |

The Docker image includes all three backends—CUDA built with CUDA 12.9 for every NVIDIA architecture from Maxwell (compute capability 5.0) through Blackwell, and HIP for all AMD architectures targeted by Vship 5.1.2—as well as the ROCm runtime and Mesa Vulkan drivers. The CUDA runtime is linked into Vship, so CUDA needs an NVIDIA driver of version 525.60.13 or newer that also supports the GPU; newer GPUs may require newer drivers. Older NVIDIA drivers can use the default Vulkan backend. GPU hardware is not needed to build the image.

For NVIDIA CUDA or Vulkan, install the NVIDIA Container Toolkit and use `--gpus all`. The image requests both the `compute` capability for CUDA and the `graphics` capability that injects NVIDIA's Vulkan ICD:

```bash
# NVIDIA with CUDA
docker run --rm --gpus all -v "$(pwd):/video" -it cogman/sav1n:latest \
  -i input.mkv -v script.vpy --metric ssimulacra2 --target 80 \
  --metric-backend cuda

# The same NVIDIA GPU with Vulkan (the default backend)
docker run --rm --gpus all -v "$(pwd):/video" -it cogman/sav1n:latest \
  -i input.mkv -v script.vpy --metric ssimulacra2 --target 80
```

For AMD or Intel Vulkan, expose `/dev/dri`:

```bash
docker run --rm --device /dev/dri -v "$(pwd):/video" -it cogman/sav1n:latest \
  -i input.mkv -v script.vpy --metric ssimulacra2 --target 80
```

AMD HIP additionally requires `/dev/kfd`:

```bash
docker run --rm --device /dev/dri --device /dev/kfd \
  -v "$(pwd):/video" -it cogman/sav1n:latest \
  -i input.mkv -v script.vpy --metric ssimulacra2 --target 80 \
  --metric-backend hip
```

If the GPU device nodes are not world-accessible, also pass `--group-add` with the host `render` group ID and, for AMD HIP, the `video` group ID. To list device indices, override the image entrypoint and use the same GPU access options as the encode:

```bash
# Vulkan; substitute --gpus all for --device /dev/dri on NVIDIA
docker run --rm --device /dev/dri --entrypoint FFVship cogman/sav1n:latest --list-gpu

# NVIDIA CUDA
docker run --rm --gpus all --entrypoint FFVship-cuda cogman/sav1n:latest --list-gpu

# AMD HIP
docker run --rm --device /dev/dri --device /dev/kfd \
  --entrypoint FFVship-hip cogman/sav1n:latest --list-gpu
```

Select a device with `--metric-gpu`; indices are specific to the selected backend. Mesa's llvmpipe software device, if available, appears in the Vulkan list and runs on the CPU, but slowly. Before encoding, Sav1n runs the selected executable's `--list-gpu` and stops if it fails or lists no GPU at the `--metric-gpu` index. This catches enumeration failures at startup, but does not guarantee that the selected GPU can run the metric.

Examples using a locally installed Sav1n:

```bash
sav1n -i input.mkv -v script.vpy --metric cvvdp --target 8 \
  --cvvdp-display standard_fhd --metric-gpu 0
sav1n -i input.mkv -v script.vpy --metric butteraugli --target 5 \
  --metric-backend cuda
sav1n -i input.mkv -v script.vpy --metric ssimulacra2 --target 80 \
  --metric-backend hip
```

These targets are examples, **not equivalent quality levels**. Choose a CVVDP display model matching the viewing conditions, particularly for HDR. Vship can reject incompatible reference and trial color tags; see [quality metrics and the search](../explanation/quality-metrics.md) before changing targets or working with HDR or full-range content.

## Run outside Docker

Build Sav1n with `cargo build --release` and run `target/release/sav1n`. Install the external programs listed in the [requirements reference](../reference/cli.md#requirements), along with any plugins required by your VapourSynth script. VMAF needs FFmpeg built with `libvmaf` and the model at `/usr/local/share/model/vmaf_v0.6.1.json`. For GPU metrics, install the executable for the selected backend on `PATH`, its `libvship.so`, and the matching GPU runtime. The backend-specific executable names match the table above.
