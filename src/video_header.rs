use crate::video_header::ColorSpaceType::C420p10;
use std::fmt::Debug;
use std::io::ErrorKind;
use std::num::ParseIntError;
use std::str::Utf8Error;
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, Error};

#[derive(PartialEq, Debug, Copy, Clone)]
pub enum ColorSpaceType {
    C410,
    C411,
    C420,
    C420p10,
    C422,
    C440,
    C444,
}

#[allow(dead_code)]
#[derive(Clone)]
pub struct VideoHeader {
    pub width: u32,
    pub height: u32,
    pub rate: String,
    pub interlace: Option<String>,
    pub aspect_ratio: Option<String>,
    pub color_space_type: Option<ColorSpaceType>,
    pub as_bytes: Vec<u8>,
}

impl VideoHeader {
    #[cfg(test)]
    pub fn new() -> Self {
        VideoHeader {
            width: 240,
            height: 160,
            rate: "1234".to_string(),
            interlace: None,
            aspect_ratio: None,
            color_space_type: None,
            as_bytes: vec![],
        }
    }

    pub fn calc_frame_size(&self) -> usize {
        let ctype = self.color_space_type.as_ref().unwrap_or(&C420p10);
        let pixels: usize = (self.width * self.height) as usize;
        match ctype {
            ColorSpaceType::C410 => (pixels * 9) / 8,
            ColorSpaceType::C411 => (pixels * 3) / 2, // 12 stored bits per pixel
            ColorSpaceType::C420p10 => pixels * 3,    // 10-bit samples in 16-bit words
            ColorSpaceType::C420 => (pixels * 3) / 2, // 12 stored bits per pixel
            ColorSpaceType::C422 => pixels * 2,       // 16 stored bits per pixel
            ColorSpaceType::C440 => pixels * 2,       // 16 stored bits per pixel
            ColorSpaceType::C444 => pixels * 3,       // 24 stored bits per pixel
        }
    }

    /// The range declared by the header's `XCOLORRANGE` extension, the range
    /// the frames' samples are actually in.
    pub fn color_range(&self) -> Option<&'static str> {
        String::from_utf8_lossy(&self.as_bytes)
            .split_ascii_whitespace()
            .find_map(|param| match param {
                "XCOLORRANGE=FULL" => Some("full"),
                "XCOLORRANGE=LIMITED" => Some("limited"),
                _ => None,
            })
    }

    pub async fn write(&self, writer: &mut (impl AsyncWriteExt + Unpin)) -> io::Result<()> {
        writer.write_all(self.as_bytes.as_slice()).await
    }

    pub async fn read(reader: &mut (impl AsyncBufReadExt + Unpin)) -> io::Result<VideoHeader> {
        let mut header: Vec<u8> = Vec::with_capacity(128);
        reader.read_until(b'\x0A', &mut header).await?;
        if header.is_empty() {
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                "empty stream, no Y4M header",
            ));
        }
        if header.pop() != Some(b'\x0A') {
            return Err(Error::new(ErrorKind::UnexpectedEof, "truncated Y4M header"));
        }
        let sections = header.split(|byte| *byte == b'\x20');

        let mut width: io::Result<u32> = Err(Error::new(ErrorKind::InvalidData, "Missing Width"));
        let mut height: io::Result<u32> = Err(Error::new(ErrorKind::InvalidData, "Missing Height"));
        let mut rate: io::Result<String> = Err(Error::new(ErrorKind::InvalidData, "Missing Rate"));
        let mut interlace: Option<String> = None;
        let mut aspect_ratio: Option<String> = None;
        let mut color_space_type: Option<ColorSpaceType> = None;
        let mut first = true;

        for section in sections {
            if first {
                if section != b"YUV4MPEG2" {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        format!("Wrong magic word {:?}", String::from_utf8_lossy(section)),
                    ));
                }
                first = false;
                continue;
            }
            // Doubled or trailing separators are tolerated, as FFmpeg and
            // libaom do.
            if section.is_empty() {
                continue;
            }
            let tail = std::str::from_utf8(&section[1..])
                .map_err(|err: Utf8Error| Error::new(ErrorKind::InvalidData, err))?;
            match section[0] {
                b'W' => {
                    width = tail
                        .parse()
                        .map_err(|err: ParseIntError| Error::new(ErrorKind::InvalidData, err))
                }
                b'H' => {
                    height = tail
                        .parse()
                        .map_err(|err: ParseIntError| Error::new(ErrorKind::InvalidData, err))
                }
                b'F' => rate = Ok(tail.to_string()),
                b'I' => interlace = Some(tail.to_string()),
                b'A' => aspect_ratio = Some(tail.to_string()),
                b'C' => match tail {
                    "410" => color_space_type = Some(ColorSpaceType::C410),
                    "411" => color_space_type = Some(ColorSpaceType::C411),
                    "420p10" => color_space_type = Some(ColorSpaceType::C420p10),
                    "420" => color_space_type = Some(ColorSpaceType::C420),
                    "422" => color_space_type = Some(ColorSpaceType::C422),
                    "440" => color_space_type = Some(ColorSpaceType::C440),
                    "444" => color_space_type = Some(ColorSpaceType::C444),
                    _ => {
                        return Err(Error::new(
                            ErrorKind::InvalidData,
                            format!("Unsupported colorspace '{}'", tail),
                        ))
                    }
                },
                b'X' => {} // Preserve extension parameters in the original header.
                _ => {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        format!("Unknown parameter {:?}", String::from_utf8_lossy(section)),
                    ))
                }
            }
        }

        header.push(b'\x0A');
        Ok(VideoHeader {
            width: width?,
            height: height?,
            rate: rate?,
            interlace,
            aspect_ratio,
            color_space_type,
            as_bytes: header,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::video_header::{ColorSpaceType, VideoHeader};
    use std::io::Cursor;

    #[tokio::test]
    async fn documented_colorspaces_and_default_frame_size() {
        let reference = include_str!("../docs/reference/cli.md");
        for (tag, expected_size) in [
            ("410", 18),
            ("411", 24),
            ("420", 24),
            ("420p10", 48),
            ("422", 32),
            ("440", 32),
            ("444", 48),
        ] {
            assert!(reference.contains(&format!("`C{tag}`")));
            let input = format!("YUV4MPEG2 W4 H4 F25:1 C{tag}\n");
            let header = VideoHeader::read(&mut Cursor::new(input)).await.unwrap();
            assert_eq!(header.calc_frame_size(), expected_size);
        }
        let header = VideoHeader::read(&mut Cursor::new("YUV4MPEG2 W4 H4 F25:1\n"))
            .await
            .unwrap();
        assert_eq!(header.calc_frame_size(), 48);
    }

    #[tokio::test]
    async fn test_read() {
        let mut vec: Vec<u8> = Vec::new();
        vec.extend(b"YUV4MPEG2 W384 H288 F25:1 Ip A0:0 C420p10\x0A");
        let header = VideoHeader::read(&mut Cursor::new(vec))
            .await
            .expect("should succeed");

        assert_eq!(384, header.width);
        assert_eq!(288, header.height);
        assert_eq!("25:1", header.rate);
        assert_eq!("p", header.interlace.unwrap());
        assert_eq!(ColorSpaceType::C420p10, header.color_space_type.unwrap());
    }

    #[tokio::test]
    async fn reads_color_range_extension() {
        for (header, range) in [
            (
                &b"YUV4MPEG2 W2 H2 F1:1 C420 XCOLORRANGE=FULL\n"[..],
                Some("full"),
            ),
            (
                b"YUV4MPEG2 W2 H2 F1:1 XCOLORRANGE=LIMITED C420\n",
                Some("limited"),
            ),
            (b"YUV4MPEG2 W2 H2 F1:1 C420 XYSCSS=420\n", None),
        ] {
            let header = VideoHeader::read(&mut Cursor::new(header.to_vec()))
                .await
                .unwrap();
            assert_eq!(header.color_range(), range);
        }
    }

    #[tokio::test]
    async fn rejects_empty_stream() {
        let err = VideoHeader::read(&mut Cursor::new(Vec::new()))
            .await
            .err()
            .expect("empty stream should fail");
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "empty stream, no Y4M header");
    }

    #[tokio::test]
    async fn rejects_truncated_header() {
        let err = VideoHeader::read(&mut Cursor::new(b"YUV4MPEG2 W2 H2".to_vec()))
            .await
            .err()
            .expect("truncated header should fail");
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "truncated Y4M header");
    }

    #[tokio::test]
    async fn tolerates_extra_separators() {
        for input in [
            &b"YUV4MPEG2 W384 H288 F25:1 C420p10 \n"[..],
            &b"YUV4MPEG2 W384  H288 F25:1 C420p10\n"[..],
        ] {
            let header = VideoHeader::read(&mut Cursor::new(input))
                .await
                .expect("extra separators should parse");
            assert_eq!((header.width, header.height), (384, 288));
            assert_eq!(header.as_bytes, input);
        }
    }

    #[tokio::test]
    async fn rejects_non_utf8_unknown_parameter() {
        let input = b"YUV4MPEG2 W384 H288 F25:1 \x80value\n";
        let err = VideoHeader::read(&mut Cursor::new(input))
            .await
            .err()
            .expect("invalid parameter should fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("Unknown parameter"));
    }

    #[tokio::test]
    async fn test_write() {
        let header_bytes = b"YUV4MPEG2 W384 H288 F25:1 Ip A0:0 C420p10\x0A";
        let mut vec: Vec<u8> = Vec::new();
        vec.extend(header_bytes);
        let header = VideoHeader::read(&mut Cursor::new(vec))
            .await
            .expect("should succeed");

        let output = vec![];
        let mut buff = Cursor::new(output);
        header.write(&mut buff).await.unwrap();
        assert_eq!(buff.get_ref(), header_bytes);
    }

    #[tokio::test]
    async fn test_frame_size() {
        let mut vec: Vec<u8> = Vec::new();
        vec.extend(b"YUV4MPEG2 W640 H480 F25:1 Ip A0:0\x0A");
        let header = VideoHeader::read(&mut Cursor::new(vec))
            .await
            .expect("should succeed");

        assert_eq!(921600, header.calc_frame_size())
    }
}
