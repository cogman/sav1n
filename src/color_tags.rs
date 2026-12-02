//! Color tags extracted from the input video stream.
//!
//! The primaries, transfer and matrix describe the colorimetry of the source
//! video, using ffprobe's names. The range comes from the processed Y4M
//! stream instead, since it states the range the samples are in. Each encoder
//! keeps only the tags it can signal (`signalled_by_*`), and that subset is
//! applied to both the FFV1 scene references and the encoder commands, so the
//! reference and the trials a metric compares report the same tags.

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColorTags {
    pub primaries: Option<String>,
    pub transfer: Option<String>,
    pub matrix: Option<String>,
    /// "limited" or "full".
    pub range: Option<String>,
}

const X265_PRIMARIES: [&str; 10] = [
    "bt709",
    "bt470m",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "film",
    "bt2020",
    "smpte428",
    "smpte431",
    "smpte432",
];

const X265_TRANSFERS: [&str; 16] = [
    "bt709",
    "bt470m",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "linear",
    "log100",
    "log316",
    "iec61966-2-4",
    "bt1361e",
    "iec61966-2-1",
    "bt2020-10",
    "bt2020-12",
    "smpte2084",
    "smpte428",
    "arib-std-b67",
];

const X265_MATRICES: [&str; 13] = [
    "bt709",
    "fcc",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "gbr",
    "ycgco",
    "bt2020nc",
    "bt2020c",
    "smpte2085",
    "chroma-derived-nc",
    "chroma-derived-c",
    "ictcp",
];

const AOM_PRIMARIES: [(&str, &str); 12] = [
    ("bt709", "bt709"),
    ("bt470m", "bt470m"),
    ("bt470bg", "bt470bg"),
    ("smpte170m", "bt601"),
    ("smpte240m", "smpte240"),
    ("film", "film"),
    ("bt2020", "bt2020"),
    ("smpte428", "xyz"),
    ("smpte431", "smpte431"),
    ("smpte432", "smpte432"),
    ("ebu3213", "ebu3213"),
    ("jedec-p22", "ebu3213"),
];

const AOM_TRANSFERS: [(&str, &str); 16] = [
    ("bt709", "bt709"),
    ("bt470m", "bt470m"),
    ("bt470bg", "bt470bg"),
    ("smpte170m", "bt601"),
    ("smpte240m", "smpte240"),
    ("linear", "lin"),
    ("log100", "log100"),
    ("log316", "log100sq10"),
    ("iec61966-2-4", "iec61966"),
    ("bt1361e", "bt1361"),
    ("iec61966-2-1", "srgb"),
    ("bt2020-10", "bt2020-10bit"),
    ("bt2020-12", "bt2020-12bit"),
    ("smpte2084", "smpte2084"),
    ("smpte428", "smpte428"),
    ("arib-std-b67", "hlg"),
];

const AOM_MATRICES: [(&str, &str); 13] = [
    ("gbr", "identity"),
    ("bt709", "bt709"),
    ("fcc", "fcc73"),
    ("bt470bg", "bt470bg"),
    ("smpte170m", "bt601"),
    ("smpte240m", "smpte240"),
    ("ycgco", "ycgco"),
    ("bt2020nc", "bt2020ncl"),
    ("bt2020c", "bt2020cl"),
    ("smpte2085", "smpte2085"),
    ("chroma-derived-nc", "chromncl"),
    ("chroma-derived-c", "chromcl"),
    ("ictcp", "ictcp"),
];

/// vpxenc color spaces supported by profile 2 (10-bit 4:2:0), keyed by the
/// matrix ffprobe reports when decoding them back. `sRGB` requires profile 1
/// or 3, so `gbr` is omitted.
const VP9_COLOR_SPACES: [(&str, &str); 5] = [
    ("bt470bg", "bt601"),
    ("bt709", "bt709"),
    ("smpte170m", "smpte170"),
    ("smpte240m", "smpte240"),
    ("bt2020nc", "bt2020"),
];

impl ColorTags {
    pub fn from_ffprobe_json(probe: &Value) -> Self {
        let stream = probe["streams"]
            .as_array()
            .and_then(|streams| streams.first());
        let tag = |name: &str| {
            stream
                .and_then(|stream| stream[name].as_str())
                .map(|value| value.trim().to_string())
                .filter(|value| !unspecified(value))
        };
        Self {
            primaries: tag("color_primaries"),
            transfer: tag("color_transfer"),
            matrix: tag("color_space"),
            range: None,
        }
    }

    /// Tags x265 can write into the HEVC VUI.
    pub fn signalled_by_x265(&self) -> Self {
        Self {
            primaries: keep(&self.primaries, &X265_PRIMARIES),
            transfer: keep(&self.transfer, &X265_TRANSFERS),
            matrix: keep(&self.matrix, &X265_MATRICES),
            range: self.range.clone(),
        }
    }

    /// Tags aomenc can write into the AV1 sequence header. aomenc has no range
    /// flag but takes the range from the Y4M it reads, which the FFV1 decoder
    /// produces from the tagged scene reference.
    pub fn signalled_by_aomenc(&self) -> Self {
        Self {
            primaries: keep_mapped(&self.primaries, &AOM_PRIMARIES),
            transfer: keep_mapped(&self.transfer, &AOM_TRANSFERS),
            matrix: keep_mapped(&self.matrix, &AOM_MATRICES),
            range: self.range.clone(),
        }
    }

    /// VP9 only signals a color space, derived from the matrix; vpxenc has no
    /// primaries, transfer or range flags.
    pub fn signalled_by_vpxenc(&self) -> Self {
        Self {
            matrix: keep_mapped(&self.matrix, &VP9_COLOR_SPACES),
            ..Self::default()
        }
    }

    /// FFmpeg output arguments that tag the frames without converting them.
    /// FFmpeg ignores `-color_primaries` and `-color_trc` for frames that
    /// carry no tags, so those are set with `setparams`. `-color_range` must
    /// match the samples' range, or FFmpeg converts them to it.
    pub fn ffmpeg_args(&self) -> Vec<String> {
        let params: Vec<String> = [
            ("color_primaries", &self.primaries),
            ("color_trc", &self.transfer),
            ("colorspace", &self.matrix),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key}={value}")))
        .collect();
        let mut args = Vec::new();
        if !params.is_empty() {
            args.push("-vf".to_string());
            args.push(format!("setparams={}", params.join(":")));
        }
        if let Some(range) = &self.range {
            args.push("-color_range".to_string());
            args.push(range.clone());
        }
        args
    }

    pub fn x265_args(&self) -> Vec<String> {
        let tags = self.signalled_by_x265();
        let mut args = Vec::new();
        push_flag(&mut args, "--colorprim", tags.primaries.as_deref());
        push_flag(&mut args, "--transfer", tags.transfer.as_deref());
        push_flag(&mut args, "--colormatrix", tags.matrix.as_deref());
        push_flag(&mut args, "--range", tags.range.as_deref());
        args
    }

    pub fn aomenc_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        push_flag(
            &mut args,
            "--color-primaries",
            lookup(&self.primaries, &AOM_PRIMARIES),
        );
        push_flag(
            &mut args,
            "--transfer-characteristics",
            lookup(&self.transfer, &AOM_TRANSFERS),
        );
        push_flag(
            &mut args,
            "--matrix-coefficients",
            lookup(&self.matrix, &AOM_MATRICES),
        );
        args
    }

    pub fn vpxenc_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        push_flag(
            &mut args,
            "--color-space",
            lookup(&self.matrix, &VP9_COLOR_SPACES),
        );
        args
    }
}

fn unspecified(tag: &str) -> bool {
    tag.is_empty() || tag.eq_ignore_ascii_case("unknown") || tag.eq_ignore_ascii_case("unspecified")
}

fn keep(tag: &Option<String>, supported: &[&str]) -> Option<String> {
    tag.clone()
        .filter(|tag| supported.contains(&tag.as_str()) && !unspecified(tag))
}

fn lookup(tag: &Option<String>, table: &[(&str, &'static str)]) -> Option<&'static str> {
    let tag = tag.as_deref()?;
    table
        .iter()
        .find(|(name, _)| *name == tag)
        .map(|(_, mapped)| *mapped)
}

fn keep_mapped(tag: &Option<String>, table: &[(&str, &'static str)]) -> Option<String> {
    lookup(tag, table).and(tag.clone())
}

fn push_flag(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        args.push(format!("{flag}={value}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tags(primaries: &str, transfer: &str, matrix: &str, range: &str) -> ColorTags {
        let tag = |value: &str| (!value.is_empty()).then(|| value.to_string());
        ColorTags {
            primaries: tag(primaries),
            transfer: tag(transfer),
            matrix: tag(matrix),
            range: tag(range),
        }
    }

    #[test]
    fn unknown_and_missing_tags_are_absent() {
        let probe = json!({"streams": [{
            "color_primaries": "unknown",
            "color_transfer": "unspecified",
            "color_space": "",
            "color_range": "unknown"
        }]});
        assert_eq!(ColorTags::from_ffprobe_json(&probe), ColorTags::default());
        assert_eq!(
            ColorTags::from_ffprobe_json(&json!({"streams": []})),
            ColorTags::default()
        );
    }

    #[test]
    fn tags_are_collected_without_the_range() {
        let probe = json!({"streams": [{
            "color_primaries": "bt2020",
            "color_transfer": "arib-std-b67",
            "color_space": "bt2020nc",
            "color_range": "pc"
        }]});
        assert_eq!(
            ColorTags::from_ffprobe_json(&probe),
            tags("bt2020", "arib-std-b67", "bt2020nc", "")
        );
    }

    #[test]
    fn ffmpeg_labels_frames_with_setparams() {
        assert_eq!(
            tags("smpte170m", "bt709", "bt470bg", "limited").ffmpeg_args(),
            [
                "-vf",
                "setparams=color_primaries=smpte170m:color_trc=bt709:colorspace=bt470bg",
                "-color_range",
                "limited",
            ]
        );
        assert_eq!(
            tags("", "", "", "full").ffmpeg_args(),
            ["-color_range", "full"]
        );
    }

    #[test]
    fn x265_passes_through_supported_names() {
        let input = tags("bt2020", "smpte2084", "bt2020nc", "full");
        assert_eq!(input.signalled_by_x265(), input);
        assert_eq!(
            input.x265_args(),
            [
                "--colorprim=bt2020",
                "--transfer=smpte2084",
                "--colormatrix=bt2020nc",
                "--range=full",
            ]
        );
        let unsupported = tags("ebu3213", "bt2020-10", "ycgco-re", "");
        assert_eq!(
            unsupported.signalled_by_x265(),
            tags("", "bt2020-10", "", "")
        );
        assert_eq!(unsupported.x265_args(), ["--transfer=bt2020-10"]);
    }

    #[test]
    fn aomenc_maps_ffprobe_names() {
        let input = tags("smpte428", "arib-std-b67", "chroma-derived-c", "full");
        assert_eq!(input.signalled_by_aomenc(), input);
        assert_eq!(
            input.aomenc_args(),
            [
                "--color-primaries=xyz",
                "--transfer-characteristics=hlg",
                "--matrix-coefficients=chromcl",
            ]
        );
        assert_eq!(
            tags("smpte170m", "log316", "bt2020c", "").aomenc_args(),
            [
                "--color-primaries=bt601",
                "--transfer-characteristics=log100sq10",
                "--matrix-coefficients=bt2020cl",
            ]
        );
        let unsupported = tags("xyz", "bt2020-10bit", "ycgco-re", "limited");
        assert_eq!(
            unsupported.signalled_by_aomenc(),
            tags("", "", "", "limited")
        );
        assert!(unsupported.aomenc_args().is_empty());
    }

    #[test]
    fn vpxenc_signals_only_a_color_space() {
        let input = tags("bt709", "bt709", "smpte170m", "full");
        assert_eq!(input.signalled_by_vpxenc(), tags("", "", "smpte170m", ""));
        assert_eq!(input.vpxenc_args(), ["--color-space=smpte170"]);
        assert_eq!(
            tags("", "", "bt470bg", "").vpxenc_args(),
            ["--color-space=bt601"]
        );
        for matrix in ["bt2020c", "gbr", "ictcp"] {
            let input = tags("", "", matrix, "");
            assert_eq!(input.signalled_by_vpxenc(), ColorTags::default());
            assert!(input.vpxenc_args().is_empty());
        }
    }

    #[test]
    fn hdr_pq_and_hlg_tags_map_for_each_encoder() {
        let pq = tags("bt2020", "smpte2084", "bt2020nc", "limited");
        assert_eq!(pq.signalled_by_x265(), pq);
        assert_eq!(pq.signalled_by_aomenc(), pq);
        assert_eq!(pq.signalled_by_vpxenc(), tags("", "", "bt2020nc", ""));
        assert_eq!(
            pq.aomenc_args(),
            [
                "--color-primaries=bt2020",
                "--transfer-characteristics=smpte2084",
                "--matrix-coefficients=bt2020ncl",
            ]
        );
        assert_eq!(pq.vpxenc_args(), ["--color-space=bt2020"]);

        let hlg = tags("bt2020", "arib-std-b67", "bt2020nc", "limited");
        assert_eq!(hlg.signalled_by_x265(), hlg);
        assert_eq!(hlg.signalled_by_aomenc(), hlg);
        assert_eq!(
            hlg.x265_args(),
            [
                "--colorprim=bt2020",
                "--transfer=arib-std-b67",
                "--colormatrix=bt2020nc",
                "--range=limited",
            ]
        );
        assert_eq!(
            hlg.aomenc_args(),
            [
                "--color-primaries=bt2020",
                "--transfer-characteristics=hlg",
                "--matrix-coefficients=bt2020ncl",
            ]
        );
    }

    #[test]
    fn empty_tags_produce_no_args() {
        let tags = ColorTags::default();
        for args in [
            tags.ffmpeg_args(),
            tags.x265_args(),
            tags.aomenc_args(),
            tags.vpxenc_args(),
        ] {
            assert!(args.is_empty());
        }
    }
}
