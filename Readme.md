[![codecov](https://codecov.io/gh/cogman/sav1n/branch/main/graph/badge.svg?token=GGPZGZQPO3)](https://codecov.io/gh/cogman/sav1n)
![rust build](https://github.com/cogman/sav1n/actions/workflows/rust.yml/badge.svg)
![docker build](https://github.com/cogman/sav1n/actions/workflows/docker-image.yml/badge.svg)

# Sav1n

Sav1n is a progressive VapourSynth encoding system. It runs VapourSynth once over the input, allowing slow filters such as QTGMC or KNLMeans to be used while keeping encoders busy. Scene detection and perceptual quality estimation adjust quality per scene using VMAF, ColorVideoVDP (CVVDP), Butteraugli, or SSIMULACRA2.

## Documentation

- **Tutorial**: [Encode your first video](docs/tutorials/first-encode.md) with Docker and the included example.
- **How-to guides**: [Configure an encode and GPU metrics](docs/how-to/configure-encoding.md); [develop and verify Sav1n](docs/how-to/development.md).
- **Reference**: [Command-line options and requirements](docs/reference/cli.md).
- **Explanation**: [The encoding pipeline](docs/explanation/pipeline.md); [quality metrics and the search](docs/explanation/quality-metrics.md).
