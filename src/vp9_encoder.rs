use crate::color_tags::ColorTags;
use crate::encoder::{Encoder, EncoderOptions};
use crate::video_header::VideoHeader;
use tokio::process::Command;

pub struct Vp9Encoder {}

unsafe impl Send for Vp9Encoder {}

unsafe impl Sync for Vp9Encoder {}

impl Encoder for Vp9Encoder {
    fn first_pass(&self, options: EncoderOptions) -> Option<Command> {
        let mut c = Command::new("vpxenc");
        c.arg("--quiet")
            .arg("--passes=2")
            .arg("--pass=1")
            .arg("-b")
            .arg("10")
            .arg("--profile=2")
            .arg(format!("--threads={}", options.threads))
            .arg(format!("--fpf={}", options.log_file))
            .arg("--end-usage=q");
        for arg in options.color.vpxenc_args() {
            c.arg(arg);
        }
        c.arg("-o").arg("/dev/null").arg(options.input);
        Some(c)
    }

    fn second_pass(&self, options: EncoderOptions) -> Command {
        let mut c = Command::new("vpxenc");
        c.arg(format!("--cq-level={}", options.cq))
            .arg(format!("--cpu-used={}", options.cpu_used))
            .arg(format!("--fpf={}", options.log_file))
            .arg("--quiet")
            .arg("--passes=2")
            .arg("--pass=2")
            .arg("--profile=2")
            .arg("--good")
            .arg("--lag-in-frames=25")
            .arg("--kf-max-dist=250")
            .arg("--auto-alt-ref=1")
            .arg("--arnr-strength=1")
            .arg("--arnr-maxframes=7")
            .arg("--enable-tpl=1")
            .arg(format!("--threads={}", options.threads))
            .arg("-b")
            .arg("10")
            .arg("--end-usage=q")
            .arg("--ivf");
        for arg in options.color.vpxenc_args() {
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

    fn validate_input(&self, header: &VideoHeader, _color: &ColorTags) -> Result<(), String> {
        if header.color_range() == Some("full") {
            return Err("vpxenc cannot signal full-range output; convert the VapourSynth output to limited range or select another encoder".into());
        }
        Ok(())
    }

    fn signalled_color(&self, color: &ColorTags) -> ColorTags {
        color.signalled_by_vpxenc()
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
    fn rejects_full_range_input() {
        let encoder = Vp9Encoder {};
        let mut header = VideoHeader::new();
        header.as_bytes = b"YUV4MPEG2 XCOLORRANGE=FULL\n".to_vec();
        assert!(encoder
            .validate_input(&header, &ColorTags::default())
            .unwrap_err()
            .contains("full-range"));
        header.as_bytes = b"YUV4MPEG2 XCOLORRANGE=LIMITED\n".to_vec();
        assert!(encoder
            .validate_input(&header, &ColorTags::default())
            .is_ok());
        header.as_bytes = b"YUV4MPEG2\n".to_vec();
        assert!(encoder
            .validate_input(&header, &ColorTags::default())
            .is_ok());
    }

    #[test]
    fn both_passes_carry_color_space() {
        let options = || EncoderOptions {
            cq: 30,
            cpu_used: 4,
            threads: 2,
            log_file: "scene.log",
            output: "out.ivf",
            input: "-",
            color: ColorTags {
                matrix: Some("bt2020nc".into()),
                ..ColorTags::default()
            },
        };
        let encoder = Vp9Encoder {};
        for command in [
            encoder.first_pass(options()).unwrap(),
            encoder.second_pass(options()),
        ] {
            assert!(args(&command).contains(&"--color-space=bt2020".to_string()));
        }
        assert!(args(&encoder.second_pass(EncoderOptions {
            color: ColorTags::default(),
            ..options()
        }))
        .iter()
        .all(|arg| !arg.starts_with("--color-space")));
    }
}
