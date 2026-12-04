use crate::color_tags::ColorTags;
use crate::encoder::{Encoder, EncoderOptions};
use crate::video_header::{ColorSpaceType, VideoHeader};
use tokio::process::Command;

/// Filter keyframes without hiding them behind overlay frames. Aomenc marks
/// mode 2 experimental and warns that it may break random access. Both passes
/// must use the same setting.
const KEYFRAME_FILTERING: &str = "--enable-keyframe-filtering=1";

pub struct Av1Encoder {}

unsafe impl Send for Av1Encoder {}

unsafe impl Sync for Av1Encoder {}

impl Encoder for Av1Encoder {
    fn first_pass(&self, options: EncoderOptions) -> Option<Command> {
        let mut c = Command::new("aomenc");
        c.arg("--quiet")
            .arg("--good")
            .arg("--passes=2")
            .arg("--pass=1")
            .arg("-b")
            .arg("10")
            .arg("--kf-max-dist=250")
            .arg("--lag-in-frames=48")
            .arg("--enable-fwd-kf=1")
            .arg("--aq-mode=1")
            .arg("--enable-qm=1")
            .arg(KEYFRAME_FILTERING)
            .arg("--deltaq-mode=0")
            .arg(format!("--threads={}", options.threads))
            .arg(format!("--fpf={}", options.log_file))
            .arg("--end-usage=q");
        for arg in options.color.aomenc_args() {
            c.arg(arg);
        }
        c.arg("-o").arg("/dev/null").arg(options.input);
        Some(c)
    }

    fn second_pass(&self, options: EncoderOptions) -> Command {
        let mut c = Command::new("aomenc");
        c.arg(format!("--cq-level={}", options.cq))
            .arg(format!("--cpu-used={}", options.cpu_used))
            .arg(format!("--fpf={}", options.log_file))
            .arg("--quiet")
            .arg("--good")
            .arg("--passes=2")
            .arg("--pass=2")
            .arg("--lag-in-frames=48")
            .arg("--enable-fwd-kf=1")
            .arg("--aq-mode=1")
            .arg("--enable-qm=1")
            .arg(KEYFRAME_FILTERING)
            .arg("--deltaq-mode=0")
            .arg("--kf-max-dist=250")
            .arg("--arnr-strength=0")
            .arg(format!("--threads={}", options.threads))
            .arg("-b")
            .arg("10")
            .arg("--end-usage=q")
            .arg("--ivf");
        for arg in options.color.aomenc_args() {
            c.arg(arg);
        }
        c.arg("-o").arg(options.output).arg(options.input);
        c
    }

    fn container_format(&self) -> &'static str {
        "ivf"
    }

    fn max_cq(&self) -> u32 {
        60
    }

    fn validate_input(&self, header: &VideoHeader, color: &ColorTags) -> Result<(), String> {
        if color.matrix.as_deref() == Some("gbr")
            && header.color_space_type != Some(ColorSpaceType::C444)
        {
            return Err("aomenc cannot use the source identity color matrix with subsampled VapourSynth output; convert the output and its color metadata consistently or use 4:4:4 output".into());
        }
        if color.matrix.as_deref() == Some("gbr")
            && color.primaries.as_deref() == Some("bt709")
            && color.transfer.as_deref() == Some("iec61966-2-1")
            && header.color_range() != Some("full")
        {
            return Err("AV1 signals BT.709/sRGB identity output as full range; convert the VapourSynth output to full range and declare it in the Y4M header".into());
        }
        Ok(())
    }

    fn signalled_color(&self, color: &ColorTags) -> ColorTags {
        color.signalled_by_aomenc()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_tags::ColorTags;

    fn args(command: &Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn identity_matrix_requires_444_input() {
        let encoder = Av1Encoder {};
        let mut header = VideoHeader::new();
        let mut color = ColorTags {
            matrix: Some("gbr".into()),
            ..ColorTags::default()
        };
        header.color_space_type = Some(ColorSpaceType::C420p10);
        assert!(encoder
            .validate_input(&header, &color)
            .unwrap_err()
            .contains("identity"));
        header.color_space_type = Some(ColorSpaceType::C444);
        assert!(encoder.validate_input(&header, &color).is_ok());
        header.color_space_type = None;
        assert!(encoder.validate_input(&header, &color).is_err());
        color.matrix = Some("bt709".into());
        assert!(encoder.validate_input(&header, &color).is_ok());
    }

    #[test]
    fn srgb_identity_requires_explicit_full_range() {
        let encoder = Av1Encoder {};
        let mut header = VideoHeader::new();
        header.color_space_type = Some(ColorSpaceType::C444);
        let mut color = ColorTags {
            primaries: Some("bt709".into()),
            transfer: Some("iec61966-2-1".into()),
            matrix: Some("gbr".into()),
            ..ColorTags::default()
        };
        header.as_bytes = b"YUV4MPEG2 XCOLORRANGE=LIMITED\n".to_vec();
        assert!(encoder
            .validate_input(&header, &color)
            .unwrap_err()
            .contains("full range"));
        header.as_bytes = b"YUV4MPEG2\n".to_vec();
        assert!(encoder.validate_input(&header, &color).is_err());
        header.as_bytes = b"YUV4MPEG2 XCOLORRANGE=FULL\n".to_vec();
        assert!(encoder.validate_input(&header, &color).is_ok());
        header.as_bytes = b"YUV4MPEG2 XCOLORRANGE=LIMITED\n".to_vec();
        color.transfer = Some("bt709".into());
        assert!(encoder.validate_input(&header, &color).is_ok());
    }

    #[test]
    fn both_passes_carry_color_tags() {
        let options = || EncoderOptions {
            cq: 30,
            cpu_used: 4,
            threads: 2,
            log_file: "scene.log",
            output: "out.ivf",
            input: "-",
            color: ColorTags {
                primaries: Some("smpte170m".into()),
                transfer: Some("arib-std-b67".into()),
                matrix: Some("bt2020c".into()),
                range: Some("limited".into()),
            },
        };
        let encoder = Av1Encoder {};
        for command in [
            encoder.first_pass(options()).unwrap(),
            encoder.second_pass(options()),
        ] {
            let args = args(&command);
            for expected in [
                "--color-primaries=bt601",
                "--transfer-characteristics=hlg",
                "--matrix-coefficients=bt2020cl",
            ] {
                assert!(args.contains(&expected.to_string()), "missing {expected}");
            }
            assert!(!args.iter().any(|arg| arg.starts_with("--range")));
        }
    }

    #[test]
    fn both_passes_keep_keyframes_shown() {
        let options = || EncoderOptions {
            cq: 30,
            cpu_used: 4,
            threads: 2,
            log_file: "scene.log",
            output: "out.ivf",
            input: "-",
            ..Default::default()
        };
        let encoder = Av1Encoder {};
        for command in [
            encoder.first_pass(options()).unwrap(),
            encoder.second_pass(options()),
        ] {
            let args = args(&command);
            let filtering: Vec<_> = args
                .iter()
                .filter(|arg| arg.starts_with("--enable-keyframe-filtering"))
                .collect();
            assert_eq!(filtering, ["--enable-keyframe-filtering=1"]);
        }
    }
}
