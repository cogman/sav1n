# Quality metrics and the search

Sav1n compares trial encodes to the **VapourSynth-processed reference scene**, not the original input. Each scene's reference is probed once. Each trial and its metric artifacts share an isolated temporary workspace, so quality search needs additional disk space.

## How the search uses a target

Sav1n searches integer CQ/CRF values, aiming for the highest value that meets the selected quality threshold. Its fixed search range is 10–60 for VP9 and AV1 and 10–51 for x265; it cannot select a value below 10 even if the target needs it. The Brent-style bracket search assumes quality does not improve as CQ/CRF rises and reports scores in native units. If no tested value qualifies, it selects the search minimum, 10.

Each scene starts with two parallel probes, normally at 20 and 40. Once at least ten previous scene choices are available, the initial probes may instead be chosen from those results. Since scenes run concurrently, the available results can depend on completion order. The search can then make up to ten additional evaluations, including any boundary probes; these limits and the search range are not CLI options.

A scene log reports `converged` and `target met` independently. An unreachable target can report `converged: true` while `target met` is false; exhausting the budget can leave `converged: false` even when a sampled value meets the target. A nonzero tolerance allows the search to stop on a qualifying score close to the target; zero asks it to resolve the CQ bracket within the evaluation budget. The final scene is encoded again using the selected CQ and final encoder speed, and its quality is not separately measured.

Reference and trial dimensions and frame counts must match. Before scoring, Sav1n compares the number of frames it wrote to the reference scene with the trial's demuxed video packets and stops on a mismatch; the reference is not decoded just to count its frames. VMAF pairs frames by index rather than rounded Matroska timestamps; Vship also compares frames by index. Metric errors or non-finite scores immediately abort the encode. Multiple simultaneous Vship trials can also increase GPU memory use.

## Metrics

| Metric | Backend | Interpretation | Default tolerance |
| --- | --- | --- | --- |
| VMAF | FFmpeg `libvmaf` (CPU) | Higher is better; the default target is 95. | `0.5` |
| CVVDP | Vship (`FFVship`, `FFVship-cuda`, or `FFVship-hip`) | Higher JOD is better; requires an explicit target. | `0.05` |
| Butteraugli | Vship (`FFVship`, `FFVship-cuda`, or `FFVship-hip`) | Lower distance is better; requires an explicit target. | `0.05` |
| SSIMULACRA2 | Vship (`FFVship`, `FFVship-cuda`, or `FFVship-hip`) | Higher is better, up to 100; requires an explicit target. | `0.5` |

Targets for different metrics are not interchangeable. See the [configuration guide](../how-to/configure-encoding.md) for example targets and GPU setup.

CVVDP is temporal: its score covers the whole scene and uses the reference frame rate. Its default display model is `standard_fhd`. Viewing conditions affect its predictions, so choose a matching model, especially for HDR content.

Butteraugli is a spatial image metric, not a temporal one. Sav1n takes the arithmetic mean of per-frame max-norm distances. Vship's results and its default 203-nit intensity target differ from the libjxl `butteraugli_main` tool used previously: on the same encodes, Vship reported roughly 1.4–1.7× the old distances. Re-check targets tuned for the old backend. Very small distances such as 1.5 may be unreachable within the search range, causing selection of CQ 10.

SSIMULACRA2 scores every frame pair and takes the arithmetic mean.

## Vship color interpretation

Vship converts YUV to RGB according to color tags. The Y4M pipe from VapourSynth carries only the range (`XCOLORRANGE`), so Sav1n probes the input's video stream once per file for its primaries, transfer, and matrix, and takes the range from the processed Y4M. It keeps the tags the chosen encoder can write into its bitstream and applies that same set to the FFV1 scene references and the encoder commands, so the reference and trials a metric reads carry matching tags. x265 receives `--colorprim`, `--transfer`, `--colormatrix`, and `--range`; aomenc receives `--color-primaries`, `--transfer-characteristics`, and `--matrix-coefficients`, and takes the range from the Y4M it decodes; vpxenc signals only `--color-space`, derived from the matrix, so VP9 references carry no primaries, transfer, or range. The primaries, transfer, and matrix describe the input, not the processed frames, so a VapourSynth script that converts colorimetry mislabels the output. For untagged video Vship typically uses BT.709 (matrix, primaries, and transfer) above 650 lines, or BT.470BG at or below 650 lines (BT.601 matrix, PAL primaries, and gamma 2.8). Limited range is assumed unless tagged.

Sav1n rejects full-range VapourSynth output for VP9 because vpxenc does not signal it; convert the output to limited range or choose another encoder. It also rejects subsampled AV1 output when the input has an identity (`gbr`) matrix, which requires 4:4:4 in AV1. AV1 with BT.709 primaries, sRGB transfer and an identity matrix also requires the processed Y4M to declare full range. Ensure the input color metadata describes the processed output.

If a reference and trial would be converted differently—for example, a tagged HDR, BT.2020, or full-range reference against an untagged trial—or carry tags Vship cannot convert, Sav1n stops with an error rather than scoring them with Vship. Make sure the script preserves the input's primaries, transfer, and matrix, or that the input is tagged the way the script outputs. Only basic color tags (primaries, transfer, matrix, and range) are propagated; HDR10 mastering-display / content-light metadata and dynamic HDR (HDR10+, Dolby Vision) are not preserved, and VP9 cannot signal HDR transfer or primaries in IVF. This reference/trial color validation is specific to Vship metrics; Sav1n does not apply it to VMAF.
