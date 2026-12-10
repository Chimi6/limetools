//! Images for drawing: a JPEG goes in unchanged (DCTDecode); a PNG is
//! read by Sublime's decoder and written as Flate-compressed samples, with
//! its alpha channel, when it has one, as a soft mask.

use sublime::image::ColorType;

use crate::Error;
use crate::cos::{Dictionary, Object, dict, flate, name};
use crate::doc::{Document, Stream};

/// An image of a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageId(pub usize);

pub(crate) struct ImageEntry {
    pub number: u32,
    pub width: u32,
    pub height: u32,
}

impl Document {
    /// Embeds a JPEG or PNG (told apart by their signatures).
    pub fn embed_image(&mut self, bytes: &[u8]) -> Result<ImageId, Error> {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            self.embed_png(bytes)
        } else if bytes.starts_with(&[0xFF, 0xD8]) {
            self.embed_jpeg(bytes)
        } else {
            Err(Error::Image("not a JPEG or PNG".into()))
        }
    }

    /// Embeds a JPEG as it is.
    pub fn embed_jpeg(&mut self, bytes: &[u8]) -> Result<ImageId, Error> {
        let info = sublime::io::pdf::writer::jpeg_info(bytes).map_err(|e| Error::Image(e.0))?;
        let mut entries = vec![
            (&b"Type"[..], name(b"XObject")),
            (b"Subtype", name(b"Image")),
            (b"Width", Object::Integer(i64::from(info.width))),
            (b"Height", Object::Integer(i64::from(info.height))),
            (b"BitsPerComponent", Object::Integer(8)),
            (
                b"ColorSpace",
                name(match info.components {
                    1 => b"DeviceGray",
                    4 => b"DeviceCMYK",
                    _ => b"DeviceRGB",
                }),
            ),
            (b"Filter", name(b"DCTDecode")),
        ];
        if info.components == 4 && info.adobe {
            // Adobe's CMYK JPEGs are stored inverted.
            entries.push((
                b"Decode",
                Object::Array(
                    [1, 0, 1, 0, 1, 0, 1, 0]
                        .iter()
                        .map(|&v| Object::Integer(v))
                        .collect(),
                ),
            ));
        }
        let number = self.add_stream(Stream::owned(dict(entries), bytes.to_vec()));
        self.images.push(ImageEntry {
            number,
            width: info.width,
            height: info.height,
        });
        Ok(ImageId(self.images.len() - 1))
    }

    /// Embeds a PNG: its color samples, and its alpha as a soft mask when
    /// any pixel is not opaque.
    pub fn embed_png(&mut self, bytes: &[u8]) -> Result<ImageId, Error> {
        let (image, _) =
            sublime::io::png::reader::read_png(bytes).map_err(|e| Error::Image(e.0))?;
        let channels = image.color.channels();
        let pixels = image.width as usize * image.height as usize;
        let color_channels = if matches!(image.color, ColorType::Gray | ColorType::GrayAlpha) {
            1
        } else {
            3
        };
        let mut color = Vec::with_capacity(pixels * color_channels);
        let mut alpha = Vec::new();
        if image.color.has_alpha() {
            alpha.reserve(pixels);
            for px in image.pixels.chunks_exact(channels) {
                color.extend_from_slice(&px[..color_channels]);
                alpha.push(px[channels - 1]);
            }
        } else {
            color = image.pixels;
        }
        let sample = |data: &[u8], gray: bool| -> (Dictionary, Vec<u8>) {
            let d = dict(vec![
                (b"Type", name(b"XObject")),
                (b"Subtype", name(b"Image")),
                (b"Width", Object::Integer(i64::from(image.width))),
                (b"Height", Object::Integer(i64::from(image.height))),
                (b"BitsPerComponent", Object::Integer(8)),
                (
                    b"ColorSpace",
                    name(if gray { b"DeviceGray" } else { b"DeviceRGB" }),
                ),
                (b"Filter", name(b"FlateDecode")),
            ]);
            (d, flate(data))
        };
        let (mut dictionary, data) = sample(&color, color_channels == 1);
        if alpha.iter().any(|&a| a != 255) {
            let (mask_dict, mask_data) = sample(&alpha, true);
            let mask = self.add_stream(Stream::owned(mask_dict, mask_data));
            dictionary
                .0
                .push((b"SMask".to_vec(), Object::Reference(mask, 0)));
        }
        let number = self.add_stream(Stream::owned(dictionary, data));
        self.images.push(ImageEntry {
            number,
            width: image.width,
            height: image.height,
        });
        Ok(ImageId(self.images.len() - 1))
    }

    /// An image's size in pixels.
    pub fn image_size(&self, id: ImageId) -> Result<(u32, u32), Error> {
        let entry = self.images.get(id.0).ok_or(Error::NoImage)?;
        Ok((entry.width, entry.height))
    }

    pub(crate) fn image_number(&self, id: ImageId) -> Result<u32, Error> {
        Ok(self.images.get(id.0).ok_or(Error::NoImage)?.number)
    }
}
