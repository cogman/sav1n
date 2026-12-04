use crate::color_tags::ColorTags;
use crate::video_header::VideoHeader;
use tokio::process::Command;

pub trait Encoder {
    fn first_pass(&self, options: EncoderOptions) -> Option<Command>;
    fn second_pass(&self, options: EncoderOptions) -> Command;
    fn container_format(&self) -> &'static str;
    fn max_cq(&self) -> u32;
    fn validate_input(&self, _header: &VideoHeader, _color: &ColorTags) -> Result<(), String> {
        Ok(())
    }
    /// The subset of `color` the encoder writes into its bitstream.
    fn signalled_color(&self, color: &ColorTags) -> ColorTags;
}

pub struct EncoderOptions<'t> {
    pub cpu_used: u32,
    pub threads: u32,
    pub cq: u32,
    pub log_file: &'t str,
    pub input: &'t str,
    pub output: &'t str,
    pub color: ColorTags,
}

impl Default for EncoderOptions<'_> {
    fn default() -> Self {
        EncoderOptions {
            cpu_used: 0,
            threads: 1,
            cq: 20,
            log_file: "",
            input: "",
            output: "",
            color: ColorTags::default(),
        }
    }
}
