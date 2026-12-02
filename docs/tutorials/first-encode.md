# Encode your first video

In this tutorial, you'll use Docker to encode the short sample from this repository. Sav1n will run the included VapourSynth script, use VMAF to choose quality per scene, and produce a new Matroska file. You don't need a GPU for this tutorial, but the image requires an x86-64-v3 CPU (including AVX2).

## 1. Prepare the example files

With Docker running, open a terminal in the repository checkout. Copy the example files to a new directory so the encode won't replace any previous output in the checkout:

```bash
mkdir first-encode
cp test.mkv test.vpy first-encode/
cd first-encode
```

`test.vpy` reads the input filename that Sav1n passes to VapourSynth. It converts the sample to 10-bit YUV 4:2:0 so the VMAF reference has the same pixel format as the encoded video.

## 2. Run the encode

```bash
docker run --rm --user "$(id -u):$(id -g)" -v "$(pwd):/video" \
  cogman/sav1n:latest -i test.mkv -v test.vpy
```

Docker mounts the example directory as `/video`. The command uses your host UID and GID so Sav1n can write there. With no quality or codec options, Sav1n uses VP9 and targets 95 VMAF.

## 3. Check the result

During the encode, look for lines showing the trial scores and the chosen CQ for each scene. When muxing starts, Sav1n prints `Writing test.new.mkv`. After the command completes, open `test.new.mkv` in a player that supports VP9 to see the result. The original `test.mkv` is unchanged.

Next, learn how to [encode with your own settings](../how-to/configure-encoding.md) or [interpret the quality search output](../explanation/quality-metrics.md).
